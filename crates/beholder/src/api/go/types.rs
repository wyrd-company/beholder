//! Go types in the canonical spelling of the `go/1` profile.

use tree_sitter::Node;

use super::{constants, embedded_name, names, FileId, Found, World};
use crate::api::source::{children, Source};
use crate::api::text::{NameRef, Term};
use crate::api::{Signature, SlotClass, SlotPath};

/// The canonical spelling of a predeclared type name.
pub(super) fn predeclared(name: &str) -> Option<&'static str> {
    const NAMES: &[&str] = &[
        "any",
        "bool",
        "comparable",
        "complex128",
        "complex64",
        "error",
        "float32",
        "float64",
        "int",
        "int16",
        "int32",
        "int64",
        "int8",
        "string",
        "uint",
        "uint16",
        "uint32",
        "uint64",
        "uint8",
        "uintptr",
    ];
    match name {
        "byte" => Some("uint8"),
        "rune" => Some("int32"),
        name => NAMES.iter().copied().find(|n| *n == name),
    }
}

/// What the names in a type denote.
pub(super) struct Scope<'w, 'a> {
    world: &'w World<'a>,
    file: FileId,
    /// Type parameters by name, each with its position. Inner ones last.
    binders: Vec<(String, String)>,
}

impl<'w, 'a> Scope<'w, 'a> {
    pub fn new(world: &'w World<'a>, file: FileId) -> Self {
        Self {
            world,
            file,
            binders: Vec::new(),
        }
    }

    pub fn source(&self) -> &'a Source<'a> {
        self.world.files[self.file].source
    }

    fn text(&self, node: Node<'_>) -> &'a str {
        self.source().text_of(node)
    }

    /// Adds a declaration's type parameters.
    pub fn bind(&mut self, node: Node<'_>, level: &str) {
        let declared: Vec<String> = node
            .child_by_field_name("type_parameters")
            .into_iter()
            .flat_map(children)
            .flat_map(names)
            .map(|n| self.text(n).to_owned())
            .collect();
        for (index, name) in declared.into_iter().enumerate() {
            self.binders.push((name, format!("{level}.{index}")));
        }
    }

    /// Adds the names a receiver gives to its type's parameters.
    pub fn bind_receiver(&mut self, node: Node<'_>) {
        let node = match node.kind() {
            "pointer_type" => children(node).first().copied().unwrap_or(node),
            _ => node,
        };
        let declared: Vec<String> = node
            .child_by_field_name("type_arguments")
            .into_iter()
            .flat_map(children)
            .map(|n| self.text(n).to_owned())
            .collect();
        for (index, name) in declared.into_iter().enumerate() {
            self.binders.push((name, format!("impl.{index}")));
        }
    }

    pub fn type_parameters(&self, node: Node<'_>, at: &SlotPath, out: &mut Signature) {
        let mut index = 0;
        for declaration in node
            .child_by_field_name("type_parameters")
            .into_iter()
            .flat_map(children)
        {
            for name in names(declaration) {
                let path = at.then("type-parameters").index(index);
                out.shape(path.then("name"), self.text(name));
                out.shape(path.then("kind"), "type");
                if let Some(constraint) = declaration.child_by_field_name("type") {
                    out.typed(
                        path.then("bounds"),
                        SlotClass::DeclaredType,
                        self.union(constraint),
                    );
                }
                index += 1;
            }
        }
    }

    /// Each parameter's name and type. A name that a call cannot see is absent.
    pub fn parameters(&self, list: Node<'_>) -> Vec<(Option<String>, Term)> {
        let mut out = Vec::new();
        for declaration in children(list) {
            let Some(ty) = declaration.child_by_field_name("type") else {
                continue;
            };
            let mut term = self.ty(ty);
            if declaration.kind() == "variadic_parameter_declaration" {
                term = Term::Sequence(vec![Term::text("..."), term]);
            }
            let named = names(declaration);
            if named.is_empty() {
                out.push((None, term));
                continue;
            }
            for name in named {
                let name = self.text(name);
                out.push(((name != "_").then(|| name.to_owned()), term.clone()));
            }
        }
        out
    }

    /// One result, or `(int, error)` for several.
    pub fn result(&self, node: Node<'_>) -> Term {
        if node.kind() != "parameter_list" {
            return self.ty(node);
        }
        let mut types: Vec<Term> = self
            .parameters(node)
            .into_iter()
            .map(|(_, ty)| ty)
            .collect();
        if types.len() == 1 {
            return types.remove(0);
        }
        if types.is_empty() {
            return Term::text("");
        }
        Term::Sequence(vec![
            Term::text("("),
            Term::joined(types, ", "),
            Term::text(")"),
        ])
    }

    /// `(int) string`: a function's type without the `func` keyword.
    pub fn function_type(&self, node: Node<'_>) -> Term {
        let parameters = node
            .child_by_field_name("parameters")
            .map(|p| self.parameters(p))
            .unwrap_or_default()
            .into_iter()
            .map(|(_, ty)| ty)
            .collect();
        let mut parts = vec![
            Term::text("("),
            Term::joined(parameters, ", "),
            Term::text(")"),
        ];
        if let Some(result) = node.child_by_field_name("result") {
            let result = self.result(result);
            if !result.is_empty() {
                parts.push(Term::text(" "));
                parts.push(result);
            }
        }
        Term::Sequence(parts)
    }

    /// The terms of a constraint, sorted.
    fn union(&self, node: Node<'_>) -> Term {
        Term::set(
            children(node).into_iter().map(|n| self.ty(n)).collect(),
            " | ",
        )
    }

    fn first(&self, node: Node<'_>) -> Term {
        children(node)
            .first()
            .map_or_else(|| self.unreadable(node), |n| self.ty(*n))
    }

    fn field(&self, node: Node<'_>, name: &str) -> Term {
        node.child_by_field_name(name)
            .map_or_else(|| self.unreadable(node), |n| self.ty(n))
    }

    fn unreadable(&self, node: Node<'_>) -> Term {
        let text: Vec<&str> = self.text(node).split_whitespace().collect();
        Term::Name(NameRef::Unresolved(text.join(" ")))
    }

    /// A type in canonical spelling.
    pub fn ty(&self, node: Node<'_>) -> Term {
        match node.kind() {
            "type_identifier" | "qualified_type" => self.name(node),
            "generic_type" => {
                let arguments = node
                    .child_by_field_name("type_arguments")
                    .into_iter()
                    .flat_map(children)
                    .map(|n| self.ty(n))
                    .collect();
                Term::Sequence(vec![
                    self.field(node, "type"),
                    Term::text("["),
                    Term::joined(arguments, ", "),
                    Term::text("]"),
                ])
            }
            "pointer_type" => Term::Sequence(vec![Term::text("*"), self.first(node)]),
            "negated_type" => Term::Sequence(vec![Term::text("~"), self.first(node)]),
            "parenthesized_type" => self.first(node),
            "type_elem" | "type_constraint" => self.union(node),
            "slice_type" => Term::Sequence(vec![Term::text("[]"), self.field(node, "element")]),
            "array_type" => {
                let length = node
                    .child_by_field_name("length")
                    .and_then(|n| constants::integer(self.world, self.file, n));
                let length = match length {
                    Some(length) => Term::text(length.to_string()),
                    None => self.unreadable(node.child_by_field_name("length").unwrap_or(node)),
                };
                Term::Sequence(vec![
                    Term::text("["),
                    length,
                    Term::text("]"),
                    self.field(node, "element"),
                ])
            }
            "map_type" => Term::Sequence(vec![
                Term::text("map["),
                self.field(node, "key"),
                Term::text("]"),
                self.field(node, "value"),
            ]),
            "channel_type" => {
                let text: String = self.text(node).split_whitespace().collect();
                let direction = if text.starts_with("<-") {
                    "<-chan "
                } else if text.starts_with("chan<-") {
                    "chan<- "
                } else {
                    "chan "
                };
                Term::Sequence(vec![Term::text(direction), self.field(node, "value")])
            }
            "function_type" => Term::Sequence(vec![Term::text("func"), self.function_type(node)]),
            "struct_type" => self.structure(node),
            "interface_type" => self.interface(node),
            _ => self.unreadable(node),
        }
    }

    fn name(&self, node: Node<'_>) -> Term {
        let written = self.text(node);
        if let Some((name, position)) = self.binders.iter().rev().find(|(n, _)| n == written) {
            return Term::Parameter {
                name: name.clone(),
                position: position.clone(),
            };
        }
        match self.world.find(self.file, self.source(), node) {
            Found::Predeclared(name) => Term::text(name),
            Found::Entity(id) => Term::Name(NameRef::Entity {
                key: self.world.key(id),
                canonical: true,
                value: None,
            }),
            // Go has no re-export, so an import path and a name are the entity.
            Found::External(package, name) => Term::Name(NameRef::Entity {
                key: self
                    .world
                    .external_key(self.world.module_of(self.file), &package, &name),
                canonical: true,
                value: None,
            }),
            Found::Nothing => Term::Name(NameRef::Unresolved(written.to_owned())),
        }
    }

    fn structure(&self, node: Node<'_>) -> Term {
        let mut fields = Vec::new();
        for field in super::descend(node, "field_declaration") {
            let Some(ty) = field.child_by_field_name("type") else {
                continue;
            };
            let term = field_type(self, field, ty);
            let tag = field
                .child_by_field_name("tag")
                .and_then(|t| constants::string(self.text(t)))
                .map(|t| format!(" {}", constants::json(&t)))
                .unwrap_or_default();
            let named = names(field);
            if named.is_empty() {
                fields.push(Term::Sequence(vec![term, Term::text(tag)]));
                continue;
            }
            for name in named {
                fields.push(Term::Sequence(vec![
                    Term::text(format!("{} ", self.text(name))),
                    term.clone(),
                    Term::text(tag.clone()),
                ]));
            }
        }
        if fields.is_empty() {
            return Term::text("struct{}");
        }
        Term::Sequence(vec![
            Term::text("struct { "),
            Term::joined(fields, "; "),
            Term::text(" }"),
        ])
    }

    /// `interface { M() int; ~int | ~string }`: the methods, then what it embeds.
    fn interface(&self, node: Node<'_>) -> Term {
        let mut methods = Vec::new();
        let mut elements = Vec::new();
        for child in children(node) {
            match child.kind() {
                "method_elem" => {
                    let name = child
                        .child_by_field_name("name")
                        .map_or("", |n| self.text(n));
                    methods.push(Term::Sequence(vec![
                        Term::text(name),
                        self.function_type(child),
                    ]));
                }
                "type_elem" => elements.push(self.union(child)),
                _ => {}
            }
        }
        let groups: Vec<Term> = [methods, elements]
            .into_iter()
            .filter(|group| !group.is_empty())
            .map(|group| Term::set(group, "; "))
            .collect();
        if groups.is_empty() {
            return Term::text("any");
        }
        Term::Sequence(vec![
            Term::text("interface { "),
            Term::joined(groups, "; "),
            Term::text(" }"),
        ])
    }
}

/// A field's type. The grammar puts an embedded field's `*` beside its type.
pub(super) fn field_type(scope: &Scope<'_, '_>, field: Node<'_>, ty: Node<'_>) -> Term {
    let term = scope.ty(ty);
    let embedded = names(field).is_empty() && embedded_name(scope.source(), ty).is_some();
    if embedded && ty.kind() != "pointer_type" && scope.text(field).starts_with('*') {
        return Term::Sequence(vec![Term::text("*"), term]);
    }
    term
}

/// A generic declaration's type with its parameters replaced by arguments.
pub(super) fn substitute(term: Term, arguments: &[Term]) -> Term {
    match term {
        Term::Parameter { name, position } => position
            .strip_prefix("item.")
            .and_then(|index| arguments.get(index.parse::<usize>().ok()?))
            .cloned()
            .unwrap_or(Term::Parameter { name, position }),
        Term::Sequence(items) => Term::Sequence(
            items
                .into_iter()
                .map(|item| substitute(item, arguments))
                .collect(),
        ),
        Term::Set {
            separator,
            mut items,
        } => {
            for item in &mut items {
                let term = std::mem::replace(&mut item.term, Term::text(""));
                item.term = substitute(term, arguments);
            }
            Term::Set { separator, items }
        }
        term => term,
    }
}
