//! Whether a change breaks a consumer, by each language's rules.
//!
//! [`compare`](super::compare()) states facts. [`assess`] judges them. It says
//! [`Verdict::Breaking`] for a change that a consumer exists for which compiled
//! before and does not after. It cannot prove the opposite, because a comparison
//! sees only what a snapshot states, so a clean result is
//! [`Outcome::NoKnownBreak`] and comes with its limits.
//!
//! Each ecosystem agrees that some breaks do not count, such as an added name that
//! collides with a consumer's own. [`Limit::Convention`] names them.

mod go;
mod rust;
mod typescript;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::compare::{ApiChange, ApiDelta, DistributionDelta, Pairing, Presence};
use super::text::{NameRef, SetItem, Term, TypeText};
use super::{
    Access, ApiMember, ApiSnapshot, EntityKey, EntityKind, Evidence, Gap, GapReason, Slot,
    SlotPath, SlotSegment, Value,
};

/// What a change does to a consumer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    /// Every consumer that the ecosystem's conventions cover still compiles.
    Compatible,
    /// The change can break a consumer, and what a snapshot states does not decide.
    Unknown,
    /// A consumer exists that the change breaks.
    Breaking,
}

/// One change with its verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Judgement {
    pub change: ApiChange,
    pub verdict: Verdict,
    /// Why, for a person who reads the result.
    pub reason: String,
}

/// What a comparison of one distribution proves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    KnownBreak,
    /// Nothing the comparison sees breaks a consumer. The limits say what it does
    /// not see.
    NoKnownBreak,
}

/// Something that a break can hide behind.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "limit", rename_all = "kebab-case")]
pub enum Limit {
    /// Slots that the library cannot compare, by what they state, such as
    /// `auto-traits`.
    UnknownSlots { slot: String, count: usize },
    /// Changes whose effect the library cannot decide.
    UndecidedChanges { count: usize },
    /// A place where a snapshot can lack members.
    Gap { gap: Gap },
    /// The two snapshots do not both hold the distribution.
    NotCompared { reason: String },
    /// A break that this check never reports, because the signature design accepts
    /// missing it or the ecosystem does not count it.
    Convention { reason: String },
}

/// What a comparison of one distribution means for its consumers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DistributionAssessment {
    pub name: String,
    pub language: String,
    pub outcome: Outcome,
    /// Every change, the breaking ones first.
    pub judgements: Vec<Judgement>,
    /// What the outcome does not cover.
    pub limits: Vec<Limit>,
}

/// A comparison with the verdict on each change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assessment {
    pub delta: ApiDelta,
    pub distributions: Vec<DistributionAssessment>,
    /// Why there is nothing to judge, when the snapshots are of different contexts.
    pub limits: Vec<Limit>,
}

impl Assessment {
    /// Whether any distribution has a change that breaks a consumer.
    pub fn is_known_break(&self) -> bool {
        self.distributions
            .iter()
            .any(|d| d.outcome == Outcome::KnownBreak)
    }
}

/// Compare two snapshots of one context, and judge each change by the rules of its
/// language.
pub fn assess(before: &ApiSnapshot, after: &ApiSnapshot) -> Assessment {
    let delta = super::compare(before, after);
    let pairing = Pairing::new(before, after);
    let sides = Sides {
        pairing: &pairing,
        before: Index::new(before),
        after: Index::new(after),
    };
    let distributions = delta
        .distributions
        .iter()
        .map(|d| distribution(&sides, d))
        .collect();
    let limits = if delta.unpaired_contexts.is_empty() {
        Vec::new()
    } else {
        vec![Limit::NotCompared {
            reason: "The snapshots are of two contexts.".to_owned(),
        }]
    };
    Assessment {
        distributions,
        delta,
        limits,
    }
}

fn index(snapshot: &ApiSnapshot) -> BTreeMap<&EntityKey, &ApiMember> {
    let mut out = BTreeMap::new();
    for member in snapshot.distributions.iter().flat_map(|d| &d.members) {
        // The distribution that declares a member states its signature.
        let known = out.entry(&member.entity).or_insert(member);
        if known.signatures.is_empty() {
            *known = member;
        }
    }
    out
}

fn distribution(sides: &Sides<'_>, delta: &DistributionDelta) -> DistributionAssessment {
    let context = Context { sides, delta };
    let mut judgements: Vec<Judgement> = delta
        .changes
        .iter()
        .map(|change| {
            let (verdict, reason) = match context.judge(change) {
                (Verdict::Breaking, _) if context.is_hidden(change) => {
                    unknown("The documentation hides the item, which says that it is not public.")
                }
                (Verdict::Breaking, _) if context.can_be_rewritten(change) => {
                    unknown("An attribute macro can write the declaration in another way.")
                }
                judged => judged,
            };
            Judgement {
                change: change.clone(),
                verdict,
                reason: reason.to_owned(),
            }
        })
        .collect();
    judgements.sort_by_key(|j| std::cmp::Reverse(j.verdict));

    let mut limits = Vec::new();
    match delta.presence {
        Presence::Both => {}
        Presence::BeforeOnly => limits.push(Limit::NotCompared {
            reason: "Only the snapshot before has the distribution.".to_owned(),
        }),
        Presence::AfterOnly => limits.push(Limit::NotCompared {
            reason: "Only the snapshot after has the distribution.".to_owned(),
        }),
    }
    let mut unknown: BTreeMap<String, usize> = BTreeMap::new();
    let mut undecided = 0;
    for judgement in judgements.iter().filter(|j| j.verdict == Verdict::Unknown) {
        match &judgement.change {
            ApiChange::SlotUnknown { slot, .. } => {
                *unknown.entry(slot.leaf().to_owned()).or_default() += 1;
            }
            _ => undecided += 1,
        }
    }
    limits.extend(
        unknown
            .into_iter()
            .map(|(slot, count)| Limit::UnknownSlots { slot, count }),
    );
    if undecided > 0 {
        limits.push(Limit::UndecidedChanges { count: undecided });
    }
    let mut gaps: Vec<&Gap> = delta.gaps_before.iter().chain(&delta.gaps_after).collect();
    gaps.sort();
    gaps.dedup();
    limits.extend(gaps.into_iter().map(|gap| Limit::Gap { gap: gap.clone() }));
    let conventions = match delta.language.as_str() {
        "rust" => rust::CONVENTIONS,
        "go" => go::CONVENTIONS,
        "typescript" => typescript::CONVENTIONS,
        _ => &[],
    };
    limits.extend(conventions.iter().map(|reason| Limit::Convention {
        reason: (*reason).to_owned(),
    }));

    DistributionAssessment {
        name: delta.name.clone(),
        language: delta.language.clone(),
        outcome: if judgements.iter().any(|j| j.verdict == Verdict::Breaking) {
            Outcome::KnownBreak
        } else {
            Outcome::NoKnownBreak
        },
        judgements,
        limits,
    }
}

type Judged = (Verdict, &'static str);

const fn breaking(reason: &'static str) -> Judged {
    (Verdict::Breaking, reason)
}

const fn compatible(reason: &'static str) -> Judged {
    (Verdict::Compatible, reason)
}

const fn unknown(reason: &'static str) -> Judged {
    (Verdict::Unknown, reason)
}

const OPEN_TYPE: Judged =
    unknown("A name in the type can be an alias or a re-export, so the two types can be one.");

struct Sides<'s> {
    pairing: &'s Pairing<'s>,
    before: Index<'s>,
    after: Index<'s>,
}

/// A snapshot's members by what the rules look them up by.
struct Index<'s> {
    by_key: BTreeMap<&'s EntityKey, &'s ApiMember>,
    by_path: BTreeMap<&'s str, Vec<&'s ApiMember>>,
    /// By distribution and canonical path.
    by_entity: BTreeMap<(&'s str, &'s str), Vec<&'s ApiMember>>,
}

impl<'s> Index<'s> {
    fn new(snapshot: &'s ApiSnapshot) -> Self {
        let mut out = Self {
            by_key: index(snapshot),
            by_path: BTreeMap::new(),
            by_entity: BTreeMap::new(),
        };
        for &member in out.by_key.values() {
            let key = (
                member.entity.distribution.as_str(),
                member.entity.path.as_str(),
            );
            out.by_entity.entry(key).or_default().push(member);
        }
        for member in snapshot.distributions.iter().flat_map(|d| &d.members) {
            for path in &member.paths {
                out.by_path.entry(path).or_default().push(member);
            }
        }
        out
    }

    fn get(&self, key: &EntityKey) -> Option<&'s ApiMember> {
        self.by_key.get(key).copied()
    }

    /// The members with a consumer path.
    fn at(&self, path: &str) -> &[&'s ApiMember] {
        self.by_path.get(path).map_or(&[], Vec::as_slice)
    }

    /// The items that a member holds, by their canonical paths in Rust.
    fn items(&self, member: &'s ApiMember) -> impl Iterator<Item = &'s ApiMember> {
        let distribution = member.entity.distribution.as_str();
        // `Service2` sorts between `Service` and `Service::`.
        let prefix = format!("{}::", member.entity.path);
        let found: Vec<&'s ApiMember> = self
            .by_entity
            .range((distribution, prefix.as_str())..)
            .take_while(|((of, path), _)| *of == distribution && path.starts_with(&prefix))
            .flat_map(|(_, members)| members.iter().copied())
            .collect();
        found.into_iter()
    }

    /// The member that holds another one, by its canonical path.
    fn holder(&self, member: &ApiMember, language: &str) -> Option<&'s ApiMember> {
        let distribution = member.entity.distribution.as_str();
        let holders = if language == "rust" {
            let (path, _) = member.entity.path.rsplit_once("::")?;
            self.by_entity.get(&(distribution, path))?
        } else {
            // The name of a TypeScript member can have a dot in it.
            let path = member.entity.path.as_str();
            path.rmatch_indices('.')
                .find_map(|(at, _)| self.by_entity.get(&(distribution, &path[..at])))?
        };
        holders.iter().copied().find(|m| {
            matches!(
                m.kind,
                EntityKind::Type | EntityKind::EnumMember | EntityKind::Module
            )
        })
    }
}

/// What the rules of a language read.
struct Context<'c> {
    sides: &'c Sides<'c>,
    delta: &'c DistributionDelta,
}

/// Which snapshot a type text is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Before,
    After,
}

/// One changed slot, with its member on both sides.
struct Changed<'c> {
    before: &'c ApiMember,
    after: &'c ApiMember,
    slot: &'c SlotPath,
    old: Option<&'c Value>,
    new: Option<&'c Value>,
}

impl Changed<'_> {
    fn text(&self, side: Side) -> Option<&TypeText> {
        match if side == Side::Before {
            self.old
        } else {
            self.new
        } {
            Some(Value::Type(text)) => Some(text),
            _ => None,
        }
    }

    fn added(&self) -> bool {
        self.old.is_none()
    }

    fn removed(&self) -> bool {
        self.new.is_none()
    }

    /// The path of the list entry that holds the slot, such as `parameters[1]`, and
    /// whether each side has the entry.
    fn entry(&self, list: &str) -> Option<(SlotPath, bool, bool)> {
        let at = self
            .slot
            .0
            .iter()
            .rposition(|s| matches!(s, SlotSegment::Part(name) if name == list))?;
        let entry = SlotPath(self.slot.0.get(..at + 2)?.to_vec());
        let has = |member: &ApiMember| slots(member).any(|slot| slot.path.0.starts_with(&entry.0));
        Some((entry.clone(), has(self.before), has(self.after)))
    }
}

fn slots(member: &ApiMember) -> impl Iterator<Item = &Slot> {
    member.signatures.iter().flat_map(|s| &s.slots)
}

/// A slot's value in its written form.
fn text_of(member: &ApiMember, path: &str) -> Option<String> {
    slots(member)
        .find(|slot| slot.path.to_string() == path)
        .and_then(|slot| slot.value.as_ref())
        .map(ToString::to_string)
}

fn has(member: &ApiMember, path: &str) -> bool {
    text_of(member, path).is_some()
}

impl<'c> Context<'c> {
    /// Whether the documentation hides the member that a change is about.
    fn is_hidden(&self, change: &ApiChange) -> bool {
        let member = match change {
            ApiChange::MemberAdded { member } | ApiChange::MemberRemoved { member } => Some(member),
            ApiChange::PathAdded { member, .. }
            | ApiChange::PathRemoved { member, .. }
            | ApiChange::AccessChanged { member, .. }
            | ApiChange::SlotChanged { member, .. }
            | ApiChange::SlotUnknown { member, .. } => self.sides.before.get(member),
        };
        let is_in_hidden_module = |path: &String| {
            ancestors(path).any(|ancestor| {
                let at = self.sides.before.at(ancestor);
                at.iter().any(|m| has(m, "hidden"))
            })
        };
        match change {
            ApiChange::PathRemoved { path, .. } => is_in_hidden_module(path),
            _ => member.is_some_and(|member| {
                has(member, "hidden") || member.paths.iter().all(is_in_hidden_module)
            }),
        }
    }

    /// Whether a macro has the last word on the declaration that a change is about: one
    /// on the declaration, or on what holds it.
    fn can_be_rewritten(&self, change: &ApiChange) -> bool {
        let is_expanded = |member: Option<&'c ApiMember>, side: Side| {
            let holders = std::iter::successors(member, |member| self.owner(member, side));
            holders.take(64).any(|member| has(member, "expanded"))
        };
        match change {
            ApiChange::SlotChanged { member, .. } => {
                let after = self.sides.pairing.after_of(member);
                let after = after.and_then(|key| self.sides.after.get(key));
                is_expanded(self.sides.before.get(member), Side::Before)
                    || is_expanded(after, Side::After)
            }
            ApiChange::MemberAdded { member } => {
                is_expanded(self.sides.after.get(&member.entity), Side::After)
            }
            ApiChange::MemberRemoved { member } => {
                is_expanded(self.sides.before.get(&member.entity), Side::Before)
            }
            ApiChange::PathRemoved { member, .. } => {
                is_expanded(self.sides.before.get(member), Side::Before)
            }
            _ => false,
        }
    }

    /// Whether what a type implements, or its methods, can be in source that the
    /// snapshot after did not read. Such source can be in any module.
    fn can_hide_implementations(&self) -> bool {
        self.delta.gaps_after.iter().any(|gap| {
            matches!(
                gap.reason,
                GapReason::Expansion
                    | GapReason::MissingSource
                    | GapReason::ParseError
                    | GapReason::UnsetOption
            )
        })
    }

    fn judge(&self, change: &'c ApiChange) -> Judged {
        match change {
            ApiChange::PathAdded { .. } => compatible("A new path takes nothing away."),
            ApiChange::SlotUnknown { .. } => {
                unknown("The library cannot compare this part of the signature.")
            }
            ApiChange::AccessChanged { before, .. } => {
                if *before == Access::All {
                    breaking("Only a derived type can use the member now.")
                } else if self.delta.language == "typescript" {
                    unknown("A subclass that overrides the member must open it too.")
                } else {
                    compatible("Every consumer can use the member now.")
                }
            }
            ApiChange::PathRemoved { member, path } => match self.sides.before.get(member) {
                Some(member) => self.removed(member, path),
                None => unknown("The member is not in the snapshot before."),
            },
            ApiChange::MemberRemoved { member } => member
                .paths
                .iter()
                .map(|path| self.removed(member, path))
                .max_by_key(|(verdict, _)| *verdict)
                .unwrap_or_else(|| unknown("The member had no path.")),
            ApiChange::MemberAdded { member } => self.added(member),
            ApiChange::SlotChanged {
                member,
                slot,
                before,
                after,
            } => {
                let old = self.sides.before.get(member);
                let new = self
                    .sides
                    .pairing
                    .after_of(member)
                    .and_then(|key| self.sides.after.get(key));
                let (Some(old), Some(new)) = (old, new) else {
                    return unknown("One snapshot does not state the member.");
                };
                let changed = Changed {
                    before: old,
                    after: new,
                    slot,
                    old: before.as_ref(),
                    new: after.as_ref(),
                };
                match self.delta.language.as_str() {
                    _ if slot.root() == "exposes" => unknown(
                        "A declaration that the signature exposes and that no path names changed.",
                    ),
                    _ if slot.root() == "alternatives" => {
                        unknown("Another declaration of the name can serve the consumer.")
                    }
                    "rust" => rust::slot(self, &changed),
                    "go" => go::slot(self, &changed),
                    "typescript" => typescript::slot(self, &changed),
                    _ => unknown("The library has no rules for the language."),
                }
            }
        }
    }

    /// A consumer path that the snapshot after does not have.
    fn removed(&self, member: &ApiMember, path: &str) -> Judged {
        let is_name = |kind: EntityKind| {
            !matches!(
                kind,
                EntityKind::Type
                    | EntityKind::TypeAlias
                    | EntityKind::Namespace
                    | EntityKind::Module
                    | EntityKind::Macro
            )
        };
        let replaced = self.sides.after.at(path).iter().any(|other| {
            is_name(other.kind) == is_name(member.kind)
                || other.kind == EntityKind::External
                || member.kind == EntityKind::External
        });
        if replaced {
            return unknown("Another kind of declaration has the path now.");
        }
        // A snapshot that stops listing paths can leave this one out.
        let mut gaps = self.delta.gaps_before.iter().chain(&self.delta.gaps_after);
        if gaps.any(|gap| gap.reason == GapReason::TooManyPaths) {
            return unknown("A snapshot does not list every path.");
        }
        // Whatever still has the longest part of the path is what would hold the
        // member. A gap there can hide it.
        // Several declarations can have it, such as an interface and a namespace.
        let (containers, name) = ancestors(path)
            .find_map(|ancestor| {
                let containers = self.sides.after.at(ancestor);
                let name = path[ancestor.len()..].trim_start_matches([':', '.', '#']);
                (!containers.is_empty()).then_some((containers, name))
            })
            .unwrap_or((&[], ""));
        let is_indirect = containers.iter().any(|container| {
            matches!(container.kind, EntityKind::TypeAlias | EntityKind::External)
        });
        if is_indirect {
            return unknown("What holds the member is another name for a type that can have it.");
        }
        // The type can have the item from somewhere else now.
        let is_inherited = containers.iter().any(|container| {
            container.kind == EntityKind::Type
                && match self.delta.language.as_str() {
                    // No trait gives a type a field.
                    "rust" => {
                        member.kind != EntityKind::Field && rust::gains_item(self, container, name)
                    }
                    "go" => {
                        text_of(container, "underlying").is_some_and(|text| go::embeds(&text, name))
                    }
                    _ => typescript::can_inherit(self, container, name, 0),
                }
        });
        if is_inherited {
            return unknown("The type can have the item from a trait, an interface or a base.");
        }
        let can_hide = |container: &&ApiMember| {
            self.delta
                .gaps_after
                .iter()
                .filter(|gap| gap.reason != GapReason::GlobalDeclaration)
                .any(|gap| gap.container == container.entity.path)
                || (container.kind == EntityKind::Type && self.can_hide_implementations())
                || slots(container).any(|slot| {
                    // A macro that derives an implementation can write methods.
                    slot.path.root() == "bases" && slot.evidence == Evidence::Unknown
                })
        };
        let hidden = if containers.is_empty() {
            !self.delta.gaps_after.is_empty()
        } else {
            containers.iter().any(can_hide)
        };
        if hidden {
            return unknown(
                "The path is gone from what the source writes, and a macro, a missing file or a dependency can still provide it.",
            );
        }
        breaking("A consumer that names the path finds nothing.")
    }

    fn added(&self, member: &'c ApiMember) -> Judged {
        let Some(parent) = self.parent(member) else {
            return compatible("A new name takes nothing away.");
        };
        match self.delta.language.as_str() {
            "rust" => rust::added(self, parent, member),
            "go" => go::added(parent, member),
            "typescript" => typescript::added(parent, member),
            _ => unknown("The library has no rules for the language."),
        }
    }

    /// The type that a new member is part of, as the snapshot before has it.
    fn parent(&self, member: &ApiMember) -> Option<&'c ApiMember> {
        let after = self.sides.after.holder(member, &self.delta.language)?;
        self.sides
            .before
            .get(self.sides.pairing.before_of(&after.entity)?)
    }

    /// The member that holds another one, on either side.
    fn owner(&self, member: &ApiMember, side: Side) -> Option<&'c ApiMember> {
        self.side(side).holder(member, &self.delta.language)
    }

    fn side(&self, side: Side) -> &'c Index<'c> {
        match side {
            Side::Before => &self.sides.before,
            Side::After => &self.sides.after,
        }
    }

    /// A type's text with its aliases replaced by what they name, in the terms of
    /// the snapshot before. `None` when it has a name that can be an alias that
    /// the library cannot see through.
    fn settled(&self, text: &TypeText, side: Side) -> Option<Term> {
        self.expand(&text.0, side, 0)
    }

    fn expand(&self, term: &Term, side: Side, depth: usize) -> Option<Term> {
        if depth > 16 {
            return None;
        }
        Some(match term {
            Term::Text(_) | Term::Parameter { .. } => term.clone(),
            Term::Name(NameRef::Unresolved(_)) => return None,
            Term::Name(NameRef::Entity {
                key,
                canonical,
                value,
            }) => {
                if !canonical {
                    return None;
                }
                match key.kind {
                    EntityKind::External => {
                        let nominal = match self.delta.language.as_str() {
                            "rust" => rust::is_nominal(&key.path),
                            "typescript" => typescript::is_nominal(&key.path),
                            _ => false,
                        };
                        return nominal.then(|| term.clone());
                    }
                    EntityKind::TypeAlias => {
                        let alias = self.side(side).get(key)?;
                        // A generic alias needs its arguments, and an associated
                        // type its implementation.
                        if slots(alias).any(|s| {
                            s.path.root() == "type-parameters" || s.path.root() == "bounds"
                        }) || text_of(alias, "language-kind")? == "associated-type"
                        {
                            return None;
                        }
                        let ty = slots(alias).find(|s| s.path == SlotPath::part("type"))?;
                        let Some(Value::Type(ty)) = &ty.value else {
                            return None;
                        };
                        self.expand(&ty.0, side, depth + 1)?
                    }
                    _ => {
                        // Only the value of a constant counts in a type.
                        if key.kind == EntityKind::Constant {
                            return Some(Term::Text(value.clone()?));
                        }
                        // A consumer cannot name the type, and what it can do with a
                        // value of it is not stated.
                        let member = self.side(side).get(key);
                        if key.kind == EntityKind::Type && member.is_none() {
                            return None;
                        }
                        // A type that another name replaced can still be that one.
                        let is_replaced = side == Side::Before
                            && self.sides.pairing.after_of(key).is_none()
                            && member.is_some_and(|member| {
                                member.paths.iter().any(|path| {
                                    self.sides.after.at(path).iter().any(|other| {
                                        matches!(
                                            other.kind,
                                            EntityKind::TypeAlias | EntityKind::External
                                        )
                                    })
                                })
                            });
                        if is_replaced {
                            return None;
                        }
                        let unified = match side {
                            Side::Before => key,
                            Side::After => self.sides.pairing.before_of(key).unwrap_or(key),
                        };
                        Term::Name(NameRef::Entity {
                            key: unified.clone(),
                            canonical: true,
                            value: None,
                        })
                    }
                }
            }
            Term::Sequence(items) => Term::Sequence(
                items
                    .iter()
                    .map(|item| self.expand(item, side, depth))
                    .collect::<Option<_>>()?,
            ),
            Term::Set { separator, items } => Term::Set {
                separator: separator.clone(),
                items: items
                    .iter()
                    .map(|item| {
                        Some(SetItem {
                            key: item.key.clone(),
                            term: self.expand(&item.term, side, depth)?,
                        })
                    })
                    .collect::<Option<_>>()?,
            },
        })
    }

    /// Both types with their aliases followed, when they are proven to be two types.
    fn distinct(&self, changed: &Changed<'_>) -> Distinct {
        let (Some(old), Some(new)) = (changed.text(Side::Before), changed.text(Side::After)) else {
            return Distinct::Open;
        };
        let (Some(old), Some(new)) = (
            self.settled(old, Side::Before),
            self.settled(new, Side::After),
        ) else {
            return Distinct::Open;
        };
        let (old, new) = (Written::new(&old), Written::new(&new));
        if old.exact == new.exact {
            Distinct::Same
        } else {
            Distinct::Different(old, new)
        }
    }
}

enum Distinct {
    /// One type, through an alias.
    Same,
    Different(Written, Written),
    /// The library cannot say.
    Open,
}

/// A settled type.
struct Written {
    /// The text, with type parameters by position.
    exact: String,
    has_parameters: bool,
}

impl Written {
    fn new(term: &Term) -> Self {
        let parameters = std::cell::Cell::new(false);
        let exact = term.render(
            &|name| match name {
                NameRef::Entity { key, .. } => format!("@{{{}:{}}}", key.distribution, key.path),
                NameRef::Unresolved(written) => format!("@?{{{written}}}"),
            },
            &|name, position| {
                // A lifetime or a label is no type.
                if !name.starts_with('\'') && position != "label" {
                    parameters.set(true);
                }
                if position == "label" {
                    "_".to_owned()
                } else if name.starts_with('\'') {
                    format!("'{}", position.replace('\'', ""))
                } else {
                    format!("#{position}")
                }
            },
        );
        Self {
            exact,
            has_parameters: parameters.get(),
        }
    }
}

/// The paths above a consumer path, the nearest first.
fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    let mut at = Some(path);
    std::iter::from_fn(move || {
        let path = at?;
        at = ["::", ".", "#"]
            .iter()
            .filter_map(|separator| path.rfind(separator))
            .max()
            .map(|end| &path[..end]);
        at
    })
}

/// The items of a set, or the one item of a text that is no set.
fn items<'t>(term: &'t Term, separator: &str) -> Vec<&'t Term> {
    match term {
        Term::Set {
            separator: own,
            items,
        } if own == separator => items.iter().map(|item| &item.term).collect(),
        Term::Sequence(parts) => match parts.as_slice() {
            [only] => items(only, separator),
            _ => vec![term],
        },
        _ => vec![term],
    }
}
