//! Type texts: a type in its language's own syntax, in one canonical spelling,
//! with each name that denotes an entity held as that entity's key.
//!
//! A type text is a small tree and not a string, because a comparison renders it
//! through the pairing of two snapshots: an entity that moved behind an unchanged
//! re-export has another key and is the same type, and the members of a set sort
//! by the name the comparison gives them.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::EntityKey;

/// A type in canonical spelling. Its [`Display`](fmt::Display) form writes each
/// name as `@{path}`, and a name the library could not resolve as `@?{name}`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TypeText(pub Term);

/// One part of a [`TypeText`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Term {
    /// Syntax, a primitive, a literal or a label.
    Text(String),
    /// A name that denotes an entity.
    Name(NameRef),
    /// A type parameter, by its declared name and its position. The position is
    /// what a comparison reads, so that renaming a parameter is no change.
    Parameter { name: String, position: String },
    /// Parts in the order the language gives meaning to.
    Sequence(Vec<Term>),
    /// Parts whose order means nothing, such as bounds or union members.
    Set {
        separator: String,
        items: Vec<SetItem>,
    },
}

/// One member of a [`Term::Set`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SetItem {
    /// What the item sorts by. An item without a key sorts by its text. Items
    /// with equal keys keep their order.
    pub key: Option<String>,
    pub term: Term,
}

/// A name in a type text.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NameRef {
    Entity {
        key: EntityKey,
        /// Whether `key` is the entity's own path. It is `false` for a name in a
        /// dependency whose source is not in the analysis: the path is the one the
        /// source wrote, and another path can name the same entity.
        canonical: bool,
        /// The value of a constant that the type depends on, such as an array
        /// length, when the library can state it.
        value: Option<String>,
    },
    /// A name with no declaration the library could find.
    Unresolved(String),
}

impl Term {
    pub(crate) fn text(text: impl Into<String>) -> Self {
        Self::Text(text.into())
    }

    /// Items joined by a separator that means nothing but a list.
    pub(crate) fn joined(items: Vec<Term>, separator: &str) -> Self {
        let mut parts = Vec::with_capacity(items.len() * 2);
        for (index, item) in items.into_iter().enumerate() {
            if index > 0 {
                parts.push(Self::text(separator));
            }
            parts.push(item);
        }
        Self::Sequence(parts)
    }

    /// A set sorted by text. One item is itself.
    pub(crate) fn set(mut items: Vec<Term>, separator: &str) -> Self {
        if items.len() == 1 {
            return items.remove(0);
        }
        Self::Set {
            separator: separator.to_owned(),
            items: items
                .into_iter()
                .map(|term| SetItem { key: None, term })
                .collect(),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        match self {
            Self::Text(text) => text.is_empty(),
            Self::Sequence(items) => items.iter().all(Self::is_empty),
            Self::Set { items, .. } => items.is_empty(),
            Self::Name(_) | Self::Parameter { .. } => false,
        }
    }

    /// Every name in the text.
    pub fn names(&self) -> Vec<&NameRef> {
        let mut out = Vec::new();
        self.collect_names(&mut out);
        out
    }

    fn collect_names<'t>(&'t self, out: &mut Vec<&'t NameRef>) {
        match self {
            Self::Name(name) => out.push(name),
            Self::Sequence(items) => items.iter().for_each(|item| item.collect_names(out)),
            Self::Set { items, .. } => items.iter().for_each(|item| item.term.collect_names(out)),
            Self::Text(_) | Self::Parameter { .. } => {}
        }
    }

    /// The text, with names and type parameters written by the caller.
    pub(crate) fn render(
        &self,
        name: &dyn Fn(&NameRef) -> String,
        parameter: &dyn Fn(&str, &str) -> String,
    ) -> String {
        match self {
            Self::Text(text) => text.clone(),
            Self::Name(reference) => name(reference),
            Self::Parameter {
                name: written,
                position,
            } => parameter(written, position),
            Self::Sequence(items) => items
                .iter()
                .map(|item| item.render(name, parameter))
                .collect(),
            Self::Set { separator, items } => {
                let mut rendered: Vec<(String, String)> = items
                    .iter()
                    .map(|item| {
                        let text = item.term.render(name, parameter);
                        (item.key.clone().unwrap_or_else(|| text.clone()), text)
                    })
                    .collect();
                rendered.sort_by(|a, b| a.0.cmp(&b.0));
                rendered.dedup();
                rendered
                    .into_iter()
                    .map(|(_, text)| text)
                    .collect::<Vec<_>>()
                    .join(separator)
            }
        }
    }
}

impl TypeText {
    /// Whether every name resolved to its own canonical entity.
    pub fn is_resolved(&self) -> bool {
        self.0.names().into_iter().all(|name| {
            matches!(
                name,
                NameRef::Entity {
                    canonical: true,
                    ..
                }
            )
        })
    }

    /// The text with each name written by `name`, for a consumer that spells
    /// entities by its own ids.
    pub fn with_names(&self, name: &dyn Fn(&NameRef) -> String) -> String {
        self.0.render(name, &|written, _| written.to_owned())
    }
}

impl fmt::Display for TypeText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.with_names(&|name| match name {
            NameRef::Entity { key, .. } => format!("@{{{}}}", key.path),
            NameRef::Unresolved(written) => format!("@?{{{written}}}"),
        }))
    }
}
