//! Rust types in the canonical spelling of the `rust/1` profile.

use tree_sitter::Node;

use super::model::{identifier, segments, EntityId, ModuleId, World};
use super::resolve::{Namespace, Target};
use super::{standard, values};
use crate::api::source::{child_of, children, Source};
use crate::api::text::{NameRef, Term};
use crate::api::EntityKind;

/// A generic parameter in scope.
#[derive(Debug, Clone)]
pub(super) struct Binder {
    pub name: String,
    pub position: String,
    /// What it is bounded by, for a projection that names no trait.
    pub bounds: Vec<Target>,
}

/// What the names in a type denote.
#[derive(Clone)]
pub(super) struct Scope<'w, 'a> {
    pub world: &'w World<'a>,
    pub module: ModuleId,
    pub source: &'a Source<'a>,
    /// Inner binders last.
    pub binders: Vec<Binder>,
    /// What `Self` is, in an implementation or a type.
    pub self_type: Option<Term>,
    /// The trait whose items `Self` has, in a trait or its implementation.
    pub self_trait: Option<(Term, Target)>,
}

/// The names that an item's generic parameters bind.
pub(super) fn parameter_names(source: &Source<'_>, item: Node<'_>) -> Vec<String> {
    item.child_by_field_name("type_parameters")
        .into_iter()
        .flat_map(children)
        .filter(|p| p.kind() != "attribute_item")
        .filter_map(|p| p.child_by_field_name("name").or(Some(p)))
        .map(|n| identifier(source.text_of(n)))
        .collect()
}

/// The segments of a path node, without its generic arguments. `None` for a type
/// that is not a path.
pub(super) fn path_segments(source: &Source<'_>, node: Node<'_>) -> Option<Vec<String>> {
    match node.kind() {
        "type_identifier" | "identifier" | "crate" | "self" | "super" | "metavariable"
        | "primitive_type" => Some(vec![identifier(source.text_of(node))]),
        "scoped_type_identifier" | "scoped_identifier" => {
            let mut path = match node.child_by_field_name("path") {
                Some(path) if path.kind() == "generic_type" => {
                    path_segments(source, path.child_by_field_name("type")?)?
                }
                Some(path) => path_segments(source, path)?,
                None => vec![String::new()],
            };
            path.extend(segments(source.text_of(node.child_by_field_name("name")?)));
            Some(path)
        }
        _ => None,
    }
}

impl<'w, 'a> Scope<'w, 'a> {
    pub fn new(world: &'w World<'a>, module: ModuleId, source: &'a Source<'a>) -> Self {
        Self {
            world,
            module,
            source,
            binders: Vec::new(),
            self_type: None,
            self_trait: None,
        }
    }

    fn text(&self, node: Node<'_>) -> &'a str {
        self.source.text_of(node)
    }

    /// Adds the generic parameters of an item. `level` tells the parameters of an
    /// implementation from those of an item in it.
    pub fn bind(&mut self, item: Node<'_>, level: &str) {
        let first = self.binders.len();
        // Lifetimes count on their own, so that adding one moves no type parameter.
        let mut counts = [0, 0];
        for name in parameter_names(self.source, item) {
            let is_lifetime = name.starts_with('\'');
            let count = &mut counts[usize::from(is_lifetime)];
            let mark = if is_lifetime { "'" } else { "" };
            let position = format!("{level}.{mark}{count}");
            *count += 1;
            self.binders.push(Binder {
                name,
                position,
                bounds: Vec::new(),
            });
        }
        // Bounds name other parameters, so they are read when all are bound.
        for (name, bounds) in self.bounds_of(item) {
            let targets: Vec<Target> = bounds
                .into_iter()
                .filter_map(|bound| self.trait_target(bound))
                .collect();
            if let Some(binder) = self.binders[first..].iter_mut().find(|b| b.name == name) {
                binder.bounds.extend(targets);
            } else if let Some(binder) = self.binders.iter_mut().rev().find(|b| b.name == name) {
                binder.bounds.extend(targets);
            }
        }
    }

    /// The bounds an item writes on its bare parameters, inline and in `where`.
    fn bounds_of<'t>(&self, item: Node<'t>) -> Vec<(String, Vec<Node<'t>>)> {
        let mut out = Vec::new();
        for parameter in item
            .child_by_field_name("type_parameters")
            .into_iter()
            .flat_map(children)
        {
            if let (Some(name), Some(bounds)) = (
                parameter.child_by_field_name("name"),
                parameter.child_by_field_name("bounds"),
            ) {
                out.push((identifier(self.text(name)), children(bounds)));
            }
        }
        for predicate in child_of(item, "where_clause")
            .into_iter()
            .flat_map(children)
        {
            if let (Some(left), Some(bounds)) = (
                predicate.child_by_field_name("left"),
                predicate.child_by_field_name("bounds"),
            ) {
                out.push((identifier(self.text(left)), children(bounds)));
            }
        }
        out
    }

    /// The trait a bound names.
    fn trait_target(&self, bound: Node<'_>) -> Option<Target> {
        let head = match bound.kind() {
            "generic_type" => bound.child_by_field_name("type")?,
            "higher_ranked_trait_bound" => {
                return self.trait_target(bound.child_by_field_name("type")?)
            }
            "function_type" => bound.child_by_field_name("trait")?,
            _ => bound,
        };
        let path = path_segments(self.source, head)?;
        self.world.resolve(self.module, &path, Namespace::Type)
    }

    fn binder(&self, name: &str) -> Option<&Binder> {
        self.binders.iter().rev().find(|b| b.name == name)
    }

    /// A target as a name in a type text.
    pub fn name(&self, target: Option<Target>, written: &str) -> Term {
        match target {
            Some(Target::Primitive(name)) => Term::Text(name),
            Some(Target::Entity(id)) => {
                let entity = &self.world.entities[id];
                let value = (entity.kind == EntityKind::Constant)
                    .then(|| values::constant(self.world, id))
                    .flatten();
                Term::Name(NameRef::Entity {
                    key: self.world.key(id),
                    canonical: true,
                    value,
                })
            }
            Some(Target::External { path, canonical }) => Term::Name(NameRef::Entity {
                key: self
                    .world
                    .external_key(self.world.modules[self.module].crate_index, &path),
                canonical,
                value: None,
            }),
            None => Term::Name(NameRef::Unresolved(written.to_owned())),
        }
    }

    /// A type in canonical spelling.
    pub fn ty(&self, node: Node<'_>) -> Term {
        match node.kind() {
            "primitive_type" | "type_identifier" | "identifier" => self.path(node, Namespace::Type),
            "scoped_type_identifier" | "scoped_identifier" => self.path(node, Namespace::Type),
            "generic_type" | "generic_type_with_turbofish" => {
                let Some(head) = node.child_by_field_name("type") else {
                    return self.unreadable(node);
                };
                let mut parts = vec![self.path(head, Namespace::Type)];
                parts.extend(self.arguments(node.child_by_field_name("type_arguments")));
                Term::Sequence(parts)
            }
            "reference_type" => {
                let mut parts = vec![Term::text("&")];
                if let Some(lifetime) = child_of(node, "lifetime") {
                    parts.push(self.lifetime(lifetime));
                    parts.push(Term::text(" "));
                }
                if child_of(node, "mutable_specifier").is_some() {
                    parts.push(Term::text("mut "));
                }
                parts.push(self.field(node, "type"));
                Term::Sequence(parts)
            }
            "pointer_type" => {
                let mode = if child_of(node, "mutable_specifier").is_some() {
                    "*mut "
                } else {
                    "*const "
                };
                Term::Sequence(vec![Term::text(mode), self.field(node, "type")])
            }
            "unit_type" => Term::text("()"),
            "never_type" => Term::text("!"),
            "tuple_type" => {
                let items: Vec<Term> = children(node).into_iter().map(|n| self.ty(n)).collect();
                // `(T)` is `T`, and `(T,)` is a tuple. The grammar reads both as a
                // tuple type.
                if items.len() == 1 && child_of(node, ",").is_none() {
                    return Term::Sequence(items);
                }
                let single = items.len() == 1;
                Term::Sequence(vec![
                    Term::text("("),
                    Term::joined(items, ", "),
                    Term::text(if single { ",)" } else { ")" }),
                ])
            }
            "array_type" => {
                let mut parts = vec![Term::text("["), self.field(node, "element")];
                if let Some(length) = node.child_by_field_name("length") {
                    parts.push(Term::text("; "));
                    parts.push(self.constant(length));
                }
                parts.push(Term::text("]"));
                Term::Sequence(parts)
            }
            "function_type" => self.function(node),
            "abstract_type" => Term::Sequence(vec![
                Term::text("impl "),
                self.with_lifetimes(node, |scope| scope.field(node, "trait")),
            ]),
            "dynamic_type" => Term::Sequence(vec![Term::text("dyn "), self.field(node, "trait")]),
            "bounded_type" => {
                // The grammar reads `dyn A + B` as `(dyn A) + B`. The keyword is
                // the whole type's.
                let mut bounds = Vec::new();
                let mut keyword = None;
                self.flatten_bounds(node, &mut keyword, &mut bounds);
                let bounds = Term::set(bounds, " + ");
                match keyword {
                    Some(keyword) => Term::Sequence(vec![Term::text(keyword), bounds]),
                    None => bounds,
                }
            }
            "higher_ranked_trait_bound" => {
                self.with_lifetimes(node, |scope| scope.field(node, "type"))
            }
            "removed_trait_bound" => {
                let inner = children(node)
                    .first()
                    .map_or_else(|| self.unreadable(node), |n| self.ty(*n));
                Term::Sequence(vec![Term::text("?"), inner])
            }
            "use_bounds" => {
                let items = children(node)
                    .into_iter()
                    .map(|n| {
                        if n.kind() == "lifetime" {
                            self.lifetime(n)
                        } else {
                            self.ty(n)
                        }
                    })
                    .collect();
                Term::Sequence(vec![
                    Term::text("use<"),
                    Term::joined(items, ", "),
                    Term::text(">"),
                ])
            }
            "lifetime" => self.lifetime(node),
            "bracketed_type" => children(node)
                .first()
                .map_or_else(|| self.unreadable(node), |n| self.ty(*n)),
            _ => self.unreadable(node),
        }
    }

    /// A type the extractor cannot read, such as a macro in type position.
    fn unreadable(&self, node: Node<'_>) -> Term {
        let text: String = self.text(node).split_whitespace().collect();
        Term::Name(NameRef::Unresolved(text))
    }

    fn field(&self, node: Node<'_>, name: &str) -> Term {
        node.child_by_field_name(name)
            .map_or_else(|| self.unreadable(node), |n| self.ty(n))
    }

    fn flatten_bounds(
        &self,
        node: Node<'_>,
        keyword: &mut Option<&'static str>,
        out: &mut Vec<Term>,
    ) {
        for child in children(node) {
            match child.kind() {
                "bounded_type" => self.flatten_bounds(child, keyword, out),
                "dynamic_type" | "abstract_type" => {
                    *keyword = Some(if child.kind() == "dynamic_type" {
                        "dyn "
                    } else {
                        "impl "
                    });
                    out.push(self.with_lifetimes(child, |scope| scope.field(child, "trait")));
                }
                _ => out.push(self.ty(child)),
            }
        }
    }

    /// Runs with the lifetimes of a `for<'a>` in scope, and writes the `for<'a> `.
    fn with_lifetimes(&self, node: Node<'_>, read: impl Fn(&Self) -> Term) -> Term {
        let list = child_of(node, "for_lifetimes").or_else(|| child_of(node, "type_parameters"));
        let Some(list) = list else {
            return read(self);
        };
        let mut scope = self.clone();
        let depth = self
            .binders
            .iter()
            .filter(|b| b.position.starts_with("for"))
            .count();
        let mut names = Vec::new();
        for (index, node) in children(list).into_iter().enumerate() {
            let node = node.child_by_field_name("name").unwrap_or(node);
            let name = self.text(node).to_owned();
            let position = format!("for{depth}.{index}");
            names.push(Term::Parameter {
                name: name.clone(),
                position: position.clone(),
            });
            scope.binders.push(Binder {
                name,
                position,
                bounds: Vec::new(),
            });
        }
        Term::Sequence(vec![
            Term::text("for<"),
            Term::joined(names, ", "),
            Term::text("> "),
            read(&scope),
        ])
    }

    pub fn lifetime(&self, node: Node<'_>) -> Term {
        let name = self.text(node);
        match self.binder(name) {
            Some(binder) => Term::Parameter {
                name: name.to_owned(),
                position: binder.position.clone(),
            },
            None => Term::text(name),
        }
    }

    /// `fn(A) -> B`, `unsafe extern "C" fn(A)` or `Fn(A) -> B`.
    fn function(&self, node: Node<'_>) -> Term {
        self.with_lifetimes(node, |scope| {
            let mut parts = Vec::new();
            match node.child_by_field_name("trait") {
                Some(name) => parts.push(scope.path(name, Namespace::Type)),
                None => {
                    if let Some(modifiers) = child_of(node, "function_modifiers") {
                        let (words, abi) = function_modifiers(scope.source, modifiers);
                        for word in words {
                            parts.push(Term::text(format!("{word} ")));
                        }
                        if let Some(abi) = abi {
                            parts.push(Term::text(format!("extern \"{abi}\" ")));
                        }
                    }
                    parts.push(Term::text("fn"));
                }
            }
            let arguments = node
                .child_by_field_name("parameters")
                .into_iter()
                .flat_map(children)
                .filter(|n| n.kind() != "attribute_item")
                .map(|n| match n.kind() {
                    "parameter" => scope.field(n, "type"),
                    "variadic_parameter" => Term::text("..."),
                    _ => scope.ty(n),
                })
                .collect();
            parts.push(Term::text("("));
            parts.push(Term::joined(arguments, ", "));
            parts.push(Term::text(")"));
            if let Some(returns) = node.child_by_field_name("return_type") {
                if returns.kind() != "unit_type" {
                    parts.push(Term::text(" -> "));
                    parts.push(scope.ty(returns));
                }
            }
            Term::Sequence(parts)
        })
    }

    /// `<A, 'b, C = D>`.
    fn arguments(&self, node: Option<Node<'_>>) -> Vec<Term> {
        let Some(node) = node else { return Vec::new() };
        let items: Vec<Term> = children(node)
            .into_iter()
            .map(|argument| match argument.kind() {
                "lifetime" => self.lifetime(argument),
                "type_binding" => {
                    let name = argument.child_by_field_name("name");
                    let mut parts = vec![Term::text(name.map_or("", |n| self.text(n)))];
                    parts.extend(self.arguments(argument.child_by_field_name("type_arguments")));
                    parts.push(Term::text(" = "));
                    parts.push(self.field(argument, "type"));
                    Term::Sequence(parts)
                }
                "trait_bounds" => self.bounds(argument),
                "block" | "integer_literal" | "boolean_literal" | "char_literal"
                | "negative_literal" | "string_literal" => self.constant(argument),
                // `Bounded<T: Clone>` arrives as a type followed by its bounds.
                _ => self.ty(argument),
            })
            .collect();
        vec![Term::text("<"), Term::joined(items, ", "), Term::text(">")]
    }

    /// A list of bounds, sorted.
    pub fn bounds(&self, node: Node<'_>) -> Term {
        Term::set(
            children(node).into_iter().map(|n| self.ty(n)).collect(),
            " + ",
        )
    }

    /// A constant in a type: an array length or a const argument.
    fn constant(&self, node: Node<'_>) -> Term {
        let node = match (node.kind(), children(node).as_slice()) {
            ("block", [only]) => *only,
            _ => node,
        };
        if matches!(node.kind(), "identifier" | "scoped_identifier") {
            if let Some(binder) = self.binder(self.text(node)) {
                return Term::Parameter {
                    name: binder.name.clone(),
                    position: binder.position.clone(),
                };
            }
            return self.path(node, Namespace::Value);
        }
        match values::evaluate(self.world, self.module, self.source, node, None) {
            Some(value) => Term::text(value.to_string()),
            None => self.unreadable(node),
        }
    }

    /// A path to a type, a trait or a constant.
    pub fn path(&self, node: Node<'_>, namespace: Namespace) -> Term {
        let written = self.text(node);
        if node.kind() == "scoped_type_identifier" || node.kind() == "scoped_identifier" {
            if let Some(projection) = self.projection(node) {
                return projection;
            }
        } else {
            if let Some(binder) = self.binder(written) {
                return Term::Parameter {
                    name: binder.name.clone(),
                    position: binder.position.clone(),
                };
            }
            if written == "Self" {
                return self.self_type.clone().unwrap_or_else(|| Term::text("Self"));
            }
            if written == "_" {
                return Term::text("_");
            }
        }
        let Some(path) = path_segments(self.source, node) else {
            return self.unreadable(node);
        };
        self.name(
            self.world.resolve(self.module, &path, namespace),
            &path.join("::"),
        )
    }

    /// An associated item of a type: `<T as Trait>::Item`, `T::Item` or
    /// `Self::Item`, fully qualified. `None` for a path through modules.
    fn projection(&self, node: Node<'_>) -> Option<Term> {
        let owner = node.child_by_field_name("path")?;
        let item = identifier(self.text(node.child_by_field_name("name")?));
        if owner.kind() == "bracketed_type" {
            let inner = *children(owner).first()?;
            if inner.kind() != "qualified_type" {
                return self.qualified(self.ty(inner), None, &item);
            }
            let subject = self.field(inner, "type");
            let alias = inner.child_by_field_name("alias")?;
            let target = self.trait_target(alias);
            return Some(self.projected(subject, self.ty(alias), target.as_ref(), &item));
        }
        let written = self.text(owner);
        if written == "Self" {
            let subject = self.self_type.clone().unwrap_or_else(|| Term::text("Self"));
            let (name, target) = self.self_trait.clone()?;
            return Some(self.projected(subject, name, Some(&target), &item));
        }
        if let Some(binder) = self.binder(written) {
            return self.qualified(
                Term::Parameter {
                    name: binder.name.clone(),
                    position: binder.position.clone(),
                },
                Some(binder),
                &item,
            );
        }
        None
    }

    /// `T::Item`, where a bound of `T` gives the trait.
    fn qualified(&self, subject: Term, binder: Option<&Binder>, item: &str) -> Option<Term> {
        let owner = binder.and_then(|binder| {
            binder
                .bounds
                .iter()
                .find_map(|bound| self.owner_of(bound, item, 0))
        });
        match owner {
            Some(owner) => {
                let name = self.name(Some(owner.clone()), item);
                Some(self.projected(subject, name, Some(&owner), item))
            }
            None => Some(Term::Sequence(vec![
                subject,
                Term::text("::"),
                Term::Name(NameRef::Unresolved(item.to_owned())),
            ])),
        }
    }

    /// The trait that declares an associated type: a bound or its supertrait.
    fn owner_of(&self, bound: &Target, item: &str, depth: usize) -> Option<Target> {
        match bound {
            Target::Entity(id) => {
                let entity = &self.world.entities[*id];
                if entity
                    .children
                    .iter()
                    .any(|&c| self.world.entities[c].name == item)
                {
                    return Some(bound.clone());
                }
                if depth > 8 {
                    return None;
                }
                let scope = Scope::new(self.world, entity.module, entity.source?);
                children(entity.node?.child_by_field_name("bounds")?)
                    .into_iter()
                    .filter_map(|n| scope.trait_target(n))
                    .find_map(|parent| self.owner_of(&parent, item, depth + 1))
            }
            Target::External { path, canonical } => {
                standard::associated(path, item).map(|owner| Target::External {
                    path: owner.to_owned(),
                    canonical: *canonical,
                })
            }
            Target::Primitive(_) => None,
        }
    }

    fn projected(&self, subject: Term, owner: Term, target: Option<&Target>, item: &str) -> Term {
        let name = match target {
            Some(Target::Entity(id)) => {
                let found: Option<EntityId> = self.world.entities[*id]
                    .children
                    .iter()
                    .copied()
                    .find(|&c| self.world.entities[c].name == item);
                self.name(found.map(Target::Entity), item)
            }
            Some(Target::External { path, canonical }) => self.name(
                Some(Target::External {
                    path: format!("{path}::{item}"),
                    canonical: *canonical,
                }),
                item,
            ),
            _ => self.name(None, item),
        };
        Term::Sequence(vec![
            Term::text("<"),
            subject,
            Term::text(" as "),
            owner,
            Term::text(">::"),
            name,
        ])
    }
}

/// The words of a function's modifiers, and its ABI.
pub(super) fn function_modifiers(
    source: &Source<'_>,
    node: Node<'_>,
) -> (Vec<String>, Option<String>) {
    let mut words = Vec::new();
    let mut abi = None;
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "extern_modifier" {
            let text = source.text_of(child);
            abi = Some(
                text.split_once('"')
                    .and_then(|(_, rest)| rest.split_once('"'))
                    .map_or("C", |(abi, _)| abi)
                    .to_owned(),
            );
        } else if !child.is_extra() {
            words.push(source.text_of(child).to_owned());
        }
    }
    (words, abi)
}
