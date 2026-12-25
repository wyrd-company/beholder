//! What breaks a Go consumer.
//!
//! The rules follow the Go 1 compatibility promise and what `apidiff` reports.

use super::super::{ApiMember, EntityKind, Value};
use super::{
    breaking, compatible, items, text_of, unknown, Changed, Context, Distinct, Judged, Side,
    OPEN_TYPE,
};

pub(super) const CONVENTIONS: &[&str] = &[
    "A new field breaks a struct literal with no field names, and a new method can collide with one that a consumer embeds. Go does not count either as a break.",
    "A pointer to a function, or a variable of a function type, can depend on the exact signature. Only a call is judged.",
];

/// Whether an interface has a method that other packages cannot write.
fn is_sealed(underlying: &str) -> bool {
    underlying
        .strip_prefix("interface { ")
        .into_iter()
        .flat_map(|body| body.split("; "))
        .any(|method| {
            method.contains('(')
                && method
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_lowercase() || c == '_')
        })
}

pub(super) fn added(parent: &ApiMember, member: &ApiMember) -> Judged {
    let underlying = text_of(parent, "underlying").unwrap_or_default();
    let is_interface = underlying.starts_with("interface") || underlying == "any";
    match member.kind {
        EntityKind::Callable if is_interface => {
            if is_sealed(&underlying) {
                compatible("Another package cannot implement the interface.")
            } else if underlying.contains("@{") {
                unknown("An interface that this one embeds can have the method already.")
            } else {
                breaking("A type that implements the interface lacks the new method.")
            }
        }
        EntityKind::Field => {
            let ty = text_of(member, "type").unwrap_or_default();
            // `==` and a map key need a type whose every field compares.
            if ty.starts_with('*') || is_predeclared(&ty) {
                compatible("A new field takes nothing away.")
            } else {
                unknown("A consumer that compares two values needs a type that compares.")
            }
        }
        _ => compatible("A new name takes nothing away."),
    }
}

/// A basic type, which has no name but its own.
fn is_predeclared(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && !matches!(text, "any" | "error" | "comparable")
}

/// Two settled types that differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Assignment {
    /// A value of one does not convert to the other by itself.
    Never,
    /// A value can: one of the two has no name, or the texts do not say.
    Open,
}

/// Whether a value of one type can be assigned to a variable of another.
fn assignment(old: &str, new: &str) -> Assignment {
    // A named type and the unnamed type beneath it assign to each other.
    let is_named = |text: &str| is_predeclared(text) || is_name(text);
    let form = |text: &str| {
        ["[]", "map[", "func(", "struct", "*"]
            .into_iter()
            .find(|prefix| text.starts_with(prefix))
    };
    let is_never = match (is_named(old), is_named(new)) {
        (true, true) => true,
        // `chan int` assigns to `<-chan int`, and an array type can be long.
        (false, false) => form(old).is_some() && form(new).is_some(),
        // A basic type is not beneath a type with a form of its own.
        (true, false) => is_predeclared(old) && form(new).is_some(),
        (false, true) => is_predeclared(new) && form(old).is_some(),
    };
    if is_never {
        Assignment::Never
    } else {
        Assignment::Open
    }
}

/// How many values a function returns.
fn results(text: &str) -> usize {
    if !text.starts_with('(') {
        return 1;
    }
    let mut depth = 0usize;
    1 + text
        .chars()
        .filter(|c| {
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                _ => {}
            }
            *c == ',' && depth == 1
        })
        .count()
}

/// Whether a settled type is one name with no arguments.
fn is_name(text: &str) -> bool {
    text.starts_with("@{") && text.ends_with('}') && text.matches("@{").count() == 1
}

/// Whether a member is a method of an interface, which a consumer's type can have.
fn is_interface_method(context: &Context<'_>, member: &ApiMember) -> bool {
    context
        .owner(member, Side::Before)
        .and_then(|owner| text_of(owner, "underlying"))
        .is_some_and(|text| text.starts_with("interface") && !is_sealed(&text))
}

pub(super) fn slot(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    let judged = call(context, changed);
    // What a caller does not notice, an implementation can.
    let is_signature =
        matches!(changed.slot.root(), "parameters" | "returns") && changed.slot.leaf() != "name";
    if is_signature
        && judged.0 == super::Verdict::Compatible
        && is_interface_method(context, changed.before)
    {
        return unknown("A type that implements the interface has the old signature.");
    }
    judged
}

fn call(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    match changed.slot.root() {
        "package-name" => {
            breaking("A consumer names the package by its old name, unless the import states one.")
        }
        "parameters" => parameter(context, changed),
        "returns" => {
            if changed.added() {
                unknown("A call that uses no result still compiles.")
            } else if changed.removed() {
                breaking("The function returns nothing.")
            } else {
                match context.distinct(changed) {
                    Distinct::Same => compatible("Both names are one type."),
                    Distinct::Open => OPEN_TYPE,
                    Distinct::Different(old, new) => {
                        if old.has_parameters || new.has_parameters {
                            unknown("The type depends on a type parameter.")
                        } else if is_interface(context, changed, Side::Before) {
                            unknown("The new type can implement the interface that was returned.")
                        } else if results(&old.exact) != results(&new.exact) {
                            breaking("The function returns another number of values.")
                        } else if assignment(&old.exact, &new.exact) == Assignment::Open {
                            unknown("A value of the new type can be assigned to the old one.")
                        } else {
                            breaking("The function returns another type.")
                        }
                    }
                }
            }
        }
        "receiver" => receiver(changed),
        "type-parameters" => type_parameter(changed),
        "bases" => {
            if changed.removed() {
                let is_visible = changed
                    .slot
                    .0
                    .get(1)
                    .and_then(|segment| match segment {
                        super::SlotSegment::Base { base, .. } => base.0.names().first().copied(),
                        _ => None,
                    })
                    .is_some_and(|name| match name {
                        super::NameRef::Entity { key, .. } => context
                            .sides
                            .pairing
                            .after_of(key)
                            .is_some_and(|key| context.sides.after.get(key).is_some()),
                        super::NameRef::Unresolved(_) => false,
                    });
                let is_embedding = text_of(changed.before, "underlying")
                    .is_some_and(|text| text.starts_with("interface"));
                if is_embedding {
                    unknown("The interface can have the methods by itself.")
                } else if is_visible {
                    breaking("The type does not implement the interface.")
                } else {
                    unknown("No consumer can name the interface.")
                }
            } else {
                compatible("The type implements one more interface.")
            }
        }
        "underlying" => underlying(changed),
        "type" => {
            let text = |side| changed.text(side).map(ToString::to_string);
            if let (Some(old), Some(new)) = (text(Side::Before), text(Side::After)) {
                match (old.starts_with("untyped"), new.starts_with("untyped")) {
                    (true, false) => {
                        return breaking("A typed constant does not convert to other types.")
                    }
                    (false, true) => return unknown("An untyped constant has a default type."),
                    (true, true) => return unknown("The constant has another default type."),
                    (false, false) => {}
                }
            }
            match context.distinct(changed) {
                Distinct::Same => compatible("Both names are one type."),
                Distinct::Open => OPEN_TYPE,
                Distinct::Different(old, new) => {
                    if assignment(&old.exact, &new.exact) == Assignment::Open {
                        unknown("A value of the new type can be assigned to the old one.")
                    } else {
                        breaking("The type is another one.")
                    }
                }
            }
        }
        "tag" => unknown("A package that reads tags, such as `encoding/json`, sees another one."),
        "value" => unknown("A consumer that depends on the value sees another one."),
        "language-kind" => unknown("The declaration has another form."),
        _ => unknown("The library has no rule for this part of a signature."),
    }
}

/// Whether a changed type is an interface, which a value of another type can satisfy.
fn is_interface(context: &Context<'_>, changed: &Changed<'_>, side: Side) -> bool {
    let Some(text) = changed.text(side) else {
        return false;
    };
    let written = text.to_string();
    if written == "any" || written == "error" || written.starts_with("interface") {
        return true;
    }
    let members = match side {
        Side::Before => &context.sides.before,
        Side::After => &context.sides.after,
    };
    match text.0.names().as_slice() {
        [super::NameRef::Entity { key, .. }] => match members.get(key) {
            Some(member) => text_of(member, "underlying")
                .is_none_or(|u| u == "any" || u.starts_with("interface")),
            // A type that is not a member has no stated form.
            None => written.starts_with("@{"),
        },
        _ => false,
    }
}

fn parameter(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    let Some((entry, old, new)) = changed.entry("parameters") else {
        return unknown("The parameter has no position.");
    };
    if !old {
        let ty = text_of(changed.after, &format!("{entry}.type")).unwrap_or_default();
        return if ty.starts_with("...") {
            compatible("A call can leave a variadic parameter out.")
        } else {
            breaking("A call lacks the new parameter.")
        };
    }
    if !new {
        return breaking("A call passes a parameter that the function does not take.");
    }
    if changed.slot.leaf() == "name" {
        return compatible("A caller does not name parameters.");
    }
    match context.distinct(changed) {
        Distinct::Same => compatible("Both names are one type."),
        Distinct::Open => OPEN_TYPE,
        Distinct::Different(old, new) => {
            if old.has_parameters || new.has_parameters {
                unknown("The function can accept what a caller passes.")
            } else if new.exact == format!("...{}", old.exact) {
                compatible("A variadic parameter accepts the one value.")
            } else if new.exact.starts_with("...")
                || old.exact.starts_with("...")
                || is_interface(context, changed, Side::After)
                || assignment(&old.exact, &new.exact) == Assignment::Open
            {
                unknown("What a caller passes can satisfy the new type.")
            } else {
                breaking("A caller passes a value of another type.")
            }
        }
    }
}

fn receiver(changed: &Changed<'_>) -> Judged {
    let is_pointer = |value: Option<&Value>| value.is_some_and(|v| v.to_string().starts_with('*'));
    match (is_pointer(changed.old), is_pointer(changed.new)) {
        (false, true) => breaking("A value of the type does not have the method."),
        (true, false) => compatible("A pointer to the type still has the method."),
        _ => unknown("The receiver has another form."),
    }
}

fn type_parameter(changed: &Changed<'_>) -> Judged {
    let Some((_, old, new)) = changed.entry("type-parameters") else {
        return unknown("The type parameter has no position.");
    };
    let is_function = changed.before.kind == EntityKind::Callable;
    if !old {
        return if is_function {
            unknown("The compiler can infer the new parameter.")
        } else {
            breaking("A consumer that names the type lacks an argument.")
        };
    }
    if !new {
        return breaking("A consumer that writes the argument passes too many.");
    }
    let terms = |side: Side| -> Option<Vec<String>> {
        let text = changed.text(side)?;
        let all: Vec<String> = items(&text.0, " | ")
            .into_iter()
            .map(|t| super::TypeText(t.clone()).to_string())
            .collect();
        // A named constraint, or one with methods, is not a list of terms.
        all.iter()
            .all(|t| !t.starts_with("@") && !t.starts_with("interface"))
            .then_some(all)
    };
    if changed.new.map(ToString::to_string).as_deref() == Some("any") {
        return compatible("Every type satisfies the constraint.");
    }
    let (Some(old), Some(new)) = (terms(Side::Before), terms(Side::After)) else {
        return unknown("The constraint can accept the same types.");
    };
    if old == ["any"] {
        return breaking("A type that a consumer uses does not satisfy the constraint.");
    }
    if old.iter().all(|t| new.contains(t)) {
        return compatible("The constraint accepts more types.");
    }
    // `~int` accepts `int`.
    if old
        .iter()
        .all(|t| new.contains(t) || new.contains(&format!("~{t}")))
    {
        return compatible("The constraint accepts more types.");
    }
    if new.iter().chain(&old).any(|t| t == "comparable") {
        return unknown("The constraint can accept the same types.");
    }
    breaking("A type that a consumer uses does not satisfy the constraint.")
}

/// The type beneath a defined type.
fn underlying(changed: &Changed<'_>) -> Judged {
    let text = |value: Option<&Value>| value.map(ToString::to_string).unwrap_or_default();
    let (old, new) = (text(changed.old), text(changed.new));
    let form = |text: &str| {
        [
            "struct",
            "interface",
            "map[",
            "[]",
            "[",
            "func",
            "chan",
            "<-chan",
            "*",
        ]
        .into_iter()
        .find(|prefix| text.starts_with(prefix))
        .unwrap_or("basic")
    };
    if new == "any" || old == "any" {
        return unknown("The interface has other methods.");
    }
    match (form(&old), form(&new)) {
        ("struct", "struct") => {
            unknown("The change to a field that a consumer can name is judged on its own.")
        }
        ("interface", "interface") => {
            if is_sealed(&new) && !is_sealed(&old) {
                return breaking("Another package cannot implement the interface.");
            }
            let has_methods = |text: &str| text.contains('(');
            if has_methods(&old) || has_methods(&new) || old.contains('@') || new.contains('@') {
                return unknown("The change to a method is judged on its own.");
            }
            let terms = |text: &str| -> Vec<String> {
                text.trim_start_matches("interface { ")
                    .trim_end_matches(" }")
                    .split(" | ")
                    .map(str::to_owned)
                    .collect()
            };
            let new = terms(&new);
            if terms(&old).iter().all(|t| new.contains(t)) {
                compatible("The constraint accepts more types.")
            } else {
                breaking("A type that a consumer uses does not satisfy the constraint.")
            }
        }
        (old_form, new_form)
            if old_form == new_form && (old.contains('@') || new.contains('@')) =>
        {
            OPEN_TYPE
        }
        _ => breaking("A consumer that converts to the type beneath finds another one."),
    }
}
