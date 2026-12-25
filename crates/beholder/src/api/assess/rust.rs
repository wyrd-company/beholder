//! What breaks a Rust consumer.
//!
//! The rules follow the Cargo book's SemVer compatibility chapter.

use super::super::{ApiMember, EntityKind, Value};
use super::{
    breaking, compatible, has, items, slots, text_of, unknown, Changed, Context, Distinct, Judged,
    Side, OPEN_TYPE,
};

pub(super) const CONVENTIONS: &[&str] = &[
    "A new item, method or implementation can collide with a consumer's own name or make inference ambiguous. Rust does not count it as a break.",
    "The arms of an exported macro are not compared.",
    "A change to a type that no path names is reported only where a signature names another type.",
];

/// Standard library types and traits that are no alias.
pub(super) fn is_nominal(path: &str) -> bool {
    // `std::io::Result` and `std::fmt::Result` are aliases of one type.
    let is_alias = path.ends_with("::Result") && path != "core::result::Result";
    ["core::", "alloc::", "std::"]
        .iter()
        .any(|krate| path.starts_with(krate))
        && !is_alias
        && path.matches("::").count() >= 2
}

/// Traits that a standard trait requires, so that a bound on it adds nothing.
const IMPLIED: &[(&str, &[&str])] = &[
    ("core::marker::Copy", &["core::clone::Clone"]),
    ("core::cmp::Eq", &["core::cmp::PartialEq"]),
    ("core::cmp::PartialOrd", &["core::cmp::PartialEq"]),
    (
        "core::cmp::Ord",
        &[
            "core::cmp::Eq",
            "core::cmp::PartialEq",
            "core::cmp::PartialOrd",
        ],
    ),
    (
        "core::error::Error",
        &["core::fmt::Debug", "core::fmt::Display"],
    ),
    ("core::ops::deref::DerefMut", &["core::ops::deref::Deref"]),
    ("core::ops::index::IndexMut", &["core::ops::index::Index"]),
];

/// Standard traits that another implementation can give a type.
const DERIVED: &[&str] = &[
    "alloc::borrow::ToOwned",
    "alloc::string::ToString",
    "core::any::Any",
    "core::borrow::Borrow",
    "core::borrow::BorrowMut",
    "core::convert::Into",
    "core::convert::TryFrom",
    "core::convert::TryInto",
    "core::future::into_future::IntoFuture",
    "core::iter::traits::collect::IntoIterator",
];

fn is_trait(member: &ApiMember) -> bool {
    text_of(member, "language-kind").as_deref() == Some("trait")
}

/// Whether other crates cannot implement a trait, because it requires one that they
/// cannot name.
fn is_sealed(context: &Context<'_>, owner: &ApiMember) -> bool {
    slots(owner)
        .filter(|slot| slot.path.root() == "bases" && slot.path.leaf() == "type")
        .filter_map(|slot| match &slot.value {
            Some(Value::Type(text)) => Some(text),
            _ => None,
        })
        .flat_map(|text| text.0.names())
        .any(|name| match name {
            super::NameRef::Entity { key, .. } => {
                key.kind != EntityKind::External && !context.sides.before.contains_key(key)
            }
            super::NameRef::Unresolved(_) => true,
        })
}

pub(super) fn added(context: &Context<'_>, parent: &ApiMember, member: &ApiMember) -> Judged {
    let kind = text_of(parent, "language-kind").unwrap_or_default();
    match (kind.as_str(), member.kind) {
        ("trait", _) => {
            let has_default = has(member, "modifiers[provided]")
                || (member.kind == EntityKind::TypeAlias && has(member, "type"));
            if has_default {
                compatible("An implementation can use the default.")
            } else if is_sealed(context, parent) {
                compatible("Other crates cannot implement the trait.")
            } else {
                breaking("An implementation of the trait lacks the new item.")
            }
        }
        ("enum", EntityKind::EnumMember) => {
            if has(parent, "modifiers[non_exhaustive]") {
                compatible("A match on the enum already needs a wildcard.")
            } else {
                breaking("A match that lists every variant is not exhaustive.")
            }
        }
        ("struct", EntityKind::Field) => {
            if has(parent, "modifiers[non_exhaustive]")
                || text_of(parent, "private-fields").as_deref() == Some("true")
            {
                compatible("A consumer could not construct the struct by its fields.")
            } else {
                breaking("A consumer that constructs the struct by its fields lacks the new one.")
            }
        }
        ("variant", EntityKind::Field) => {
            if text_of(parent, "non-exhaustive").as_deref() == Some("true") {
                compatible("A consumer could not construct the variant.")
            } else {
                breaking("A consumer that constructs or matches the variant lacks the new field.")
            }
        }
        _ => compatible("A new name takes nothing away."),
    }
}

pub(super) fn slot(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    let in_trait = context
        .owner(changed.before, Side::Before)
        .is_some_and(|owner| is_trait(owner) && !is_sealed(context, owner));
    let leaf = changed.slot.leaf();
    match changed.slot.root() {
        "hidden" => compatible("Only the documentation differs."),
        "language-kind" => match (changed.old, changed.new) {
            (Some(Value::Text(old)), Some(Value::Text(new)))
                if old.starts_with("foreign")
                    || new.starts_with("foreign")
                    || old == "static-mut" =>
            {
                unknown("The declaration has another form, and most uses stay.")
            }
            _ => breaking("The declaration is of another kind."),
        },
        "private-fields" => {
            if changed.new.map(ToString::to_string).as_deref() != Some("true") {
                compatible("A consumer can name every field now.")
            } else if has(changed.before, "modifiers[non_exhaustive]") {
                compatible("A consumer could not construct the type by its fields.")
            } else {
                breaking("A consumer that constructs the type by its fields cannot name them all.")
            }
        }
        "bases" | "implementations" => implementation(context, changed),
        "impl" => {
            if leaf == "bounds" && has_same_parameters(changed, 1) {
                bounds(context, changed, false)
            } else {
                unknown("The block that holds the item applies to other types.")
            }
        }
        "type-parameters" => type_parameter(context, changed, in_trait),
        "where" => {
            if changed.removed() && !in_trait {
                compatible("The item needs less.")
            } else {
                unknown("A type can satisfy the new predicates without a change.")
            }
        }
        "parameters" => parameter(context, changed, in_trait),
        "returns" => returned(context, changed),
        "abi" => breaking("A pointer to the function has another type."),
        "modifiers" => modifier(changed, in_trait),
        "type" => match changed.before.kind {
            EntityKind::TypeAlias
                if text_of(changed.before, "language-kind").as_deref()
                    == Some("associated-type") =>
            {
                unknown("The default of an associated type changed.")
            }
            _ => type_changed(context, changed),
        },
        "value" => unknown("A consumer that depends on the value sees another one."),
        "bounds" => bounds(context, changed, true),
        _ => unknown("The library has no rule for this part of a signature."),
    }
}

fn type_changed(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    match context.distinct(changed) {
        Distinct::Same => compatible("Both names are one type."),
        Distinct::Open => OPEN_TYPE,
        Distinct::Different(old, new) if is_lifetime_only(&old.exact, &new.exact) => {
            unknown("Only lifetimes differ.")
        }
        Distinct::Different(old, new) if old.has_parameters != new.has_parameters => {
            unknown("The type depends on a type parameter on one side only.")
        }
        Distinct::Different(..) => breaking("The type is another one."),
    }
}

/// Whether two texts are one without their lifetimes.
fn is_lifetime_only(old: &str, new: &str) -> bool {
    let plain = |text: &str| {
        let mut out = String::new();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            // A lifetime parameter is written by its position.
            if c == '\'' {
                while chars
                    .next_if(|c| c.is_alphanumeric() || matches!(c, '_' | '.'))
                    .is_some()
                {}
                // `<'a, T>` is `<T>` without it, and `&'a T` is `&T`.
                chars.next_if_eq(&',');
                chars.next_if_eq(&' ');
            } else {
                out.push(c);
            }
        }
        out.replace(", >", ">").replace("<>", "")
    };
    plain(old) == plain(new)
}

fn returned(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    if changed.added() || changed.removed() {
        return breaking("One side returns nothing, and `()` is another type.");
    }
    match context.distinct(changed) {
        Distinct::Same => compatible("Both names are one type."),
        Distinct::Open => OPEN_TYPE,
        Distinct::Different(old, new) => {
            if is_lifetime_only(&old.exact, &new.exact) {
                unknown("Only lifetimes differ.")
            } else if old.exact.contains("impl ") {
                unknown("The consumer knew only the bounds of the type that was returned.")
            } else if old.has_parameters || new.has_parameters {
                unknown("The type depends on a type parameter.")
            } else {
                breaking("The function returns another type.")
            }
        }
    }
}

fn parameter(context: &Context<'_>, changed: &Changed<'_>, in_trait: bool) -> Judged {
    let Some((entry, old, new)) = changed.entry("parameters") else {
        return unknown("The parameter has no position.");
    };
    if !old {
        return breaking("A call lacks the new parameter.");
    }
    if !new {
        return breaking("A call passes a parameter that the function does not take.");
    }
    // A value of a type that copies stays with the caller.
    let copies = context.owner(changed.after, Side::After).is_some_and(|owner| {
        slots(owner).any(|slot| {
            slot.path.root() == "bases"
                && matches!(&slot.value, Some(Value::Type(text)) if text.to_string() == "@{core::marker::Copy}")
        })
    });
    match changed.slot.leaf() {
        "name" => compatible("A caller does not name parameters."),
        "mode" => {
            match (
                receiver(changed.before, &entry).as_str(),
                receiver(changed.after, &entry).as_str(),
            ) {
                (old, new) if old == new => compatible("Only a lifetime is written out."),
                ("self-mut-ref", "self-ref") if !in_trait => {
                    compatible("A mutable reference serves as a shared one.")
                }
                (_, "") if copies && !in_trait => unknown("A method call can copy the value."),
                // A method call borrows the value by itself.
                ("", _) if !in_trait => unknown("A method call can borrow the value."),
                ("self-ref" | "self-mut-ref" | "", "self-ref" | "self-mut-ref" | "") => {
                    breaking("The method takes `self` another way.")
                }
                _ => unknown("The parameter has another form."),
            }
        }
        "type" if changed.added() || changed.removed() => {
            if receiver(changed.before, &entry) == receiver(changed.after, &entry) {
                return compatible("Only a lifetime is written out.");
            }
            unknown("The receiver has another form.")
        }
        "type" => match context.distinct(changed) {
            Distinct::Same => compatible("Both names are one type."),
            Distinct::Open => OPEN_TYPE,
            Distinct::Different(old, new) => {
                if is_lifetime_only(&old.exact, &new.exact) {
                    unknown("Only lifetimes differ.")
                } else if old.has_parameters || new.has_parameters || new.exact.contains("impl ") {
                    unknown("The function can accept what a caller passes.")
                } else if old.exact.starts_with('&') && new.exact.starts_with('&') {
                    unknown("A reference can coerce to the new type.")
                } else {
                    breaking("A caller passes a value of another type.")
                }
            }
        },
        _ => unknown("The parameter has another form."),
    }
}

/// How a method takes `self`, as a mode: `&'a self` is `self-ref`, as `&self` is.
fn receiver(member: &ApiMember, entry: &super::SlotPath) -> String {
    if let Some(mode) = text_of(member, &format!("{entry}.mode")) {
        return mode;
    }
    match text_of(member, &format!("{entry}.type")) {
        None => String::new(),
        Some(ty) if !ty.starts_with('&') => ty,
        Some(ty)
            if ty
                .split_whitespace()
                .any(|word| word == "mut" || word == "&mut") =>
        {
            "self-mut-ref".to_owned()
        }
        Some(_) => "self-ref".to_owned(),
    }
}

fn modifier(changed: &Changed<'_>, in_trait: bool) -> Judged {
    let name = changed
        .old
        .or(changed.new)
        .map(ToString::to_string)
        .unwrap_or_default();
    let is_type = changed.before.kind == EntityKind::Type;
    match (name.as_str(), changed.added()) {
        ("async", _) => breaking("The call returns a future on one side only."),
        ("const", true) => compatible("A constant function is still a function."),
        ("const", false) => breaking("A constant expression cannot call the function."),
        ("unsafe", _) if is_type => breaking("An implementation says `unsafe` on one side only."),
        ("unsafe", true) => breaking("A call needs an `unsafe` block."),
        ("unsafe", false) if in_trait => {
            breaking("An implementation says `unsafe`, and the trait does not.")
        }
        ("unsafe", false) => compatible("A call needs no `unsafe` block."),
        ("non_exhaustive", true) => {
            if text_of(changed.before, "private-fields").as_deref() == Some("true") {
                unknown("A consumer could not construct the type, and a pattern needs `..`.")
            } else {
                breaking("A consumer cannot construct the type or match all of it.")
            }
        }
        ("non_exhaustive", false) => compatible("A consumer can do more with the type."),
        ("provided", true) => compatible("An implementation can use the default."),
        ("provided", false) => breaking("An implementation that uses the default lacks the item."),
        _ => unknown("The modifier has no rule."),
    }
}

fn type_parameter(context: &Context<'_>, changed: &Changed<'_>, in_trait: bool) -> Judged {
    let Some((entry, old, new)) = changed.entry("type-parameters") else {
        return unknown("The type parameter has no position.");
    };
    let part = |member: &ApiMember, name: &str| text_of(member, &format!("{entry}.{name}"));
    let is_function = changed.before.kind == EntityKind::Callable;
    if !old {
        return if part(changed.after, "default").is_some() {
            compatible("The type parameter has a default.")
        } else if is_function || part(changed.after, "kind").as_deref() == Some("lifetime") {
            unknown("The compiler can infer the new parameter.")
        } else {
            breaking("A consumer that names the type lacks an argument.")
        };
    }
    if !new {
        return if part(changed.before, "kind").as_deref() == Some("lifetime") {
            unknown("A consumer can leave the lifetime out.")
        } else {
            breaking("A consumer that writes the argument passes too many.")
        };
    }
    if !has_same_parameters(changed, entry.0.len() - 2) {
        return unknown("The parameters have another order or another number.");
    }
    match changed.slot.leaf() {
        "bounds" => bounds(context, changed, in_trait),
        "default" if changed.added() => compatible("The argument can be left out."),
        "default" if changed.removed() => breaking("A consumer that uses the default lacks it."),
        _ => unknown("The type parameter has another form."),
    }
}

/// Whether both sides declare the same kinds of type parameters in the same order,
/// in the first parts of the slot's path.
fn has_same_parameters(changed: &Changed<'_>, prefix: usize) -> bool {
    let place = &changed.slot.0[..prefix];
    let kinds = |member: &ApiMember| -> Vec<String> {
        slots(member)
            .filter(|slot| {
                slot.path.0.starts_with(place)
                    && slot.path.0.len() == prefix + 3
                    && slot.path.leaf() == "kind"
            })
            .filter_map(|slot| slot.value.as_ref())
            .map(ToString::to_string)
            .collect()
    };
    kinds(changed.before) == kinds(changed.after)
}

/// A changed list of bounds. `is_contract` says that an implementation relies on them
/// too, so that taking one away can break it.
fn bounds(context: &Context<'_>, changed: &Changed<'_>, is_contract: bool) -> Judged {
    let list = |side: Side| -> Option<Vec<String>> {
        let Some(text) = changed.text(side) else {
            return Some(Vec::new());
        };
        items(&text.0, " + ")
            .into_iter()
            .map(|bound| {
                let term = context.expand(bound, side, 0)?;
                Some(super::Written::new(&term).exact)
            })
            .collect()
    };
    let (Some(old), Some(new)) = (list(Side::Before), list(Side::After)) else {
        return OPEN_TYPE;
    };
    let is_relaxed = |bound: &String| bound.starts_with('?');
    let gained: Vec<&String> = new.iter().filter(|b| !old.contains(b)).collect();
    let lost: Vec<&String> = old.iter().filter(|b| !new.contains(b)).collect();
    // `?Sized` takes a bound away.
    if lost.iter().any(|b| is_relaxed(b)) {
        return breaking("A type with no fixed size does not satisfy the bound.");
    }
    let gained: Vec<&String> = gained.into_iter().filter(|b| !is_relaxed(b)).collect();
    if gained.is_empty() {
        return if is_contract {
            unknown("An implementation or a use of the item can rely on the bound.")
        } else {
            compatible("The item needs less.")
        };
    }
    let standard = |bound: &str| {
        bound
            .strip_prefix("@{")
            .and_then(|b| b.split_once(':'))
            .and_then(|(_, path)| path.strip_suffix('}'))
            .filter(|path| is_nominal(path))
            .map(str::to_owned)
    };
    // A bound of another crate can require the new one already.
    let known = old.iter().map(|b| standard(b)).collect::<Option<Vec<_>>>();
    let Some(known) = known else {
        return unknown("A bound that was there can require the new one.");
    };
    // A trait of the crate that every type implements takes nothing away.
    let is_blanket = gained.iter().any(|bound| {
        context.sides.after.values().any(|member| {
            bound.contains(&format!(":{}}}", member.entity.path)) && slots(member).any(|slot| {
                slot.path.root() == "implementations"
                    && slot.path.leaf() == "self-type"
                    && matches!(
                        &slot.value,
                        Some(Value::Type(text)) if matches!(text.0, super::Term::Parameter { .. })
                    )
            })
        })
    });
    if is_blanket {
        return unknown("The library implements the new bound for every type of some kind.");
    }
    let is_new = gained.iter().any(|bound| match standard(bound) {
        Some(path) => {
            path != "core::marker::Sized"
                && !known.iter().any(|k| {
                    IMPLIED
                        .iter()
                        .any(|(name, implied)| name == k && implied.contains(&path.as_str()))
                })
        }
        None => !bound.starts_with('\''),
    });
    if is_new {
        breaking("A type that a consumer uses can lack the new bound.")
    } else {
        compatible("The bounds that were there require the new one.")
    }
}

fn implementation(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    let list = changed.slot.root();
    let Some((entry, old, new)) = changed.entry(list) else {
        return unknown("The implementation has no key.");
    };
    let Some(super::SlotSegment::Base { base, self_type }) = entry.0.get(1) else {
        return unknown("The implementation has no key.");
    };
    // The trait without its arguments.
    let head = |text: &super::TypeText| text.0.names().first().map(|n| (*n).clone());
    let of = head(base);
    // Two paths of a dependency that end alike can be one trait.
    let is_same = |other: Option<super::NameRef>| match (&of, &other) {
        (
            Some(super::NameRef::Entity { key, canonical, .. }),
            Some(super::NameRef::Entity {
                key: other,
                canonical: is_other_canonical,
                ..
            }),
        ) => {
            let last = |path: &str| path.rsplit("::").next().map(str::to_owned);
            key == other
                || (!(*canonical && *is_other_canonical) && last(&key.path) == last(&other.path))
        }
        _ => of == other,
    };
    let others = |member: &ApiMember| {
        slots(member).any(|slot| {
            slot.path.root() == list
                && !slot.path.0.starts_with(&entry.0)
                && matches!(
                    slot.path.0.get(1),
                    Some(super::SlotSegment::Base { base, .. }) if is_same(head(base))
                )
        })
    };
    if is_trait(changed.before) && list == "bases" {
        let changes_only = |added: bool| {
            context.delta.changes.iter().any(|c| match c {
                super::ApiChange::SlotChanged {
                    member,
                    slot,
                    before,
                    ..
                } => {
                    *member == changed.before.entity
                        && slot.root() == "bases"
                        && before.is_none() == added
                }
                _ => false,
            })
        };
        let is_sized = base.to_string() == "@{core::marker::Sized}";
        return if new && !old {
            if is_sized {
                unknown("Almost every type that implements the trait has a fixed size.")
            } else if is_sealed(context, changed.before) {
                compatible("Other crates cannot implement the trait.")
            } else if changes_only(false) {
                unknown("The trait requires other traits.")
            } else {
                breaking("An implementation of the trait can lack the new supertrait.")
            }
        } else if changes_only(true) {
            unknown("A new supertrait can require the one that is gone.")
        } else {
            breaking("A consumer that uses the supertrait through the trait lacks it.")
        };
    }
    if !new {
        if others(changed.after) {
            return unknown("Another implementation of the trait can take its place.");
        }
        let hidden = slots(changed.after)
            .any(|s| s.path.root() == "bases" && s.evidence == super::Evidence::Unknown);
        if hidden || context.can_hide_implementations() {
            return unknown("A macro can write the implementation.");
        }
        let is_drop = of.as_ref().is_some_and(|name| {
            matches!(name, super::NameRef::Entity { key, .. } if key.path == "core::ops::drop::Drop")
        });
        if is_drop {
            return compatible("A consumer does not use the implementation of `Drop`.");
        }
        let blanket = of.as_ref().is_some_and(|name| match name {
            super::NameRef::Entity { key, .. } => {
                DERIVED.contains(&key.path.as_str())
                    || context
                        .sides
                        .pairing
                        .after_of(key)
                        .and_then(|key| context.sides.after.get(key))
                        .is_some_and(|m| slots(m).any(|s| s.path.root() == "implementations"))
            }
            super::NameRef::Unresolved(_) => true,
        });
        if blanket {
            return unknown("An implementation for every type can take its place.");
        }
        return breaking("The type does not implement the trait.");
    }
    if !old {
        let is_blanket = self_type
            .as_ref()
            .is_some_and(|t| matches!(t.0, super::Term::Parameter { .. }));
        if is_blanket && is_sealed(context, changed.before) {
            return compatible("Other crates cannot implement the trait.");
        }
        if is_blanket {
            return breaking("An implementation that a consumer wrote conflicts with the new one.");
        }
        let is_drop = of.as_ref().is_some_and(|name| {
            matches!(name, super::NameRef::Entity { key, .. } if key.path == "core::ops::drop::Drop")
        });
        if is_drop {
            return unknown("A consumer cannot move a field out of a type that implements `Drop`.");
        }
        return compatible("A new implementation takes nothing away.");
    }
    match changed.slot.leaf() {
        "bounds" if !has_same_parameters(changed, 2) => {
            unknown("The parameters have another order or another number.")
        }
        "bounds" => bounds(context, changed, false),
        "where" if changed.removed() => compatible("The implementation needs less."),
        "where" => unknown("A type can satisfy the new predicates without a change."),
        "value" => unknown("A consumer that depends on the value sees another one."),
        "type" | "returns" if changed.added() || changed.removed() => {
            unknown("The implementation states another item.")
        }
        "type" | "returns" => match context.distinct(changed) {
            Distinct::Different(old, new) if old.has_parameters || new.has_parameters => {
                unknown("The type depends on a type parameter.")
            }
            _ => type_changed(context, changed),
        },
        _ => unknown("The implementation has another form."),
    }
}
