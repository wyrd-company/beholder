//! What breaks a Rust consumer.
//!
//! The rules follow the Cargo book's SemVer compatibility chapter.

use std::collections::BTreeMap;

use super::super::{ApiMember, EntityKind, Value};
use super::{
    breaking, compatible, has, items, slots, text_of, unknown, Changed, Context, Distinct, Judged,
    Side, OPEN_TYPE,
};

pub(super) const CONVENTIONS: &[&str] = &[
    "A new item, method or implementation can collide with a consumer's own name or make inference ambiguous. Rust does not count it as a break.",
    "The arms of an exported macro are not compared.",
    "A call is judged, and not a use of the function as a value, such as an argument or a function pointer.",
    "The auto traits and the variance that a private field gives a type are not compared, for a type that no path names or for any other.",
    "A new implementation can conflict with one that a consumer wrote for its own type.",
];

/// Whether a standard library path is the one definition of a type or a trait, and no
/// alias or re-export of another.
pub(super) fn is_nominal(path: &str) -> bool {
    super::super::rust::is_standard_definition(path)
}

/// The standard traits whose supertraits are all in [`IMPLIED`], and that no other
/// implementation gives a type.
const PLAIN: &[&str] = &[
    "core::clone::Clone",
    "core::cmp::Eq",
    "core::cmp::Ord",
    "core::cmp::PartialEq",
    "core::cmp::PartialOrd",
    "core::default::Default",
    "core::fmt::Debug",
    "core::fmt::Display",
    "core::hash::Hash",
    "core::marker::Copy",
    "core::marker::Send",
    "core::marker::Sync",
    "core::marker::Unpin",
];

/// The standard traits that the standard library implements for every type of some kind.
const BLANKET: &[&str] = &[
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
    "core::ops::async_function::AsyncFn",
    "core::ops::async_function::AsyncFnMut",
    "core::ops::async_function::AsyncFnOnce",
    "core::ops::function::Fn",
    "core::ops::function::FnMut",
    "core::ops::function::FnOnce",
];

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
];

/// The trait of a bound that is one standard trait with no arguments.
fn standard(bound: &str) -> Option<&str> {
    let path = bound
        .strip_prefix("@{")?
        .split_once(':')?
        .1
        .strip_suffix('}')?;
    is_nominal(path).then_some(path)
}

/// Whether some type has every bound in a list and lacks another one.
fn is_independent(context: &Context<'_>, bound: &str, others: &[String]) -> bool {
    let is_plain = |bound: &str| standard(bound).is_some_and(|path| PLAIN.contains(&path));
    let others: Vec<&String> = others
        .iter()
        .filter(|b| !b.starts_with('?') && !b.starts_with('\''))
        .collect();
    if !others.iter().all(|b| is_plain(b)) {
        return false;
    }
    if is_plain(bound) {
        return !others.iter().filter_map(|b| standard(b)).any(|other| {
            standard(bound) == Some(other)
                || IMPLIED.iter().any(|(name, implied)| {
                    *name == other && standard(bound).is_some_and(|b| implied.contains(&b))
                })
        });
    }
    // A trait of the crate that a consumer can see, and that no implementation gives
    // every type. A trait in an argument of the bound is not the one it requires.
    head_members(context, bound, Side::After)
        .iter()
        .any(|member| is_trait(member) && !has_broad_implementation(member))
}

/// The distribution and the path of the entity that a written type or bound starts with,
/// and not of one in its arguments.
fn head(written: &str) -> Option<(&str, &str)> {
    let written = match written.strip_prefix("for<") {
        Some(rest) => rest.split_once("> ")?.1,
        None => written,
    };
    let (name, _) = written.strip_prefix("@{")?.split_once('}')?;
    name.split_once(':')
}

fn head_path(written: &str) -> Option<&str> {
    head(written).map(|(_, path)| path)
}

/// The members of a snapshot that a written type or bound starts with.
fn head_members<'c>(context: &Context<'c>, written: &str, side: Side) -> Vec<&'c ApiMember> {
    let found = head(written).and_then(|head| context.side(side).by_entity.get(&head));
    found.into_iter().flatten().copied().collect()
}

/// Whether a trait has an implementation for a type parameter, or for a type built
/// from one.
fn has_broad_implementation(member: &ApiMember) -> bool {
    slots(member).any(|slot| {
        slot.path.root() == "implementations"
            && slot.path.leaf() == "self-type"
            && matches!(&slot.value, Some(Value::Type(text)) if has_parameter(&text.0))
    })
}

fn has_parameter(term: &super::Term) -> bool {
    match term {
        super::Term::Parameter { name, .. } => !name.starts_with('\''),
        super::Term::Sequence(items) => items.iter().any(has_parameter),
        super::Term::Set { items, .. } => items.iter().any(|item| has_parameter(&item.term)),
        super::Term::Text(_) | super::Term::Name(_) => false,
    }
}

/// The items of the standard traits that a type often derives, and of the others in the
/// prelude.
const ITEMS: &[(&str, &[&str])] = &[
    // `Clone` gives a type `ToOwned`.
    ("core::clone::Clone", &["clone", "clone_from", "to_owned"]),
    ("core::convert::AsMut", &["as_mut"]),
    ("core::convert::AsRef", &["as_ref"]),
    ("core::cmp::Eq", &[]),
    ("core::cmp::Ord", &["cmp", "max", "min", "clamp"]),
    ("core::cmp::PartialEq", &["eq", "ne"]),
    (
        "core::cmp::PartialOrd",
        &["partial_cmp", "lt", "le", "gt", "ge"],
    ),
    ("core::default::Default", &["default"]),
    // `Display` gives a type `ToString`.
    ("core::fmt::Debug", &["fmt"]),
    ("core::fmt::Display", &["fmt", "to_string"]),
    // `Future` gives a type `IntoFuture`.
    ("core::future::future::Future", &["poll", "into_future"]),
    ("core::future::into_future::IntoFuture", &["into_future"]),
    ("core::hash::Hash", &["hash", "hash_slice"]),
    ("core::marker::Copy", &[]),
];

/// The items that every type has from the prelude, through `impl From<T> for T` and
/// what follows from it.
const EVERY: &[&str] = &["from", "into", "try_from", "try_into"];

/// Whether a type can have an item of a name from a trait: one of the standard prelude,
/// which a consumer has in scope, or one that the type did not implement before.
pub(super) fn gains_item(context: &Context<'_>, after: &ApiMember, name: &str) -> bool {
    let bases = |member: &'_ ApiMember| -> BTreeMap<String, Option<super::NameRef>> {
        slots(member)
            .filter(|s| s.path.root() == "bases" && s.path.leaf() == "type")
            .map(|s| (s.path.to_string(), s.names().next().cloned()))
            .collect()
    };
    let before = context
        .sides
        .pairing
        .before_of(&after.entity)
        .and_then(|key| context.sides.before.get(key))
        .map(bases)
        .unwrap_or_default();
    EVERY.contains(&name)
        || bases(after).into_iter().any(|(path, base)| {
            let is_new = !before.contains_key(&path);
            let Some(super::NameRef::Entity { key, .. }) = base else {
                return is_new;
            };
            if key.kind == EntityKind::External {
                return match ITEMS.iter().find(|(path, _)| *path == key.path) {
                    Some((_, items)) => items.contains(&name),
                    None => is_new || key.path.starts_with("core::iter::"),
                };
            }
            if !is_new {
                return false;
            }
            match context.sides.after.get(&key) {
                Some(base) => context
                    .sides
                    .after
                    .items(base)
                    .filter(|item| !is_object_item(item))
                    .any(|item| item.entity.path.ends_with(&format!("::{name}"))),
                None => true,
            }
        })
}

/// Whether a member is an item of `impl dyn Trait`, which nothing that implements the
/// trait has.
fn is_object_item(member: &ApiMember) -> bool {
    text_of(member, "impl.self-type").is_some_and(|text| text.starts_with("dyn "))
}

fn is_trait(member: &ApiMember) -> bool {
    text_of(member, "language-kind").as_deref() == Some("trait")
}

/// The supertraits of a trait. `None` when one can be an alias.
fn supertraits(context: &Context<'_>, member: &ApiMember, side: Side) -> Option<Vec<String>> {
    slots(member)
        .filter(|s| s.path.root() == "bases" && s.path.leaf() == "type")
        .map(|slot| match &slot.value {
            Some(Value::Type(text)) => {
                Some(super::Written::new(&context.settled(text, side)?).exact)
            }
            _ => None,
        })
        .collect()
}

/// Each bound in a list. `None` when one can be an alias.
fn each_bound(context: &Context<'_>, text: &super::TypeText, side: Side) -> Option<Vec<String>> {
    items(&text.0, " + ")
        .into_iter()
        .map(|bound| {
            let term = context.expand(bound, side, 0)?;
            Some(super::Written::new(&term).exact)
        })
        .collect()
}

/// Whether the trait's own implementation can be for every type that meets its
/// supertraits, so that no other one can exist.
fn can_cover_every_type(context: &Context<'_>, owner: &ApiMember) -> bool {
    let blankets = slots(owner).filter(|slot| {
        slot.path.root() == "implementations"
            && slot.path.leaf() == "self-type"
            && matches!(&slot.value, Some(Value::Type(text)) if matches!(text.0, super::Term::Parameter { .. }))
    });
    blankets.into_iter().any(|blanket| {
        let entry = &blanket.path.0[..2];
        let bounds: Option<Vec<String>> = slots(owner)
            .filter(|slot| slot.path.0.starts_with(entry) && slot.path.leaf() == "bounds")
            .map(|slot| match &slot.value {
                Some(Value::Type(text)) => each_bound(context, text, Side::Before),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .map(|all| all.concat());
        let (Some(bounds), Some(required)) = (bounds, supertraits(context, owner, Side::Before))
        else {
            return true;
        };
        // A bound that a type can lack leaves that type to other crates.
        !bounds
            .iter()
            .filter(|bound| !required.contains(bound))
            .any(|bound| is_independent(context, bound, &required))
    })
}

/// Whether other crates can be unable to implement a trait, because it requires a trait
/// that they cannot name or an item with a type that they cannot, or because the trait's
/// own implementation leaves no type for them.
fn can_be_sealed(context: &Context<'_>, owner: &ApiMember) -> bool {
    if can_cover_every_type(context, owner) {
        return true;
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut open = vec![owner];
    while let Some(owner) = open.pop() {
        if !seen.insert(&owner.entity) {
            continue;
        }
        // What the trait's own text names, as a supertrait or in `where Self: ..`.
        let required = slots(owner).filter(|slot| {
            (slot.path.root() == "bases" && slot.path.leaf() == "type")
                || slot.path.root() == "where"
        });
        for name in required.flat_map(super::Slot::names) {
            match name {
                super::NameRef::Unresolved(_) => return true,
                super::NameRef::Entity { key, .. } if key.kind == EntityKind::External => {}
                super::NameRef::Entity { key, .. } => {
                    let member = context.sides.before.get(key).or_else(|| {
                        let before = context.sides.pairing.before_of(key)?;
                        context.sides.before.get(before)
                    });
                    match member {
                        Some(member) => open.push(member),
                        None => return true,
                    }
                }
            }
        }
        let needs_hidden = context
            .sides
            .before
            .items(owner)
            .filter(|item| !is_object_item(item))
            .any(|item| slots(item).any(|slot| slot.path.root() == "exposes"));
        if needs_hidden {
            return true;
        }
    }
    false
}

/// The verdict on a change that breaks what implements a trait, and nothing else.
fn for_implementations(
    context: &Context<'_>,
    owner: Option<&ApiMember>,
    reason: &'static str,
) -> Judged {
    match owner {
        Some(owner) if is_trait(owner) && !can_be_sealed(context, owner) => breaking(reason),
        _ => unknown("Other crates may not be able to implement the trait."),
    }
}

pub(super) fn added(context: &Context<'_>, parent: &ApiMember, member: &ApiMember) -> Judged {
    let kind = text_of(parent, "language-kind").unwrap_or_default();
    match (kind.as_str(), member.kind) {
        ("trait", _) if is_object_item(member) => {
            compatible("What implements the trait does not have the item.")
        }
        ("trait", _) => {
            let has_default = has(member, "modifiers[provided]")
                || (member.kind == EntityKind::TypeAlias && has(member, "type"));
            if has_default && keeps_trait_objects(member) {
                compatible("An implementation can use the default.")
            } else if has_default {
                unknown("A trait object of the trait may not compile with the new item.")
            } else if can_be_sealed(context, parent) {
                unknown("Other crates may not be able to implement the trait.")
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

/// Whether a trait with a new item can still be a trait object: the item is a method on
/// a reference to `self`, with no type parameter and no `Self` or opaque type in it.
fn keeps_trait_objects(member: &ApiMember) -> bool {
    let is_method = matches!(
        text_of(member, "parameters[0].mode").as_deref(),
        Some("self-ref" | "self-mut-ref")
    );
    let is_plain = slots(member).all(|slot| {
        let text = slot.value.as_ref().map(ToString::to_string);
        let text = text.unwrap_or_default();
        !(text.contains("Self")
            || text.contains("impl ")
            || text == "async"
            || (slot.path.root() == "type-parameters" && slot.path.leaf() == "kind")
                && text != "lifetime")
    });
    member.kind == EntityKind::Callable && is_method && is_plain
}

pub(super) fn slot(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    let owner = context
        .owner(changed.before, Side::Before)
        .filter(|owner| is_trait(owner) && !is_object_item(changed.before));
    let in_trait = owner.is_some();
    let leaf = changed.slot.leaf();
    match changed.slot.root() {
        "hidden" => compatible("Only the documentation differs."),
        "form" => {
            let form = |value: Option<&Value>| value.map(ToString::to_string).unwrap_or_default();
            // `S { }` still constructs a unit, and a private field hides the rest.
            if changed.added()
                || changed.removed()
                || form(changed.old) == "named"
                || text_of(changed.before, "private-fields").as_deref() == Some("true")
                || has(changed.before, "modifiers[non_exhaustive]")
                || text_of(changed.before, "non-exhaustive").as_deref() == Some("true")
            {
                unknown("A consumer may not depend on how the type is written.")
            } else {
                breaking("The name is no value, or is constructed another way.")
            }
        }
        "expanded" => unknown("An attribute macro can write the declaration in another way."),
        "layout" => unknown("The representation of the type changed."),
        "target-features" => unknown("A call can need other target features."),
        "lifetime-bounds" => unknown("What can implement the trait changed."),
        "language-kind" => match (changed.old, changed.new) {
            (Some(Value::Text(old)), Some(Value::Text(new)))
                if old.starts_with("foreign")
                    || new.starts_with("foreign")
                    || old == "static-mut" =>
            {
                unknown("The declaration has another form, and most uses stay.")
            }
            (Some(Value::Text(old)), Some(Value::Text(new)))
                if matches!(
                    (old.as_str(), new.as_str()),
                    ("struct", "union") | ("union", "struct")
                ) =>
            {
                unknown("A consumer that only constructs the type may not notice.")
            }
            _ => breaking("The declaration is of another kind."),
        },
        "private-fields" => {
            if changed.new.map(ToString::to_string).as_deref() != Some("true") {
                compatible("A consumer can name every field now.")
            } else if has(changed.before, "modifiers[non_exhaustive]") {
                compatible("A consumer could not construct the type by its fields.")
            } else if text_of(changed.before, "language-kind").as_deref() == Some("union") {
                unknown("A consumer constructs a union by one of its fields.")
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
        "type-parameters" => type_parameter(context, changed, in_trait || is_trait(changed.before)),
        "where" => {
            if changed.removed() && !in_trait && changed.before.kind == EntityKind::Callable {
                compatible("The item needs less.")
            } else {
                unknown("A type can satisfy the new predicates without a change.")
            }
        }
        "parameters" => parameter(context, changed, owner),
        "returns" => returned(context, changed),
        "abi" if !in_trait => {
            unknown("A call stays the same, and a function pointer to it has another type.")
        }
        "abi" => for_implementations(context, owner, "An implementation has another ABI."),
        "modifiers" => modifier(context, changed, owner),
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
        "bounds" => match bounds(context, changed, true) {
            (super::Verdict::Breaking, reason) => for_implementations(context, owner, reason),
            judged => judged,
        },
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
        Distinct::Different(old, new) if can_be_one(&old.exact, &new.exact) => {
            unknown("The two texts can be one type.")
        }
        Distinct::Different(..) => breaking("The type is another one."),
    }
}

/// Whether two settled types that are written differently can be one: a default
/// argument can be left out, and a projection stands for a type.
fn can_be_one(old: &str, new: &str) -> bool {
    let without_arguments = |text: &str| {
        let mut depth = 0usize;
        text.chars()
            .filter(|c| {
                match c {
                    '<' => depth += 1,
                    '>' => {
                        depth = depth.saturating_sub(1);
                        return false;
                    }
                    _ => {}
                }
                depth == 0
            })
            .collect::<String>()
    };
    let count = |text: &str| text.matches(['<', ',']).count();
    let is_projection = |text: &str| text.contains(" as ") || text.contains(">::");
    is_projection(old)
        || is_projection(new)
        || (without_arguments(old) == without_arguments(new) && count(old) != count(new))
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
        out.replace(", >", ">")
            .replace("<>", "")
            .replace("dyn + ", "dyn ")
            .replace("impl + ", "impl ")
    };
    plain(old) == plain(new)
}

/// Whether one side is an `async` function and the other can return a future of its
/// own, so that a consumer can await both.
fn can_both_be_awaited(context: &Context<'_>, changed: &Changed<'_>) -> bool {
    let is_async = |member: &ApiMember| has(member, "modifiers[async]");
    let (plain, side) = match (is_async(changed.before), is_async(changed.after)) {
        (true, false) => (changed.after, Side::After),
        (false, true) => (changed.before, Side::Before),
        _ => return false,
    };
    let returns = slots(plain).find(|slot| slot.path.to_string() == "returns");
    let settled = match returns.map(|slot| &slot.value) {
        // The function returns `()`.
        None => return false,
        Some(Some(Value::Type(text))) => context.settled(text, side),
        Some(_) => None,
    };
    let Some(written) = settled.map(|term| super::Written::new(&term)) else {
        return true;
    };
    if written.exact == "&str" || written.exact.starts_with(['(', '[']) {
        return false;
    }
    let Some(head) = head_path(&written.exact) else {
        let is_primitive = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
        return !written.exact.chars().all(is_primitive);
    };
    const NO_FUTURE: &[&str] = &[
        "alloc::string::String",
        "alloc::vec::Vec",
        "core::option::Option",
        "core::result::Result",
    ];
    if NO_FUTURE.contains(&head) {
        return false;
    }
    // A type of the crate says what it implements.
    let mut members = head_members(context, &written.exact, side).into_iter();
    let ty = members.find(|member| member.kind == EntityKind::Type);
    ty.is_none_or(|ty| {
        context.can_hide_implementations()
            || slots(ty)
                .filter(|slot| slot.path.root() == "bases" && slot.path.leaf() == "type")
                .any(|slot| {
                    slot.evidence == super::Evidence::Unknown
                        || slot.names().next().is_none_or(|name| match name {
                            super::NameRef::Entity { key, .. } => {
                                key.path.ends_with("::Future") || key.path.ends_with("::IntoFuture")
                            }
                            super::NameRef::Unresolved(_) => true,
                        })
                })
    })
}

const AWAITED: Judged = unknown("A consumer can await what both sides return.");

fn returned(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    if can_both_be_awaited(context, changed) {
        return AWAITED;
    }
    if changed.added() || changed.removed() {
        // An alias can name `()`.
        let side = if changed.added() {
            Side::After
        } else {
            Side::Before
        };
        let settled = changed
            .text(side)
            .and_then(|text| context.settled(text, side));
        return match settled {
            None => OPEN_TYPE,
            Some(term) if super::Written::new(&term).exact == "()" => {
                compatible("Both sides return nothing.")
            }
            Some(_) => breaking("One side returns nothing, and `()` is another type."),
        };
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
            } else if can_be_one(&old.exact, &new.exact) {
                unknown("The two texts can be one type.")
            } else {
                breaking("The function returns another type.")
            }
        }
    }
}

fn parameter(context: &Context<'_>, changed: &Changed<'_>, owner: Option<&ApiMember>) -> Judged {
    let in_trait = owner.is_some();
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
                (old, new) if old == new => unknown(
                    "The receiver has a lifetime that another part of the signature can use.",
                ),
                ("self-mut-ref", "self-ref") if !in_trait => {
                    compatible("A mutable reference serves as a shared one.")
                }
                ("self-mut-ref", "self-ref") => for_implementations(
                    context,
                    owner,
                    "An implementation takes `self` another way.",
                ),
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
                return unknown(
                    "The receiver has a lifetime that another part of the signature can use.",
                );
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
                } else if old.exact.contains('&') && new.exact.contains('&') {
                    unknown("A reference can coerce where the caller builds the value.")
                } else if new.exact.contains("dyn ") {
                    unknown("A value can coerce to a trait object.")
                } else if new.exact.starts_with('*') {
                    unknown("A reference can coerce to a pointer.")
                } else if old.exact.contains("fn(") && new.exact.contains("fn(") {
                    unknown("A function pointer can coerce to one with fewer promises.")
                } else if old.exact.contains('[') && new.exact.contains('[') {
                    unknown("A pointer to an array can coerce to one to a slice.")
                } else if can_be_one(&old.exact, &new.exact) {
                    unknown("The two texts can be one type.")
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

fn modifier(context: &Context<'_>, changed: &Changed<'_>, owner: Option<&ApiMember>) -> Judged {
    let name = changed
        .old
        .or(changed.new)
        .map(ToString::to_string)
        .unwrap_or_default();
    let is_type = changed.before.kind == EntityKind::Type;
    match (name.as_str(), changed.added()) {
        ("async", _) if can_both_be_awaited(context, changed) => AWAITED,
        ("async", _) => breaking("The call returns a future on one side only."),
        ("const", true) => compatible("A constant function is still a function."),
        ("const", false) => breaking("A constant expression cannot call the function."),
        ("unsafe", _) if is_type => for_implementations(
            context,
            Some(changed.before),
            "An implementation says `unsafe` on one side only.",
        ),
        ("unsafe", true) => breaking("A call needs an `unsafe` block."),
        ("unsafe", false) if owner.is_some() => for_implementations(
            context,
            owner,
            "An implementation says `unsafe`, and the trait does not.",
        ),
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
        ("provided", false) => for_implementations(
            context,
            owner,
            "An implementation that uses the default lacks the item.",
        ),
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
        return if part(changed.after, "default").is_some() && !is_function {
            if default_can_fail(changed.after, &entry) {
                return unknown("A type that a consumer uses can fail to satisfy the default.");
            }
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

/// Whether the default of a type parameter can be a type that the parameter does not
/// accept, for some arguments. One that names no other parameter is what the compiler
/// checked.
fn default_can_fail(member: &ApiMember, entry: &super::SlotPath) -> bool {
    let term = |path: String| {
        let slot = slots(member).find(|slot| slot.path.to_string() == path);
        match slot.map(|slot| &slot.value) {
            Some(Some(Value::Type(text))) => Some(&text.0),
            _ => None,
        }
    };
    let default = term(format!("{entry}.default"));
    let bounds = term(format!("{entry}.bounds"));
    // `Self` can have no size, and a trait object cannot leave such a default out.
    if default.is_some_and(names_self) {
        return true;
    }
    let depends = [default, bounds].into_iter().flatten().any(has_parameter);
    let can_be_unsized = slots(member).any(|slot| {
        slot.path.root() == "type-parameters"
            && slot.path.leaf() == "bounds"
            && slot
                .value
                .as_ref()
                .is_some_and(|v| v.to_string().contains('?'))
    });
    depends && (bounds.is_some() || can_be_unsized)
}

fn names_self(term: &super::Term) -> bool {
    match term {
        super::Term::Text(text) => text == "Self",
        super::Term::Sequence(items) => items.iter().any(names_self),
        super::Term::Set { items, .. } => items.iter().any(|item| names_self(&item.term)),
        super::Term::Parameter { name, .. } => name == "Self",
        super::Term::Name(_) => false,
    }
}

/// A changed supertrait.
fn supertrait(
    context: &Context<'_>,
    changed: &Changed<'_>,
    base: &super::TypeText,
    is_new: bool,
) -> Judged {
    let side = if is_new { Side::After } else { Side::Before };
    let bound = context
        .settled(base, side)
        .map(|term| super::Written::new(&term).exact);
    let (Some(bound), Some(old), Some(new)) = (
        bound,
        supertraits(context, changed.before, Side::Before),
        supertraits(context, changed.after, Side::After),
    ) else {
        return unknown("The library cannot see what the supertraits require.");
    };
    if is_new {
        if can_be_sealed(context, changed.before) {
            unknown("Other crates may not be able to implement the trait.")
        } else if is_independent(context, &bound, &old) {
            breaking("An implementation of the trait can lack the new supertrait.")
        } else {
            unknown("What implements the trait can have the new supertrait.")
        }
    } else if is_independent(context, &bound, &new) {
        breaking("A consumer that uses the supertrait through the trait lacks it.")
    } else {
        unknown("Another supertrait can require the one that is gone.")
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
        each_bound(context, text, side)
    };
    let (Some(old), Some(new)) = (list(Side::Before), list(Side::After)) else {
        return OPEN_TYPE;
    };
    let is_relaxed = |bound: &String| bound.starts_with('?');
    let gained: Vec<&String> = new.iter().filter(|b| !old.contains(b)).collect();
    let lost: Vec<&String> = old.iter().filter(|b| !new.contains(b)).collect();
    // `?Sized` takes a bound away.
    if lost.iter().any(|b| is_relaxed(b)) {
        let mut others = old.iter().filter(|b| !is_relaxed(b));
        return if others.all(|bound| can_be_unsized(context, bound, &mut Vec::new())) {
            breaking("A type with no fixed size does not satisfy the bound.")
        } else {
            unknown("Another bound can need a fixed size too.")
        };
    }
    let gained: Vec<&String> = gained.into_iter().filter(|b| !is_relaxed(b)).collect();
    if gained.is_empty() {
        return if is_contract {
            unknown("An implementation or a use of the item can rely on the bound.")
        } else {
            compatible("The item needs less.")
        };
    }
    if !lost.is_empty() {
        return unknown("The bound that is gone can require the new one.");
    }
    let after = predicates(changed.after);
    if predicates(changed.before)
        .iter()
        .any(|one| !after.contains(one))
    {
        return unknown("The predicate that is gone can require the new bound.");
    }
    if gained
        .iter()
        .any(|bound| is_independent(context, bound, &old))
    {
        breaking("A type that a consumer uses can lack the new bound.")
    } else {
        unknown("Every type that a consumer uses can have the new bound.")
    }
}

/// Each predicate that a member's `where` clauses state.
fn predicates(member: &ApiMember) -> Vec<String> {
    slots(member)
        .filter(|slot| slot.path.leaf() == "where")
        .filter_map(|slot| match &slot.value {
            Some(Value::Type(text)) => Some(items(&text.0, ", ")),
            _ => None,
        })
        .flatten()
        .map(|term| super::Written::new(term).exact)
        .collect()
}

/// Whether a type with no fixed size can satisfy a bound. `seen` holds the traits that
/// lead to it, because broken source can have a trait that requires itself.
fn can_be_unsized(context: &Context<'_>, bound: &str, seen: &mut Vec<String>) -> bool {
    const SIZED: &[&str] = &[
        "core::clone::Clone",
        "core::default::Default",
        "core::marker::Copy",
    ];
    const UNSIZED: &[&str] = &[
        "core::borrow::Borrow",
        "core::convert::AsRef",
        "core::error::Error",
        "core::ops::function::Fn",
        "core::ops::function::FnMut",
        "core::ops::function::FnOnce",
        "std::io::Read",
        "std::io::Write",
    ];
    if bound.starts_with('\'') {
        return true;
    }
    let Some(head) = head_path(bound) else {
        return false;
    };
    if is_nominal(head) {
        return UNSIZED.contains(&head) || (PLAIN.contains(&head) && !SIZED.contains(&head));
    }
    if seen.iter().any(|one| one == bound) {
        return false;
    }
    seen.push(bound.to_owned());
    let mut members = head_members(context, bound, Side::Before).into_iter();
    let found = members.find(|m| is_trait(m)).is_some_and(|member| {
        !slots(member).any(|slot| slot.path.root() == "where")
            && supertraits(context, member, Side::Before)
                .is_some_and(|all| all.iter().all(|b| can_be_unsized(context, b, seen)))
    });
    seen.pop();
    found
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
    // The standard library implements most traits of `T` for `&T` too, so on a type both
    // lists count.
    let is_list = |name: &str| {
        name == list || (!is_trait(changed.before) && matches!(name, "bases" | "implementations"))
    };
    let states = |member: &ApiMember, path: &str| {
        slots(member).any(|slot| {
            is_list(slot.path.root())
                && matches!(
                    slot.path.0.get(1),
                    Some(super::SlotSegment::Base { base, .. })
                        if matches!(head(base), Some(super::NameRef::Entity { key, .. }) if key.path == path)
                )
        })
    };
    let others = |member: &ApiMember| {
        slots(member).any(|slot| {
            is_list(slot.path.root())
                && !slot.path.0.starts_with(&entry.0)
                && matches!(
                    slot.path.0.get(1),
                    Some(super::SlotSegment::Base { base, .. }) if is_same(head(base))
                )
        })
    };
    if is_trait(changed.before) && list == "bases" {
        return supertrait(context, changed, base, new && !old);
    }
    if [changed.before, changed.after]
        .into_iter()
        .any(|member| has(member, &format!("{entry}.expanded")))
    {
        return unknown("An attribute macro can write the implementation in another way.");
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
        // A trait that a consumer can name, and that nothing else gives the type.
        let is_provable = of.as_ref().is_some_and(|name| match name {
            super::NameRef::Entity { key, .. } if key.kind == EntityKind::External => {
                match key.path.as_str() {
                    // An `Into` gives the same conversion, a `Box<dyn Error>` takes every
                    // error, and an iterator is one of itself.
                    "core::convert::From" => {
                        !states(changed.after, "core::convert::Into")
                            && !entry.to_string().contains("dyn ")
                    }
                    "core::iter::traits::collect::IntoIterator" => {
                        !states(changed.after, "core::iter::traits::iterator::Iterator")
                    }
                    path => is_nominal(path) && !BLANKET.contains(&path),
                }
            }
            super::NameRef::Entity { key, .. } => context
                .sides
                .pairing
                .after_of(key)
                .and_then(|key| context.sides.after.get(key))
                .is_some_and(|member| !has_broad_implementation(member)),
            super::NameRef::Unresolved(_) => false,
        });
        if !is_provable {
            return unknown(
                "Another implementation can give the type the trait, or no consumer can name it.",
            );
        }
        return breaking("The type does not implement the trait.");
    }
    if !old {
        let self_type = self_type.as_ref().map(|t| &t.0);
        let is_blanket = matches!(self_type, Some(super::Term::Parameter { .. }));
        // With a bound, it can be that no type of a consumer meets it.
        let is_bounded = slots(changed.after).any(|slot| {
            slot.path.0.starts_with(&entry.0) && matches!(slot.path.leaf(), "bounds" | "where")
        });
        if is_blanket && !is_bounded && !can_be_sealed(context, changed.before) {
            return breaking("An implementation that a consumer wrote conflicts with the new one.");
        }
        if list == "implementations" && self_type.is_some_and(has_parameter) {
            return unknown(
                "An implementation that a consumer wrote can conflict with the new one.",
            );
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
        "bounds" => {
            // The implementation's parameters, or those of an associated type in it.
            let prefix = changed
                .entry("type-parameters")
                .map_or(2, |(entry, ..)| entry.0.len() - 2);
            if has_same_parameters(changed, prefix) {
                bounds(context, changed, false)
            } else {
                unknown("The parameters have another order or another number.")
            }
        }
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
