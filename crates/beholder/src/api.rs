//! The public API of a distribution, and what changed in it.
//!
//! [`snapshot`] states the members that a consumer of a distribution can name and
//! the signature of each one, in one context. [`compare`] pairs the members of two
//! snapshots and reports the differences as facts. [`assess`] judges each difference by
//! its language's rules.
//!
//! The library reads syntax. It says what it cannot state instead of guessing: a
//! slot with [`Evidence::Unknown`] is one that the declaration has and that syntax
//! does not give, such as an inferred return type or a Rust auto trait, and a
//! [`Gap`] is a place where members can exist that the snapshot does not list,
//! such as the expansion of a macro.
//!
//! Reading a declaration's type needs the language's own type grammar, so each
//! language has an extractor here, and [`assess`] has its rules for what breaks a
//! consumer. The comparison between the two is one code path.
//!
//! # Example
//!
//! ```
//! use beholder::api::{
//!     assess, snapshot, ApiSnapshot, ContextSpec, DistributionKey, DistributionSpec, Layout,
//!     RustCrate,
//! };
//! use beholder::walk::SourceFile;
//!
//! fn at(revision: &str, source: &str) -> ApiSnapshot {
//!     let files = [SourceFile {
//!         path: "src/lib.rs".to_owned(),
//!         contents: source.to_owned(),
//!     }];
//!     let analysis = beholder::analysis::run(&files, &beholder::Config::default());
//!     let context = ContextSpec {
//!         id: "default".into(),
//!         revision: revision.to_owned(),
//!         distributions: vec![DistributionSpec {
//!             key: DistributionKey::new("shapes", None),
//!             layout: Layout::Rust(RustCrate::new("shapes", "src/lib.rs")),
//!         }],
//!     };
//!     snapshot(&analysis, &context)
//! }
//!
//! let assessment = assess(
//!     &at("1.0.0", "pub fn area(side: u32) -> u32 { side * side }"),
//!     &at("1.1.0", "pub fn area(side: u32) -> u64 { u64::from(side * side) }"),
//! );
//! assert!(assessment.is_known_break());
//! // What a result with no known break does not cover.
//! assert!(!assessment.distributions[0].limits.is_empty());
//! ```

mod assess;
mod compare;
mod go;
mod rust;
mod source;
mod text;
mod typescript;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Analysis;

pub use assess::{assess, Assessment, DistributionAssessment, Judgement, Limit, Outcome, Verdict};
pub use compare::{compare, ApiChange, ApiDelta, DistributionDelta, Presence};
pub use go::{go_target_tags, GoModule};
pub use rust::{rust_target_cfg, Edition, RustCrate};
pub use text::{NameRef, SetItem, Term, TypeText};
pub use typescript::{ModuleMode, TypeScriptEntry, TypeScriptPackage};

/// The languages, by [`crate::lang::LANGUAGES`] id, whose public API the library can
/// state.
pub const SUPPORTED_LANGUAGES: &[&str] = &["go", "rust", "typescript"];

/// The name a consumer gives one build context, such as `default`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ContextId(pub String);

impl From<&str> for ContextId {
    fn from(id: &str) -> Self {
        Self(id.to_owned())
    }
}

/// What to read a public API from: the distributions, and what configures them.
///
/// The analysis holds source and no manifests, so the caller states what a manifest
/// and a build command decide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextSpec {
    pub id: ContextId,
    /// What the snapshot calls the revision the analysis read.
    pub revision: String,
    /// Every distribution to report. A name in one that another declares resolves
    /// to that declaration.
    pub distributions: Vec<DistributionSpec>,
}

/// One distribution, and where its entry points are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DistributionSpec {
    pub key: DistributionKey,
    pub layout: Layout,
}

/// What a language needs to find a distribution's public API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Layout {
    Rust(RustCrate),
    Go(GoModule),
    TypeScript(TypeScriptPackage),
    /// A distribution in a language whose public API the library cannot state. Its
    /// snapshot has a gap and no members.
    Unsupported {
        language: String,
    },
}

/// A distribution: a crate, a Go module or an npm package.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DistributionKey {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

impl DistributionKey {
    pub fn new(name: impl Into<String>, version: Option<&str>) -> Self {
        Self {
            name: name.into(),
            version: version.map(str::to_owned),
        }
    }
}

/// What an entity is, in the terms every language shares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EntityKind {
    Module,
    Namespace,
    Type,
    TypeAlias,
    Callable,
    Field,
    Property,
    Variable,
    Constant,
    EnumMember,
    Macro,
    /// An entity of a dependency whose source is not in the analysis.
    External,
}

impl EntityKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Module => "module",
            Self::Namespace => "namespace",
            Self::Type => "type",
            Self::TypeAlias => "type-alias",
            Self::Callable => "callable",
            Self::Field => "field",
            Self::Property => "property",
            Self::Variable => "variable",
            Self::Constant => "constant",
            Self::EnumMember => "enum-member",
            Self::Macro => "macro",
            Self::External => "external",
        }
    }
}

/// An entity's identity: its distribution, its canonical path and its kind.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EntityKey {
    pub distribution: String,
    /// Present only when the context holds two versions of the distribution. A
    /// release changes the version of every entity and moves none of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub path: String,
    pub kind: EntityKind,
}

impl fmt::Display for EntityKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.path)
    }
}

/// Which consumers can use a member.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Access {
    All,
    /// Only a type a consumer derives.
    Subtypes,
}

/// How far the library could establish a slot's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Evidence {
    /// The declaration states the value, and each name in it was followed to the
    /// entity it denotes.
    Resolved,
    /// The declaration states the value, and at least one name in it was not
    /// followed to a declaration: the library did not find one, or it is in a
    /// dependency whose source is not in the analysis.
    Syntactic,
    /// The declaration has the slot and the library cannot state its value.
    Unknown,
}

/// What a slot states, which decides the capability it needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SlotClass {
    /// A name, an order, a mode or a modifier.
    Shape,
    DeclaredType,
    /// A type that no source token states.
    InferredType,
    Value,
    AutoTrait,
    /// A fact the signature contract has no slot for, which the comparison needs.
    /// [`ApiSnapshot::observations`] leaves it out.
    Library,
}

/// A slot's value.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Value {
    Text(String),
    Type(TypeText),
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(text) => f.write_str(text),
            Self::Type(text) => text.fmt(f),
        }
    }
}

/// Where a slot is in its signature, such as `parameters[1].type`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(transparent)]
pub struct SlotPath(pub Vec<SlotSegment>);

/// One step of a [`SlotPath`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SlotSegment {
    /// A named part, such as `returns`.
    Part(String),
    /// A position in an ordered list, such as the `[1]` of `parameters[1]`.
    Index(usize),
    /// An element of a set, such as the `[async]` of `modifiers[async]`.
    Element(String),
    /// A base or an implementation, by its type and, when it has one, the type it
    /// is written for.
    Base {
        base: TypeText,
        self_type: Option<TypeText>,
    },
}

impl SlotPath {
    /// A path of one named part.
    pub fn part(name: &str) -> Self {
        Self::default().then(name)
    }

    pub(crate) fn then(&self, name: &str) -> Self {
        self.push(SlotSegment::Part(name.to_owned()))
    }

    pub(crate) fn index(&self, index: usize) -> Self {
        self.push(SlotSegment::Index(index))
    }

    pub(crate) fn element(&self, element: &str) -> Self {
        self.push(SlotSegment::Element(element.to_owned()))
    }

    pub(crate) fn push(&self, segment: SlotSegment) -> Self {
        let mut segments = self.0.clone();
        segments.push(segment);
        Self(segments)
    }

    /// The path, with each type in it written by `text`.
    pub(crate) fn render(&self, text: &dyn Fn(&TypeText) -> String) -> String {
        let mut out = String::new();
        for segment in &self.0 {
            match segment {
                SlotSegment::Part(name) => {
                    if !out.is_empty() {
                        out.push('.');
                    }
                    out.push_str(name);
                }
                SlotSegment::Index(index) => out.push_str(&format!("[{index}]")),
                SlotSegment::Element(element) => out.push_str(&format!("[{element}]")),
                SlotSegment::Base { base, self_type } => {
                    out.push('[');
                    out.push_str(&text(base));
                    if let Some(self_type) = self_type {
                        out.push_str(", ");
                        out.push_str(&text(self_type));
                    }
                    out.push(']');
                }
            }
        }
        out
    }

    /// The path with each type in it written by `text`, for a consumer that spells
    /// entities by its own ids.
    pub fn with_text(&self, text: &dyn Fn(&TypeText) -> String) -> String {
        self.render(text)
    }

    /// The first named part, such as `parameters`.
    pub fn root(&self) -> &str {
        match self.0.first() {
            Some(SlotSegment::Part(name)) => name,
            _ => "",
        }
    }

    /// The last named part, such as the `type` of `parameters[1].type`.
    pub fn leaf(&self) -> &str {
        self.0
            .iter()
            .rev()
            .find_map(|segment| match segment {
                SlotSegment::Part(name) => Some(name.as_str()),
                _ => None,
            })
            .unwrap_or("")
    }
}

impl fmt::Display for SlotPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.render(&TypeText::to_string))
    }
}

/// One slot of a signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slot {
    pub path: SlotPath,
    pub class: SlotClass,
    /// Absent exactly when the evidence is [`Evidence::Unknown`].
    pub value: Option<Value>,
    pub evidence: Evidence,
}

impl Slot {
    /// Every name in the slot's value and in its path.
    pub(crate) fn names(&self) -> impl Iterator<Item = &NameRef> {
        let value = match &self.value {
            Some(Value::Type(text)) => Some(text),
            _ => None,
        };
        let bases = self.path.0.iter().filter_map(|segment| match segment {
            SlotSegment::Base { base, .. } => Some(base),
            _ => None,
        });
        value
            .into_iter()
            .chain(bases)
            .flat_map(|text| text.0.names())
    }
}

/// The facts about a member's declaration that a consumer depends on, as a list of
/// slots. A slot that is not here has no value.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    pub slots: Vec<Slot>,
}

impl Signature {
    pub(crate) fn shape(&mut self, path: SlotPath, value: impl Into<String>) {
        self.text(path, SlotClass::Shape, value);
    }

    pub(crate) fn text(&mut self, path: SlotPath, class: SlotClass, value: impl Into<String>) {
        self.slots.push(Slot {
            path,
            class,
            value: Some(Value::Text(value.into())),
            evidence: Evidence::Resolved,
        });
    }

    pub(crate) fn typed(&mut self, path: SlotPath, class: SlotClass, term: Term) {
        if term.is_empty() {
            return;
        }
        let text = TypeText(term);
        self.slots.push(Slot {
            path,
            class,
            evidence: if text.is_resolved() {
                Evidence::Resolved
            } else {
                Evidence::Syntactic
            },
            value: Some(Value::Type(text)),
        });
    }

    pub(crate) fn unknown(&mut self, path: SlotPath, class: SlotClass) {
        self.slots.push(Slot {
            path,
            class,
            value: None,
            evidence: Evidence::Unknown,
        });
    }

    /// Keeps which slots there are and no value, for a declaration that the parser
    /// did not read in full.
    pub(crate) fn forget(&mut self) {
        for slot in &mut self.slots {
            if slot.class != SlotClass::Library {
                slot.value = None;
                slot.evidence = Evidence::Unknown;
            }
        }
    }

    pub(crate) fn modifiers(&mut self, path: &SlotPath, modifiers: &BTreeSet<String>) {
        for modifier in modifiers {
            self.shape(path.then("modifiers").element(modifier), modifier.clone());
        }
    }

    /// The value of the slot at a path in its written form, such as
    /// `parameters[1].type`.
    pub fn get(&self, path: &str) -> Option<&Slot> {
        self.slots.iter().find(|slot| slot.path.to_string() == path)
    }
}

/// An entity that an external consumer can name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiMember {
    pub entity: EntityKey,
    pub kind: EntityKind,
    /// Every path by which a consumer names the member, sorted.
    pub paths: Vec<String>,
    pub access: Access,
    /// The member's signatures. Empty for an entity of another distribution that a
    /// re-export names. Several when several declarations have the member's path, such
    /// as one method in implementations for two instances of a type.
    pub signatures: Vec<Signature>,
}

/// Why members can exist that a snapshot does not list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GapReason {
    /// A macro or an attribute writes declarations when the compiler expands it.
    Expansion,
    /// A build option that the context does not set disables a declaration. The compiler
    /// does not set it by itself, and a build script can.
    UnsetOption,
    /// The analysis does not hold the source of a file the distribution needs.
    MissingSource,
    /// The library has no extractor for the language.
    UnsupportedLanguage,
    /// The file does not parse.
    ParseError,
    /// A wildcard re-export or an embedded type adds names of a dependency whose
    /// source is not in the analysis.
    ExternalNames,
    /// A declaration in another file adds to the module.
    Augmentation,
    /// A block adds names to the global scope, which no module exports.
    GlobalDeclaration,
    /// Modules that re-export each other give the members more paths than the snapshot
    /// lists.
    TooManyPaths,
    /// A re-export names something that the library did not find.
    UnresolvedExport,
}

/// A place in a distribution where members can exist that the snapshot does not
/// list. A member that a comparison finds removed under a gap may still exist.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Gap {
    /// The canonical path of the container.
    pub container: String,
    pub reason: GapReason,
    /// What the source writes there: a macro, a file or a path.
    pub detail: String,
}

/// The public API of one distribution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DistributionApi {
    pub key: DistributionKey,
    /// The language id, as [`crate::lang::LANGUAGES`] names it.
    pub language: String,
    /// Sorted by entity.
    pub members: Vec<ApiMember>,
    pub gaps: Vec<Gap>,
}

/// The public API of a context's distributions at one revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiSnapshot {
    pub revision: String,
    pub context: ContextId,
    /// In the order of the [`ContextSpec`].
    pub distributions: Vec<DistributionApi>,
}

/// State the public API of each distribution of a context.
///
/// The analysis must hold the source it read, which it does when
/// [`crate::analysis::run`] or [`crate::analysis::run_with_cache`] produced it. An
/// analysis read back from storage has no source, and its distributions have a
/// [`Gap`] and no members.
pub fn snapshot(analysis: &Analysis, context: &ContextSpec) -> ApiSnapshot {
    let sources = source::Sources::new(analysis);
    let versions = duplicated_names(&context.distributions);
    // Each language reads its distributions together, because one can name another's.
    let mut crates = Vec::new();
    let mut modules = Vec::new();
    let mut packages = Vec::new();
    for distribution in &context.distributions {
        match &distribution.layout {
            Layout::Rust(layout) => crates.push((distribution.key.clone(), layout)),
            Layout::Go(layout) => modules.push((distribution.key.clone(), layout)),
            Layout::TypeScript(layout) => packages.push((distribution.key.clone(), layout)),
            Layout::Unsupported { .. } => {}
        }
    }
    let mut crates = rust::extract(&sources, &crates, &versions).into_iter();
    let mut modules = go::extract(&sources, &modules, &versions).into_iter();
    let mut packages = typescript::extract(&sources, &packages, &versions).into_iter();
    let distributions = context
        .distributions
        .iter()
        .filter_map(|distribution| match &distribution.layout {
            Layout::Rust(_) => crates.next(),
            Layout::Go(_) => modules.next(),
            Layout::TypeScript(_) => packages.next(),
            Layout::Unsupported { language } => Some(DistributionApi {
                key: distribution.key.clone(),
                language: language.clone(),
                members: Vec::new(),
                gaps: vec![Gap {
                    container: distribution.key.name.clone(),
                    reason: GapReason::UnsupportedLanguage,
                    detail: language.clone(),
                }],
            }),
        })
        .collect();

    ApiSnapshot {
        revision: context.revision.clone(),
        context: context.id.clone(),
        distributions,
    }
}

/// The parts of an entity: its own signature, by an empty name, and that of each item
/// that a consumer can use.
type Parts = Vec<(String, Signature)>;

/// What an entity that no consumer can name declares.
struct Exposed {
    text: String,
    /// The hidden entities that it names.
    names: Vec<EntityKey>,
    /// Whether the library cannot state some of it.
    is_unknown: bool,
}

impl Exposed {
    fn new(parts: Parts, hidden_in: &dyn Fn(&Signature) -> Vec<EntityKey>) -> Self {
        let write = |text: &TypeText| {
            text.0.render(
                &|name| match name {
                    // Only the value of a constant counts in a type.
                    NameRef::Entity {
                        value: Some(value), ..
                    } => value.clone(),
                    NameRef::Entity { key, .. } => format!("@{{{key}}}"),
                    NameRef::Unresolved(written) => format!("@?{{{written}}}"),
                },
                &|_, position| format!("#{position}"),
            )
        };
        let mut lines = Vec::new();
        let mut out = Self {
            text: String::new(),
            names: Vec::new(),
            is_unknown: false,
        };
        for (name, signature) in &parts {
            for slot in &signature.slots {
                let is_label = slot.path.leaf() == "name"
                    && matches!(slot.path.0.last(), Some(SlotSegment::Part(_)));
                if is_label {
                    continue;
                }
                let value = match &slot.value {
                    Some(Value::Type(text)) => write(text),
                    Some(Value::Text(text)) => text.clone(),
                    None => "?".to_owned(),
                };
                let path = slot.path.render(&write);
                lines.push(format!("{name}\0{path}\0{value}\n"));
                // Every Rust type has an unknown auto trait slot, and
                // `Limit::Convention` names it for a hidden type.
                out.is_unknown |=
                    slot.evidence == Evidence::Unknown && slot.class != SlotClass::AutoTrait;
                // The digest would state the constant and not its value.
                out.is_unknown |= slot.names().any(|name| {
                    matches!(
                        name,
                        NameRef::Entity { key, value: None, .. } if key.kind == EntityKind::Constant
                    )
                });
            }
            out.names.extend(hidden_in(signature));
        }
        // The order of items and of implementations means nothing.
        lines.sort();
        out.text = lines.concat();
        out.names.sort();
        out.names.dedup();
        out
    }
}

/// States, for each entity that a signature names and that no consumer can name, a
/// digest of what it declares.
///
/// A consumer uses such an entity through the value it has, so a change to it can
/// break a signature whose own text stays. `describe` gives the parts of an entity of
/// these distributions.
fn expose(distributions: &mut [DistributionApi], describe: &dyn Fn(&EntityKey) -> Option<Parts>) {
    let members: BTreeSet<EntityKey> = distributions
        .iter()
        .flat_map(|d| &d.members)
        .map(|m| m.entity.clone())
        .collect();
    let hidden_in = |signature: &Signature| -> Vec<EntityKey> {
        let mut out: Vec<EntityKey> = signature
            .slots
            .iter()
            .flat_map(Slot::names)
            .filter_map(|name| match name {
                NameRef::Entity { key, .. } => Some(key),
                NameRef::Unresolved(_) => None,
            })
            .filter(|key| {
                key.kind != EntityKind::External
                    && key.kind != EntityKind::Constant
                    && !members.contains(key)
            })
            .cloned()
            .collect();
        out.sort();
        out.dedup();
        out
    };

    // Every hidden entity that a member leads to.
    let mut known: BTreeMap<EntityKey, Exposed> = BTreeMap::new();
    let mut open: Vec<EntityKey> = distributions
        .iter()
        .flat_map(|d| &d.members)
        .flat_map(|m| &m.signatures)
        .flat_map(&hidden_in)
        .collect();
    while let Some(key) = open.pop() {
        if known.contains_key(&key) {
            continue;
        }
        if let Some(parts) = describe(&key) {
            let exposed = Exposed::new(parts, &hidden_in);
            open.extend(exposed.names.iter().cloned());
            known.insert(key, exposed);
        }
    }
    let digests = digests(&known);

    for signature in distributions
        .iter_mut()
        .flat_map(|d| &mut d.members)
        .flat_map(|m| &mut m.signatures)
    {
        for key in hidden_in(signature) {
            let path = SlotPath::part("exposes").element(&key.path);
            match digests.get(&key) {
                Some(Some(digest)) => signature.text(path, SlotClass::Library, &digest[..16]),
                Some(None) => signature.unknown(path, SlotClass::Library),
                None => {}
            }
        }
    }
}

/// A digest of each entity and of all that it leads to. `None` when some of that is
/// unknown.
///
/// Entities that lead to each other share one digest. This is Tarjan's algorithm with
/// its own stack, so that a long chain of types does not overflow the thread's.
fn digests(known: &BTreeMap<EntityKey, Exposed>) -> BTreeMap<&EntityKey, Option<String>> {
    #[derive(Clone, Copy)]
    struct Mark {
        index: usize,
        low: usize,
        is_open: bool,
    }
    let mut out: BTreeMap<&EntityKey, Option<String>> = BTreeMap::new();
    let mut marks: BTreeMap<&EntityKey, Mark> = BTreeMap::new();
    let mut group: Vec<&EntityKey> = Vec::new();
    for root in known.keys() {
        if marks.contains_key(root) {
            continue;
        }
        // Each entity with how many of its names it has followed.
        let mut calls: Vec<(&EntityKey, usize)> = vec![(root, 0)];
        while let Some((key, at)) = calls.pop() {
            if at == 0 {
                let index = marks.len();
                let mark = Mark {
                    index,
                    low: index,
                    is_open: true,
                };
                marks.insert(key, mark);
                group.push(key);
            } else {
                // Back from the name before this one.
                let low = known[key].names[at - 1].clone();
                let low = marks.get(&low).filter(|m| m.is_open).map(|m| m.low);
                if let (Some(low), Some(mark)) = (low, marks.get_mut(key)) {
                    mark.low = mark.low.min(low);
                }
            }
            if let Some(name) = known[key].names.get(at) {
                calls.push((key, at + 1));
                let next = known.get_key_value(name).map(|(name, _)| name);
                if let Some(name) = next.filter(|name| !marks.contains_key(*name)) {
                    calls.push((name, 0));
                }
                continue;
            }
            let mark = marks[key];
            if mark.low != mark.index {
                continue;
            }
            // Everything above this entity in the group leads back to it.
            let start = group.iter().rposition(|k| *k == key).unwrap_or(0);
            let mut together = group.split_off(start);
            together.sort();
            let mut material = String::new();
            let mut is_unknown = false;
            let mut outside: BTreeSet<&EntityKey> = BTreeSet::new();
            for one in &together {
                material.push_str(&format!("{one}\n{}", known[*one].text));
                is_unknown |= known[*one].is_unknown;
                outside.extend(
                    known[*one]
                        .names
                        .iter()
                        .filter(|n| together.binary_search(n).is_err()),
                );
            }
            for name in outside {
                match out.get(name) {
                    Some(Some(digest)) => material.push_str(&format!("{name}={digest}\n")),
                    Some(None) => is_unknown = true,
                    None => {}
                }
            }
            let digest = (!is_unknown).then(|| crate::hash::hex_sha256(material.as_bytes()));
            for one in together {
                if let Some(mark) = marks.get_mut(one) {
                    mark.is_open = false;
                }
                out.insert(one, digest.clone());
            }
        }
    }
    out
}

/// Whether to stop listing the consumer paths of a distribution: there are many, and
/// many for each member. A large package has many members, and that is no reason.
fn has_too_many_paths(paths: usize, members: usize) -> bool {
    paths > 50_000 && paths > 8 * members
}

/// The distributions of which the context has more than one version, so that their
/// entities need the version in their keys.
fn duplicated_names(distributions: &[DistributionSpec]) -> BTreeSet<String> {
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for distribution in distributions {
        *seen.entry(&distribution.key.name).or_default() += 1;
    }
    seen.into_iter()
        .filter(|(_, count)| *count > 1)
        .map(|(name, _)| name.to_owned())
        .collect()
}

/// One observation of a snapshot, in the terms of the semantic-oracle model, so
/// that an evaluation grades the data a consumer receives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiObservation<'s> {
    PublicApiMember {
        distribution: &'s DistributionKey,
        entity: &'s EntityKey,
        path: &'s str,
        access: Access,
    },
    Signature {
        distribution: &'s DistributionKey,
        entity: &'s EntityKey,
        slot: &'s SlotPath,
        class: SlotClass,
        value: &'s Value,
    },
}

impl ApiSnapshot {
    /// Every member path and every slot the snapshot states. An unknown slot states
    /// nothing, so it is not here.
    pub fn observations(&self) -> Vec<ApiObservation<'_>> {
        let mut out = Vec::new();
        for distribution in &self.distributions {
            for member in &distribution.members {
                for path in &member.paths {
                    out.push(ApiObservation::PublicApiMember {
                        distribution: &distribution.key,
                        entity: &member.entity,
                        path,
                        access: member.access,
                    });
                }
                for slot in member.signatures.iter().flat_map(|s| &s.slots) {
                    let Some(value) = &slot.value else { continue };
                    if slot.class == SlotClass::Library {
                        continue;
                    }
                    out.push(ApiObservation::Signature {
                        distribution: &distribution.key,
                        entity: &member.entity,
                        slot: &slot.path,
                        class: slot.class,
                        value,
                    });
                }
            }
        }
        out
    }
}
