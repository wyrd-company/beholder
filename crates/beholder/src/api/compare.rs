//! What changed between two snapshots of a context.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::text::{NameRef, TypeText};
use super::{
    Access, ApiMember, ApiSnapshot, ContextId, DistributionApi, DistributionKey, EntityKey,
    EntityKind, Evidence, Gap, Slot, SlotPath, SlotSegment, Value,
};

/// One difference between two snapshots. It states a fact and does not judge it.
///
/// `member` is the entity's key in the snapshot before, except for a member that
/// only the snapshot after has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "kebab-case")]
pub enum ApiChange {
    MemberAdded {
        member: ApiMember,
    },
    MemberRemoved {
        member: ApiMember,
    },
    PathAdded {
        member: EntityKey,
        path: String,
    },
    PathRemoved {
        member: EntityKey,
        path: String,
    },
    AccessChanged {
        member: EntityKey,
        before: Access,
        after: Access,
    },
    /// A slot's value differs, or only one side has the slot.
    SlotChanged {
        member: EntityKey,
        slot: SlotPath,
        before: Option<Value>,
        after: Option<Value>,
    },
    /// The snapshots cannot say whether the slot changed.
    SlotUnknown {
        member: EntityKey,
        slot: SlotPath,
    },
}

/// Which snapshots hold a distribution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Presence {
    Both,
    BeforeOnly,
    AfterOnly,
}

/// What changed in one distribution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DistributionDelta {
    pub name: String,
    pub language: String,
    /// The version in each snapshot that has the distribution.
    pub before: Option<DistributionKey>,
    pub after: Option<DistributionKey>,
    pub presence: Presence,
    /// Empty when only one snapshot holds the distribution.
    pub changes: Vec<ApiChange>,
    /// Where each snapshot can lack members.
    pub gaps_before: Vec<Gap>,
    pub gaps_after: Vec<Gap>,
}

/// What changed between two snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiDelta {
    pub before: String,
    pub after: String,
    /// The context of both snapshots.
    pub context: Option<ContextId>,
    /// The contexts, when each snapshot has its own. Members of different contexts
    /// do not compare, so there are no distributions then.
    pub unpaired_contexts: Vec<ContextId>,
    pub distributions: Vec<DistributionDelta>,
}

impl ApiDelta {
    /// Whether the comparison found no difference. A slot that it could not compare
    /// is not a difference.
    pub fn is_unchanged(&self) -> bool {
        self.unpaired_contexts.is_empty()
            && self.distributions.iter().all(|d| {
                d.presence == Presence::Both
                    && d.changes
                        .iter()
                        .all(|c| matches!(c, ApiChange::SlotUnknown { .. }))
            })
    }
}

/// Compare two snapshots of one context, distribution by distribution.
///
/// Members pair by the consumer paths they share, so a declaration that moves behind
/// an unchanged re-export is no change, and neither is a signature that names it.
pub fn compare(before: &ApiSnapshot, after: &ApiSnapshot) -> ApiDelta {
    let mut delta = ApiDelta {
        before: before.revision.clone(),
        after: after.revision.clone(),
        context: None,
        unpaired_contexts: Vec::new(),
        distributions: Vec::new(),
    };
    if before.context != after.context {
        delta.unpaired_contexts = vec![before.context.clone(), after.context.clone()];
        return delta;
    }
    delta.context = Some(before.context.clone());

    let pairing = Pairing::new(before, after);
    let pairs = distribution_pairs(before, after);
    for (old, new) in pairs {
        let named = new.or(old);
        let Some(named) = named else { continue };
        let presence = match (old, new) {
            (Some(_), Some(_)) => Presence::Both,
            (Some(_), None) => Presence::BeforeOnly,
            _ => Presence::AfterOnly,
        };
        let changes = match (old, new) {
            (Some(old), Some(new)) => pairing.changes(old, new),
            _ => Vec::new(),
        };
        delta.distributions.push(DistributionDelta {
            name: named.key.name.clone(),
            language: named.language.clone(),
            before: old.map(|d| d.key.clone()),
            after: new.map(|d| d.key.clone()),
            presence,
            changes,
            gaps_before: old.map(|d| d.gaps.clone()).unwrap_or_default(),
            gaps_after: new.map(|d| d.gaps.clone()).unwrap_or_default(),
        });
    }
    delta
}

type DistributionPair<'s> = (Option<&'s DistributionApi>, Option<&'s DistributionApi>);

/// Distributions pair by name. When a context has several versions of one, equal
/// versions pair first and the rest pair in order.
fn distribution_pairs<'s>(
    before: &'s ApiSnapshot,
    after: &'s ApiSnapshot,
) -> Vec<DistributionPair<'s>> {
    let mut rest: Vec<&DistributionApi> = after.distributions.iter().collect();
    let mut found: BTreeMap<usize, &DistributionApi> = BTreeMap::new();
    for exact in [true, false] {
        for (index, old) in before.distributions.iter().enumerate() {
            if found.contains_key(&index) {
                continue;
            }
            let matching = rest.iter().position(|new| {
                if exact {
                    new.key == old.key
                } else {
                    new.key.name == old.key.name
                }
            });
            if let Some(position) = matching {
                found.insert(index, rest.remove(position));
            }
        }
    }
    before
        .distributions
        .iter()
        .enumerate()
        .map(|(index, old)| (Some(old), found.get(&index).copied()))
        .chain(rest.into_iter().map(|new| (None, Some(new))))
        .collect()
}

/// A signature's slots by path.
type Slots<'m> = BTreeMap<String, &'m Slot>;

/// Which entity of one snapshot is which entity of the other.
pub(super) struct Pairing<'s> {
    /// The key after, by the key before.
    after: BTreeMap<&'s EntityKey, &'s EntityKey>,
    /// The key before, by the key after.
    before: BTreeMap<&'s EntityKey, &'s EntityKey>,
    /// The members of both snapshots.
    members: BTreeSet<&'s EntityKey>,
}

impl<'s> Pairing<'s> {
    pub fn new(before: &'s ApiSnapshot, after: &'s ApiSnapshot) -> Self {
        let mut pairing = Self {
            after: BTreeMap::new(),
            before: BTreeMap::new(),
            members: BTreeSet::new(),
        };
        let old = members(before);
        let new = members(after);
        pairing.members.extend(old.keys());
        pairing.members.extend(new.keys());

        // Every pair with a path in common, most shared paths first.
        let mut by_path: BTreeMap<(EntityKind, &str), Vec<&'s EntityKey>> = BTreeMap::new();
        for (key, paths) in &new {
            for path in paths {
                by_path.entry((key.kind, path)).or_default().push(key);
            }
        }
        let mut candidates: BTreeMap<(&'s EntityKey, &'s EntityKey), Vec<&str>> = BTreeMap::new();
        for (key, paths) in &old {
            for path in paths {
                for other in by_path.get(&(key.kind, *path)).into_iter().flatten() {
                    candidates.entry((key, other)).or_default().push(path);
                }
            }
        }
        let mut candidates: Vec<_> = candidates.into_iter().collect();
        candidates.sort_by(|((a, b), shared), ((c, d), others)| {
            others
                .len()
                .cmp(&shared.len())
                .then_with(|| shared.first().cmp(&others.first()))
                .then_with(|| (a != b).cmp(&(c != d)))
                .then_with(|| (&a.path, &b.path).cmp(&(&c.path, &d.path)))
                .then_with(|| (a, b).cmp(&(c, d)))
        });
        for ((key, other), _) in candidates {
            pairing.pair(key, other);
        }
        // Entities that share no path pair by their own.
        for key in old.keys() {
            if let Some((other, _)) = new.get_key_value(*key) {
                pairing.pair(key, other);
            }
        }
        pairing
    }

    pub fn after_of(&self, before: &EntityKey) -> Option<&'s EntityKey> {
        self.after.get(before).copied()
    }

    pub fn before_of(&self, after: &EntityKey) -> Option<&'s EntityKey> {
        self.before.get(after).copied()
    }

    fn pair(&mut self, before: &'s EntityKey, after: &'s EntityKey) {
        if !self.after.contains_key(before) && !self.before.contains_key(after) {
            self.after.insert(before, after);
            self.before.insert(after, before);
        }
    }

    /// The name of a key after in the terms of the snapshot before.
    fn unify<'k>(&'k self, key: &'k EntityKey, is_after: bool) -> &'k EntityKey {
        if is_after {
            self.before.get(key).copied().unwrap_or(key)
        } else {
            key
        }
    }

    fn changes(&self, old: &'s DistributionApi, new: &'s DistributionApi) -> Vec<ApiChange> {
        let mut out = Vec::new();
        let new_members: BTreeMap<&EntityKey, &ApiMember> =
            new.members.iter().map(|m| (&m.entity, m)).collect();
        let mut seen = BTreeSet::new();
        for before in &old.members {
            let after = self
                .after
                .get(&before.entity)
                .and_then(|key| new_members.get(*key));
            let Some(after) = after else {
                out.push(ApiChange::MemberRemoved {
                    member: before.clone(),
                });
                continue;
            };
            seen.insert(&after.entity);
            self.member(before, after, &mut out);
        }
        for after in &new.members {
            if !seen.contains(&after.entity) {
                out.push(ApiChange::MemberAdded {
                    member: after.clone(),
                });
            }
        }
        out
    }

    fn member(&self, before: &ApiMember, after: &ApiMember, out: &mut Vec<ApiChange>) {
        let member = &before.entity;
        for path in before.paths.iter().filter(|p| !after.paths.contains(p)) {
            out.push(ApiChange::PathRemoved {
                member: member.clone(),
                path: path.clone(),
            });
        }
        for path in after.paths.iter().filter(|p| !before.paths.contains(p)) {
            out.push(ApiChange::PathAdded {
                member: member.clone(),
                path: path.clone(),
            });
        }
        if before.access != after.access {
            out.push(ApiChange::AccessChanged {
                member: member.clone(),
                before: before.access,
                after: after.access,
            });
        }
        let old: Vec<Slots<'_>> = self.signatures(before, false);
        let new: Vec<Slots<'_>> = self.signatures(after, true);
        if old.len() <= 1 && new.len() <= 1 {
            let none = Slots::new();
            self.signature(
                member,
                None,
                old.first().unwrap_or(&none),
                new.first().unwrap_or(&none),
                out,
            );
            return;
        }
        // Several declarations have the name, such as one method in implementations
        // for several instances of a type. The equal ones pair, and then the ones in
        // the same implementation.
        let mut old: Vec<Option<Slots<'_>>> = old.into_iter().map(Some).collect();
        let mut new: Vec<Option<Slots<'_>>> = new.into_iter().map(Some).collect();
        let mut pairs = Vec::new();
        for is_pair in [Self::is_equal, Self::is_in_same_place] {
            for one in &mut old {
                let found = one.as_ref().and_then(|one| {
                    new.iter()
                        .position(|other| other.as_ref().is_some_and(|o| is_pair(self, one, o)))
                });
                if let Some(at) = found {
                    pairs.push((one.take(), new[at].take()));
                }
            }
        }
        pairs.extend(old.into_iter().flatten().map(|one| (Some(one), None)));
        pairs.extend(new.into_iter().flatten().map(|one| (None, Some(one))));
        let none = Slots::new();
        for (index, (old, new)) in pairs.iter().enumerate() {
            self.signature(
                member,
                Some(index),
                old.as_ref().unwrap_or(&none),
                new.as_ref().unwrap_or(&none),
                out,
            );
        }
    }

    fn is_equal(&self, old: &Slots<'_>, new: &Slots<'_>) -> bool {
        old.len() == new.len()
            && old.iter().all(|(path, slot)| {
                new.get(path).is_some_and(|other| {
                    let both_unknown =
                        slot.evidence == Evidence::Unknown && other.evidence == Evidence::Unknown;
                    both_unknown
                        || matches!(self.compare(Some(slot), Some(other)), Comparison::Same)
                })
            })
    }

    fn is_in_same_place(&self, old: &Slots<'_>, new: &Slots<'_>) -> bool {
        let place = |slots: &Slots<'_>, is_after| {
            slots
                .get("impl.self-type")
                .and_then(|slot| match &slot.value {
                    Some(Value::Type(text)) => Some(self.exact(text, is_after)),
                    _ => None,
                })
        };
        place(old, false) == place(new, true)
    }

    /// The differences between two signatures. `alternative` counts the declarations
    /// of a member that has several.
    fn signature(
        &self,
        member: &EntityKey,
        alternative: Option<usize>,
        old: &Slots<'_>,
        new: &Slots<'_>,
        out: &mut Vec<ApiChange>,
    ) {
        let mut paths: Vec<&String> = old.keys().chain(new.keys()).collect();
        paths.sort();
        paths.dedup();
        let (before, after) = (old, new);
        for path in paths {
            let (old, new) = (old.get(path).copied(), new.get(path).copied());
            let Some(slot) = old.or(new) else { continue };
            // What a signature exposes is compared where both sides expose it. When
            // the other side still names it, a consumer can name it on that side, and
            // nothing compares the two. Otherwise the text that names it differs.
            if slot.path.root() == "exposes" && (old.is_none() || new.is_none()) {
                let other = if old.is_none() { before } else { after };
                if names_entity(other, &slot.path) {
                    out.push(ApiChange::SlotUnknown {
                        member: member.clone(),
                        slot: slot.path.clone(),
                    });
                }
                continue;
            }
            // A type parameter compares by position.
            if slot.path.leaf() == "name"
                && path.contains("type-parameters[")
                && old.is_some()
                && new.is_some()
            {
                continue;
            }
            let at = match alternative {
                Some(index) => {
                    let mut at = SlotPath::part("alternatives").index(index);
                    at.0.extend(slot.path.0.iter().cloned());
                    at
                }
                None => slot.path.clone(),
            };
            match self.compare(old, new) {
                Comparison::Same => {}
                Comparison::Changed => out.push(ApiChange::SlotChanged {
                    member: member.clone(),
                    slot: at,
                    before: old.and_then(|s| s.value.clone()),
                    after: new.and_then(|s| s.value.clone()),
                }),
                Comparison::Unknown => out.push(ApiChange::SlotUnknown {
                    member: member.clone(),
                    slot: at,
                }),
            }
        }
    }

    /// Each signature's slots by their path in the terms of the snapshot before.
    fn signatures<'m>(&self, member: &'m ApiMember, is_after: bool) -> Vec<Slots<'m>> {
        member
            .signatures
            .iter()
            .map(|signature| {
                signature
                    .slots
                    .iter()
                    .map(|slot| {
                        let path = slot.path.render(&|text| self.exact(text, is_after));
                        (path, slot)
                    })
                    .collect()
            })
            .collect()
    }

    fn compare(&self, before: Option<&Slot>, after: Option<&Slot>) -> Comparison {
        let unknown = |slot: Option<&Slot>| slot.is_some_and(|s| s.evidence == Evidence::Unknown);
        if unknown(before) || unknown(after) {
            return Comparison::Unknown;
        }
        let value = |slot: Option<&Slot>| slot.and_then(|s| s.value.clone());
        match (value(before), value(after)) {
            (Some(Value::Type(before)), Some(Value::Type(after))) => {
                if self.loose(&before, false) != self.loose(&after, true) {
                    Comparison::Changed
                } else if self.exact(&before, false) != self.exact(&after, true)
                    || has_unresolved(&before)
                    || has_unresolved(&after)
                    || self.has_open_constant(&before, false)
                    || self.has_open_constant(&after, true)
                {
                    Comparison::Unknown
                } else {
                    Comparison::Same
                }
            }
            (before, after) if before == after => Comparison::Same,
            _ => Comparison::Changed,
        }
    }

    /// Whether a type depends on a constant that is no member and whose value the library
    /// cannot state, so that nothing else reports a change to it.
    fn has_open_constant(&self, text: &TypeText, is_after: bool) -> bool {
        text.0.names().into_iter().any(|name| match name {
            NameRef::Entity {
                key, value: None, ..
            } => {
                key.kind == EntityKind::Constant
                    && !self.members.contains(self.unify(key, is_after))
            }
            _ => false,
        })
    }

    /// A type text with every name as its entity in the snapshot before.
    fn exact(&self, text: &TypeText, is_after: bool) -> String {
        text.0.render(
            &|name| match name {
                NameRef::Entity { key, value, .. } => {
                    let key = self.unify(key, is_after);
                    format!(
                        "@{{{}{}{}:{}}}{}",
                        key.distribution,
                        key.version
                            .as_ref()
                            .map(|v| format!("@{v}"))
                            .unwrap_or_default(),
                        key.kind.as_str(),
                        key.path,
                        // A consumer cannot see a constant that is no member, so
                        // its value is part of the type.
                        value
                            .as_ref()
                            .filter(|_| !self.members.contains(key))
                            .map(|v| format!("={v}"))
                            .unwrap_or_default()
                    )
                }
                NameRef::Unresolved(written) => format!("@?{{{written}}}"),
            },
            &|_, position| format!("#{position}"),
        )
    }

    /// As [`Self::exact`], with every name that can denote the same entity as
    /// another name written alike: two texts that differ here are different types.
    fn loose(&self, text: &TypeText, is_after: bool) -> String {
        text.0.render(
            &|name| match name {
                NameRef::Entity { key, canonical, .. } => {
                    if *canonical {
                        self.exact(&TypeText(super::Term::Name(name.clone())), is_after)
                    } else {
                        // A path in a dependency can be a re-export.
                        let last = key.path.rsplit([':', '.', '#']).next().unwrap_or("");
                        format!("~{}:{last}", key.distribution)
                    }
                }
                NameRef::Unresolved(_) => "~".to_owned(),
            },
            &|_, position| format!("#{position}"),
        )
    }
}

fn members(snapshot: &ApiSnapshot) -> BTreeMap<&EntityKey, BTreeSet<&str>> {
    let mut out: BTreeMap<&EntityKey, BTreeSet<&str>> = BTreeMap::new();
    for member in snapshot.distributions.iter().flat_map(|d| &d.members) {
        out.entry(&member.entity)
            .or_default()
            .extend(member.paths.iter().map(String::as_str));
    }
    out
}

/// Whether a signature names the entity of an `exposes` slot.
fn names_entity(slots: &Slots<'_>, exposes: &SlotPath) -> bool {
    let Some(SlotSegment::Element(path)) = exposes.0.last() else {
        return false;
    };
    slots.values().any(|slot| {
        slot.names()
            .any(|name| matches!(name, NameRef::Entity { key, .. } if key.path == *path))
    })
}

fn has_unresolved(text: &TypeText) -> bool {
    text.0
        .names()
        .into_iter()
        .any(|name| matches!(name, NameRef::Unresolved(_)))
}

enum Comparison {
    Same,
    Changed,
    Unknown,
}
