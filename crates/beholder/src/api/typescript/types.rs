//! TypeScript types in the canonical spelling of the `typescript/1` profile.

use tree_sitter::Node;

use super::{unquoted, values, Meaning, ScopeId, Target, World};
use crate::api::source::{child_of, children};
use crate::api::text::{NameRef, SetItem, Term};
use crate::api::{EntityKey, EntityKind, Signature, SlotClass, SlotPath};

/// The standard library's declarations that signatures use, by the `lib` file that
/// declares them first.
const STANDARD: &[(&str, &str)] = &[
    (
        "lib.es5.d.ts",
        "Array ArrayBuffer ArrayBufferLike ArrayBufferView ArrayLike Awaited Boolean \
         Capitalize ConstructorParameters DataView Date Error EvalError Exclude Extract \
         Float32Array Float64Array Function InstanceType Int16Array Int32Array Int8Array \
         Lowercase NoInfer NonNullable Number Object Omit OmitThisParameter Parameters \
         Partial Pick Promise PromiseLike PropertyDescriptor PropertyKey RangeError \
         Readonly ReadonlyArray Record ReferenceError RegExp Required ReturnType String \
         Symbol SyntaxError TemplateStringsArray ThisParameterType ThisType TypeError \
         URIError Uint16Array Uint32Array Uint8Array Uint8ClampedArray Uncapitalize \
         Uppercase",
    ),
    (
        "lib.es2015.collection.d.ts",
        "Map ReadonlyMap ReadonlySet Set WeakMap WeakSet",
    ),
    ("lib.es2015.generator.d.ts", "Generator"),
    (
        "lib.es2015.iterable.d.ts",
        "Iterable IterableIterator Iterator IteratorResult",
    ),
    (
        "lib.es2018.asynciterable.d.ts",
        "AsyncIterable AsyncIterableIterator AsyncIterator",
    ),
    ("lib.es2018.asyncgenerator.d.ts", "AsyncGenerator"),
    ("lib.es2021.weakref.d.ts", "FinalizationRegistry WeakRef"),
    (
        "lib.esnext.disposable.d.ts",
        "AsyncDisposable AsyncDisposableStack Disposable DisposableStack",
    ),
    (
        "lib.dom.d.ts",
        "AbortController AbortSignal Blob Document Element Event EventListener \
         EventTarget File FormData HTMLElement Headers MessageEvent Node ReadableStream Request \
         RequestInit Response TransformStream URL URLSearchParams WebSocket Window \
         WritableStream",
    ),
];

/// Names of the type syntax that the grammar reads as identifiers.
const BARE: &[&str] = &["bigint", "globalThis", "intrinsic", "undefined"];

/// What the names in a type denote.
#[derive(Clone)]
pub(super) struct Reader<'w, 'a> {
    world: &'w World<'a>,
    scope: ScopeId,
    /// Type parameters by name, each with its position. Inner ones last.
    binders: Vec<(String, String)>,
}

/// Where a type is written, which decides whether it needs parentheses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Before `[]`, `[K]` or `?`.
    Element,
    /// After `keyof` or `readonly`.
    Operand,
    Intersection,
    Union,
    /// Before `extends`.
    Condition,
    /// After `extends`.
    Bound,
}

impl<'w, 'a> Reader<'w, 'a> {
    pub fn new(world: &'w World<'a>, scope: ScopeId) -> Self {
        Self {
            world,
            scope,
            binders: Vec::new(),
        }
    }

    fn text(&self, node: Node<'_>) -> &'a str {
        self.world.scopes[self.scope].source.text_of(node)
    }

    /// Whether a declaration with no type is `any`, because nothing infers it.
    pub fn is_ambient(&self) -> bool {
        self.world.scopes[self.scope].is_ambient
    }

    /// Adds a declaration's type parameters.
    pub fn bind(&mut self, node: Node<'_>, level: &str) {
        for (index, parameter) in type_parameters_of(node).into_iter().enumerate() {
            if let Some(name) = parameter.child_by_field_name("name") {
                self.binders
                    .push((self.text(name).to_owned(), format!("{level}.{index}")));
            }
        }
    }

    pub fn type_parameters(&self, node: Node<'_>, at: &SlotPath, out: &mut Signature) {
        for (index, parameter) in type_parameters_of(node).into_iter().enumerate() {
            let path = at.then("type-parameters").index(index);
            if let Some(name) = parameter.child_by_field_name("name") {
                out.shape(path.then("name"), self.text(name));
            }
            out.shape(path.then("kind"), "type");
            for (slot, field) in [("bounds", "constraint"), ("default", "value")] {
                if let Some(ty) = clause_type(parameter, field) {
                    out.typed(path.then(slot), SlotClass::DeclaredType, self.ty(ty));
                }
            }
            let variance: Vec<&str> = ["in", "out"]
                .into_iter()
                .filter(|word| child_of(parameter, word).is_some())
                .collect();
            if !variance.is_empty() {
                out.shape(path.then("variance"), variance.join(" "));
            }
            if child_of(parameter, "const").is_some() {
                out.shape(path.then("modifiers").element("const"), "const");
            }
        }
    }

    /// The slots of one signature: its type parameters, parameters and return.
    pub fn callable(&self, node: Node<'_>, at: &SlotPath, out: &mut Signature) {
        let mut reader = self.clone();
        reader.bind(node, "call");
        reader.type_parameters(node, at, out);

        if node.kind() == "index_signature" {
            let path = at.then("parameters").index(0);
            if let Some(name) = node.child_by_field_name("name") {
                out.shape(path.then("name"), reader.text(name));
            }
            if let Some(ty) = node.child_by_field_name("index_type") {
                out.typed(path.then("type"), SlotClass::DeclaredType, reader.ty(ty));
            }
            if let Some(ty) = node.child_by_field_name("type") {
                out.typed(
                    at.then("returns"),
                    SlotClass::DeclaredType,
                    reader.annotation(ty),
                );
            }
            return;
        }

        let has_body = node.child_by_field_name("body").is_some();
        let parameters: Vec<Node<'_>> = node
            .child_by_field_name("parameters")
            .into_iter()
            .flat_map(children)
            .filter(|n| matches!(n.kind(), "required_parameter" | "optional_parameter"))
            .collect();
        let last_required = parameters.iter().rposition(|n| {
            n.kind() == "required_parameter"
                && n.child_by_field_name("value").is_none()
                && !is_rest(*n)
        });
        for (index, parameter) in parameters.iter().enumerate() {
            let path = at.then("parameters").index(index);
            let pattern = parameter.child_by_field_name("pattern");
            let name = pattern.and_then(|p| match p.kind() {
                "rest_pattern" => children(p).into_iter().find(|c| c.kind() == "identifier"),
                "identifier" | "this" => Some(p),
                _ => None,
            });
            if let Some(name) = name {
                out.shape(path.then("name"), reader.text(name));
            }
            let has_default = parameter.child_by_field_name("value").is_some();
            // A default before a required parameter is not optional for a caller,
            // who can pass `undefined`.
            let widened = has_default && last_required.is_some_and(|last| last > index);
            match parameter.child_by_field_name("type") {
                Some(ty) if !widened => out.typed(
                    path.then("type"),
                    SlotClass::DeclaredType,
                    reader.annotation(ty),
                ),
                None if !has_body && !has_default => {
                    out.typed(
                        path.then("type"),
                        SlotClass::DeclaredType,
                        Term::text("any"),
                    );
                }
                _ => out.unknown(path.then("type"), SlotClass::InferredType),
            }
            if is_rest(*parameter) {
                out.shape(path.then("mode"), "rest");
            } else if parameter.kind() == "optional_parameter" || (has_default && !widened) {
                out.shape(path.then("mode"), "optional");
            }
        }

        let returns = node
            .child_by_field_name("return_type")
            .or_else(|| node.child_by_field_name("type"));
        let is_constructor = node
            .child_by_field_name("name")
            .is_some_and(|n| self.text(n) == "constructor");
        match returns {
            Some(ty) => out.typed(
                at.then("returns"),
                SlotClass::DeclaredType,
                reader.annotation(ty),
            ),
            None if is_constructor => {}
            None if !has_body => {
                out.typed(
                    at.then("returns"),
                    SlotClass::DeclaredType,
                    Term::text("any"),
                );
            }
            None => out.unknown(at.then("returns"), SlotClass::InferredType),
        }
    }

    /// The types an `extends` or `implements` clause names.
    pub fn heritage(&self, clause: Node<'_>) -> Vec<Term> {
        if clause.kind() != "extends_clause" {
            return children(clause).into_iter().map(|n| self.ty(n)).collect();
        }
        let Some(value) = clause.child_by_field_name("value") else {
            return Vec::new();
        };
        let mut parts = vec![match value.kind() {
            "identifier" | "member_expression" => self.named(value, Meaning::Value),
            // `extends mixin(Base)` has a computed base.
            _ => self.unreadable(value),
        }];
        if let Some(arguments) = clause.child_by_field_name("type_arguments") {
            parts.extend(self.arguments(arguments));
        }
        vec![Term::Sequence(parts)]
    }

    /// The type of an annotation: `: T`, `: x is T` or `: asserts x`.
    pub fn annotation(&self, node: Node<'_>) -> Term {
        if node.kind().ends_with("_annotation") {
            return self.inner(node);
        }
        self.ty(node)
    }

    fn unreadable(&self, node: Node<'_>) -> Term {
        let text: Vec<&str> = self.text(node).split_whitespace().collect();
        Term::Name(NameRef::Unresolved(text.join(" ")))
    }

    /// The type that a node wraps.
    fn inner(&self, node: Node<'_>) -> Term {
        children(node)
            .first()
            .map_or_else(|| self.unreadable(node), |n| self.ty(*n))
    }

    fn field(&self, node: Node<'_>, name: &str) -> Term {
        node.child_by_field_name(name)
            .map_or_else(|| self.unreadable(node), |n| self.ty(n))
    }

    /// A type in canonical spelling, with no parentheses around it.
    pub fn ty(&self, node: Node<'_>) -> Term {
        let node = peeled(node);
        match node.kind() {
            "predefined_type" | "this_type" | "this" | "true" | "false" | "null" | "undefined"
            | "existential_type" => Term::text(self.text(node)),
            "call_expression" | "member_expression" if self.text(node).starts_with("import(") => {
                self.imported(self.text(node))
            }
            "type_identifier" | "nested_type_identifier" | "identifier" => {
                if self.text(node) == "undefined" {
                    return Term::text("undefined");
                }
                self.named(node, Meaning::Type)
            }
            "generic_type" => {
                if let Some((prefix, element)) = self.array_of(node) {
                    return Term::Sequence(vec![
                        Term::text(prefix),
                        self.placed(element, Place::Element),
                        Term::text("[]"),
                    ]);
                }
                let mut parts = vec![node
                    .child_by_field_name("name")
                    .map_or_else(|| self.unreadable(node), |n| self.named(n, Meaning::Type))];
                if let Some(arguments) = node.child_by_field_name("type_arguments") {
                    parts.extend(self.arguments(arguments));
                }
                Term::Sequence(parts)
            }
            "union_type" => self.set(node, " | ", Place::Union),
            "intersection_type" => self.set(node, " & ", Place::Intersection),
            "array_type" => {
                Term::Sequence(vec![self.first(node, Place::Element), Term::text("[]")])
            }
            "readonly_type" => {
                // The grammar reads `readonly T[] | null` as `readonly (T[] | null)`,
                // which is no type: `readonly` applies to an array or a tuple.
                if let Some(union) = children(node).first().filter(|n| n.kind() == "union_type") {
                    let mut items: Vec<Term> = Vec::new();
                    for member in children(*union) {
                        let term = self.placed(member, Place::Union);
                        items.push(if items.is_empty() {
                            Term::Sequence(vec![Term::text("readonly "), term])
                        } else {
                            term
                        });
                    }
                    return Term::set(items, " | ");
                }
                Term::Sequence(vec![
                    Term::text("readonly "),
                    self.first(node, Place::Operand),
                ])
            }
            "index_type_query" => {
                Term::Sequence(vec![Term::text("keyof "), self.first(node, Place::Operand)])
            }
            "literal_type" => self.literal(node),
            "template_literal_type" => {
                let mut parts = vec![Term::text("`")];
                for child in children(node) {
                    if child.kind() == "template_type" {
                        parts.push(Term::text("${"));
                        parts.push(self.inner(child));
                        parts.push(Term::text("}"));
                    } else {
                        parts.push(Term::text(self.text(child)));
                    }
                }
                parts.push(Term::text("`"));
                Term::Sequence(parts)
            }
            "lookup_type" => match children(node).as_slice() {
                [object, index] => Term::Sequence(vec![
                    self.placed(*object, Place::Element),
                    Term::text("["),
                    self.ty(*index),
                    Term::text("]"),
                ]),
                _ => self.unreadable(node),
            },
            "type_query" => match children(node).as_slice() {
                [name]
                    if matches!(name.kind(), "identifier" | "member_expression")
                        || self.text(*name).starts_with("import(") =>
                {
                    Term::Sequence(vec![
                        Term::text("typeof "),
                        self.named(*name, Meaning::Value),
                    ])
                }
                _ => self.unreadable(node),
            },
            "tuple_type" => {
                let items = children(node)
                    .into_iter()
                    .map(|n| self.element(n))
                    .collect();
                Term::Sequence(vec![
                    Term::text("["),
                    Term::joined(items, ", "),
                    Term::text("]"),
                ])
            }
            "function_type" => self.function(node, " => "),
            "constructor_type" => Term::Sequence(vec![
                Term::text(if child_of(node, "abstract").is_some() {
                    "abstract new "
                } else {
                    "new "
                }),
                self.function(node, " => "),
            ]),
            "conditional_type" => self.conditional(node),
            "infer_type" => {
                let parts = children(node);
                let mut out = vec![Term::text("infer "), self.inner(node)];
                if let Some(constraint) = parts.get(1) {
                    out.push(Term::text(" extends "));
                    out.push(self.ty(*constraint));
                }
                Term::Sequence(out)
            }
            "object_type" => self.object(node),
            "type_predicate" => {
                let name = node.child_by_field_name("name");
                Term::Sequence(vec![
                    name.map_or_else(|| self.unreadable(node), |n| self.label(n)),
                    Term::text(" is "),
                    self.field(node, "type"),
                ])
            }
            "asserts" => {
                let inner = children(node).first().copied();
                Term::Sequence(vec![
                    Term::text("asserts "),
                    match inner {
                        Some(n) if n.kind() == "type_predicate" => self.ty(n),
                        Some(n) => self.label(n),
                        None => self.unreadable(node),
                    },
                ])
            }
            _ => self.unreadable(node),
        }
    }

    /// A name that a consumer does not depend on, such as a parameter's in a function
    /// type. It is written, and a comparison does not read it.
    fn label(&self, node: Node<'_>) -> Term {
        Term::Parameter {
            name: self.text(node).to_owned(),
            position: "label".to_owned(),
        }
    }

    fn first(&self, node: Node<'_>, place: Place) -> Term {
        children(node)
            .first()
            .map_or_else(|| self.unreadable(node), |n| self.placed(*n, place))
    }

    /// `T` of `Array<T>` or `ReadonlyArray<T>`, with what comes before `T[]`.
    fn array_of<'t>(&self, node: Node<'t>) -> Option<(&'static str, Node<'t>)> {
        let name = self.text(node.child_by_field_name("name")?);
        let prefix = match name {
            "Array" => "",
            "ReadonlyArray" => "readonly ",
            _ => return None,
        };
        let arguments = children(node.child_by_field_name("type_arguments")?);
        match arguments.as_slice() {
            [element] if self.world.lookup(self.scope, name, 0).is_empty() => {
                Some((prefix, *element))
            }
            _ => None,
        }
    }

    /// A type with the parentheses that its place needs.
    fn placed(&self, node: Node<'_>, place: Place) -> Term {
        let inner = peeled(node);
        let kind = match inner.kind() {
            "generic_type" if matches!(self.array_of(inner), Some(("readonly ", _))) => {
                "readonly_type"
            }
            kind => kind,
        };
        let needs = match kind {
            "conditional_type" => true,
            "function_type" | "constructor_type" => place != Place::Bound,
            "union_type" => {
                matches!(place, Place::Element | Place::Operand | Place::Intersection)
            }
            "intersection_type" => matches!(place, Place::Element | Place::Operand),
            "readonly_type" | "index_type_query" | "infer_type" | "type_query" => {
                place == Place::Element
            }
            _ => false,
        };
        let term = self.ty(inner);
        if needs {
            Term::Sequence(vec![Term::text("("), term, Term::text(")")])
        } else {
            term
        }
    }

    /// A union or an intersection, flattened. The rendering sorts it.
    fn set(&self, node: Node<'_>, separator: &str, place: Place) -> Term {
        let mut items = Vec::new();
        let mut open = vec![node];
        while let Some(at) = open.pop() {
            for child in children(at) {
                let inner = peeled(child);
                if inner.kind() == node.kind() {
                    open.push(inner);
                } else {
                    items.push(self.placed(inner, place));
                }
            }
        }
        Term::set(items, separator)
    }

    fn literal(&self, node: Node<'_>) -> Term {
        let text = self.text(node);
        match values::string(text) {
            Some(value) => Term::text(values::json(&value)),
            None => Term::text(text.split_whitespace().collect::<String>()),
        }
    }

    fn arguments(&self, node: Node<'_>) -> Vec<Term> {
        let items = children(node).into_iter().map(|n| self.ty(n)).collect();
        vec![Term::text("<"), Term::joined(items, ", "), Term::text(">")]
    }

    /// A tuple's element: `T`, `T?`, `...T[]` or `name?: T`.
    fn element(&self, node: Node<'_>) -> Term {
        match node.kind() {
            "optional_type" => {
                Term::Sequence(vec![self.first(node, Place::Element), Term::text("?")])
            }
            "rest_type" => Term::Sequence(vec![Term::text("..."), self.inner(node)]),
            "required_parameter" | "optional_parameter" => self.parameter(node),
            _ => self.ty(node),
        }
    }

    /// `name: T`, `name?: T` or `...name: T[]`.
    fn parameter(&self, node: Node<'_>) -> Term {
        let mut parts = Vec::new();
        if let Some(pattern) = node
            .child_by_field_name("pattern")
            .or_else(|| node.child_by_field_name("name"))
        {
            if pattern.kind() == "rest_pattern" {
                parts.push(Term::text("..."));
                parts.extend(children(pattern).first().map(|n| self.label(*n)));
            } else {
                parts.push(self.label(pattern));
            }
        }
        parts.push(Term::text(if node.kind() == "optional_parameter" {
            "?: "
        } else {
            ": "
        }));
        parts.push(self.annotated(node));
        Term::Sequence(parts)
    }

    /// The type a declaration writes, or the `any` of one with no type.
    fn annotated(&self, node: Node<'_>) -> Term {
        node.child_by_field_name("type")
            .map_or_else(|| Term::text("any"), |ty| self.annotation(ty))
    }

    /// How many binders of a level are open, so that nested ones have their own
    /// positions.
    fn depth(&self, level: &str) -> usize {
        self.binders
            .iter()
            .filter(|(_, position)| position.starts_with(level))
            .count()
    }

    /// `<T>(x: T) => U`, with the separator that its place uses.
    fn function(&self, node: Node<'_>, separator: &str) -> Term {
        let mut reader = self.clone();
        reader.bind(node, &format!("fn{}", self.depth("fn")));
        let mut parts = Vec::new();
        let generics: Vec<Term> = type_parameters_of(node)
            .into_iter()
            .map(|parameter| {
                let mut parts = Vec::new();
                if child_of(parameter, "const").is_some() {
                    parts.push(Term::text("const "));
                }
                if let Some(name) = parameter.child_by_field_name("name") {
                    parts.push(reader.ty(name));
                }
                for (word, field) in [(" extends ", "constraint"), (" = ", "value")] {
                    if let Some(ty) = clause_type(parameter, field) {
                        parts.push(Term::text(word));
                        parts.push(reader.ty(ty));
                    }
                }
                Term::Sequence(parts)
            })
            .collect();
        if !generics.is_empty() {
            parts.push(Term::text("<"));
            parts.push(Term::joined(generics, ", "));
            parts.push(Term::text(">"));
        }
        let parameters = node
            .child_by_field_name("parameters")
            .into_iter()
            .flat_map(children)
            .map(|n| reader.parameter(n))
            .collect();
        parts.push(Term::text("("));
        parts.push(Term::joined(parameters, ", "));
        parts.push(Term::text(")"));
        parts.push(Term::text(separator));
        parts.push(match node.child_by_field_name("return_type") {
            Some(ty) => reader.annotation(ty),
            None => reader.annotated(node),
        });
        Term::Sequence(parts)
    }

    fn conditional(&self, node: Node<'_>) -> Term {
        let (Some(left), Some(right)) = (
            node.child_by_field_name("left"),
            node.child_by_field_name("right"),
        ) else {
            return self.unreadable(node);
        };
        // `infer U` binds `U` in the condition and in the consequence.
        let mut reader = self.clone();
        let mut inferred: Vec<String> = Vec::new();
        let mut open = vec![right];
        while let Some(node) = open.pop() {
            let parts = children(node);
            if let ("infer_type", Some(name)) = (node.kind(), parts.first()) {
                let name = self.text(*name).to_owned();
                if !inferred.contains(&name) {
                    inferred.push(name);
                }
            }
            open.extend(parts.into_iter().rev());
        }
        let level = format!("infer{}", self.depth("infer"));
        for (index, name) in inferred.into_iter().enumerate() {
            reader.binders.push((name, format!("{level}.{index}")));
        }
        Term::Sequence(vec![
            self.placed(left, Place::Condition),
            Term::text(" extends "),
            reader.placed(right, Place::Bound),
            Term::text(" ? "),
            reader.field(node, "consequence"),
            Term::text(" : "),
            self.field(node, "alternative"),
        ])
    }

    /// `{ a: T; b?: U }`, with named members sorted.
    fn object(&self, node: Node<'_>) -> Term {
        let mut items = Vec::new();
        for member in children(node) {
            if let Some(clause) = child_of(member, "mapped_type_clause") {
                return self.mapped(member, clause);
            }
            let name = member.child_by_field_name("name");
            let mut parts = Vec::new();
            for word in ["readonly", "get", "set"] {
                if child_of(member, word).is_some() {
                    parts.push(Term::text(format!("{word} ")));
                }
            }
            let optional = if child_of(member, "?").is_some() {
                "?"
            } else {
                ""
            };
            let mut key = String::new();
            match (member.kind(), name) {
                ("property_signature", Some(name)) => {
                    key = unquoted(self.text(name));
                    parts.push(self.property(name));
                    parts.push(Term::text(format!("{optional}: ")));
                    parts.push(self.annotated(member));
                }
                ("method_signature", Some(name)) => {
                    key = unquoted(self.text(name));
                    parts.push(self.property(name));
                    parts.push(Term::text(optional));
                    parts.push(self.function(member, ": "));
                }
                ("call_signature", _) => parts.push(self.function(member, ": ")),
                ("construct_signature", _) => {
                    parts.push(Term::text("new "));
                    parts.push(self.function(member, ": "));
                }
                ("index_signature", Some(name)) => {
                    parts.push(Term::text("["));
                    parts.push(self.label(name));
                    parts.push(Term::text(": "));
                    parts.push(self.field(member, "index_type"));
                    parts.push(Term::text("]: "));
                    parts.push(self.annotated(member));
                }
                _ => return self.unreadable(node),
            }
            items.push(SetItem {
                key: Some(key),
                term: Term::Sequence(parts),
            });
        }
        if items.is_empty() {
            return Term::text("{}");
        }
        Term::Sequence(vec![
            Term::text("{ "),
            Term::Set {
                separator: "; ".to_owned(),
                items,
            },
            Term::text(" }"),
        ])
    }

    /// A property's name: bare when it is an identifier, else quoted.
    fn property(&self, name: Node<'_>) -> Term {
        let text = self.text(name);
        match values::string(text) {
            Some(value) if !is_identifier(&value) => Term::text(values::json(&value)),
            Some(value) => Term::text(value),
            None => Term::text(text),
        }
    }

    /// `{ readonly [K in keyof T]?: T[K] }`.
    fn mapped(&self, member: Node<'_>, clause: Node<'_>) -> Term {
        let Some(name) = clause.child_by_field_name("name") else {
            return self.unreadable(member);
        };
        let mut reader = self.clone();
        reader.binders.push((
            self.text(name).to_owned(),
            format!("map{}", self.depth("map")),
        ));
        let mut parts = vec![Term::text("{ ")];
        if child_of(member, "readonly").is_some() {
            let sign = member
                .child_by_field_name("sign")
                .map_or("", |s| self.text(s));
            parts.push(Term::text(format!("{sign}readonly ")));
        }
        parts.push(Term::text("["));
        parts.push(reader.ty(name));
        parts.push(Term::text(" in "));
        parts.push(self.field(clause, "type"));
        if let Some(alias) = clause.child_by_field_name("alias") {
            parts.push(Term::text(" as "));
            parts.push(reader.ty(alias));
        }
        parts.push(Term::text("]"));
        if let Some(ty) = member.child_by_field_name("type") {
            parts.push(Term::text(match ty.kind() {
                "opting_type_annotation" => "?: ",
                "adding_type_annotation" => "+?: ",
                "omitting_type_annotation" => "-?: ",
                _ => ": ",
            }));
            parts.push(reader.annotation(ty));
        }
        parts.push(Term::text(" }"));
        Term::Sequence(parts)
    }

    /// A name or a dotted path.
    fn named(&self, node: Node<'_>, meaning: Meaning) -> Term {
        let written = self.text(node);
        if written.starts_with("import(") {
            return self.imported(written);
        }
        if let Some((name, position)) = self.binders.iter().rev().find(|(n, _)| n == written) {
            return Term::Parameter {
                name: name.clone(),
                position: position.clone(),
            };
        }
        let path: Vec<String> = written.split('.').map(super::trimmed).collect();
        let found = |path: &[String]| {
            self.world
                .path(self.scope, path, Some(meaning), 0)
                .into_iter()
                .next()
        };
        if let Some(target) = found(&path) {
            return self.target(target);
        }
        if BARE.contains(&written) {
            return Term::text(written);
        }
        if let Some(key) = standard(written) {
            return Term::Name(NameRef::Entity {
                key,
                canonical: true,
                value: None,
            });
        }
        // `typeof value.property` names a property of the value's type.
        if meaning == Meaning::Value {
            for length in (1..path.len()).rev() {
                if let Some(target) = found(&path[..length]) {
                    return Term::Sequence(vec![
                        self.target(target),
                        Term::text(format!(".{}", path[length..].join("."))),
                    ]);
                }
            }
        }
        Term::Name(NameRef::Unresolved(written.to_owned()))
    }

    fn target(&self, target: Target) -> Term {
        let (key, canonical) = match target {
            Target::Entity(id) => (self.world.key(id), true),
            Target::Module(module) => (self.world.key(self.world.scopes[module].entity), true),
            // A package can re-export the declaration from another module.
            Target::External { specifier, name } => {
                (self.world.external_key(&specifier, &name), false)
            }
        };
        Term::Name(NameRef::Entity {
            key,
            canonical,
            value: None,
        })
    }

    /// `import("./module").Name`.
    fn imported(&self, written: &str) -> Term {
        let unresolved = || Term::Name(NameRef::Unresolved(written.to_owned()));
        let Some((specifier, path)) = super::import_type(written) else {
            return unresolved();
        };
        let mut found = self
            .world
            .bound(self.scope, &super::Binding::Module(specifier), 0);
        for name in &path {
            found = found
                .iter()
                .flat_map(|target| self.world.member(target, name, 0))
                .collect();
        }
        found
            .into_iter()
            .next()
            .map_or_else(unresolved, |target| self.target(target))
    }
}

/// A global of the standard library.
fn standard(name: &str) -> Option<EntityKey> {
    let (file, _) = STANDARD
        .iter()
        .find(|(_, names)| names.split_whitespace().any(|n| n == name))?;
    Some(EntityKey {
        distribution: "typescript".to_owned(),
        version: None,
        path: format!("typescript/lib/{file}#{name}"),
        kind: EntityKind::External,
    })
}

fn type_parameters_of(node: Node<'_>) -> Vec<Node<'_>> {
    node.child_by_field_name("type_parameters")
        .map(children)
        .unwrap_or_default()
}

/// The type in a type parameter's `extends` or `=` clause.
fn clause_type<'t>(parameter: Node<'t>, field: &str) -> Option<Node<'t>> {
    children(parameter.child_by_field_name(field)?)
        .first()
        .copied()
}

/// A type without the parentheses around it, or the leading `|` of a union of one.
fn peeled(node: Node<'_>) -> Node<'_> {
    let mut node = node;
    loop {
        let inner = children(node);
        let is_wrapper = match node.kind() {
            "parenthesized_type" => true,
            "union_type" | "intersection_type" => inner.len() == 1,
            _ => false,
        };
        match inner.first() {
            Some(only) if is_wrapper => node = *only,
            _ => return node,
        }
    }
}

fn is_rest(parameter: Node<'_>) -> bool {
    parameter
        .child_by_field_name("pattern")
        .is_some_and(|p| p.kind() == "rest_pattern")
}

fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}
