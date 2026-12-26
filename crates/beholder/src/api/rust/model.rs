//! The items of each crate, in one context.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Node;

use super::attributes::{Attributes, Meta};
use super::resolve::{Namespace, Target};
use super::types::path_segments;
use super::values::Constant;
use super::RustCrate;
use crate::api::source::{child_of, children, directory, join, Source, Sources};
use crate::api::{DistributionKey, EntityKey, EntityKind, Gap, GapReason};

pub(super) type EntityId = usize;
pub(super) type ModuleId = usize;

/// Who can name an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Visibility {
    Private,
    /// `pub(crate)`, `pub(super)` or `pub(in ..)`: some of the crate.
    Restricted,
    Public,
    /// As its container: a variant, its fields and a trait's items.
    Inherited,
}

/// A named item.
pub(super) struct Entity<'a> {
    pub crate_index: usize,
    /// The canonical path, from the crate name.
    pub path: String,
    pub name: String,
    pub kind: EntityKind,
    /// The construct that declares it, as the Rust profile names it.
    pub language_kind: &'static str,
    pub parent: Option<EntityId>,
    /// The module whose scope the declaration is in.
    pub module: ModuleId,
    /// For a module, its own scope.
    pub module_of_itself: Option<ModuleId>,
    pub visibility: Visibility,
    pub source: Option<&'a Source<'a>>,
    pub node: Option<Node<'a>>,
    pub attributes: Attributes,
    /// Fields, variants, trait items and inherent associated items.
    pub children: Vec<EntityId>,
    /// The inherent implementation the item is in.
    pub implementation: Option<usize>,
}

impl Entity<'_> {
    pub fn is_exported(&self) -> bool {
        matches!(self.visibility, Visibility::Public | Visibility::Inherited)
    }
}

/// A name a `use` or an `extern crate` adds to a module.
#[derive(Debug, Clone)]
pub(super) struct Import {
    pub name: String,
    /// The path's segments. A first segment that is empty is a leading `::`.
    pub path: Vec<String>,
    pub visibility: Visibility,
}

#[derive(Default)]
pub(super) struct Module {
    pub entity: EntityId,
    pub crate_index: usize,
    pub parent: Option<ModuleId>,
    pub items: BTreeMap<(Namespace, String), Vec<EntityId>>,
    pub imports: Vec<Import>,
    /// Wildcard imports, with no name.
    pub globs: Vec<Import>,
}

/// An `impl` block.
pub(super) struct Implementation<'a> {
    pub module: ModuleId,
    pub source: &'a Source<'a>,
    pub node: Node<'a>,
    pub attributes: Attributes,
    /// The type it is for, when the context declares it.
    pub implemented: Option<EntityId>,
}

pub(super) struct Crate<'a> {
    pub layout: &'a RustCrate,
    pub distribution: String,
    /// The version, when entity keys need it.
    pub version: Option<String>,
    pub root: Option<EntityId>,
    pub gaps: RefCell<Vec<Gap>>,
}

/// A path in a module, and the namespace that it is looked up in.
type Question = (ModuleId, Vec<String>, Namespace);

/// Every crate of a context.
pub(super) struct World<'a> {
    pub crates: Vec<Crate<'a>>,
    pub entities: Vec<Entity<'a>>,
    pub modules: Vec<Module>,
    pub implementations: Vec<Implementation<'a>>,
    pub by_distribution: BTreeMap<DistributionKey, usize>,
    /// The trait implementations written for each type.
    pub bases: BTreeMap<EntityId, Vec<usize>>,
    /// The implementations of each trait for a type parameter or for a type that the
    /// context does not declare.
    pub foreign: BTreeMap<EntityId, Vec<usize>>,
    pub ids: BTreeMap<EntityKey, EntityId>,
    /// What each path in a module denotes, once every item is known.
    pub resolved: RefCell<BTreeMap<Question, Option<Target>>>,
    /// The module or enum that each wildcard import names.
    pub wildcards: RefCell<BTreeMap<(ModuleId, usize), Target>>,
    /// The constants with a known value.
    pub constants: RefCell<BTreeMap<EntityId, Constant>>,
    versioned: BTreeSet<String>,
}

/// Where a module's nested files are.
#[derive(Clone)]
struct Place {
    /// The directory of the file being read.
    file_directory: String,
    /// The directory that a nested `mod name;` is looked up in.
    module_directory: String,
    /// Whether the module is inline in its file.
    inline: bool,
}

impl<'a> World<'a> {
    pub fn build(
        sources: &'a Sources<'a>,
        crates: &'a [(DistributionKey, &'a RustCrate)],
        versioned: &BTreeSet<String>,
    ) -> Self {
        let mut world = Self {
            crates: Vec::new(),
            entities: Vec::new(),
            modules: Vec::new(),
            implementations: Vec::new(),
            by_distribution: BTreeMap::new(),
            bases: BTreeMap::new(),
            foreign: BTreeMap::new(),
            ids: BTreeMap::new(),
            resolved: RefCell::default(),
            wildcards: RefCell::default(),
            constants: RefCell::default(),
            versioned: versioned.clone(),
        };
        for (index, (key, layout)) in crates.iter().enumerate() {
            world.by_distribution.insert(key.clone(), index);
            world.crates.push(Crate {
                layout,
                distribution: key.name.clone(),
                version: versioned
                    .contains(&key.name)
                    .then(|| key.version.clone())
                    .flatten(),
                root: None,
                gaps: RefCell::default(),
            });
            world.read_crate(sources, index);
        }
        world.attach_implementations();
        // Implementations give a type items, so an earlier answer can be incomplete.
        world.resolved.borrow_mut().clear();
        world.constants.borrow_mut().clear();
        world.index_implementations();
        world.ids = (0..world.entities.len())
            .rev()
            .map(|id| (world.key(id), id))
            .collect();
        world
    }

    fn read_crate(&mut self, sources: &'a Sources<'a>, index: usize) {
        let layout = self.crates[index].layout;
        let Some(source) = sources.get(&layout.root) else {
            self.gap(index, &layout.name, GapReason::MissingSource, &layout.root);
            return;
        };
        let root = self.entities.len();
        let module = self.modules.len();
        self.modules.push(Module {
            entity: root,
            crate_index: index,
            ..Module::default()
        });
        self.entities.push(Entity {
            crate_index: index,
            path: layout.name.clone(),
            name: layout.name.clone(),
            kind: EntityKind::Module,
            language_kind: "crate",
            parent: None,
            module,
            module_of_itself: Some(module),
            visibility: Visibility::Public,
            source: None,
            node: None,
            attributes: Attributes::default(),
            children: Vec::new(),
            implementation: None,
        });
        self.crates[index].root = Some(root);
        // `#![cfg(..)]` on a crate leaves nothing of it.
        let cfg = &layout.cfg;
        if let Some(node) = source.root() {
            let attributes = inner_attributes(source, node, cfg);
            self.note_unset(index, &layout.name, node, &attributes);
            let is_enabled = attributes.enabled(cfg);
            self.entities[root].attributes = attributes;
            if !is_enabled {
                return;
            }
        }
        let here = directory(&layout.root).to_owned();
        let place = Place {
            file_directory: here.clone(),
            module_directory: here,
            inline: false,
        };
        self.read_file(sources, module, source, &place);
    }

    pub fn gap(&self, crate_index: usize, container: &str, reason: GapReason, detail: &str) {
        self.crates[crate_index].gaps.borrow_mut().push(Gap {
            container: container.to_owned(),
            reason,
            detail: detail.to_owned(),
        });
    }

    fn read_file(
        &mut self,
        sources: &'a Sources<'a>,
        module: ModuleId,
        source: &'a Source<'a>,
        place: &Place,
    ) {
        let Some(root) = source.root() else {
            return;
        };
        self.read_items(sources, module, source, root, place);
    }

    /// Reads the items of a file or of an inline module's body.
    fn read_items(
        &mut self,
        sources: &'a Sources<'a>,
        module: ModuleId,
        source: &'a Source<'a>,
        container: Node<'a>,
        place: &Place,
    ) {
        let crate_index = self.modules[module].crate_index;
        let cfg = &self.crates[crate_index].layout.cfg;
        let owner = self.entities[self.modules[module].entity].path.clone();
        for (node, attributes) in attributed(source, children(container), cfg) {
            self.note_unset(crate_index, &owner, node, &attributes);
            if !attributes.enabled(cfg) {
                continue;
            }
            self.read_item(sources, module, source, node, attributes, place, &owner);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn read_item(
        &mut self,
        sources: &'a Sources<'a>,
        module: ModuleId,
        source: &'a Source<'a>,
        node: Node<'a>,
        attributes: Attributes,
        place: &Place,
        owner: &str,
    ) {
        let crate_index = self.modules[module].crate_index;
        let named = node.child_by_field_name("name");
        let name = named.map(|n| identifier(source.text_of(n)));
        if !matches!(node.kind(), "use_declaration" | "extern_crate_declaration") {
            for path in attributes.macros().map(str::to_owned).collect::<Vec<_>>() {
                self.gap(crate_index, owner, GapReason::Expansion, &path);
            }
        }
        // A body can hold implementations: a function's, a method's or a constant's.
        if matches!(
            node.kind(),
            "function_item" | "impl_item" | "trait_item" | "const_item" | "static_item"
        ) {
            self.read_bodies(module, source, node);
        }
        let item = |kind, language_kind| Declaration {
            source,
            node,
            kind,
            language_kind,
            visibility: visibility(source, node),
            attributes: attributes.clone(),
        };
        match node.kind() {
            "mod_item" => self.read_module(sources, module, item(EntityKind::Module, "mod"), place),
            "function_item" => {
                if let Some((language_kind, name)) = proc_macro(&attributes, name.as_deref()) {
                    let id = self.declare(module, &name, item(EntityKind::Macro, language_kind));
                    self.entities[id].visibility = Visibility::Public;
                    return;
                }
                let id = self.item(module, item(EntityKind::Callable, "fn"));
                self.name(module, Namespace::Value, id);
            }
            "struct_item" | "union_item" => {
                let kind = if node.kind() == "union_item" {
                    "union"
                } else {
                    "struct"
                };
                let id = self.item(module, item(EntityKind::Type, kind));
                self.name(module, Namespace::Type, id);
                self.read_fields(module, id, source, node.child_by_field_name("body"), false);
            }
            "enum_item" => {
                let id = self.item(module, item(EntityKind::Type, "enum"));
                self.name(module, Namespace::Type, id);
                self.read_variants(module, id, source, node);
            }
            "trait_item" => {
                let id = self.item(module, item(EntityKind::Type, "trait"));
                self.name(module, Namespace::Type, id);
                if let Some(body) = node.child_by_field_name("body") {
                    self.read_associated(module, id, source, body, None);
                }
            }
            "type_item" => {
                let id = self.item(module, item(EntityKind::TypeAlias, "type"));
                self.name(module, Namespace::Type, id);
            }
            "const_item" if name.as_deref() != Some("_") => {
                let id = self.item(module, item(EntityKind::Constant, "const"));
                self.name(module, Namespace::Value, id);
            }
            "static_item" => {
                let kind = if child_of(node, "mutable_specifier").is_some() {
                    "static-mut"
                } else {
                    "static"
                };
                let id = self.item(module, item(EntityKind::Variable, kind));
                self.name(module, Namespace::Value, id);
            }
            "foreign_mod_item" => {
                let rewriting: Vec<Meta> = attributes
                    .macros()
                    .map(|path| Meta {
                        path: path.to_owned(),
                        arguments: Vec::new(),
                        value: None,
                    })
                    .collect();
                let Some(body) = node.child_by_field_name("body") else {
                    return;
                };
                for (node, attributes) in self.enabled(crate_index, owner, source, children(body)) {
                    let (kind, language_kind) = match node.kind() {
                        "function_signature_item" => (EntityKind::Callable, "foreign-fn"),
                        "static_item" => (EntityKind::Variable, "foreign-static"),
                        "macro_invocation" => {
                            self.gap(
                                crate_index,
                                owner,
                                GapReason::Expansion,
                                source.text_of(node),
                            );
                            continue;
                        }
                        _ => continue,
                    };
                    // A macro on the block can rewrite what is in it.
                    let mut attributes = attributes;
                    attributes.0.extend(rewriting.iter().cloned());
                    let id = self.item(
                        module,
                        Declaration {
                            source,
                            node,
                            kind,
                            language_kind,
                            visibility: visibility(source, node),
                            attributes,
                        },
                    );
                    self.name(module, Namespace::Value, id);
                }
            }
            "use_declaration" => {
                let visibility = visibility(source, node);
                if let Some(argument) = node.child_by_field_name("argument") {
                    let mut imports = Vec::new();
                    use_tree(source, argument, &[], &mut imports);
                    for (name, path) in imports {
                        let import = Import {
                            name: name.clone().unwrap_or_default(),
                            path,
                            visibility,
                        };
                        match name {
                            Some(_) => self.modules[module].imports.push(import),
                            None => self.modules[module].globs.push(import),
                        }
                    }
                }
            }
            "extern_crate_declaration" => {
                let Some(krate) = name else { return };
                let alias = node
                    .child_by_field_name("alias")
                    .map(|n| identifier(source.text_of(n)));
                let path = if krate == "self" {
                    vec!["crate".to_owned()]
                } else {
                    vec![String::new(), krate.clone()]
                };
                self.modules[module].imports.push(Import {
                    name: alias.unwrap_or(krate),
                    path,
                    visibility: visibility(source, node),
                });
            }
            "impl_item" => self.implementations.push(Implementation {
                module,
                source,
                node,
                attributes: attributes.clone(),
                implemented: None,
            }),
            "macro_definition" => {
                if !attributes.has("macro_export") {
                    return;
                }
                // `#[macro_export]` puts the macro at the crate root.
                let Some(root) = self.crates[crate_index].root else {
                    return;
                };
                let root = self.entities[root].module;
                let Some(name) = name else { return };
                let id = self.declare(root, &name, item(EntityKind::Macro, "macro-rules"));
                self.entities[id].visibility = Visibility::Public;
                self.name(root, Namespace::Macro, id);
            }
            "macro_invocation" => self.read_invocation(sources, module, source, node, place, owner),
            "expression_statement" => {
                if let Some(node) = child_of(node, "macro_invocation") {
                    self.read_invocation(sources, module, source, node, place, owner);
                }
            }
            "ERROR" => self.gap(crate_index, owner, GapReason::ParseError, source.path),
            _ => {}
        }
    }

    fn read_module(
        &mut self,
        sources: &'a Sources<'a>,
        parent: ModuleId,
        mut declaration: Declaration<'a>,
        place: &Place,
    ) {
        let node = declaration.node;
        let source = declaration.source;
        let path_attribute = declaration
            .attributes
            .named("path")
            .find_map(|a| a.value.clone());
        let crate_index = self.modules[parent].crate_index;
        let name = node
            .child_by_field_name("name")
            .map(|n| identifier(source.text_of(n)))
            .unwrap_or_default();
        let nested =
            |directory: &str, path: &str| join(directory, path).unwrap_or_else(|| path.to_owned());
        let body = node.child_by_field_name("body");
        // The file of `mod name;`, and the directory its own modules are in.
        let candidates = match &path_attribute {
            _ if body.is_some() => Vec::new(),
            Some(path) => {
                let from = if place.inline {
                    &place.module_directory
                } else {
                    &place.file_directory
                };
                let file = nested(from, path);
                let own = directory(&file).to_owned();
                vec![(file, own)]
            }
            None => {
                let own = nested(&place.module_directory, &name);
                vec![
                    (format!("{own}.rs"), own.clone()),
                    (format!("{own}/mod.rs"), own),
                ]
            }
        };
        let found = candidates
            .iter()
            .find_map(|(file, own)| Some((sources.get(file)?, own)));

        // What `#![..]` in the module says holds for the module.
        let inside = match (body, found) {
            (Some(body), _) => Some((source, body)),
            (None, Some((source, _))) => source.root().map(|root| (source, root)),
            (None, None) => None,
        };
        if let Some((source, container)) = inside {
            let cfg = &self.crates[crate_index].layout.cfg;
            let inner = inner_attributes(source, container, cfg);
            let owner = self.entities[self.modules[parent].entity].path.clone();
            self.note_unset(crate_index, &owner, node, &inner);
            if !inner.enabled(cfg) {
                return;
            }
            declaration.attributes.0.extend(inner.0);
        }

        let id = self.item(parent, declaration);
        self.name(parent, Namespace::Type, id);
        let module = self.modules.len();
        self.modules.push(Module {
            entity: id,
            crate_index,
            parent: Some(parent),
            ..Module::default()
        });
        self.entities[id].module_of_itself = Some(module);

        if let Some(body) = body {
            let place = Place {
                module_directory: nested(
                    &place.module_directory,
                    path_attribute.as_deref().unwrap_or(&name),
                ),
                inline: true,
                ..place.clone()
            };
            self.read_items(sources, module, source, body, &place);
            return;
        }

        match found {
            Some((source, own)) => {
                let place = Place {
                    file_directory: directory(source.path).to_owned(),
                    module_directory: own.clone(),
                    inline: false,
                };
                self.read_file(sources, module, source, &place);
            }
            None => {
                let path = self.entities[id].path.clone();
                self.gap(
                    crate_index,
                    &path,
                    GapReason::MissingSource,
                    &candidates[0].0,
                );
            }
        }
    }

    /// An item-position macro. `include!` of a file is that file's items; any other
    /// writes items the source does not show.
    fn read_invocation(
        &mut self,
        sources: &'a Sources<'a>,
        module: ModuleId,
        source: &'a Source<'a>,
        node: Node<'a>,
        place: &Place,
        owner: &str,
    ) {
        let crate_index = self.modules[module].crate_index;
        let name = node
            .child_by_field_name("macro")
            .map_or("", |n| source.text_of(n));
        let text = source.text_of(node);
        if matches!(name, "include" | "std::include" | "core::include") {
            let file = text
                .split_once('"')
                .and_then(|(before, rest)| {
                    // `include!(concat!(..))` names no file here.
                    (!before.contains("concat")).then(|| rest.split_once('"'))?
                })
                .and_then(|(file, _)| join(directory(source.path), file));
            if let Some(source) = file.as_deref().and_then(|f| sources.get(f)) {
                self.read_file(sources, module, source, place);
                return;
            }
        }
        if !matches!(name, "compile_error" | "assert" | "const_assert") {
            self.gap(crate_index, owner, GapReason::Expansion, name);
        }
    }

    fn read_fields(
        &mut self,
        module: ModuleId,
        owner: EntityId,
        source: &'a Source<'a>,
        body: Option<Node<'a>>,
        inherited: bool,
    ) {
        let Some(body) = body else { return };
        let crate_index = self.entities[owner].crate_index;
        let container = self.entities[owner].path.clone();
        let named = body.kind() == "field_declaration_list";
        // A tuple field's visibility is a sibling of its type.
        let mut public = Visibility::Private;
        let mut index = 0;
        for (node, attributes) in self.enabled(crate_index, &container, source, children(body)) {
            if node.kind() == "visibility_modifier" {
                public = visibility_of(source.text_of(node));
                continue;
            }
            let (name, declared) = if named {
                if node.kind() != "field_declaration" {
                    continue;
                }
                let Some(name) = node.child_by_field_name("name") else {
                    continue;
                };
                (identifier(source.text_of(name)), visibility(source, node))
            } else {
                index += 1;
                (
                    (index - 1).to_string(),
                    std::mem::replace(&mut public, Visibility::Private),
                )
            };
            let id = self.declare_in(
                module,
                owner,
                &name,
                Declaration {
                    source,
                    node,
                    kind: EntityKind::Field,
                    language_kind: "field",
                    visibility: if inherited {
                        Visibility::Inherited
                    } else {
                        declared
                    },
                    attributes,
                },
            );
            self.entities[owner].children.push(id);
        }
    }

    fn read_variants(
        &mut self,
        module: ModuleId,
        owner: EntityId,
        source: &'a Source<'a>,
        node: Node<'a>,
    ) {
        let Some(body) = node.child_by_field_name("body") else {
            return;
        };
        let crate_index = self.entities[owner].crate_index;
        let container = self.entities[owner].path.clone();
        for (node, attributes) in self.enabled(crate_index, &container, source, children(body)) {
            let Some(name) = node.child_by_field_name("name") else {
                continue;
            };
            let id = self.declare_in(
                module,
                owner,
                &identifier(source.text_of(name)),
                Declaration {
                    source,
                    node,
                    kind: EntityKind::EnumMember,
                    language_kind: "variant",
                    visibility: Visibility::Inherited,
                    attributes,
                },
            );
            self.entities[owner].children.push(id);
            self.read_fields(module, id, source, node.child_by_field_name("body"), true);
        }
    }

    /// The items of a trait, or of an inherent implementation.
    fn read_associated(
        &mut self,
        module: ModuleId,
        owner: EntityId,
        source: &'a Source<'a>,
        body: Node<'a>,
        implementation: Option<usize>,
    ) {
        let crate_index = self.entities[owner].crate_index;
        let container = self.entities[owner].path.clone();
        for (node, attributes) in self.enabled(crate_index, &container, source, children(body)) {
            let (kind, language_kind) = match node.kind() {
                "function_item" | "function_signature_item" => (EntityKind::Callable, "method"),
                "const_item" => (EntityKind::Constant, "const"),
                "associated_type" | "type_item" => (EntityKind::TypeAlias, "associated-type"),
                "macro_invocation" | "expression_statement" => {
                    let path = self.entities[owner].path.clone();
                    let text = source.text_of(node);
                    let name = text.split('!').next().unwrap_or(text);
                    self.gap(crate_index, &path, GapReason::Expansion, name);
                    continue;
                }
                _ => continue,
            };
            let Some(name) = node.child_by_field_name("name") else {
                continue;
            };
            let id = self.declare_in(
                module,
                owner,
                &identifier(source.text_of(name)),
                Declaration {
                    source,
                    node,
                    kind,
                    language_kind,
                    visibility: if implementation.is_none() {
                        Visibility::Inherited
                    } else {
                        visibility(source, node)
                    },
                    attributes,
                },
            );
            self.entities[id].implementation = implementation;
            self.entities[owner].children.push(id);
        }
    }

    /// Finds the implementations in an item's bodies. One for a type or a trait of
    /// the module holds outside the body too.
    fn read_bodies(&mut self, module: ModuleId, source: &'a Source<'a>, item: Node<'a>) {
        if !source.text_of(item).contains("impl") {
            return;
        }
        let mut found = Vec::new();
        let mut declared = BTreeSet::new();
        // Each node with whether a block holds it.
        let mut open: Vec<(Node<'a>, bool)> =
            children(item).into_iter().map(|n| (n, false)).collect();
        while let Some((node, inside)) = open.pop() {
            match node.kind() {
                "impl_item" if inside => found.push(node),
                "struct_item" | "enum_item" | "union_item" | "trait_item" | "type_item"
                    if inside =>
                {
                    let name = node.child_by_field_name("name");
                    declared.extend(name.map(|n| identifier(source.text_of(n))));
                }
                kind => {
                    let inside = inside || kind == "block";
                    open.extend(children(node).into_iter().map(|n| (n, inside)));
                }
            }
        }
        found.sort_by_key(Node::start_byte);
        for node in found {
            // The body's own items are not the module's.
            let is_local = ["type", "trait"].into_iter().any(|field| {
                node.child_by_field_name(field).is_some_and(|n| {
                    let head = n.child_by_field_name("type").unwrap_or(n);
                    declared.contains(&identifier(source.text_of(head)))
                })
            });
            if !is_local {
                self.implementations.push(Implementation {
                    module,
                    source,
                    node,
                    attributes: Attributes::default(),
                    implemented: None,
                });
            }
        }
    }

    fn index_implementations(&mut self) {
        for (index, block) in self.implementations.iter().enumerate() {
            let Some(implemented) = block.node.child_by_field_name("trait") else {
                continue;
            };
            if let Some(id) = block.implemented {
                self.bases.entry(id).or_default().push(index);
                continue;
            }
            let head = implemented
                .child_by_field_name("type")
                .filter(|_| implemented.kind() == "generic_type")
                .unwrap_or(implemented);
            let target = path_segments(block.source, head)
                .and_then(|path| self.resolve(block.module, &path, Namespace::Type));
            if let Some(Target::Entity(id)) = target {
                self.foreign.entry(id).or_default().push(index);
            } else if let Some(id) = self.type_in_header(block) {
                self.foreign.entry(id).or_default().push(index);
            }
        }
    }

    /// The first type of the context that an implementation's header names, as in
    /// `impl IntoIterator for &W` and `impl From<W> for u64`.
    fn type_in_header(&self, block: &Implementation<'_>) -> Option<EntityId> {
        let parameters = super::types::parameter_names(block.source, block.node);
        let field = |name| block.node.child_by_field_name(name);
        let arguments = field("trait").and_then(|t| t.child_by_field_name("type_arguments"));
        let mut open: Vec<Node<'_>> = arguments.into_iter().chain(field("type")).collect();
        while let Some(node) = open.pop() {
            if matches!(node.kind(), "type_identifier" | "scoped_type_identifier") {
                let path = path_segments(block.source, node)?;
                if matches!(path.as_slice(), [only] if parameters.contains(only)) {
                    continue;
                }
                let Some(Target::Entity(id)) = self.resolve(block.module, &path, Namespace::Type)
                else {
                    continue;
                };
                let id = match self.entities[id].kind {
                    EntityKind::TypeAlias => self.aliased(id),
                    _ => Some(id),
                };
                if id.is_some_and(|id| {
                    self.entities[id].kind == EntityKind::Type
                        && self.entities[id].language_kind != "trait"
                }) {
                    return id;
                }
                continue;
            }
            open.extend(children(node).into_iter().rev());
        }
        None
    }

    /// Each node with the attributes before it. Drops the nodes that the context's
    /// `cfg` disables, and states a gap for one that a build script could enable.
    pub fn enabled<'t>(
        &self,
        crate_index: usize,
        container: &str,
        source: &Source<'_>,
        nodes: Vec<Node<'t>>,
    ) -> Vec<(Node<'t>, Attributes)> {
        let cfg = &self.crates[crate_index].layout.cfg;
        let mut out = attributed(source, nodes, cfg);
        out.retain(|(node, attributes)| {
            self.note_unset(crate_index, container, *node, attributes);
            attributes.enabled(cfg)
        });
        out
    }

    /// States a gap for each option that could enable a disabled declaration, or change
    /// an enabled one.
    fn note_unset(
        &self,
        crate_index: usize,
        container: &str,
        node: Node<'_>,
        attributes: &Attributes,
    ) {
        // An expression or a comment declares nothing.
        if !node.is_named() || node.kind() == "inner_attribute_item" {
            return;
        }
        for option in attributes.unset_options(&self.crates[crate_index].layout.cfg) {
            self.gap(crate_index, container, GapReason::UnsetOption, &option);
        }
    }

    /// Gives each inherent implementation's items to its type.
    fn attach_implementations(&mut self) {
        for index in 0..self.implementations.len() {
            let implemented = self.implemented_type(index);
            self.implementations[index].implemented = implemented;
            let Implementation {
                module,
                source,
                node,
                ..
            } = &self.implementations[index];
            let (module, source, node) = (*module, *source, *node);
            if node.child_by_field_name("trait").is_some() {
                continue;
            }
            let Some(owner) = implemented else {
                continue;
            };
            if let Some(body) = node.child_by_field_name("body") {
                self.read_associated(module, owner, source, body, Some(index));
            }
        }
    }

    fn item(&mut self, module: ModuleId, declaration: Declaration<'a>) -> EntityId {
        let name = declaration
            .node
            .child_by_field_name("name")
            .map(|n| identifier(declaration.source.text_of(n)))
            .unwrap_or_default();
        self.declare(module, &name, declaration)
    }

    fn declare(&mut self, module: ModuleId, name: &str, declaration: Declaration<'a>) -> EntityId {
        let owner = self.modules[module].entity;
        self.declare_in(module, owner, name, declaration)
    }

    fn declare_in(
        &mut self,
        module: ModuleId,
        owner: EntityId,
        name: &str,
        declaration: Declaration<'a>,
    ) -> EntityId {
        self.entities.push(Entity {
            crate_index: self.modules[module].crate_index,
            path: format!("{}::{name}", self.entities[owner].path),
            name: name.to_owned(),
            kind: declaration.kind,
            language_kind: declaration.language_kind,
            parent: Some(owner),
            module,
            module_of_itself: None,
            visibility: declaration.visibility,
            source: Some(declaration.source),
            node: Some(declaration.node),
            attributes: declaration.attributes,
            children: Vec::new(),
            implementation: None,
        });
        self.entities.len() - 1
    }

    /// Adds an item to its module's scope.
    fn name(&mut self, module: ModuleId, namespace: Namespace, id: EntityId) {
        let name = self.entities[id].name.clone();
        self.modules[module]
            .items
            .entry((namespace, name))
            .or_default()
            .push(id);
    }

    pub fn key(&self, id: EntityId) -> EntityKey {
        let entity = &self.entities[id];
        let krate = &self.crates[entity.crate_index];
        EntityKey {
            distribution: krate.distribution.clone(),
            version: krate.version.clone(),
            path: entity.path.clone(),
            kind: entity.kind,
        }
    }

    /// The key of an entity in a crate whose source is not in the analysis. The
    /// path's first segment is the name the crate has in the crate that wrote it.
    pub fn external_key(&self, from: usize, path: &str) -> EntityKey {
        let krate = path.split("::").next().unwrap_or(path);
        let dependency = self.crates[from]
            .layout
            .dependencies
            .get(krate)
            .filter(|_| !super::standard::CRATES.contains(&krate));
        EntityKey {
            distribution: dependency.map_or_else(|| krate.to_owned(), |d| d.name.clone()),
            version: dependency
                .filter(|d| self.versioned.contains(&d.name))
                .and_then(|d| d.version.clone()),
            path: path.to_owned(),
            kind: EntityKind::External,
        }
    }
}

/// One item, as [`World::read_item`] found it.
struct Declaration<'a> {
    source: &'a Source<'a>,
    node: Node<'a>,
    kind: EntityKind,
    language_kind: &'static str,
    visibility: Visibility,
    attributes: Attributes,
}

/// Each node with the attributes before it.
fn attributed<'t>(
    source: &Source<'_>,
    nodes: Vec<Node<'t>>,
    cfg: &BTreeSet<String>,
) -> Vec<(Node<'t>, Attributes)> {
    let mut out = Vec::new();
    let mut pending = Attributes::default();
    for node in nodes {
        match node.kind() {
            "attribute_item" => {
                if let Some(meta) = attribute(source.text_of(node)) {
                    pending.add(meta, cfg);
                }
            }
            "inner_attribute_item" => {}
            // A tuple field's visibility comes between its attributes and its type.
            "visibility_modifier" => out.push((node, pending.clone())),
            _ => {
                out.push((node, std::mem::take(&mut pending)));
            }
        }
    }
    out
}

/// What `#[..]` or `#![..]` holds.
fn attribute(text: &str) -> Option<Meta> {
    text.trim_start_matches(['#', '!', ' '])
        .strip_prefix('[')
        .and_then(|t| t.strip_suffix(']'))
        .and_then(Meta::parse)
}

/// The attributes that a file or a module's body states about the module, of the kinds
/// that decide whether a consumer can use it.
fn inner_attributes(
    source: &Source<'_>,
    container: Node<'_>,
    cfg: &BTreeSet<String>,
) -> Attributes {
    let mut out = Attributes::default();
    for node in children(container) {
        if node.kind() == "inner_attribute_item" {
            if let Some(meta) = attribute(source.text_of(node)) {
                out.add(meta, cfg);
            }
        }
    }
    out.0
        .retain(|meta| matches!(meta.path.as_str(), "cfg" | "cfg_attr" | "doc"));
    out
}

/// An identifier without its raw prefix.
pub(super) fn identifier(text: &str) -> String {
    text.strip_prefix("r#").unwrap_or(text).to_owned()
}

fn visibility(source: &Source<'_>, node: Node<'_>) -> Visibility {
    child_of(node, "visibility_modifier")
        .map_or(Visibility::Private, |v| visibility_of(source.text_of(v)))
}

fn visibility_of(text: &str) -> Visibility {
    match text {
        "pub" => Visibility::Public,
        "pub(self)" => Visibility::Private,
        _ => Visibility::Restricted,
    }
}

fn proc_macro(attributes: &Attributes, name: Option<&str>) -> Option<(&'static str, String)> {
    let name = name?.to_owned();
    if attributes.has("proc_macro") {
        return Some(("proc-macro", name));
    }
    if attributes.has("proc_macro_attribute") {
        return Some(("proc-macro-attribute", name));
    }
    let derive = attributes.named("proc_macro_derive").next()?;
    let name = derive.arguments.first().map_or(name, |a| a.path.clone());
    Some(("proc-macro-derive", name))
}

/// The names a `use` tree adds. A wildcard has no name.
fn use_tree(
    source: &Source<'_>,
    node: Node<'_>,
    prefix: &[String],
    out: &mut Vec<(Option<String>, Vec<String>)>,
) {
    let absolute = |segments: Vec<String>| {
        let mut path = prefix.to_vec();
        path.extend(segments);
        path
    };
    match node.kind() {
        "use_list" => {
            for child in children(node) {
                use_tree(source, child, prefix, out);
            }
        }
        "scoped_use_list" => {
            let path = node
                .child_by_field_name("path")
                .map(|p| segments(source.text_of(p)));
            // `use ::{a, b}` has a leading `::` and no path.
            let path = path.unwrap_or_else(|| {
                if source.text_of(node).starts_with("::") {
                    vec![String::new()]
                } else {
                    Vec::new()
                }
            });
            if let Some(list) = node.child_by_field_name("list") {
                use_tree(source, list, &absolute(path), out);
            }
        }
        "use_wildcard" => {
            let text = source.text_of(node);
            let path = text.trim_end_matches('*').trim_end_matches("::");
            let path = if path.is_empty() && text.starts_with("::") {
                vec![String::new()]
            } else if path.is_empty() {
                Vec::new()
            } else {
                segments(path)
            };
            out.push((None, absolute(path)));
        }
        "use_as_clause" => {
            let (Some(path), Some(alias)) = (
                node.child_by_field_name("path"),
                node.child_by_field_name("alias"),
            ) else {
                return;
            };
            let mut path = absolute(segments(source.text_of(path)));
            if path.len() > 1 && path.last().is_some_and(|s| s == "self") {
                path.pop();
            }
            let alias = identifier(source.text_of(alias));
            if alias != "_" {
                out.push((Some(alias), path));
            }
        }
        _ => {
            let mut path = absolute(segments(source.text_of(node)));
            if path.len() > 1 && path.last().is_some_and(|s| s == "self") {
                path.pop();
            }
            // `use foo as _` and `use self` add no name.
            if let Some(name) = path.last().cloned() {
                out.push((Some(name), path));
            }
        }
    }
}

/// The segments of a path with no generic arguments.
pub(super) fn segments(text: &str) -> Vec<String> {
    text.split("::").map(|s| identifier(s.trim())).collect()
}
