//! The public API of an npm package, from its TypeScript source or declarations.
//!
//! A package exports modules, and a module exports names that its own declarations,
//! its export clauses and other modules give it. Declarations of one name merge.
//! The compiler infers a type that a declaration does not write, so that type is
//! unknown here.

mod types;
mod values;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Node;

use super::source::{child_of, children, directory, is_flawed, join, Source, Sources};
use super::text::{Term, TypeText};
use super::{
    Access, ApiMember, DistributionApi, DistributionKey, EntityKey, EntityKind, Gap, GapReason,
    Signature, SlotClass, SlotPath, SlotSegment,
};
use types::Reader;

/// How a consumer loads a module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ModuleMode {
    Import,
    Require,
}

/// A module that a package exports, as its `package.json` and the compiler's module
/// resolution select it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeScriptEntry {
    pub mode: ModuleMode,
    /// What a consumer imports, such as `@scope/package/utils`.
    pub specifier: String,
    /// The repository-relative path of the TypeScript source or declaration file.
    pub file: String,
    /// Whether the entry is the `declare module "<specifier>"` in the file, and not
    /// the file itself.
    pub ambient: bool,
}

/// An npm package.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TypeScriptPackage {
    pub entries: Vec<TypeScriptEntry>,
    /// The `paths` of the compiler options: a specifier, with at most one `*`, and
    /// the repository-relative path it maps to.
    pub paths: Vec<(String, String)>,
}

impl TypeScriptPackage {
    /// A package whose one entry, by its own name, is a module for `import`.
    pub fn new(name: impl Into<String>, file: impl Into<String>) -> Self {
        Self {
            entries: vec![TypeScriptEntry {
                mode: ModuleMode::Import,
                specifier: name.into(),
                file: file.into(),
                ambient: false,
            }],
            paths: Vec::new(),
        }
    }
}

type EntityId = usize;
type ScopeId = usize;
/// Exported names, each with what it denotes.
type Names = BTreeMap<String, BTreeSet<Target>>;

/// A declaration, or the declarations that merge into one entity.
struct Entity<'a> {
    scope: ScopeId,
    package: usize,
    path: String,
    name: String,
    kind: EntityKind,
    language_kind: &'static str,
    /// Each declaration, with the index of the merged block it is in.
    nodes: Vec<(usize, Node<'a>)>,
    /// The class, interface or enum that a member is part of.
    owner: Option<EntityId>,
    children: Vec<EntityId>,
    /// `None` for a member that no consumer can use.
    access: Option<Access>,
    /// A module's or a namespace's own scope.
    body: Option<ScopeId>,
    is_static: bool,
}

/// What an import or an export clause names.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Binding {
    /// A name that a module exports. `default` is one.
    Named(String, String),
    /// A module itself.
    Module(String),
    /// A name in this scope, by its segments.
    Local(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Export {
    Entity(EntityId),
    Binding(Binding),
}

/// The names of a scope that `export type` and `import type` leave with no value.
#[derive(Default)]
struct TypeOnly {
    exports: BTreeSet<String>,
    imports: BTreeSet<String>,
    /// The modules that `export type *` names.
    stars: Vec<String>,
}

/// A module or a namespace.
struct Scope<'a> {
    source: &'a Source<'a>,
    package: usize,
    parent: Option<ScopeId>,
    /// The entity of the module or the namespace.
    entity: EntityId,
    names: BTreeMap<String, Vec<EntityId>>,
    imports: BTreeMap<String, Binding>,
    exports: BTreeMap<String, Vec<Export>>,
    /// The modules that `export *` names.
    stars: Vec<String>,
    type_only: TypeOnly,
    /// Whether the declarations have no implementation, so that a missing type is
    /// `any` and is not inferred.
    is_ambient: bool,
    /// Whether every declaration is exported, as in a declaration file with no
    /// export clause.
    is_implicit: bool,
}

/// What a name denotes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    Entity(EntityId),
    Module(ScopeId),
    /// A name of a module whose source is not in the analysis. An empty name is the
    /// module itself.
    External {
        specifier: String,
        name: String,
    },
}

/// Which declarations of a name a position reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Meaning {
    Type,
    Value,
}

struct Package<'a> {
    layout: &'a TypeScriptPackage,
    name: String,
    version: Option<String>,
    gaps: RefCell<Vec<Gap>>,
}

struct World<'a> {
    sources: &'a Sources<'a>,
    packages: Vec<Package<'a>>,
    entities: Vec<Entity<'a>>,
    scopes: Vec<Scope<'a>>,
    /// Scopes by file, and by `ambient:` and the module's name.
    modules: BTreeMap<String, ScopeId>,
    /// The enum members with a known value.
    values: RefCell<BTreeMap<EntityId, values::Constant>>,
}

pub(super) fn extract(
    sources: &Sources<'_>,
    packages: &[(DistributionKey, &TypeScriptPackage)],
    versioned: &BTreeSet<String>,
) -> Vec<DistributionApi> {
    let mut world = World {
        sources,
        packages: packages
            .iter()
            .map(|(key, layout)| Package {
                layout,
                name: key.name.clone(),
                version: versioned
                    .contains(&key.name)
                    .then(|| key.version.clone())
                    .flatten(),
                gaps: RefCell::default(),
            })
            .collect(),
        entities: Vec::new(),
        scopes: Vec::new(),
        modules: BTreeMap::new(),
        values: RefCell::default(),
    };
    for (index, (_, layout)) in packages.iter().enumerate() {
        for entry in &layout.entries {
            world.load(index, &entry.file);
        }
    }
    let mut out: Vec<DistributionApi> = packages
        .iter()
        .enumerate()
        .map(|(index, (key, _))| {
            let members = world.members(index);
            let mut gaps = world.packages[index].gaps.borrow().clone();
            gaps.sort();
            gaps.dedup();
            DistributionApi {
                key: key.clone(),
                language: "typescript".to_owned(),
                members,
                gaps,
            }
        })
        .collect();
    let ids: BTreeMap<EntityKey, EntityId> = (0..world.entities.len())
        .rev()
        .map(|id| (world.key(id), id))
        .collect();
    super::expose(&mut out, &|key| {
        let &id = ids.get(key)?;
        let mut parts = vec![(String::new(), world.signature(id))];
        for &child in &world.entities[id].children {
            let entity = &world.entities[child];
            if entity.access.is_some() {
                parts.push((entity.path.clone(), world.signature(child)));
            }
        }
        Some(parts)
    });
    out
}

/// A module's or a namespace's place, for [`World::open_scope`].
struct Container<'a> {
    package: usize,
    source: &'a Source<'a>,
    parent: Option<ScopeId>,
    path: String,
    name: String,
    language_kind: &'static str,
    is_ambient: bool,
}

/// One member of a class, an interface or an enum, for [`World::child`].
struct Member<'a> {
    name: String,
    kind: EntityKind,
    language_kind: &'static str,
    block: usize,
    node: Node<'a>,
    access: Option<Access>,
    is_static: bool,
}

impl<'a> World<'a> {
    fn gap(&self, package: usize, container: &str, reason: GapReason, detail: &str) {
        self.packages[package].gaps.borrow_mut().push(Gap {
            container: container.to_owned(),
            reason,
            detail: detail.to_owned(),
        });
    }

    /// Reads a file and every file it imports from or re-exports.
    fn load(&mut self, package: usize, file: &str) {
        let mut open = vec![(package, file.to_owned())];
        while let Some((package, file)) = open.pop() {
            if self.modules.contains_key(&file) {
                continue;
            }
            let path = format!("\"{file}\"");
            let Some(source) = self.sources.get(&file) else {
                self.gap(package, &path, GapReason::MissingSource, &file);
                continue;
            };
            let Some(root) = source.root() else { continue };
            if root.has_error() {
                self.gap(package, &path, GapReason::ParseError, &file);
            }
            let first = self.scopes.len();
            let scope = self.open_scope(Container {
                package,
                source,
                parent: None,
                path,
                name: file.clone(),
                language_kind: "module",
                is_ambient: [".d.ts", ".d.mts", ".d.cts"]
                    .iter()
                    .any(|suffix| file.ends_with(suffix)),
            });
            self.modules.insert(file.clone(), scope);
            self.read_scope(scope, children(root));
            for specifier in import_types(source.text) {
                open.extend(self.file_of(package, &file, &specifier));
            }
            for scope in first..self.scopes.len() {
                for specifier in self.specifiers(scope) {
                    open.extend(self.file_of(package, &file, &specifier));
                }
            }
        }
    }

    /// Every module that a scope's imports and exports name.
    fn specifiers(&self, scope: ScopeId) -> Vec<String> {
        let scope = &self.scopes[scope];
        let exports = scope.exports.values().flatten().filter_map(|e| match e {
            Export::Binding(binding) => Some(binding),
            Export::Entity(_) => None,
        });
        scope
            .imports
            .values()
            .chain(exports)
            .filter_map(|binding| match binding {
                Binding::Named(specifier, _) | Binding::Module(specifier) => Some(specifier),
                Binding::Local(_) => None,
            })
            .chain(&scope.stars)
            .cloned()
            .collect()
    }

    /// The file a module specifier selects, when the analysis holds it, with the
    /// package it is in.
    fn file_of(&self, package: usize, from: &str, specifier: &str) -> Option<(usize, String)> {
        if specifier.starts_with('.') {
            let base = join(directory(from), specifier)?;
            return self.existing(&base).map(|file| (package, file));
        }
        for (pattern, target) in &self.packages[package].layout.paths {
            let matched = match pattern.split_once('*') {
                Some((before, after)) => specifier
                    .strip_prefix(before)
                    .and_then(|rest| rest.strip_suffix(after))
                    .map(|part| target.replace('*', part)),
                None => (specifier == pattern).then(|| target.clone()),
            };
            if let Some(file) = matched.and_then(|base| self.existing(&base)) {
                return Some((package, file));
            }
        }
        self.packages.iter().enumerate().find_map(|(index, p)| {
            let entry = p
                .layout
                .entries
                .iter()
                .find(|e| e.specifier == specifier && !e.ambient)?;
            Some((index, entry.file.clone()))
        })
    }

    /// The source or declaration file of a module path, by the compiler's extension
    /// substitution.
    fn existing(&self, base: &str) -> Option<String> {
        let mut candidates = Vec::new();
        for (written, extensions) in [
            (".js", [".ts", ".d.ts"]),
            (".mjs", [".mts", ".d.mts"]),
            (".cjs", [".cts", ".d.cts"]),
        ] {
            if let Some(stem) = base.strip_suffix(written) {
                candidates.extend(extensions.map(|e| format!("{stem}{e}")));
            }
        }
        candidates.push(base.to_owned());
        candidates.extend(
            [".ts", ".d.ts", "/index.ts", "/index.d.ts"]
                .map(|e| format!("{base}{e}").trim_start_matches('/').to_owned()),
        );
        candidates
            .into_iter()
            .find(|file| self.sources.get(file).is_some())
    }

    fn open_scope(&mut self, container: Container<'a>) -> ScopeId {
        let scope = self.scopes.len();
        let entity = self.entities.len();
        self.entities.push(Entity {
            scope: container.parent.unwrap_or(scope),
            package: container.package,
            path: container.path,
            name: container.name,
            kind: if container.language_kind == "namespace" {
                EntityKind::Namespace
            } else {
                EntityKind::Module
            },
            language_kind: container.language_kind,
            nodes: Vec::new(),
            owner: None,
            children: Vec::new(),
            access: Some(Access::All),
            body: Some(scope),
            is_static: false,
        });
        self.scopes.push(Scope {
            source: container.source,
            package: container.package,
            parent: container.parent,
            entity,
            names: BTreeMap::new(),
            imports: BTreeMap::new(),
            exports: BTreeMap::new(),
            stars: Vec::new(),
            type_only: TypeOnly::default(),
            is_ambient: container.is_ambient,
            is_implicit: container.is_ambient,
        });
        scope
    }

    fn read_scope(&mut self, scope: ScopeId, statements: Vec<Node<'a>>) {
        for statement in statements {
            self.read_statement(scope, statement, false);
        }
        // An ambient module that names its exports exports nothing else.
        if self.scopes[scope].is_implicit {
            for (name, ids) in self.scopes[scope].names.clone() {
                for id in ids {
                    self.export(scope, &name, Export::Entity(id));
                }
            }
        }
    }

    fn export(&mut self, scope: ScopeId, name: &str, export: Export) {
        let exports = self.scopes[scope]
            .exports
            .entry(name.to_owned())
            .or_default();
        if !exports.contains(&export) {
            exports.push(export);
        }
    }

    fn read_statement(&mut self, scope: ScopeId, node: Node<'a>, exported: bool) {
        let source = self.scopes[scope].source;
        match node.kind() {
            "export_statement" => self.read_export(scope, node),
            "import_statement" => self.read_import(scope, node),
            "ambient_declaration" => {
                for child in children(node) {
                    if child.kind() == "statement_block" {
                        // `declare global { }` adds names that no module exports.
                        let container = &self.entities[self.scopes[scope].entity].path;
                        self.gap(
                            self.scopes[scope].package,
                            container,
                            GapReason::GlobalDeclaration,
                            "declare global",
                        );
                    } else {
                        self.read_statement(scope, child, exported);
                    }
                }
            }
            "expression_statement" => {
                if let Some(namespace) = child_of(node, "internal_module") {
                    self.read_namespace(scope, namespace, exported);
                }
            }
            "module" | "internal_module" => self.read_namespace(scope, node, exported),
            "import_alias" => {
                if let [name, target] = children(node).as_slice() {
                    let path = source.text_of(*target).split('.').map(trimmed).collect();
                    let name = source.text_of(*name).to_owned();
                    let binding = Binding::Local(path);
                    if exported {
                        self.export(scope, &name, Export::Binding(binding.clone()));
                    }
                    self.scopes[scope].imports.insert(name, binding);
                }
            }
            "lexical_declaration" | "variable_declaration" => {
                let kind = match node.child_by_field_name("kind").map(|k| source.text_of(k)) {
                    Some("const") => "const",
                    Some("let") => "let",
                    _ => "var",
                };
                for declarator in children(node) {
                    let Some(pattern) = declarator.child_by_field_name("name") else {
                        continue;
                    };
                    for name in bound_names(pattern) {
                        let name = source.text_of(name);
                        let id = self.declare(scope, name, EntityKind::Variable, kind, declarator);
                        if exported {
                            self.export(scope, name, Export::Entity(id));
                        }
                    }
                }
            }
            _ => {
                if let Some((id, name)) = self.read_declaration(scope, node, None) {
                    if exported {
                        self.export(scope, &name, Export::Entity(id));
                    }
                }
            }
        }
    }

    /// Reads a class, an interface, an enum, an alias or a function. `default` is
    /// the name that an export with no name of its own has in its path.
    fn read_declaration(
        &mut self,
        scope: ScopeId,
        node: Node<'a>,
        default: Option<&str>,
    ) -> Option<(EntityId, String)> {
        let source = self.scopes[scope].source;
        let (kind, language_kind) = match node.kind() {
            "class_declaration" | "class" => (EntityKind::Type, "class"),
            "abstract_class_declaration" => (EntityKind::Type, "abstract-class"),
            "interface_declaration" => (EntityKind::Type, "interface"),
            "enum_declaration" if child_of(node, "const").is_some() => {
                (EntityKind::Type, "const-enum")
            }
            "enum_declaration" => (EntityKind::Type, "enum"),
            "type_alias_declaration" => (EntityKind::TypeAlias, "type"),
            "function_declaration"
            | "generator_function_declaration"
            | "function_signature"
            | "function_expression" => (EntityKind::Callable, "function"),
            _ => return None,
        };
        let local = node
            .child_by_field_name("name")
            .map(|n| source.text_of(n).to_owned());
        let name = default.map(str::to_owned).or_else(|| local.clone())?;
        let id = self.declare(scope, &name, kind, language_kind, node);
        // A default export keeps its local name in the module.
        if let Some(local) = local.filter(|local| *local != name) {
            let names = self.scopes[scope].names.entry(local).or_default();
            if !names.contains(&id) {
                names.push(id);
            }
        }
        match kind {
            EntityKind::Type if language_kind.ends_with("enum") => self.read_enum(id, node),
            EntityKind::Type => self.read_members(id, node),
            _ => {}
        }
        Some((id, name))
    }

    /// The path of a name in a module or a namespace.
    fn path_in(&self, scope: ScopeId, name: &str) -> String {
        let owner = &self.entities[self.scopes[scope].entity];
        let separator = if owner.kind == EntityKind::Module {
            '#'
        } else {
            '.'
        };
        format!("{}{separator}{name}", owner.path)
    }

    /// Adds a declaration to the entity it merges with, or makes one.
    fn declare(
        &mut self,
        scope: ScopeId,
        name: &str,
        kind: EntityKind,
        language_kind: &'static str,
        node: Node<'a>,
    ) -> EntityId {
        let merged = self.scopes[scope].names.get(name).and_then(|ids| {
            ids.iter()
                .copied()
                .find(|&id| self.entities[id].kind == kind && kind != EntityKind::TypeAlias)
        });
        if let Some(id) = merged {
            let block = self.entities[id].nodes.len();
            self.entities[id].nodes.push((block, node));
            // A class and an interface of one name are a class.
            if language_kind.ends_with("class") {
                self.entities[id].language_kind = language_kind;
            }
            return id;
        }
        let id = self.entities.len();
        self.entities.push(Entity {
            scope,
            package: self.scopes[scope].package,
            path: self.path_in(scope, name),
            name: name.to_owned(),
            kind,
            language_kind,
            nodes: vec![(0, node)],
            owner: None,
            children: Vec::new(),
            access: Some(Access::All),
            body: None,
            is_static: false,
        });
        self.scopes[scope]
            .names
            .entry(name.to_owned())
            .or_default()
            .push(id);
        id
    }

    fn read_namespace(&mut self, scope: ScopeId, node: Node<'a>, exported: bool) {
        let source = self.scopes[scope].source;
        let package = self.scopes[scope].package;
        let Some(name) = node.child_by_field_name("name") else {
            return;
        };
        let statements = node
            .child_by_field_name("body")
            .map(children)
            .unwrap_or_default();
        if name.kind() == "string" {
            let name = unquoted(source.text_of(name));
            // In a module, the block adds to a module that the specifier selects.
            let is_module = source.root().is_some_and(|root| {
                children(root)
                    .iter()
                    .any(|n| matches!(n.kind(), "import_statement" | "export_statement"))
            });
            if let Some((_, file)) = self
                .file_of(package, source.path, &name)
                .filter(|_| is_module)
            {
                if file == source.path {
                    for statement in statements {
                        self.read_statement(scope, statement, true);
                    }
                } else {
                    let path = format!("\"{file}\"");
                    self.gap(package, &path, GapReason::Augmentation, source.path);
                }
                return;
            }
            let key = format!("ambient:{name}");
            let inner = match self.modules.get(&key) {
                Some(&inner) if self.scopes[inner].source.path == source.path => inner,
                // Another file declares the module too, and the two merge.
                Some(_) => {
                    let path = format!("ambient:\"{name}\"");
                    self.gap(package, &path, GapReason::Augmentation, source.path);
                    return;
                }
                None => {
                    let inner = self.open_scope(Container {
                        package,
                        source,
                        parent: Some(scope),
                        path: format!("ambient:\"{name}\""),
                        name,
                        language_kind: "ambient-module",
                        is_ambient: true,
                    });
                    self.modules.insert(key, inner);
                    inner
                }
            };
            self.read_scope(inner, statements);
            return;
        }
        // `declare namespace` and a namespace in a declaration file are ambient.
        let is_ambient = self.scopes[scope].is_ambient
            || node
                .parent()
                .is_some_and(|p| p.kind() == "ambient_declaration");
        // `namespace A.B` is `B` exported from `A`.
        let mut scope = scope;
        let mut exported = exported;
        for name in source.text_of(name).split('.').map(trimmed) {
            let found = self.scopes[scope]
                .names
                .get(&name)
                .into_iter()
                .flatten()
                .copied()
                .find(|&id| self.entities[id].kind == EntityKind::Namespace);
            let id = found.unwrap_or_else(|| {
                let inner = self.open_scope(Container {
                    package,
                    source,
                    parent: Some(scope),
                    path: self.path_in(scope, &name),
                    name: name.clone(),
                    language_kind: "namespace",
                    is_ambient,
                });
                let id = self.scopes[inner].entity;
                self.scopes[scope]
                    .names
                    .entry(name.clone())
                    .or_default()
                    .push(id);
                id
            });
            if exported {
                self.export(scope, &name, Export::Entity(id));
            }
            exported = true;
            scope = self.entities[id].body.unwrap_or(scope);
        }
        self.read_scope(scope, statements);
    }

    fn read_export(&mut self, scope: ScopeId, node: Node<'a>) {
        let source = self.scopes[scope].source;
        let from = node
            .child_by_field_name("source")
            .map(|n| unquoted(source.text_of(n)));
        let is_default = child_of(node, "default").is_some();
        // The grammar has no `export type *`, and reads its `type` as an error.
        let is_type = child_of(node, "type").is_some()
            || child_of(node, "ERROR").is_some_and(|n| source.text_of(n).trim() == "type");
        if let Some(clause) = child_of(node, "export_clause") {
            self.scopes[scope].is_implicit = false;
            for specifier in children(clause) {
                let Some(name) = specifier.child_by_field_name("name") else {
                    continue;
                };
                let name = unquoted(source.text_of(name));
                let alias = specifier
                    .child_by_field_name("alias")
                    .map_or_else(|| name.clone(), |n| unquoted(source.text_of(n)));
                let binding = match &from {
                    Some(from) => Binding::Named(from.clone(), name),
                    None => Binding::Local(vec![name]),
                };
                if is_type || child_of(specifier, "type").is_some() {
                    self.scopes[scope].type_only.exports.insert(alias.clone());
                }
                self.export(scope, &alias, Export::Binding(binding));
            }
            return;
        }
        if let Some(from) = from {
            self.scopes[scope].is_implicit = false;
            match child_of(node, "namespace_export").and_then(|n| children(n).first().copied()) {
                Some(name) => {
                    let name = unquoted(source.text_of(name));
                    if is_type {
                        self.scopes[scope].type_only.exports.insert(name.clone());
                    }
                    self.export(scope, &name, Export::Binding(Binding::Module(from)));
                }
                None => {
                    if is_type {
                        self.scopes[scope].type_only.stars.push(from.clone());
                    }
                    self.scopes[scope].stars.push(from);
                }
            }
            return;
        }
        if let Some(declaration) = node.child_by_field_name("declaration") {
            if !is_default {
                self.read_statement(scope, declaration, true);
                return;
            }
            self.scopes[scope].is_implicit = false;
            if let Some((id, _)) = self.read_declaration(scope, declaration, Some("default")) {
                self.export(scope, "default", Export::Entity(id));
            }
            return;
        }
        // `export default expression;` or `export = name;`
        let name = if is_default {
            "default"
        } else if child_of(node, "=").is_some() {
            "export="
        } else {
            return;
        };
        let value = node
            .child_by_field_name("value")
            .or_else(|| children(node).into_iter().last());
        let Some(value) = value else { return };
        self.scopes[scope].is_implicit = false;
        if matches!(value.kind(), "identifier" | "member_expression") {
            let path = source.text_of(value).split('.').map(trimmed).collect();
            self.export(scope, name, Export::Binding(Binding::Local(path)));
            return;
        }
        let id = match self.read_declaration(scope, value, Some(name)) {
            Some((id, _)) => id,
            None => self.declare(scope, name, EntityKind::Variable, "const", node),
        };
        self.export(scope, name, Export::Entity(id));
    }

    fn read_import(&mut self, scope: ScopeId, node: Node<'a>) {
        let source = self.scopes[scope].source;
        let mut found = Vec::new();
        let is_type = child_of(node, "type").is_some();
        if let Some(clause) = child_of(node, "import_require_clause") {
            if let (Some(name), Some(from)) = (
                child_of(clause, "identifier"),
                clause.child_by_field_name("source"),
            ) {
                let from = unquoted(source.text_of(from));
                found.push((source.text_of(name).to_owned(), Binding::Module(from)));
            }
        } else if let (Some(from), Some(clause)) = (
            node.child_by_field_name("source"),
            child_of(node, "import_clause"),
        ) {
            let from = unquoted(source.text_of(from));
            for part in children(clause) {
                match part.kind() {
                    "identifier" => found.push((
                        source.text_of(part).to_owned(),
                        Binding::Named(from.clone(), "default".to_owned()),
                    )),
                    "namespace_import" => {
                        if let Some(name) = child_of(part, "identifier") {
                            found.push((
                                source.text_of(name).to_owned(),
                                Binding::Module(from.clone()),
                            ));
                        }
                    }
                    "named_imports" => {
                        for specifier in children(part) {
                            let Some(name) = specifier.child_by_field_name("name") else {
                                continue;
                            };
                            let name = unquoted(source.text_of(name));
                            let local = specifier
                                .child_by_field_name("alias")
                                .map_or_else(|| name.clone(), |n| source.text_of(n).to_owned());
                            if child_of(specifier, "type").is_some() {
                                self.scopes[scope].type_only.imports.insert(local.clone());
                            }
                            found.push((local, Binding::Named(from.clone(), name)));
                        }
                    }
                    _ => {}
                }
            }
        }
        if is_type {
            let names = found.iter().map(|(name, _)| name.clone());
            self.scopes[scope].type_only.imports.extend(names);
        }
        self.scopes[scope].imports.extend(found);
    }

    fn read_enum(&mut self, owner: EntityId, node: Node<'a>) {
        let source = self.scopes[self.entities[owner].scope].source;
        let block = self.entities[owner].nodes.len() - 1;
        for member in node
            .child_by_field_name("body")
            .into_iter()
            .flat_map(children)
        {
            let name = member.child_by_field_name("name").unwrap_or(member);
            self.child(
                owner,
                Member {
                    name: unquoted(source.text_of(name)),
                    kind: EntityKind::EnumMember,
                    language_kind: "enum-member",
                    block,
                    node: member,
                    access: Some(Access::All),
                    is_static: false,
                },
            );
        }
    }

    /// The named members of a class or an interface.
    fn read_members(&mut self, owner: EntityId, node: Node<'a>) {
        let source = self.scopes[self.entities[owner].scope].source;
        let block = self.entities[owner].nodes.len() - 1;
        let is_interface = node.kind() == "interface_declaration";
        for member in node
            .child_by_field_name("body")
            .into_iter()
            .flat_map(children)
        {
            let Some(name) = member.child_by_field_name("name") else {
                continue;
            };
            let text = unquoted(source.text_of(name));
            let is_static = child_of(member, "static").is_some();
            let (kind, language_kind) = match member.kind() {
                "method_definition" | "method_signature" | "abstract_method_signature" => {
                    if !is_accessor(member) && text == "constructor" && !is_interface {
                        self.read_parameter_properties(owner, member, block);
                        continue;
                    }
                    match (is_accessor(member), is_static) {
                        (true, true) => (EntityKind::Property, "static-accessor"),
                        (true, false) => (EntityKind::Property, "accessor"),
                        (false, true) => (EntityKind::Callable, "static-method"),
                        (false, false) => (EntityKind::Callable, "method"),
                    }
                }
                "public_field_definition" if is_static => (EntityKind::Field, "static-field"),
                "public_field_definition" => (EntityKind::Field, "field"),
                "property_signature" => (EntityKind::Field, "property-signature"),
                _ => continue,
            };
            self.child(
                owner,
                Member {
                    name: text,
                    kind,
                    language_kind,
                    block,
                    node: member,
                    access: access(source, member)
                        .filter(|_| name.kind() != "private_property_identifier"),
                    is_static,
                },
            );
        }
    }

    /// The fields that a constructor's parameters declare.
    fn read_parameter_properties(&mut self, owner: EntityId, constructor: Node<'a>, block: usize) {
        let source = self.scopes[self.entities[owner].scope].source;
        for parameter in constructor
            .child_by_field_name("parameters")
            .into_iter()
            .flat_map(children)
        {
            let declares = child_of(parameter, "accessibility_modifier").is_some()
                || child_of(parameter, "readonly").is_some();
            let name = parameter
                .child_by_field_name("pattern")
                .filter(|p| declares && p.kind() == "identifier");
            if let Some(name) = name {
                self.child(
                    owner,
                    Member {
                        name: source.text_of(name).to_owned(),
                        kind: EntityKind::Field,
                        language_kind: "parameter-property",
                        block,
                        node: parameter,
                        access: access(source, parameter),
                        is_static: false,
                    },
                );
            }
        }
    }

    /// Adds a member to the declarations of its name, or makes one.
    fn child(&mut self, owner: EntityId, member: Member<'a>) {
        let found = self.entities[owner].children.iter().copied().find(|&c| {
            let child = &self.entities[c];
            child.name == member.name
                && child.kind == member.kind
                && child.is_static == member.is_static
        });
        if let Some(id) = found {
            self.entities[id].nodes.push((member.block, member.node));
            return;
        }
        let id = self.entities.len();
        let prefix = if member.is_static { "static:" } else { "" };
        self.entities.push(Entity {
            scope: self.entities[owner].scope,
            package: self.entities[owner].package,
            path: format!("{}.{prefix}{}", self.entities[owner].path, member.name),
            name: member.name,
            kind: member.kind,
            language_kind: member.language_kind,
            nodes: vec![(member.block, member.node)],
            owner: Some(owner),
            children: Vec::new(),
            access: member.access,
            body: None,
            is_static: member.is_static,
        });
        self.entities[owner].children.push(id);
    }

    // --- Names ---

    /// The module that a specifier in a scope selects.
    fn module(&self, scope: ScopeId, specifier: &str) -> Option<ScopeId> {
        if let Some(&ambient) = self.modules.get(&format!("ambient:{specifier}")) {
            return Some(ambient);
        }
        let source = self.scopes[scope].source;
        let (_, file) = self.file_of(self.scopes[scope].package, source.path, specifier)?;
        self.modules.get(&file).copied()
    }

    /// Every declaration a name has in a scope, or in the nearest one around it.
    fn lookup(&self, scope: ScopeId, name: &str, depth: usize) -> Vec<Target> {
        let mut at = Some(scope);
        while let Some(scope) = at {
            let mut found: Vec<Target> = self.scopes[scope]
                .names
                .get(name)
                .into_iter()
                .flatten()
                .map(|&id| Target::Entity(id))
                .collect();
            if let Some(binding) = self.scopes[scope].imports.get(name) {
                found.extend(self.bound(scope, binding, depth + 1));
            }
            if !found.is_empty() {
                return found;
            }
            at = self.scopes[scope].parent;
        }
        Vec::new()
    }

    fn bound(&self, scope: ScopeId, binding: &Binding, depth: usize) -> Vec<Target> {
        // An import that leads to itself does not compile.
        if depth > 32 {
            return Vec::new();
        }
        let external = |specifier: &str, name: &str| {
            vec![Target::External {
                specifier: specifier.to_owned(),
                name: name.to_owned(),
            }]
        };
        match binding {
            Binding::Local(path) => self.path(scope, path, None, depth + 1),
            Binding::Module(specifier) => match self.module(scope, specifier) {
                Some(module) => {
                    let assigned = self.exported(module, "export=", depth + 1);
                    if assigned.is_empty() {
                        vec![Target::Module(module)]
                    } else {
                        assigned
                    }
                }
                None => external(specifier, ""),
            },
            Binding::Named(specifier, name) => match self.module(scope, specifier) {
                Some(module) => {
                    let found = self.exported(module, name, depth + 1);
                    if found.is_empty() && name == "default" {
                        return self.exported(module, "export=", depth + 1);
                    }
                    found
                }
                None => external(specifier, name),
            },
        }
    }

    /// What a dotted path denotes, for one meaning of its last segment.
    fn path(
        &self,
        scope: ScopeId,
        path: &[String],
        meaning: Option<Meaning>,
        depth: usize,
    ) -> Vec<Target> {
        let Some((first, rest)) = path.split_first() else {
            return Vec::new();
        };
        let mut found = self.lookup(scope, first, depth);
        for name in rest {
            found = found
                .into_iter()
                .flat_map(|target| self.member(&target, name, depth))
                .collect();
        }
        if let Some(meaning) = meaning {
            found.retain(|target| self.has(target, meaning));
        }
        found
    }

    /// A name in a module, a namespace, a class or an enum.
    fn member(&self, target: &Target, name: &str, depth: usize) -> Vec<Target> {
        match target {
            Target::Module(module) => self.exported(*module, name, depth + 1),
            Target::External {
                specifier,
                name: outer,
            } => vec![Target::External {
                specifier: specifier.clone(),
                name: if outer.is_empty() {
                    name.to_owned()
                } else {
                    format!("{outer}.{name}")
                },
            }],
            Target::Entity(id) => {
                let entity = &self.entities[*id];
                if let Some(body) = entity.body {
                    return self.exported(body, name, depth + 1);
                }
                entity
                    .children
                    .iter()
                    .copied()
                    .filter(|&c| {
                        let child = &self.entities[c];
                        child.name == name
                            && (child.is_static || child.kind == EntityKind::EnumMember)
                    })
                    .map(Target::Entity)
                    .collect()
            }
        }
    }

    fn has(&self, target: &Target, meaning: Meaning) -> bool {
        let Target::Entity(id) = target else {
            return true;
        };
        let entity = &self.entities[*id];
        match meaning {
            Meaning::Type => matches!(
                entity.kind,
                EntityKind::Type | EntityKind::TypeAlias | EntityKind::EnumMember
            ),
            Meaning::Value => {
                entity.kind != EntityKind::TypeAlias && entity.language_kind != "interface"
            }
        }
    }

    /// What a module or a namespace exports under a name.
    fn exported(&self, scope: ScopeId, name: &str, depth: usize) -> Vec<Target> {
        if depth > 32 {
            return Vec::new();
        }
        if let Some(exports) = self.scopes[scope].exports.get(name) {
            return exports
                .iter()
                .flat_map(|export| self.export_target(scope, export, depth))
                .collect();
        }
        if name == "default" || name == "export=" {
            return Vec::new();
        }
        // The nearest module that exports the name by itself has it.
        let mut seen = BTreeSet::from([scope]);
        let mut level = vec![scope];
        while !level.is_empty() {
            let mut next = Vec::new();
            for at in level {
                for star in &self.scopes[at].stars {
                    let Some(module) = self.module(at, star).filter(|m| seen.insert(*m)) else {
                        continue;
                    };
                    if let Some(exports) = self.scopes[module].exports.get(name) {
                        let found: Vec<Target> = exports
                            .iter()
                            .flat_map(|export| self.export_target(module, export, depth + 1))
                            .collect();
                        if !found.is_empty() {
                            return found;
                        }
                    }
                    next.push(module);
                }
            }
            level = next;
        }
        Vec::new()
    }

    fn export_target(&self, scope: ScopeId, export: &Export, depth: usize) -> Vec<Target> {
        match export {
            Export::Entity(id) => vec![Target::Entity(*id)],
            Export::Binding(binding) => self.bound(scope, binding, depth + 1),
        }
    }

    /// Every name that a module or a namespace exports, and those of them that lead to
    /// a declaration with no `export type` and no `import type` on the way, so that a
    /// consumer can use a value.
    fn all_exports(&self, scope: ScopeId, package: usize) -> (Names, BTreeSet<String>) {
        struct Reached {
            names: Names,
            values: BTreeSet<String>,
            /// Each module that `export *` names, with whether it leaves values.
            stars: Vec<(ScopeId, bool)>,
        }
        // `export *` can lead back, so each module that it reaches starts with its own
        // names and takes the others' until nothing changes.
        let mut reached: BTreeMap<ScopeId, Reached> = BTreeMap::new();
        let mut open = vec![scope];
        while let Some(at) = open.pop() {
            if reached.contains_key(&at) {
                continue;
            }
            let container = &self.entities[self.scopes[at].entity].path;
            let mut names = Names::new();
            let mut values = BTreeSet::new();
            for (name, exports) in &self.scopes[at].exports {
                let targets: BTreeSet<Target> = exports
                    .iter()
                    .flat_map(|export| self.export_target(at, export, 0))
                    .collect();
                if targets.is_empty() {
                    self.gap(package, container, GapReason::UnresolvedExport, name);
                } else {
                    names.insert(name.clone(), targets);
                    if self.is_value_export(at, name) {
                        values.insert(name.clone());
                    }
                }
            }
            let mut stars = Vec::new();
            // `export * from` and `export type * from` can name one module.
            let mut only_types = self.scopes[at].type_only.stars.clone();
            for star in &self.scopes[at].stars {
                let marked = only_types.iter().position(|s| s == star);
                if let Some(index) = marked {
                    only_types.remove(index);
                }
                match self.module(at, star) {
                    Some(module) => stars.push((module, marked.is_none())),
                    None => self.gap(package, container, GapReason::ExternalNames, star),
                }
            }
            open.extend(stars.iter().map(|(module, _)| *module));
            reached.insert(
                at,
                Reached {
                    names,
                    values,
                    stars,
                },
            );
        }
        loop {
            let mut additions: Vec<(ScopeId, String, BTreeSet<Target>, bool)> = Vec::new();
            for (&at, one) in &reached {
                for (from, leaves_values) in &one.stars {
                    let from = &reached[from];
                    for (name, targets) in &from.names {
                        let is_own = self.scopes[at].exports.contains_key(name);
                        let is_value = *leaves_values && from.values.contains(name);
                        let is_known = one.names.get(name).is_some_and(|t| t.is_superset(targets))
                            && (!is_value || one.values.contains(name));
                        if name != "default" && name != "export=" && !is_own && !is_known {
                            additions.push((at, name.clone(), targets.clone(), is_value));
                        }
                    }
                }
            }
            if additions.is_empty() {
                break;
            }
            for (at, name, targets, is_value) in additions {
                if let Some(one) = reached.get_mut(&at) {
                    if is_value {
                        one.values.insert(name.clone());
                    }
                    one.names.entry(name).or_default().extend(targets);
                }
            }
        }
        reached
            .remove(&scope)
            .map(|one| (one.names, one.values))
            .unwrap_or_default()
    }

    /// Whether an exported name leads to a declaration with no `export type` and no
    /// `import type` on the way, so that a consumer can use its value.
    fn is_value_export(&self, scope: ScopeId, name: &str) -> bool {
        let mut seen = BTreeSet::new();
        let mut open = vec![(scope, name.to_owned())];
        while let Some((scope, name)) = open.pop() {
            if !seen.insert((scope, name.clone())) {
                continue;
            }
            let at = &self.scopes[scope];
            let Some(exports) = at.exports.get(&name) else {
                // `export * from` and `export type * from` can name one module.
                let mut stars = at.stars.clone();
                for star in &at.type_only.stars {
                    if let Some(index) = stars.iter().position(|s| s == star) {
                        stars.remove(index);
                    }
                }
                let modules = stars.iter().filter_map(|star| self.module(scope, star));
                open.extend(modules.map(|module| (module, name.clone())));
                continue;
            };
            if at.type_only.exports.contains(&name) {
                continue;
            }
            for export in exports {
                let binding = match export {
                    Export::Entity(_) => return true,
                    Export::Binding(Binding::Local(path)) => {
                        let first = path.first().map_or("", String::as_str);
                        match at.imports.get(first) {
                            Some(_) if at.type_only.imports.contains(first) => continue,
                            Some(binding) if path.len() == 1 => binding,
                            _ => return true,
                        }
                    }
                    Export::Binding(binding) => binding,
                };
                let Binding::Named(specifier, name) = binding else {
                    return true;
                };
                let Some(module) = self.module(scope, specifier) else {
                    return true;
                };
                if name == "default" {
                    open.push((module, "export=".to_owned()));
                }
                open.push((module, name.clone()));
            }
        }
        false
    }

    /// Whether what a name denotes has a value, and is no type alone.
    fn has_value(&self, target: &Target, depth: usize) -> bool {
        let body = match target {
            Target::External { .. } => return true,
            Target::Module(module) => *module,
            Target::Entity(id) => match self.entities[*id].body {
                Some(body) => body,
                None => return self.has(target, Meaning::Value),
            },
        };
        let scope = &self.scopes[body];
        depth < 16
            && (scope
                .stars
                .iter()
                .any(|star| match self.module(body, star) {
                    Some(module) => self.has_value(&Target::Module(module), depth + 1),
                    None => false,
                })
                || scope.exports.values().flatten().any(|export| {
                    self.export_target(body, export, 0)
                        .iter()
                        .any(|target| self.has_value(target, depth + 1))
                }))
    }

    // --- Members ---

    fn members(&self, package: usize) -> Vec<ApiMember> {
        let mut found = Found::default();
        for entry in &self.packages[package].layout.entries {
            let mode = match entry.mode {
                ModuleMode::Import => "import",
                ModuleMode::Require => "require",
            };
            let key = if entry.ambient {
                format!("ambient:{}", entry.specifier)
            } else {
                entry.file.clone()
            };
            match self.modules.get(&key) {
                Some(&scope) => {
                    let path = format!("{mode}:{}", entry.specifier);
                    self.walk(package, scope, &path, '#', &mut found, &mut Vec::new());
                }
                None => self.gap(package, &key, GapReason::MissingSource, &entry.specifier),
            }
        }
        if found.is_full() {
            self.gap(
                package,
                &self.packages[package].name,
                GapReason::TooManyPaths,
                "modules that re-export each other",
            );
        }
        let mut out: Vec<ApiMember> = found
            .entities
            .into_iter()
            .map(|(id, paths)| {
                let entity = &self.entities[id];
                let mut signature = if entity.package == package {
                    self.signature(id)
                } else {
                    Signature::default()
                };
                mark_type_only(&mut signature, &paths, &found.type_only);
                ApiMember {
                    kind: entity.kind,
                    entity: self.key(id),
                    paths: paths.into_iter().collect(),
                    access: entity.access.unwrap_or(Access::All),
                    signatures: Some(signature)
                        .filter(|s| !s.slots.is_empty())
                        .into_iter()
                        .collect(),
                }
            })
            .collect();
        out.extend(found.external.into_iter().map(|(entity, paths)| {
            let mut signature = Signature::default();
            mark_type_only(&mut signature, &paths, &found.type_only);
            ApiMember {
                kind: entity.kind,
                entity,
                paths: paths.into_iter().collect(),
                access: Access::All,
                signatures: Some(signature)
                    .filter(|s| !s.slots.is_empty())
                    .into_iter()
                    .collect(),
            }
        }));
        out.sort_by(|a, b| a.entity.cmp(&b.entity));
        out
    }

    /// Adds a module or a namespace and its export namespace.
    fn walk(
        &self,
        package: usize,
        scope: ScopeId,
        path: &str,
        separator: char,
        found: &mut Found,
        open: &mut Vec<ScopeId>,
    ) {
        if open.contains(&scope) || found.is_full() {
            return;
        }
        found.add(self.scopes[scope].entity, path.to_owned());
        open.push(scope);
        let (names, values) = self.all_exports(scope, package);
        for (name, targets) in names {
            let path = format!("{path}{separator}{name}");
            let is_type_only = !values.contains(&name);
            for target in targets {
                if is_type_only && self.has_value(&target, 0) {
                    found.type_only.insert(path.clone());
                }
                match target {
                    Target::Module(module) => {
                        self.walk(package, module, &path, '.', found, open);
                    }
                    Target::External { specifier, name } => {
                        found
                            .external
                            .entry(self.external_key(&specifier, &name))
                            .or_default()
                            .insert(path.clone());
                    }
                    Target::Entity(id) => {
                        let entity = &self.entities[id];
                        if let Some(body) = entity.body {
                            self.walk(package, body, &path, '.', found, open);
                            continue;
                        }
                        found.add(id, path.clone());
                        for &child in &entity.children {
                            let member = &self.entities[child];
                            if member.access.is_some() {
                                let prefix = if member.is_static { "static:" } else { "" };
                                found.add(child, format!("{path}.{prefix}{}", member.name));
                            }
                        }
                    }
                }
            }
        }
        open.pop();
    }

    fn key(&self, id: EntityId) -> EntityKey {
        let entity = &self.entities[id];
        let package = &self.packages[entity.package];
        EntityKey {
            distribution: package.name.clone(),
            version: package.version.clone(),
            path: entity.path.clone(),
            kind: entity.kind,
        }
    }

    fn external_key(&self, specifier: &str, name: &str) -> EntityKey {
        let segments = if specifier.starts_with('@') { 2 } else { 1 };
        let package: Vec<&str> = specifier.split('/').take(segments).collect();
        EntityKey {
            distribution: package.join("/"),
            version: None,
            path: if name.is_empty() {
                specifier.to_owned()
            } else {
                format!("{specifier}#{name}")
            },
            kind: EntityKind::External,
        }
    }

    // --- Signatures ---

    fn signature(&self, id: EntityId) -> Signature {
        let entity = &self.entities[id];
        let mut out = Signature::default();
        let Some(&(_, node)) = entity.nodes.first() else {
            return out;
        };
        out.text(
            SlotPath::part("language-kind"),
            SlotClass::Library,
            match entity.language_kind {
                // `abstract` is a modifier.
                "abstract-class" => "class",
                "parameter-property" => "field",
                kind => kind,
            },
        );
        let mut reader = Reader::new(self, entity.scope);
        let root = SlotPath::default();
        // A member's type can name its class's type parameters.
        if let Some(owner) = entity.owner {
            if let Some(&(_, owner)) = self.entities[owner].nodes.first() {
                reader.bind(owner, "item");
            }
        }
        match entity.kind {
            EntityKind::Callable => self.function_signature(entity, &reader, &mut out),
            EntityKind::Type if entity.language_kind.ends_with("enum") => {}
            EntityKind::Type => self.type_signature(entity, &mut reader, &mut out),
            EntityKind::TypeAlias => {
                reader.bind(node, "item");
                reader.type_parameters(node, &root, &mut out);
                if let Some(value) = node.child_by_field_name("value") {
                    let term = reader.ty(value);
                    out.typed(SlotPath::part("type"), SlotClass::DeclaredType, term);
                }
            }
            EntityKind::Field | EntityKind::Variable => {
                let path = SlotPath::part("type");
                // The annotation of a pattern is the whole value's.
                let is_pattern = node
                    .child_by_field_name("name")
                    .is_some_and(|n| n.kind().ends_with("_pattern"));
                match node.child_by_field_name("type").filter(|_| !is_pattern) {
                    Some(ty) => {
                        out.typed(path, SlotClass::DeclaredType, reader.annotation(ty));
                    }
                    None if !is_pattern
                        && (reader.is_ambient() || node.kind() == "property_signature")
                        && node.child_by_field_name("value").is_none() =>
                    {
                        out.typed(path, SlotClass::DeclaredType, Term::text("any"));
                    }
                    None => out.unknown(path, SlotClass::InferredType),
                }
                if entity.kind == EntityKind::Field {
                    out.modifiers(&root, &modifiers(&entity.nodes));
                }
            }
            EntityKind::Property => {
                for (_, node) in &entity.nodes {
                    let is_getter = child_of(*node, "get").is_some();
                    let path = SlotPath::part(if is_getter { "get" } else { "set" }).then("type");
                    let annotation = if is_getter {
                        node.child_by_field_name("return_type")
                    } else {
                        node.child_by_field_name("parameters")
                            .and_then(|p| children(p).first()?.child_by_field_name("type"))
                    };
                    match annotation {
                        Some(ty) => {
                            out.typed(path, SlotClass::DeclaredType, reader.annotation(ty));
                        }
                        None => out.unknown(path, SlotClass::InferredType),
                    }
                }
                out.modifiers(&root, &modifiers(&entity.nodes));
            }
            EntityKind::EnumMember => {
                let path = SlotPath::part("value");
                match values::enum_member(self, id, 0) {
                    Some(value) => out.text(path, SlotClass::Value, value.to_string()),
                    None => out.unknown(path, SlotClass::Value),
                }
            }
            _ => {}
        }
        if entity.nodes.iter().any(|(_, node)| is_flawed(*node)) {
            out.forget();
        }
        out
    }

    fn function_signature(
        &self,
        entity: &Entity<'a>,
        reader: &Reader<'_, 'a>,
        out: &mut Signature,
    ) {
        let root = SlotPath::default();
        let mut nodes = entity.nodes.clone();
        // The members of a later merged declaration come first.
        if entity.owner.is_some() {
            nodes.sort_by_key(|(block, _)| std::cmp::Reverse(*block));
        }
        let modifiers = modifiers(&nodes);
        let signatures = overloads(nodes.into_iter().map(|(_, node)| node).collect());
        let single = signatures.len() == 1;
        for (index, node) in signatures.into_iter().enumerate() {
            let at = if single {
                root.clone()
            } else {
                root.then("overloads").index(index)
            };
            reader.callable(node, &at, out);
            out.modifiers(&at, &modifiers);
        }
    }

    /// A class or an interface, from every declaration that merges into it.
    fn type_signature(
        &self,
        entity: &Entity<'a>,
        reader: &mut Reader<'_, 'a>,
        out: &mut Signature,
    ) {
        let root = SlotPath::default();
        let source = self.scopes[entity.scope].source;
        let Some(&(_, first)) = entity.nodes.first() else {
            return;
        };
        reader.bind(first, "item");
        reader.type_parameters(first, &root, out);
        let mut constructors = Vec::new();
        let mut calls = Vec::new();
        let mut constructs = Vec::new();
        let mut indexes = Vec::new();
        let mut extends = false;
        for (_, node) in entity.nodes.iter().rev() {
            for clause in heritage(*node) {
                extends |= clause.kind() == "extends_clause";
                for base in reader.heritage(clause) {
                    let path = SlotPath::part("bases").push(SlotSegment::Base {
                        base: TypeText(base.clone()),
                        self_type: None,
                    });
                    out.typed(path.then("type"), SlotClass::DeclaredType, base);
                }
            }
            for member in node
                .child_by_field_name("body")
                .into_iter()
                .flat_map(children)
            {
                match member.kind() {
                    "call_signature" => calls.push(member),
                    "construct_signature" => constructs.push(member),
                    "index_signature" => indexes.push(member),
                    _ => {
                        let is_constructor = node.kind() != "interface_declaration"
                            && member.kind().contains("method")
                            && !is_accessor(member)
                            && member
                                .child_by_field_name("name")
                                .is_some_and(|n| source.text_of(n) == "constructor");
                        if is_constructor {
                            constructors.push(member);
                        }
                    }
                }
            }
        }
        if entity.language_kind != "interface" {
            let constructors = overloads(constructors);
            // A class that declares no constructor has its base's.
            if constructors.is_empty() && extends {
                let path = SlotPath::part("constructors").index(0);
                out.unknown(path, SlotClass::InferredType);
            }
            for (index, node) in constructors.into_iter().enumerate() {
                let path = SlotPath::part("constructors").index(index);
                reader.callable(node, &path, out);
                let access = child_of(node, "accessibility_modifier").map(|m| source.text_of(m));
                if let Some(access @ ("protected" | "private")) = access {
                    out.shape(path.then("access"), access);
                }
            }
            if entity.language_kind == "abstract-class" {
                out.modifiers(&root, &BTreeSet::from(["abstract".to_owned()]));
            }
            let hidden = entity
                .children
                .iter()
                .any(|&c| self.entities[c].access != Some(Access::All));
            out.text(
                SlotPath::part("private-fields"),
                SlotClass::Library,
                hidden.to_string(),
            );
        }
        // They have no order of their own.
        indexes.sort_by_cached_key(|node: &Node<'_>| {
            let key = node.child_by_field_name("index_type");
            key.map(|key| TypeText(reader.ty(key)).to_string())
        });
        for (slot, nodes) in [
            ("call-signatures", calls),
            ("construct-signatures", constructs),
            ("index-signatures", indexes),
        ] {
            for (index, node) in nodes.into_iter().enumerate() {
                reader.callable(node, &SlotPath::part(slot).index(index), out);
            }
        }
    }
}

/// The consumer paths of every member.
#[derive(Default)]
struct Found {
    count: usize,
    entities: BTreeMap<EntityId, BTreeSet<String>>,
    external: BTreeMap<EntityKey, BTreeSet<String>>,
    /// The paths of a value that is exported as a type only.
    type_only: BTreeSet<String>,
}

/// States which of a member's paths give a consumer its type and not its value.
fn mark_type_only(signature: &mut Signature, paths: &BTreeSet<String>, marked: &BTreeSet<String>) {
    for path in paths.intersection(marked) {
        let slot = SlotPath::part("type-only").element(path);
        signature.text(slot, SlotClass::Library, "true");
    }
}

impl Found {
    fn is_full(&self) -> bool {
        super::has_too_many_paths(self.count, self.entities.len() + self.external.len())
    }

    fn add(&mut self, id: EntityId, path: String) {
        self.count += 1;
        self.entities.entry(id).or_default().insert(path);
    }
}

/// The signatures of a function that a consumer sees: its overloads, or its only
/// declaration. The implementation of an overloaded function is not one.
fn overloads(nodes: Vec<Node<'_>>) -> Vec<Node<'_>> {
    let is_signature = |n: &Node<'_>| n.child_by_field_name("body").is_none();
    if nodes.iter().any(is_signature) {
        nodes.into_iter().filter(is_signature).collect()
    } else {
        nodes
    }
}

/// The modifiers that the declarations of a member write.
fn modifiers(nodes: &[(usize, Node<'_>)]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (_, node) in nodes {
        for word in ["abstract", "readonly", "static"] {
            if child_of(*node, word).is_some() {
                out.insert(word.to_owned());
            }
        }
        if node.kind() == "abstract_method_signature" {
            out.insert("abstract".to_owned());
        }
        if child_of(*node, "?").is_some() || node.kind() == "optional_parameter" {
            out.insert("optional".to_owned());
        }
    }
    out
}

/// The names that a variable's pattern binds: `a`, or the ones in `{ a, b: [c] }`.
fn bound_names(pattern: Node<'_>) -> Vec<Node<'_>> {
    match pattern.kind() {
        "identifier" | "shorthand_property_identifier_pattern" => vec![pattern],
        "pair_pattern" => pattern
            .child_by_field_name("value")
            .map(bound_names)
            .unwrap_or_default(),
        "assignment_pattern" | "object_assignment_pattern" => pattern
            .child_by_field_name("left")
            .map(bound_names)
            .unwrap_or_default(),
        _ => children(pattern)
            .into_iter()
            .flat_map(bound_names)
            .collect(),
    }
}

fn is_accessor(node: Node<'_>) -> bool {
    child_of(node, "get").is_some() || child_of(node, "set").is_some()
}

/// The `extends` and `implements` clauses of a class or an interface.
fn heritage(node: Node<'_>) -> Vec<Node<'_>> {
    children(node)
        .into_iter()
        .flat_map(|n| match n.kind() {
            "class_heritage" => children(n),
            "extends_type_clause" => vec![n],
            _ => Vec::new(),
        })
        .collect()
}

/// Which consumers can use a class member. `None` for a private one.
fn access(source: &Source<'_>, node: Node<'_>) -> Option<Access> {
    match child_of(node, "accessibility_modifier").map(|m| source.text_of(m)) {
        Some("private") => None,
        Some("protected") => Some(Access::Subtypes),
        _ => Some(Access::All),
    }
}

/// The module and the path of an `import("./module", options).A.B` type.
fn import_type(text: &str) -> Option<(String, Vec<String>)> {
    let rest = text.strip_prefix("import(")?.trim_start();
    let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let (specifier, rest) = rest[1..].split_once(quote)?;
    let (_, path) = rest.split_once(')')?;
    let path = path
        .split('.')
        .map(trimmed)
        .filter(|name| !name.is_empty())
        .collect();
    Some((specifier.to_owned(), path))
}

/// Every `import(...)` in a file, whose module the file's types can name.
fn import_types(text: &str) -> Vec<String> {
    text.match_indices("import(")
        .filter_map(|(at, _)| import_type(&text[at..]))
        .map(|(specifier, _)| specifier)
        .collect()
}

fn trimmed(text: &str) -> String {
    text.trim().to_owned()
}

/// A string literal's or a property name's text, without quotes.
fn unquoted(text: &str) -> String {
    values::string(text).unwrap_or_else(|| text.to_owned())
}
