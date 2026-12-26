//! What breaks a TypeScript consumer that compiles with `strict`.
//!
//! TypeScript compares types by structure, so a changed type is proven to break only
//! where both sides are unions of primitives and literals.

use std::collections::BTreeSet;

use super::super::{ApiMember, EntityKind, Term, Value};
use super::{
    breaking, compatible, items, text_of, unknown, Changed, Context, Judged, Side, OPEN_TYPE,
};

pub(super) const CONVENTIONS: &[&str] = &[
    "A new class member or optional member can collide with one that a consumer's subclass or object declares. TypeScript packages do not count it as a break.",
    "A type that the compiler infers is not compared, unless an annotation states it.",
    "The verdicts hold for a consumer that compiles with `strict`.",
    "A call is judged, and not a function that a consumer passes as a value.",
    "A value can get a narrower type. A check for what it no longer is, or a later assignment to a variable whose type the consumer left out, then does not compile.",
];

/// Standard library interfaces that are no alias.
pub(super) fn is_nominal(path: &str) -> bool {
    const ALIASES: &[&str] = &[
        "Awaited",
        "ConstructorParameters",
        "Exclude",
        "Extract",
        "InstanceType",
        "NoInfer",
        "NonNullable",
        "Omit",
        "OmitThisParameter",
        "Parameters",
        "Partial",
        "Pick",
        "PropertyKey",
        "Readonly",
        "Record",
        "Required",
        "ReturnType",
        "ThisParameterType",
        "ArrayBufferLike",
        "EventListener",
    ];
    path.strip_prefix("typescript/lib/")
        .and_then(|rest| rest.rsplit_once('#'))
        .is_some_and(|(_, name)| !ALIASES.contains(&name))
}

pub(super) fn added(parent: &ApiMember, member: &ApiMember) -> Judged {
    let kind = text_of(parent, "language-kind").unwrap_or_default();
    let is_optional = text_of(member, "modifiers[optional]").is_some();
    let is_abstract = text_of(member, "modifiers[abstract]").is_some();
    match kind.as_str() {
        "interface" if is_optional => compatible("The new member is optional."),
        "interface" => breaking("An object that a consumer writes lacks the new member."),
        "class" if is_abstract && !is_optional && !is_closed(parent) => {
            breaking("A subclass that a consumer writes lacks the new member.")
        }
        "enum" | "const-enum" => {
            breaking("A record that lists every member of the enum lacks the new one.")
        }
        "class" if !is_optional && text_of(parent, "private-fields").as_deref() != Some("true") => {
            unknown("An object that a consumer writes in place of the class lacks the new member.")
        }
        _ => compatible("A new name takes nothing away."),
    }
}

/// Whether no consumer can derive a class or construct it.
fn is_closed(class: &ApiMember) -> bool {
    text_of(class, "constructors[0].access").as_deref() == Some("private") || is_type_only(class)
}

/// Whether every path of a member is exported as a type only.
fn is_type_only(member: &ApiMember) -> bool {
    let is_marked = |path: &String| {
        super::slots(member)
            .filter(|slot| slot.path.root() == "type-only")
            .any(|slot| slot.path == super::SlotPath::part("type-only").element(path))
    };
    !member.paths.is_empty() && member.paths.iter().all(is_marked)
}

/// Whether a member had a value that a consumer could use.
fn has_value(context: &Context<'_>, member: &ApiMember) -> bool {
    let is_value = |member: &ApiMember| match member.kind {
        EntityKind::Type => text_of(member, "language-kind").as_deref() != Some("interface"),
        EntityKind::TypeAlias | EntityKind::Namespace => false,
        _ => true,
    };
    if member.kind != EntityKind::Namespace {
        return is_value(member);
    }
    // A namespace has one when something in it does. The members of an interface in it
    // are no values of the namespace.
    let distribution = member.entity.distribution.as_str();
    let prefix = format!("{}.", member.entity.path);
    let members = &context.sides.before.by_entity;
    members
        .range((distribution, prefix.as_str())..)
        .take_while(|((of, path), _)| *of == distribution && path.starts_with(&prefix))
        .flat_map(|(_, members)| members)
        .any(|member| {
            is_value(member)
                && context
                    .owner(member, Side::Before)
                    .is_none_or(|owner| owner.kind != EntityKind::Type || is_value(owner))
        })
}

/// A path of a value that is exported as a type only on one side.
fn exported_as_type(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    let is_new_path = match changed.slot.0.last() {
        Some(super::SlotSegment::Element(path)) => !changed.before.paths.contains(path),
        _ => false,
    };
    if changed.removed() {
        compatible("A consumer can use the value too.")
    } else if is_new_path {
        compatible("A new path takes nothing away.")
    } else if changed.before.kind == EntityKind::External {
        unknown("The name can be one of a type.")
    } else if !has_value(context, changed.before) {
        if changed.before.kind == EntityKind::Namespace {
            // One that it does not export gives it a value too.
            unknown("The namespace can have had no value.")
        } else {
            compatible("The name had no value.")
        }
    } else {
        breaking("A consumer cannot use the value of a name that is exported as a type only.")
    }
}

/// Whether a member is a variable of a namespace, which a consumer can assign to. The
/// variable of a module is read-only to a consumer.
fn is_writable(context: &Context<'_>, member: &ApiMember) -> bool {
    let is_variable = matches!(
        text_of(member, "language-kind").as_deref(),
        Some("let" | "var")
    );
    let entity = &member.entity;
    let holder = entity.path.rsplit_once('.').and_then(|(path, _)| {
        let before = &context.sides.before.by_entity;
        before.get(&(entity.distribution.as_str(), path))
    });
    is_variable && holder.is_some()
}

/// Whether a type can have a member of a name from what it extends.
pub(super) fn can_inherit(
    context: &Context<'_>,
    owner: &ApiMember,
    name: &str,
    depth: usize,
) -> bool {
    let bases = super::slots(owner)
        .filter(|slot| slot.path.root() == "bases" && slot.path.leaf() == "type");
    bases.into_iter().any(|slot| {
        let Some(super::NameRef::Entity { key, .. }) = slot.names().next() else {
            return true;
        };
        let Some(base) = context.sides.after.get(key) else {
            return true;
        };
        let path = format!("{}.{name}", base.entity.path);
        let has_member = context
            .sides
            .after
            .by_entity
            .contains_key(&(base.entity.distribution.as_str(), path.as_str()));
        depth > 16
            || base.kind != EntityKind::Type
            || has_member
            || can_inherit(context, base, name, depth + 1)
    })
}

/// Whether a consumer writes values of the type that holds a member, reads them, or
/// both.
fn is_interface_member(context: &Context<'_>, member: &ApiMember) -> bool {
    context
        .owner(member, Side::Before)
        .and_then(|owner| text_of(owner, "language-kind"))
        .as_deref()
        == Some("interface")
}

pub(super) fn slot(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    if changed.slot.root() == "type-only" {
        return exported_as_type(context, changed);
    }
    let kind = |member: &ApiMember| text_of(member, "language-kind");
    if changed.slot.root() != "language-kind" && kind(changed.before) != kind(changed.after) {
        return unknown("The declaration has another form.");
    }
    let judged = use_of(context, changed);
    // What a caller does not notice, a class that a consumer writes can.
    let is_signature = changed.slot.leaf() != "name"
        && matches!(
            changed.slot.root(),
            "parameters"
                | "returns"
                | "type-parameters"
                | "get"
                | "set"
                | "type"
                | "call-signatures"
        );
    let is_member = context
        .owner(changed.before, Side::Before)
        .is_some_and(|owner| owner.kind == EntityKind::Type);
    if judged.0 == super::Verdict::Compatible && is_signature && is_member {
        return unknown("A type that a consumer derives has the old declaration.");
    }
    judged
}

fn use_of(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    let root = changed.slot.root();
    // With several signatures, a change to one can be another overload's.
    let is_overloaded = |list: &str| {
        [changed.before, changed.after]
            .iter()
            .any(|m| super::slots(m).any(|s| s.path.to_string().starts_with(&format!("{list}[1]"))))
    };
    match root {
        "overloads" | "index-signatures" | "construct-signatures" => {
            unknown("Another signature can accept the call.")
        }
        "constructors" | "call-signatures" if is_overloaded(root) => {
            unknown("Another signature can accept the call.")
        }
        "constructors" | "call-signatures" | "parameters" | "returns" => {
            if root == "constructors" && is_type_only(changed.before) {
                return unknown("A consumer could not call the constructor.");
            }
            // No consumer calls a private constructor.
            if root == "constructors"
                && changed.slot.leaf() != "access"
                && is_closed(changed.before)
            {
                return compatible("A consumer could not call the constructor.");
            }
            // Every slot of one side can be absent when the function has overloads
            // on the other.
            if root != "constructors" && is_overloaded("overloads") {
                return unknown("The function has several signatures on one side.");
            }
            signature(context, changed)
        }
        "type-parameters" => type_parameter(context, changed),
        "bases" => unknown("The type has another structure only where a member changes."),
        "modifiers" => modifier(context, changed),
        "get" | "set" => {
            if changed.removed() {
                breaking(if root == "get" {
                    "A consumer cannot read the property."
                } else {
                    "A consumer cannot write the property."
                })
            } else if changed.added() {
                compatible("A consumer can do more with the property.")
            } else if root == "get" {
                produced(context, changed)
            } else {
                accepted(context, changed)
            }
        }
        "type" => match changed.before.kind {
            EntityKind::Field => field(context, changed),
            EntityKind::Variable if !is_writable(context, changed.before) => {
                produced(context, changed)
            }
            _ => both(context, changed),
        },
        "value" => unknown("A consumer that depends on the value sees another one."),
        "private-fields" => unknown("An object of the same structure is not the class."),
        "language-kind" => unknown("The declaration has another form."),
        _ => unknown("The library has no rule for this part of a signature."),
    }
}

fn signature(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    let leaf = changed.slot.leaf();
    // A consumer can write an object with the call signature too.
    let is_written = changed.slot.root() == "call-signatures";
    let Some((entry, old, new)) = changed.entry("parameters") else {
        return match leaf {
            "returns" if changed.added() || changed.removed() => {
                unknown("One side infers the type.")
            }
            "returns" if is_written => both(context, changed),
            "returns" => produced(context, changed),
            "access" => {
                let rank = |value: Option<&Value>| match value.map(ToString::to_string).as_deref() {
                    None => 0,
                    Some("protected") => 1,
                    _ => 2,
                };
                if rank(changed.new) > rank(changed.old) {
                    breaking("A consumer cannot call the constructor.")
                } else {
                    compatible("More consumers can call the constructor.")
                }
            }
            _ => unknown("The signature has another form."),
        };
    };
    // `this` is the first entry, so the others move when only one side has it.
    let has_this = |member: &ApiMember| {
        let list = super::SlotPath(entry.0[..entry.0.len() - 1].to_vec());
        text_of(member, &format!("{list}[0].name")).as_deref() == Some("this")
    };
    if has_this(changed.before) != has_this(changed.after) {
        return unknown("Only one side has a `this` parameter.");
    }
    if !old {
        let mode = text_of(changed.after, &format!("{entry}.mode"));
        let ty = text_of(changed.after, &format!("{entry}.type")).unwrap_or_default();
        return if mode.as_deref() == Some("rest") && !ty.ends_with("[]") {
            // `...a: [string]` needs an argument.
            unknown("A rest parameter can need arguments.")
        } else if matches!(mode.as_deref(), Some("optional" | "rest")) {
            compatible("A call can leave the new parameter out.")
        } else {
            breaking("A call lacks the new parameter.")
        };
    }
    if !new {
        let has_rest = super::slots(changed.after).any(|slot| {
            slot.path.leaf() == "mode"
                && slot.value.as_ref().map(ToString::to_string).as_deref() == Some("rest")
        });
        return if has_rest {
            unknown("A rest parameter can take the argument.")
        } else {
            breaking("A call passes a parameter that the function does not take.")
        };
    }
    match leaf {
        "name" => compatible("A caller does not name parameters."),
        "mode" => {
            let mode = |value: Option<&Value>| value.map(ToString::to_string).unwrap_or_default();
            match (mode(changed.old).as_str(), mode(changed.new).as_str()) {
                ("", "optional") => compatible("A call can leave the parameter out."),
                ("optional", "") => breaking("A call that leaves the parameter out lacks it."),
                _ => unknown("The parameter has another form."),
            }
        }
        "type" if changed.added() || changed.removed() => unknown("One side infers the type."),
        "type" if is_written => both(context, changed),
        "type" => accepted(context, changed),
        _ => unknown("The parameter has another form."),
    }
}

fn type_parameter(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    let Some((entry, old, new)) = changed.entry("type-parameters") else {
        return unknown("The type parameter has no position.");
    };
    let is_function = changed.before.kind == EntityKind::Callable;
    if !old {
        let has_default = text_of(changed.after, &format!("{entry}.default")).is_some();
        return if has_default && !is_function {
            compatible("The type parameter has a default.")
        } else if is_function {
            unknown("The compiler can infer the new parameter.")
        } else {
            breaking("A consumer that names the type lacks an argument.")
        };
    }
    if !new {
        return breaking("A consumer that writes the argument passes too many.");
    }
    match changed.slot.leaf() {
        "bounds" if changed.added() => {
            let bound = changed
                .text(Side::After)
                .and_then(|text| context.settled(text, Side::After));
            let Some(bound) = bound else {
                return OPEN_TYPE;
            };
            let accepts_most = items(&bound, " | ")
                .into_iter()
                .flat_map(|item| items(item, " | "))
                .any(|item| {
                    let text = super::Written::new(item).exact;
                    matches!(text.as_str(), "any" | "unknown" | "{}")
                });
            if accepts_most {
                unknown("Almost every type satisfies the constraint.")
            } else {
                breaking("A type that a consumer uses does not satisfy the constraint.")
            }
        }
        "bounds" if changed.removed() => {
            unknown("Every type satisfies the constraint, and the compiler can infer another one.")
        }
        "default" if changed.added() => compatible("The argument can be left out."),
        "default" if changed.removed() => breaking("A consumer that uses the default lacks it."),
        _ => unknown("The type parameter has another form."),
    }
}

fn modifier(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    let name = changed
        .old
        .or(changed.new)
        .map(ToString::to_string)
        .unwrap_or_default();
    match (name.as_str(), changed.added()) {
        ("optional", true) => breaking("A consumer that reads the member can find `undefined`."),
        ("optional", false) if is_interface_member(context, changed.before) => {
            breaking("An object that a consumer writes can lack the member.")
        }
        ("optional", false) => unknown("A subclass can lack the member."),
        ("readonly", true) => breaking("A consumer cannot write the member."),
        ("readonly", false) => compatible("A consumer can write the member."),
        ("abstract", true)
            if is_closed(changed.before)
                || context
                    .owner(changed.before, Side::Before)
                    .is_some_and(is_closed) =>
        {
            unknown("A consumer could not derive the class or construct it.")
        }
        ("abstract", true) => breaking("A consumer must write a subclass that has the member."),
        ("abstract", false) => compatible("A consumer can use the class as it is."),
        _ => unknown("The modifier has no rule."),
    }
}

/// Whether every value of one type is a value of another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fits {
    Yes,
    No,
    Open,
}

/// The types that no declaration can stand for.
fn is_atom(text: &str) -> bool {
    matches!(
        text,
        "string"
            | "number"
            | "boolean"
            | "bigint"
            | "symbol"
            | "undefined"
            | "null"
            | "true"
            | "false"
    ) || text.starts_with('"')
        || text.parse::<f64>().is_ok()
}

fn fits(from: &BTreeSet<String>, to: &BTreeSet<String>) -> Fits {
    let is_any = |set: &BTreeSet<String>| set.contains("any") || set.contains("unknown");
    if is_any(from) {
        return if from == to {
            Fits::Yes
        } else if !is_any(to) && to.iter().all(|t| is_atom(t)) {
            Fits::No
        } else {
            Fits::Open
        };
    }
    if is_any(to) {
        // A callback gets the types of its parameters from the type that it is passed
        // for.
        return if from.iter().all(|t| is_atom(t)) {
            Fits::Yes
        } else {
            Fits::Open
        };
    }
    let one = |item: &String| -> Fits {
        let general = if item.starts_with('"') {
            Some("string")
        } else if item == "true" || item == "false" {
            Some("boolean")
        } else if item.parse::<f64>().is_ok() {
            Some("number")
        } else {
            None
        };
        let covers_boolean = item == "boolean" && to.contains("true") && to.contains("false");
        if item == "never"
            || to.contains(item)
            || general.is_some_and(|g| to.contains(g))
            || covers_boolean
        {
            Fits::Yes
        } else if is_atom(item) && to.iter().all(|t| is_atom(t) || t == "never") {
            Fits::No
        } else {
            Fits::Open
        }
    };
    let all: Vec<Fits> = from.iter().map(one).collect();
    if all.contains(&Fits::No) {
        Fits::No
    } else if all.contains(&Fits::Open) {
        Fits::Open
    } else {
        Fits::Yes
    }
}

/// The members of a type that is a union, or the type itself.
fn union(context: &Context<'_>, changed: &Changed<'_>, side: Side) -> Option<BTreeSet<String>> {
    let term: Term = context.settled(changed.text(side)?, side)?;
    let mut out = BTreeSet::new();
    for item in items(&term, " | ") {
        // An alias in a union can be a union.
        for item in items(item, " | ") {
            out.insert(super::Written::new(item).exact);
        }
    }
    Some(out)
}

/// Whether the type after is `any`, as every union with `any` in it is.
fn becomes_any(context: &Context<'_>, changed: &Changed<'_>) -> bool {
    union(context, changed, Side::After).is_some_and(|new| new.contains("any"))
}

/// Whether a value of the type before fits the type after, and the reverse.
fn relation(context: &Context<'_>, changed: &Changed<'_>) -> Option<(Fits, Fits)> {
    let mut old = union(context, changed, Side::Before)?;
    let mut new = union(context, changed, Side::After)?;
    // An optional member can be `undefined`, whether or not its type says so.
    for (member, set) in [(changed.before, &mut old), (changed.after, &mut new)] {
        let is_optional = match changed.entry("parameters") {
            Some((entry, ..)) => {
                text_of(member, &format!("{entry}.mode")).as_deref() == Some("optional")
            }
            None => {
                changed.slot.root() == "type" && text_of(member, "modifiers[optional]").is_some()
            }
        };
        if is_optional {
            set.insert("undefined".to_owned());
        }
    }
    Some((fits(&old, &new), fits(&new, &old)))
}

/// A type that a consumer passes values of.
fn accepted(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    match relation(context, changed) {
        None => OPEN_TYPE,
        Some((Fits::Yes, _)) => compatible("The new type accepts every value of the old one."),
        Some((Fits::No, _)) => breaking("The new type does not accept what a consumer passes."),
        Some((Fits::Open, _)) => unknown("The new type can have the structure of the old one."),
    }
}

/// A type that a consumer receives values of.
fn produced(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    if changed.added() || changed.removed() {
        return unknown("One side infers the type.");
    }
    match relation(context, changed) {
        None => OPEN_TYPE,
        Some(_) if changed.new.map(ToString::to_string).as_deref() == Some("never") => {
            unknown("A consumer that uses the value uses none.")
        }
        Some((_, Fits::Yes)) => compatible("Every value of the new type is one of the old."),
        Some((_, Fits::No)) if becomes_any(context, changed) => {
            unknown("A value of type `any` is accepted everywhere, and nothing checks its use.")
        }
        Some((_, Fits::No)) => breaking("A consumer receives a value that the old type excludes."),
        Some((_, Fits::Open)) => unknown("The new type can have the structure of the old one."),
    }
}

/// A type that a consumer writes values of and reads.
fn both(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    if changed.added() || changed.removed() {
        return unknown("One side infers the type.");
    }
    match relation(context, changed) {
        None => OPEN_TYPE,
        Some((Fits::Yes, Fits::Yes)) => compatible("Both types have the same values."),
        Some(_) if becomes_any(context, changed) => {
            unknown("A value of type `any` is accepted everywhere, and nothing checks its use.")
        }
        Some((Fits::No, _) | (_, Fits::No)) => {
            breaking("The type excludes a value that it had, or has one that it excluded.")
        }
        _ => unknown("The new type can have the structure of the old one."),
    }
}

fn field(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    let is_readonly = text_of(changed.before, "modifiers[readonly]").is_some();
    if is_readonly && !is_interface_member(context, changed.before) {
        produced(context, changed)
    } else {
        both(context, changed)
    }
}
