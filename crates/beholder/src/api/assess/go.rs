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
    elements(underlying).into_iter().any(|element| {
        // `m(int)`, and not `func(int)` or `map[string]func(int)`.
        element.split_once('(').is_some_and(|(name, _)| {
            name != "func"
                && name.starts_with(|c: char| c.is_lowercase() || c == '_')
                && name.chars().all(|c| c.is_alphanumeric() || c == '_')
        })
    })
}

/// The methods of an interface, and what it embeds.
fn elements(underlying: &str) -> Vec<&str> {
    underlying
        .strip_prefix("interface { ")
        .and_then(|body| body.strip_suffix(" }"))
        .map(|body| split(body, "; "))
        .unwrap_or_default()
}

/// The last name in a path.
fn last_name(path: &str) -> &str {
    path.rsplit('.').next().unwrap_or(path)
}

/// Whether a type text names a type that its package does not export.
fn names_unexported(text: &str) -> bool {
    text.split("@{").skip(1).any(|rest| {
        let key = rest.split('}').next().unwrap_or(rest);
        last_name(key).starts_with(|c: char| c.is_lowercase() || c == '_')
    })
}

pub(super) fn added(parent: &ApiMember, member: &ApiMember) -> Judged {
    let underlying = text_of(parent, "underlying").unwrap_or_default();
    let is_interface = underlying.starts_with("interface") || underlying == "any";
    match member.kind {
        EntityKind::Callable if is_interface => {
            if is_sealed(&underlying) {
                compatible("Another package cannot implement the interface.")
            } else if names_unexported(&underlying) {
                unknown("Another package may not be able to write every method of the interface.")
            } else if embeds(&underlying, last_name(&member.entity.path)) {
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

/// The parts of a text between separators that no bracket holds.
fn split<'t>(text: &'t str, separator: &str) -> Vec<&'t str> {
    let mut depth = 0usize;
    let mut start = 0;
    let mut out = Vec::new();
    for (at, c) in text.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth == 0 && at >= start && text[at..].starts_with(separator) {
            out.push(&text[start..at]);
            start = at + separator.len();
        }
    }
    out.push(&text[start..]);
    out
}

/// Whether an interface embeds another that can give it a method of a name.
pub(super) fn embeds(underlying: &str, name: &str) -> bool {
    elements(underlying)
        .into_iter()
        .any(|e| e.starts_with("@{") || (e == "error" && name == "Error"))
}

/// The types that a function returns.
fn results(text: &str) -> Vec<&str> {
    match text.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
        Some(list) => split(list, ", "),
        None => vec![text],
    }
}

/// What a settled type is.
enum Shape {
    Interface,
    /// A defined or basic type. A defined one has the text beneath it.
    Named(String),
    /// A type with no name.
    Unnamed,
    /// The library cannot say.
    Open,
}

/// What a type is on one side. The text names each entity as the snapshot before does.
fn shape(context: &Context<'_>, text: &str, side: Side) -> Shape {
    if text == "any" || text == "error" || text.starts_with("interface") {
        return Shape::Interface;
    }
    if is_predeclared(text) {
        return Shape::Named(text.to_owned());
    }
    let Some(name) = text.strip_prefix("@{") else {
        return Shape::Unnamed;
    };
    // `@{distribution:path}`, with no type arguments.
    let key = name.strip_suffix('}').filter(|k| !k.contains('}'));
    let Some((distribution, path)) = key.and_then(|key| key.split_once(':')) else {
        return Shape::Open;
    };
    let find = |side: Side| -> Option<&ApiMember> {
        let members = context.side(side).by_entity.get(&(distribution, path))?;
        members.first().copied()
    };
    let member = match side {
        Side::Before => find(Side::Before),
        Side::After => match find(Side::Before) {
            Some(before) => {
                let after = context.sides.pairing.after_of(&before.entity);
                after.and_then(|key| context.sides.after.get(key))
            }
            None => find(Side::After),
        },
    };
    match member.and_then(|member| text_of(member, "underlying")) {
        None => Shape::Open,
        Some(text) if text == "any" || text.starts_with("interface") => Shape::Interface,
        Some(text) => Shape::Named(text),
    }
}

/// Whether a value of one settled type is proven not to assign to a variable of
/// another, different one. Each type is with the side that it is from.
fn never_assigns(context: &Context<'_>, from: (&str, Side), to: (&str, Side)) -> bool {
    let shapes = (shape(context, from.0, from.1), shape(context, to.0, to.1));
    let (from, to) = (from.0, to.0);
    let form = |text: &str| {
        ["[]", "[", "map[", "func(", "struct", "*", "chan", "<-chan"]
            .into_iter()
            .find(|prefix| text.starts_with(prefix))
    };
    match shapes {
        (Shape::Open, _) | (_, Shape::Open | Shape::Interface) => false,
        // An interface value needs a type assertion.
        (Shape::Interface, _) => true,
        (Shape::Named(_), Shape::Named(_)) => from != to,
        (Shape::Unnamed, Shape::Unnamed) => match (channel_of(from), channel_of(to)) {
            // `chan int` assigns to `<-chan int`.
            (Some(from), Some(to)) => from != to,
            _ => from != to,
        },
        // A named type and the unnamed type beneath it assign to each other.
        (Shape::Named(beneath), Shape::Unnamed) => differs(&beneath, to, form),
        (Shape::Unnamed, Shape::Named(beneath)) => differs(&beneath, from, form),
    }
}

/// What a channel carries, in any direction.
fn channel_of(text: &str) -> Option<&str> {
    ["<-chan ", "chan<- ", "chan "]
        .into_iter()
        .find_map(|prefix| text.strip_prefix(prefix))
}

/// Whether the type beneath a named one is another than an unnamed one.
fn differs(beneath: &str, unnamed: &str, form: impl Fn(&str) -> Option<&'static str>) -> bool {
    if let (Some(from), Some(to)) = (channel_of(beneath), channel_of(unnamed)) {
        return from != to && !from.contains('@') && !to.contains('@');
    }
    form(beneath) != form(unnamed)
        || (beneath != unnamed && !beneath.contains('@') && !unnamed.contains('@'))
}

/// Whether a consumer can need a method to have its exact signature: one of an
/// interface, which a consumer's type can have, or one of another type, which an
/// interface of a consumer can need.
fn is_matched(context: &Context<'_>, member: &ApiMember) -> bool {
    member.kind == EntityKind::Callable
        && context
            .owner(member, Side::Before)
            .is_some_and(|owner| text_of(owner, "underlying").is_none_or(|text| !is_sealed(&text)))
}

pub(super) fn slot(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
    let judged = call(context, changed);
    // What a caller does not notice, an implementation can.
    let is_signature =
        matches!(changed.slot.root(), "parameters" | "returns") && changed.slot.leaf() != "name";
    if is_signature
        && judged.0 == super::Verdict::Compatible
        && is_matched(context, changed.before)
        && !matches!(context.distinct(changed), Distinct::Same)
    {
        return unknown(
            "An interface of a consumer, or a type for this one, can have the old signature.",
        );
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
                        let (from, to) = (results(&new.exact), results(&old.exact));
                        if from.len() != to.len() {
                            breaking("The function returns another number of values.")
                        } else if old.has_parameters || new.has_parameters {
                            unknown("The type depends on a type parameter.")
                        } else if from.iter().zip(&to).any(|(from, to)| {
                            let (from, to) = ((*from, Side::After), (*to, Side::Before));
                            from.0 != to.0 && never_assigns(context, from, to)
                        }) {
                            breaking("The function returns another type.")
                        } else {
                            unknown("A value of the new type can be assigned to the old one.")
                        }
                    }
                }
            }
        }
        "receiver" => receiver(changed),
        "type-parameters" => type_parameter(context, changed),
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
                    // A consumer reads the value, and writes it.
                    let old = (old.exact.as_str(), Side::Before);
                    let new = (new.exact.as_str(), Side::After);
                    if never_assigns(context, new, old) || never_assigns(context, old, new) {
                        breaking("The type is another one.")
                    } else {
                        unknown("A value of the new type can be assigned to the old one.")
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
                || !never_assigns(
                    context,
                    (&old.exact, Side::Before),
                    (&new.exact, Side::After),
                )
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

fn type_parameter(context: &Context<'_>, changed: &Changed<'_>) -> Judged {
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
        let settled = context.settled(changed.text(side)?, side)?;
        let all: Vec<String> = items(&settled, " | ")
            .into_iter()
            .map(|t| super::Written::new(t).exact)
            .collect();
        // A named constraint, or one with methods, is not a list of terms.
        all.iter()
            .all(|t| !t.contains('@') && !t.starts_with("interface"))
            .then_some(all)
    };
    let new = terms(Side::After);
    if new.as_ref().is_some_and(|new| *new == ["any"]) {
        return compatible("Every type satisfies the constraint.");
    }
    let (Some(old), Some(new)) = (terms(Side::Before), new) else {
        return unknown("The constraint can accept the same types.");
    };
    match accepts(&old, &new) {
        Some(true) => compatible("The constraint accepts more types."),
        Some(false) => breaking("A type that a consumer uses does not satisfy the constraint."),
        None => unknown("The constraint can accept the same types."),
    }
}

/// Whether a union of terms accepts every type that another one does. `None` when the
/// library cannot say.
fn accepts(old: &[String], new: &[String]) -> Option<bool> {
    // `~int` accepts `int`.
    let is_covered = |t: &String| new.contains(t) || new.contains(&format!("~{t}"));
    if old.iter().all(is_covered) {
        Some(true)
    } else if old != ["any"] && new.iter().any(|t| t == "comparable") {
        None
    } else {
        Some(false)
    }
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
            let (old, new) = (elements(&old), elements(&new));
            let ([old], [new]) = (old.as_slice(), new.as_slice()) else {
                return unknown("A type has to meet every element of the constraint.");
            };
            let terms = |text: &str| -> Vec<String> {
                split(text, " | ").into_iter().map(str::to_owned).collect()
            };
            match accepts(&terms(old), &terms(new)) {
                Some(false) => {
                    breaking("A type that a consumer uses does not satisfy the constraint.")
                }
                // Its body can use what only the types before have.
                _ => unknown("A generic function of a consumer can use the constraint."),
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
