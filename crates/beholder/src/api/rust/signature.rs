//! The slots of each Rust member.

use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Node;

use super::attributes::Attributes;
use super::model::{identifier, EntityId, World};
use super::resolve::{Namespace, Target};
use super::types::{function_modifiers, parameter_names, Scope};
use super::values::{self, Constant};
use super::{model, standard};
use crate::api::source::{child_of, children, is_flawed};
use crate::api::text::{NameRef, Term, TypeText};
use crate::api::{EntityKind, Signature, SlotClass, SlotPath, SlotSegment};

/// A member's signature.
pub(super) fn of(world: &World<'_>, id: EntityId) -> Signature {
    let mut out = Signature::default();
    let entity = &world.entities[id];
    let (Some(source), Some(node)) = (entity.source, entity.node) else {
        return out;
    };
    out.text(
        SlotPath::part("language-kind"),
        SlotClass::Library,
        entity.language_kind,
    );
    let is_hidden = std::iter::successors(Some(id), |&id| world.entities[id].parent).any(|id| {
        world.entities[id]
            .attributes
            .named("doc")
            .any(|doc| doc.arguments.iter().any(|a| a.path == "hidden"))
    });
    if is_hidden {
        out.text(SlotPath::part("hidden"), SlotClass::Library, "true");
    }
    // A macro on a module or on an `impl` block writes what is in it.
    let block = entity.implementation.map(|i| &world.implementations[i]);
    let can_be_rewritten = std::iter::successors(Some(id), |&id| world.entities[id].parent)
        .map(|id| &world.entities[id].attributes)
        .chain(block.map(|block| &block.attributes))
        .any(Attributes::can_rewrite);
    if can_be_rewritten {
        out.text(SlotPath::part("expanded"), SlotClass::Library, "true");
    }
    // The attributes that decide how a consumer lays out a value or calls a function.
    for (slot, attribute) in [("layout", "repr"), ("target-features", "target_feature")] {
        let mut parts: Vec<String> = entity
            .attributes
            .named(attribute)
            .flat_map(|a| &a.arguments)
            .map(ToString::to_string)
            .collect();
        parts.sort();
        if !parts.is_empty() {
            out.text(SlotPath::part(slot), SlotClass::Library, parts.join(", "));
        }
    }
    if matches!(entity.language_kind, "struct" | "variant") {
        let form = match node.child_by_field_name("body").map(|b| b.kind()) {
            Some("field_declaration_list") => "named",
            Some("ordered_field_declaration_list") => "tuple",
            _ => "unit",
        };
        out.text(SlotPath::part("form"), SlotClass::Library, form);
    }
    let mut scope = Scope::new(world, entity.module, source);
    if let Some(index) = entity.implementation {
        implementation(world, index, &mut scope, &mut out);
    } else if let Some(owner) = entity.parent {
        owner_scope(world, owner, &mut scope);
    }
    let modifiers = |names: &[&str]| -> BTreeSet<String> {
        names
            .iter()
            .filter(|n| entity.attributes.has(n))
            .map(|n| (*n).to_owned())
            .collect()
    };
    match entity.kind {
        EntityKind::Callable => {
            scope.bind(node, "item");
            callable(world, id, &scope, node, &mut out);
        }
        EntityKind::Type => {
            scope.bind(node, "item");
            if entity.language_kind != "trait" {
                let name = scope.name(Some(Target::Entity(id)), &entity.name);
                scope.self_type = Some(applied(name, &scope, node));
            }
            generics(&scope, node, &SlotPath::default(), &mut out);
            let mut modifiers = modifiers(&["non_exhaustive"]);
            if entity.language_kind == "trait" {
                if let Some(bounds) = node.child_by_field_name("bounds") {
                    for bound in children(bounds) {
                        // `trait T: 'static` names no base, and still limits what can
                        // implement the trait.
                        if bound.kind() == "lifetime" {
                            let lifetime = source.text_of(bound);
                            out.text(
                                SlotPath::part("lifetime-bounds").element(lifetime),
                                SlotClass::Library,
                                lifetime,
                            );
                            continue;
                        }
                        let term = scope.ty(bound);
                        out.typed(
                            base_path("bases", &term, None).then("type"),
                            SlotClass::DeclaredType,
                            term,
                        );
                    }
                }
                for word in ["unsafe", "auto"] {
                    if child_of(node, word).is_some() {
                        modifiers.insert(word.to_owned());
                    }
                }
                foreign_implementations(world, id, &mut out);
            } else {
                // As in an implementation that the source writes.
                let mut scope = Scope::new(world, entity.module, source);
                scope.bind(node, "impl");
                let name = scope.name(Some(Target::Entity(id)), &entity.name);
                scope.self_type = Some(applied(name, &scope, node));
                derives(world, id, &scope, node, &mut out);
                bases(world, id, &mut out);
                // The contract has no slot for these.
                let mut elsewhere = Signature::default();
                foreign_implementations(world, id, &mut elsewhere);
                for slot in &mut elsewhere.slots {
                    slot.class = SlotClass::Library;
                }
                out.slots.append(&mut elsewhere.slots);
                out.unknown(SlotPath::part("auto-traits"), SlotClass::AutoTrait);
                if entity.language_kind != "enum" {
                    let hidden = entity.children.iter().any(|&c| {
                        world.entities[c].kind == EntityKind::Field
                            && !world.entities[c].is_exported()
                    });
                    out.text(
                        SlotPath::part("private-fields"),
                        SlotClass::Library,
                        hidden.to_string(),
                    );
                }
            }
            out.modifiers(&SlotPath::default(), &modifiers);
        }
        EntityKind::TypeAlias => {
            scope.bind(node, "item");
            generics(&scope, node, &SlotPath::default(), &mut out);
            if let Some(bounds) = node.child_by_field_name("bounds") {
                out.typed(
                    SlotPath::part("bounds"),
                    SlotClass::DeclaredType,
                    scope.bounds(bounds),
                );
            }
            if let Some(ty) = node.child_by_field_name("type") {
                out.typed(
                    SlotPath::part("type"),
                    SlotClass::DeclaredType,
                    scope.ty(ty),
                );
            }
        }
        EntityKind::Field => {
            // A tuple field's node is its type.
            let ty = node
                .child_by_field_name("type")
                .filter(|_| node.kind() == "field_declaration");
            out.typed(
                SlotPath::part("type"),
                SlotClass::DeclaredType,
                scope.ty(ty.unwrap_or(node)),
            );
        }
        EntityKind::Variable => {
            if let Some(ty) = node.child_by_field_name("type") {
                out.typed(
                    SlotPath::part("type"),
                    SlotClass::DeclaredType,
                    scope.ty(ty),
                );
            }
        }
        EntityKind::Constant => constant(world, id, &scope, node, &mut out),
        EntityKind::EnumMember => {
            out.text(
                SlotPath::part("non-exhaustive"),
                SlotClass::Library,
                entity.attributes.has("non_exhaustive").to_string(),
            );
            if let Some(owner) = entity.parent {
                variant(world, owner, id, &mut out);
            }
        }
        _ => {}
    }
    if is_flawed(node) {
        out.forget();
    }
    out
}

/// Puts what contains an item in scope: a trait or a type with its parameters.
fn owner_scope(world: &World<'_>, owner: EntityId, scope: &mut Scope<'_, '_>) {
    let mut owner = owner;
    if world.entities[owner].kind == EntityKind::EnumMember {
        owner = world.entities[owner].parent.unwrap_or(owner);
    }
    let entity = &world.entities[owner];
    let Some(node) = entity.node else { return };
    match entity.language_kind {
        "trait" => {
            scope.bind(node, "impl");
            let name = scope.name(Some(Target::Entity(owner)), &entity.name);
            let target = Target::Entity(owner);
            scope.self_trait = Some((applied(name, scope, node), target));
        }
        "struct" | "enum" | "union" => {
            scope.bind(node, "impl");
            let name = scope.name(Some(Target::Entity(owner)), &entity.name);
            scope.self_type = Some(applied(name, scope, node));
        }
        _ => {}
    }
}

/// A generic declaration's own name with its parameters, `Trait<T>`.
fn applied(name: Term, scope: &Scope<'_, '_>, node: Node<'_>) -> Term {
    let names = parameter_names(scope.source, node);
    if names.is_empty() {
        return name;
    }
    let first = scope.binders.len() - names.len();
    let arguments = scope.binders[first..]
        .iter()
        .map(|b| Term::Parameter {
            name: b.name.clone(),
            position: b.position.clone(),
        })
        .collect();
    Term::Sequence(vec![
        name,
        Term::text("<"),
        Term::joined(arguments, ", "),
        Term::text(">"),
    ])
}

/// The `impl` slot of a member of an inherent implementation, and its scope.
fn implementation(world: &World<'_>, index: usize, scope: &mut Scope<'_, '_>, out: &mut Signature) {
    let block = &world.implementations[index].node;
    scope.bind(*block, "impl");
    let Some(self_type) = block.child_by_field_name("type") else {
        return;
    };
    let term = scope.ty(self_type);
    if is_specialized(*block, self_type) {
        let path = SlotPath::part("impl");
        generics(scope, *block, &path, out);
        out.typed(
            path.then("self-type"),
            SlotClass::DeclaredType,
            term.clone(),
        );
    }
    scope.self_type = Some(term);
}

/// Whether a block has binders, or a self type that is more than a name.
fn is_specialized(block: Node<'_>, self_type: Node<'_>) -> bool {
    matches!(
        self_type.kind(),
        "generic_type" | "dynamic_type" | "bounded_type" | "tuple_type"
    ) || block
        .child_by_field_name("type_parameters")
        .is_some_and(|p| !children(p).is_empty())
}

/// `type-parameters` and `where`. A bound on a bare parameter is in the parameter's
/// `bounds`, wherever the source writes it.
fn generics(scope: &Scope<'_, '_>, item: Node<'_>, at: &SlotPath, out: &mut Signature) {
    let source = scope.source;
    let names = parameter_names(source, item);
    let mut bounds: BTreeMap<String, Vec<Term>> = BTreeMap::new();
    let mut predicates = Vec::new();
    for predicate in child_of(item, "where_clause")
        .into_iter()
        .flat_map(children)
    {
        let (Some(left), Some(right)) = (
            predicate.child_by_field_name("left"),
            predicate.child_by_field_name("bounds"),
        ) else {
            continue;
        };
        let name = identifier(source.text_of(left));
        if names.contains(&name) {
            bounds
                .entry(name)
                .or_default()
                .extend(children(right).into_iter().map(|n| scope.ty(n)));
        } else {
            predicates.push(Term::Sequence(vec![
                scope.ty(left),
                Term::text(": "),
                scope.bounds(right),
            ]));
        }
    }
    let parameters: Vec<Node<'_>> = item
        .child_by_field_name("type_parameters")
        .into_iter()
        .flat_map(children)
        .filter(|n| n.kind() != "attribute_item")
        .collect();
    for (index, (parameter, name)) in parameters.into_iter().zip(names).enumerate() {
        let path = at.then("type-parameters").index(index);
        out.shape(path.then("name"), name.clone());
        let kind = match parameter.kind() {
            "lifetime_parameter" | "lifetime" => "lifetime",
            "const_parameter" => "const",
            _ => "type",
        };
        out.shape(path.then("kind"), kind);
        if kind == "const" {
            if let Some(ty) = parameter.child_by_field_name("type") {
                out.typed(path.then("type"), SlotClass::DeclaredType, scope.ty(ty));
            }
        }
        let mut all: Vec<Term> = parameter
            .child_by_field_name("bounds")
            .into_iter()
            .flat_map(children)
            .map(|n| scope.ty(n))
            .collect();
        all.extend(bounds.remove(&name).unwrap_or_default());
        if !all.is_empty() {
            out.typed(
                path.then("bounds"),
                SlotClass::DeclaredType,
                Term::set(all, " + "),
            );
        }
        if let Some(default) = parameter.child_by_field_name("default_type") {
            out.typed(
                path.then("default"),
                SlotClass::DeclaredType,
                scope.ty(default),
            );
        } else if let Some(default) = parameter.child_by_field_name("value") {
            match values::evaluate(scope.world, scope.module, source, default, None) {
                Some(value) => out.typed(
                    path.then("default"),
                    SlotClass::DeclaredType,
                    Term::text(value.to_string()),
                ),
                None => out.unknown(path.then("default"), SlotClass::DeclaredType),
            }
        }
    }
    if !predicates.is_empty() {
        out.typed(
            at.then("where"),
            SlotClass::DeclaredType,
            Term::set(predicates, ", "),
        );
    }
}

fn callable(
    world: &World<'_>,
    id: EntityId,
    scope: &Scope<'_, '_>,
    node: Node<'_>,
    out: &mut Signature,
) {
    let entity = &world.entities[id];
    let source = scope.source;
    let root = SlotPath::default();
    generics(scope, node, &root, out);

    let (words, mut abi) = child_of(node, "function_modifiers")
        .map(|m| function_modifiers(source, m))
        .unwrap_or_default();
    let mut modifiers: BTreeSet<String> = words
        .iter()
        .filter(|w| matches!(w.as_str(), "async" | "const" | "unsafe"))
        .cloned()
        .collect();
    let in_trait = entity.implementation.is_none() && entity.language_kind == "method";
    let has_body = node.child_by_field_name("body").is_some();
    if in_trait && has_body {
        modifiers.insert("provided".to_owned());
    }
    if entity.language_kind == "foreign-fn" {
        let block = std::iter::successors(node.parent(), |n| n.parent())
            .find(|n| n.kind() == "foreign_mod_item");
        abi = block.and_then(|b| child_of(b, "extern_modifier")).map(|m| {
            source
                .text_of(m)
                .split('"')
                .nth(1)
                .unwrap_or("C")
                .to_owned()
        });
        if !source.text_of(node).split_whitespace().any(|w| w == "safe") {
            modifiers.insert("unsafe".to_owned());
        }
    }
    if let Some(abi) = abi.filter(|abi| abi != "Rust") {
        out.shape(SlotPath::part("abi"), abi);
    }

    let mut index = 0;
    for parameter in node
        .child_by_field_name("parameters")
        .into_iter()
        .flat_map(children)
    {
        let path = SlotPath::part("parameters").index(index);
        match parameter.kind() {
            "attribute_item" => continue,
            "self_parameter" => receiver(scope, parameter, &path, out),
            "variadic_parameter" => out.shape(path.then("mode"), "c-variadic"),
            "parameter" => self::parameter(scope, parameter, &path, out),
            _ => out.typed(
                path.then("type"),
                SlotClass::DeclaredType,
                scope.ty(parameter),
            ),
        }
        index += 1;
    }

    let returns = node.child_by_field_name("return_type");
    if let Some(returns) = returns.filter(|r| r.kind() != "unit_type") {
        out.typed(
            SlotPath::part("returns"),
            SlotClass::DeclaredType,
            scope.ty(returns),
        );
    }
    // The auto traits of an opaque type or a future follow the body.
    let hidden = modifiers.contains("async") || returns.is_some_and(is_opaque);
    if hidden && (!in_trait || has_body) {
        out.unknown(SlotPath::part("auto-traits"), SlotClass::AutoTrait);
    }
    out.modifiers(&root, &modifiers);
}

/// Whether a type contains `impl Trait`.
fn is_opaque(node: Node<'_>) -> bool {
    node.kind() == "abstract_type" || children(node).into_iter().any(is_opaque)
}

/// `self`, `&self`, `&mut self` or `&'a self`.
fn receiver(scope: &Scope<'_, '_>, node: Node<'_>, path: &SlotPath, out: &mut Signature) {
    out.shape(path.then("name"), "self");
    let by_reference = child_of(node, "&").is_some();
    let mutable = child_of(node, "mutable_specifier").is_some();
    if !by_reference {
        return;
    }
    match child_of(node, "lifetime") {
        Some(lifetime) => {
            let mut parts = vec![
                Term::text("&"),
                scope.lifetime(lifetime),
                Term::text(if mutable { " mut " } else { " " }),
            ];
            parts.push(
                scope
                    .self_type
                    .clone()
                    .unwrap_or_else(|| Term::text("Self")),
            );
            out.typed(
                path.then("type"),
                SlotClass::DeclaredType,
                Term::Sequence(parts),
            );
        }
        None => out.shape(
            path.then("mode"),
            if mutable { "self-mut-ref" } else { "self-ref" },
        ),
    }
}

fn parameter(scope: &Scope<'_, '_>, node: Node<'_>, path: &SlotPath, out: &mut Signature) {
    let source = scope.source;
    let pattern = node.child_by_field_name("pattern");
    let Some(ty) = node.child_by_field_name("type") else {
        return;
    };
    if pattern.is_some_and(|p| p.kind() == "self") {
        out.shape(path.then("name"), "self");
        let text: String = source.text_of(ty).split_whitespace().collect();
        match text.as_str() {
            "Self" => {}
            "&Self" => out.shape(path.then("mode"), "self-ref"),
            "&mutSelf" => out.shape(path.then("mode"), "self-mut-ref"),
            _ => out.typed(path.then("type"), SlotClass::DeclaredType, scope.ty(ty)),
        }
        return;
    }
    let name = pattern.and_then(|p| match p.kind() {
        "identifier" => Some(p),
        "mut_pattern" => children(p).into_iter().find(|c| c.kind() == "identifier"),
        _ => None,
    });
    if let Some(name) = name {
        out.shape(path.then("name"), identifier(source.text_of(name)));
    }
    out.typed(path.then("type"), SlotClass::DeclaredType, scope.ty(ty));
}

fn constant(
    world: &World<'_>,
    id: EntityId,
    scope: &Scope<'_, '_>,
    node: Node<'_>,
    out: &mut Signature,
) {
    let entity = &world.entities[id];
    let Some(ty) = node.child_by_field_name("type") else {
        return;
    };
    out.typed(
        SlotPath::part("type"),
        SlotClass::DeclaredType,
        scope.ty(ty),
    );
    let value = node.child_by_field_name("value");
    // A type outside the value forms has no value slot.
    if value.is_some() && values::primitive(world, entity.module, scope.source, ty).is_some() {
        match values::constant(world, id) {
            Some(value) => out.text(SlotPath::part("value"), SlotClass::Value, value),
            None => out.unknown(SlotPath::part("value"), SlotClass::Value),
        }
    }
    if entity.implementation.is_none() && value.is_some() && is_trait_item(world, id) {
        out.modifiers(
            &SlotPath::default(),
            &BTreeSet::from(["provided".to_owned()]),
        );
    }
}

fn is_trait_item(world: &World<'_>, id: EntityId) -> bool {
    world.entities[id]
        .parent
        .is_some_and(|p| world.entities[p].language_kind == "trait")
}

/// A variant's discriminant, for an enum whose variants are all units or that states
/// a discriminant.
fn variant(world: &World<'_>, owner: EntityId, id: EntityId, out: &mut Signature) {
    let variants: Vec<EntityId> = world.entities[owner]
        .children
        .iter()
        .copied()
        .filter(|&c| world.entities[c].kind == EntityKind::EnumMember)
        .collect();
    let stated = |id: EntityId| world.entities[id].node?.child_by_field_name("value");
    let units = variants.iter().all(|&v| {
        world.entities[v]
            .node
            .is_some_and(|n| n.child_by_field_name("body").is_none())
    });
    if !units && !variants.iter().any(|&v| stated(v).is_some()) {
        return;
    }
    let path = SlotPath::part("value");
    // An implicit discriminant is one more than the one before it.
    let mut next = Some(0);
    for variant in variants {
        let entity = &world.entities[variant];
        if let (Some(expression), Some(source)) = (stated(variant), entity.source) {
            next = match values::evaluate(world, entity.module, source, expression, None) {
                Some(Constant::Integer(value)) => Some(value),
                _ => None,
            };
        }
        if variant == id {
            match next {
                Some(value) => out.text(path, SlotClass::Value, value.to_string()),
                None => out.unknown(path, SlotClass::Value),
            }
            return;
        }
        next = next.and_then(|value: i128| value.checked_add(1));
    }
}

fn base_path(slot: &str, base: &Term, self_type: Option<&Term>) -> SlotPath {
    SlotPath::part(slot).push(SlotSegment::Base {
        base: TypeText(base.clone()),
        self_type: self_type.map(|t| TypeText(t.clone())),
    })
}

/// The implementations that a type's derives write.
fn derives(
    world: &World<'_>,
    id: EntityId,
    scope: &Scope<'_, '_>,
    node: Node<'_>,
    out: &mut Signature,
) {
    let entity = &world.entities[id];
    let generic = !parameter_names(scope.source, node).is_empty();
    for derive in entity.attributes.derives() {
        let path = model::segments(derive);
        let name = path.last().map_or(derive, String::as_str);
        // A derive that the module imports under a standard name is another macro
        // only when a dependency defines it, and those keep their own path.
        let known = standard::derive(name).filter(|_| {
            !matches!(
                world.resolve(entity.module, &path, Namespace::Type),
                Some(Target::External { path, .. })
                    if !standard::CRATES.contains(&path.split("::").next().unwrap_or(""))
            )
        });
        let Some(definition) = known else {
            // Another derive can implement anything, and says so here only by name.
            let term = Term::Name(NameRef::Unresolved(derive.to_owned()));
            out.unknown(
                base_path("bases", &term, None).then("type"),
                SlotClass::DeclaredType,
            );
            continue;
        };
        let base = scope.name(
            Some(Target::External {
                path: definition,
                canonical: true,
            }),
            name,
        );
        let self_type = generic.then(|| {
            applied(
                scope.name(Some(Target::Entity(id)), &entity.name),
                scope,
                node,
            )
        });
        let path = base_path("bases", &base, self_type.as_ref());
        out.typed(path.then("type"), SlotClass::DeclaredType, base.clone());
        if let Some(self_type) = self_type {
            derived_generics(scope, node, &base, &path, out);
            out.typed(path.then("self-type"), SlotClass::DeclaredType, self_type);
        }
    }
}

/// The generics of a derived implementation: the type's own, with the derived trait
/// added to each type parameter's bounds.
fn derived_generics(
    scope: &Scope<'_, '_>,
    node: Node<'_>,
    base: &Term,
    path: &SlotPath,
    out: &mut Signature,
) {
    let mut own = Signature::default();
    generics(scope, node, path, &mut own);
    let parameters: Vec<Node<'_>> = node
        .child_by_field_name("type_parameters")
        .into_iter()
        .flat_map(children)
        .filter(|n| n.kind() != "attribute_item")
        .collect();
    for (index, parameter) in parameters.into_iter().enumerate() {
        if matches!(
            parameter.kind(),
            "lifetime_parameter" | "lifetime" | "const_parameter"
        ) {
            continue;
        }
        let at = path.then("type-parameters").index(index).then("bounds");
        let mut bounds = vec![base.clone()];
        if let Some(slot) = own.slots.iter().position(|s| s.path == at) {
            if let Some(crate::api::Value::Type(text)) = own.slots.remove(slot).value {
                match text.0 {
                    Term::Set { items, .. } => {
                        bounds.extend(items.into_iter().map(|item| item.term));
                    }
                    term => bounds.push(term),
                }
            }
        }
        own.typed(at, SlotClass::DeclaredType, Term::set(bounds, " + "));
    }
    // An implementation repeats no default.
    out.slots.extend(
        own.slots
            .into_iter()
            .filter(|slot| slot.path.leaf() != "default"),
    );
}

/// The trait implementations written for a type.
fn bases(world: &World<'_>, id: EntityId, out: &mut Signature) {
    for &index in world.bases.get(&id).into_iter().flatten() {
        trait_implementation(world, index, "bases", out);
    }
}

/// The implementations of a trait for a type parameter or for a type that the
/// context does not declare, or those of a dependency's trait whose header names a type
/// in another place than as the implementing type.
fn foreign_implementations(world: &World<'_>, id: EntityId, out: &mut Signature) {
    for &index in world.foreign.get(&id).into_iter().flatten() {
        trait_implementation(world, index, "implementations", out);
    }
}

/// One `bases` or `implementations` entry.
fn trait_implementation(world: &World<'_>, index: usize, slot: &str, out: &mut Signature) {
    let block = &world.implementations[index];
    let node = block.node;
    // `impl !Send for T` states what the type does not implement.
    if child_of(node, "!").is_some() {
        return;
    }
    let (Some(implemented), Some(self_node)) = (
        node.child_by_field_name("trait"),
        node.child_by_field_name("type"),
    ) else {
        return;
    };
    let mut scope = Scope::new(world, block.module, block.source);
    scope.bind(node, "impl");
    let base = scope.ty(implemented);
    // An auto trait's implementation is stated by `auto-traits`.
    if let Term::Name(NameRef::Entity { key, .. }) = &base {
        if matches!(
            key.path.as_str(),
            "core::marker::Send"
                | "core::marker::Sync"
                | "core::marker::Unpin"
                | "core::panic::UnwindSafe"
                | "core::panic::RefUnwindSafe"
        ) {
            return;
        }
    }
    let self_type = scope.ty(self_node);
    let stated = slot == "implementations" || is_specialized(node, self_node);
    let path = base_path(slot, &base, stated.then_some(&self_type));
    out.typed(path.then("type"), SlotClass::DeclaredType, base.clone());
    if block.attributes.can_rewrite() {
        out.text(path.then("expanded"), SlotClass::Library, "true");
    }
    scope.self_type = Some(self_type.clone());
    generics(&scope, node, &path, out);
    if stated {
        out.typed(
            path.then("self-type"),
            SlotClass::DeclaredType,
            self_type.clone(),
        );
    }

    let head = match implemented.kind() {
        "generic_type" => implemented
            .child_by_field_name("type")
            .unwrap_or(implemented),
        _ => implemented,
    };
    let target = super::types::path_segments(block.source, head)
        .and_then(|path| world.resolve(block.module, &path, Namespace::Type));
    scope.self_trait = target.clone().map(|target| (base, target));

    let crate_index = world.modules[block.module].crate_index;
    let container = &world.entities[world.modules[block.module].entity].path;
    let items = node
        .child_by_field_name("body")
        .map(|body| world.enabled(crate_index, container, block.source, children(body)))
        .unwrap_or_default();
    for (item, _) in items {
        let Some(name) = item.child_by_field_name("name") else {
            continue;
        };
        let name = identifier(block.source.text_of(name));
        let path = path.then("bindings").element(&name);
        let mut scope = scope.clone();
        scope.bind(item, "item");
        match item.kind() {
            "type_item" | "associated_type" => {
                generics(&scope, item, &path, out);
                if let Some(ty) = item.child_by_field_name("type") {
                    out.typed(path.then("type"), SlotClass::DeclaredType, scope.ty(ty));
                }
            }
            "const_item" => {
                let (Some(ty), Some(value)) = (
                    item.child_by_field_name("type"),
                    item.child_by_field_name("value"),
                ) else {
                    continue;
                };
                let Some(ty) = values::primitive(world, block.module, block.source, ty) else {
                    continue;
                };
                match values::evaluate(world, block.module, block.source, value, Some(&ty)) {
                    Some(value) => {
                        out.text(path.then("value"), SlotClass::Value, value.to_string())
                    }
                    None => out.unknown(path.then("value"), SlotClass::Value),
                }
            }
            "function_item" => {
                method_binding(world, &scope, item, &name, target.as_ref(), &path, out);
            }
            _ => {}
        }
    }
}

/// A trait implementation's method states its return when it is not the trait's own,
/// and the auto traits of an opaque one.
fn method_binding(
    world: &World<'_>,
    scope: &Scope<'_, '_>,
    item: Node<'_>,
    name: &str,
    target: Option<&Target>,
    path: &SlotPath,
    out: &mut Signature,
) {
    let returns = item.child_by_field_name("return_type");
    let is_async = child_of(item, "function_modifiers").is_some_and(|m| {
        function_modifiers(scope.source, m)
            .0
            .iter()
            .any(|w| w == "async")
    });
    let hidden = is_async || returns.is_some_and(is_opaque);
    // A trait whose source is not here states its return in its own documentation,
    // and a refinement of it cannot be seen.
    if let Some(Target::Entity(id)) = target {
        let declared = world.entities[*id]
            .children
            .iter()
            .find(|&&c| world.entities[c].name == name)
            .and_then(|&c| world.entities[c].node)
            .and_then(|n| n.child_by_field_name("return_type"));
        // Only a trait's opaque return can be refined.
        if let (Some(declared), Some(returns)) = (declared, returns) {
            if is_opaque(declared) && !is_opaque(returns) {
                out.typed(
                    path.then("returns"),
                    SlotClass::DeclaredType,
                    scope.ty(returns),
                );
            }
        }
    }
    if hidden {
        out.unknown(path.then("auto-traits"), SlotClass::AutoTrait);
    }
}
