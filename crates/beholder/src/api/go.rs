//! The public API of a Go module, from source.
//!
//! Go exports by spelling, so membership needs no import resolution. Types need the
//! package scope and each file's imports, a constant needs `iota` and exact
//! arithmetic, and a defined type needs the full type beneath it.

mod constants;
mod types;

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Node;

use super::source::{child_of, children, directory, is_flawed, Source, Sources};
use super::text::{NameRef, Term, TypeText};
use super::{
    Access, ApiMember, DistributionApi, DistributionKey, EntityKey, EntityKind, Gap, GapReason,
    Signature, SlotClass, SlotPath, SlotSegment,
};
use types::Scope;

/// A Go module, as its `go.mod` and the build command configure it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoModule {
    /// The module path, which starts every import path.
    pub path: String,
    /// The repository-relative directory of `go.mod`. Empty for the root.
    pub directory: String,
    /// The directories below it that are other modules.
    pub nested: BTreeSet<String>,
    /// Every build tag that is satisfied, with the operating system and the
    /// architecture ([`go_target_tags`]), and without release tags.
    pub tags: BTreeSet<String>,
    /// The minor version of the Go release, which satisfies `go1.1` to `go1.N`.
    pub release: u32,
    /// The distribution of each required module, by its module path.
    pub dependencies: BTreeMap<String, DistributionKey>,
}

impl GoModule {
    /// A module with no dependencies, built by the current release for
    /// `linux/amd64`.
    pub fn new(path: impl Into<String>, directory: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            directory: directory.into(),
            nested: BTreeSet::new(),
            tags: go_target_tags("linux", "amd64"),
            release: 27,
            dependencies: BTreeMap::new(),
        }
    }
}

const SYSTEMS: &[&str] = &[
    "aix",
    "android",
    "darwin",
    "dragonfly",
    "freebsd",
    "hurd",
    "illumos",
    "ios",
    "js",
    "linux",
    "nacl",
    "netbsd",
    "openbsd",
    "plan9",
    "solaris",
    "wasip1",
    "windows",
    "zos",
];
const ARCHITECTURES: &[&str] = &[
    "386", "amd64", "arm", "arm64", "loong64", "mips", "mips64", "mips64le", "mipsle", "ppc64",
    "ppc64le", "riscv64", "s390x", "wasm",
];

/// The build tags that a target sets, with the `gc` compiler and cgo.
pub fn go_target_tags(goos: &str, goarch: &str) -> BTreeSet<String> {
    let mut tags = BTreeSet::from([goos, goarch, "gc", "cgo"].map(str::to_owned));
    match goos {
        "android" => {
            tags.insert("linux".to_owned());
        }
        "illumos" => {
            tags.insert("solaris".to_owned());
        }
        "ios" => {
            tags.insert("darwin".to_owned());
        }
        _ => {}
    }
    if !matches!(goos, "js" | "nacl" | "plan9" | "wasip1" | "windows" | "zos") {
        tags.insert("unix".to_owned());
    }
    tags
}

type EntityId = usize;
type FileId = usize;
type PackageId = usize;

/// A package-level declaration, a field or a method.
struct Entity<'a> {
    package: PackageId,
    file: FileId,
    path: String,
    name: String,
    kind: EntityKind,
    language_kind: &'static str,
    node: Node<'a>,
    /// The type that a field or a method is part of.
    owner: Option<EntityId>,
    children: Vec<EntityId>,
    /// For a constant, its place in its declaration.
    constant: Option<constants::Place<'a>>,
}

struct Package {
    module: usize,
    path: String,
    /// The name in the package clause.
    name: String,
    names: BTreeMap<String, EntityId>,
}

struct File<'a> {
    source: &'a Source<'a>,
    package: PackageId,
    /// Import path by the name the file has for the package.
    imports: BTreeMap<String, String>,
    /// The paths of the packages whose names are in the file's scope.
    dots: Vec<String>,
}

struct Module<'a> {
    layout: &'a GoModule,
    distribution: String,
    version: Option<String>,
    gaps: RefCell<Vec<Gap>>,
}

struct World<'a> {
    modules: Vec<Module<'a>>,
    packages: Vec<Package>,
    files: Vec<File<'a>>,
    entities: Vec<Entity<'a>>,
    /// Packages by import path.
    by_path: BTreeMap<String, PackageId>,
    versioned: &'a BTreeSet<String>,
    ids: BTreeMap<EntityKey, EntityId>,
    /// The constants with a known value.
    constants: RefCell<BTreeMap<EntityId, constants::Constant>>,
    interfaces: OnceCell<Interfaces>,
}

/// The interfaces of a context that a type can implement.
#[derive(Default)]
struct Interfaces {
    all: Vec<(EntityId, Methods)>,
    /// Indexes into `all` by the first method that an interface needs, so that a type
    /// is held only against interfaces that share a method with it.
    by_method: BTreeMap<String, Vec<usize>>,
    /// The interfaces that need no method.
    empty: Vec<usize>,
}

pub(super) fn extract(
    sources: &Sources<'_>,
    modules: &[(DistributionKey, &GoModule)],
    versioned: &BTreeSet<String>,
) -> Vec<DistributionApi> {
    let world = World::build(sources, modules, versioned);
    let mut out: Vec<DistributionApi> = modules
        .iter()
        .enumerate()
        .map(|(index, (key, _))| {
            let members = world.members(index);
            let mut gaps = world.modules[index].gaps.borrow().clone();
            gaps.sort();
            gaps.dedup();
            DistributionApi {
                key: key.clone(),
                language: "go".to_owned(),
                members,
                gaps,
            }
        })
        .collect();
    super::expose(&mut out, &|key| {
        let &id = world.ids.get(key)?;
        let entity = &world.entities[id];
        let promoted = world.promoted(id);
        let mut parts = vec![(String::new(), world.signature(id))];
        parts.extend(
            entity
                .children
                .iter()
                .chain(&promoted)
                .filter(|&&c| is_exported(&world.entities[c].name))
                .map(|&c| (world.entities[c].name.clone(), world.signature(c))),
        );
        Some(parts)
    });
    out
}

pub(super) fn is_exported(name: &str) -> bool {
    name.chars().next().is_some_and(char::is_uppercase)
}

/// Whether an import path is under an `internal` directory.
fn is_internal(path: &str) -> bool {
    path.split('/').any(|element| element == "internal")
}

impl<'a> World<'a> {
    fn build(
        sources: &'a Sources<'a>,
        modules: &'a [(DistributionKey, &'a GoModule)],
        versioned: &'a BTreeSet<String>,
    ) -> Self {
        let mut world = Self {
            modules: modules
                .iter()
                .map(|(key, layout)| Module {
                    layout,
                    distribution: key.name.clone(),
                    version: versioned
                        .contains(&key.name)
                        .then(|| key.version.clone())
                        .flatten(),
                    gaps: RefCell::default(),
                })
                .collect(),
            packages: Vec::new(),
            files: Vec::new(),
            entities: Vec::new(),
            by_path: BTreeMap::new(),
            versioned,
            ids: BTreeMap::new(),
            constants: RefCell::default(),
            interfaces: OnceCell::new(),
        };
        let mut found = Vec::new();
        for index in 0..modules.len() {
            for source in sources.all().filter(|s| s.path.ends_with(".go")) {
                if let Some(path) = world.import_path(index, source) {
                    found.push((index, path, source));
                }
            }
        }
        // An analysis read back from a store has no source.
        for (index, module) in world.modules.iter().enumerate() {
            if !found.iter().any(|(of, ..)| *of == index) {
                world.gap(
                    index,
                    &module.layout.path,
                    GapReason::MissingSource,
                    "no Go file of the module",
                );
            }
        }
        // A method can be in a file before its type's, so types come first.
        let mut files = Vec::new();
        for (module, path, source) in found {
            files.extend(world.open_file(module, path, source));
        }
        for &(package, file) in &files {
            world.read_types(package, file);
        }
        for (package, file) in files {
            world.read_functions(package, file);
        }
        world.name_imports();
        world.ids = (0..world.entities.len())
            .rev()
            .map(|id| (world.key(id), id))
            .collect();
        world
    }

    /// The import path of the package a file is in, when the module builds it.
    fn import_path(&self, module: usize, source: &Source<'_>) -> Option<String> {
        let layout = self.modules[module].layout;
        let below = |parent: &str, path: &str| -> Option<String> {
            if parent.is_empty() {
                return Some(path.to_owned());
            }
            if path == parent {
                return Some(String::new());
            }
            path.strip_prefix(parent)?
                .strip_prefix('/')
                .map(str::to_owned)
        };
        let directory = directory(source.path);
        let relative = below(&layout.directory, directory)?;
        if layout.nested.iter().any(|n| below(n, directory).is_some()) {
            return None;
        }
        let ignored = |element: &str| {
            element.starts_with(['.', '_']) || element == "testdata" || element == "vendor"
        };
        if !relative.is_empty() && relative.split('/').any(ignored) {
            return None;
        }
        let name = source.path.rsplit('/').next()?;
        if name.starts_with(['.', '_']) || name.ends_with("_test.go") {
            return None;
        }
        if !self.is_built(layout, name, source.text) {
            return None;
        }
        Some(if relative.is_empty() {
            layout.path.clone()
        } else {
            format!("{}/{relative}", layout.path)
        })
    }

    /// Whether a file's name and its `//go:build` line select it.
    fn is_built(&self, layout: &GoModule, name: &str, text: &str) -> bool {
        let stem = name.trim_end_matches(".go");
        // What comes before the first `_` is a name and no constraint.
        let parts: Vec<&str> = stem.split('_').skip(1).collect();
        let selected = match parts.as_slice() {
            [.., system, architecture]
                if SYSTEMS.contains(system) && ARCHITECTURES.contains(architecture) =>
            {
                layout.tags.contains(*system) && layout.tags.contains(*architecture)
            }
            [.., last] if SYSTEMS.contains(last) || ARCHITECTURES.contains(last) => {
                layout.tags.contains(*last)
            }
            _ => true,
        };
        selected
            && build_constraint(text).is_none_or(|expression| {
                let mut tokens = build_tokens(expression).into_iter().peekable();
                build_or(&mut tokens, layout)
            })
    }

    fn module_of(&self, file: FileId) -> usize {
        self.packages[self.files[file].package].module
    }

    fn gap(&self, module: usize, container: &str, reason: GapReason, detail: &str) {
        self.modules[module].gaps.borrow_mut().push(Gap {
            container: container.to_owned(),
            reason,
            detail: detail.to_owned(),
        });
    }

    fn open_file(
        &mut self,
        module: usize,
        path: String,
        source: &'a Source<'a>,
    ) -> Option<(PackageId, FileId)> {
        let root = source.root()?;
        let name = child_of(root, "package_clause")
            .and_then(|clause| children(clause).first().copied())
            .map(|n| source.text_of(n).to_owned())?;
        if name == "documentation" {
            return None;
        }
        if root.has_error() {
            self.gap(module, &path, GapReason::ParseError, source.path);
        }
        let package = *self.by_path.entry(path.clone()).or_insert_with(|| {
            self.packages.push(Package {
                module,
                path,
                name,
                names: BTreeMap::new(),
            });
            self.packages.len() - 1
        });
        self.files.push(File {
            source,
            package,
            imports: BTreeMap::new(),
            dots: Vec::new(),
        });
        Some((package, self.files.len() - 1))
    }

    /// Reads a file's imports, once every package is known by name.
    fn name_imports(&mut self) {
        for file in 0..self.files.len() {
            let source = self.files[file].source;
            let Some(root) = source.root() else { continue };
            for spec in children(root)
                .into_iter()
                .filter(|n| n.kind() == "import_declaration")
                .flat_map(|n| descend(n, "import_spec"))
            {
                let Some(path) = spec.child_by_field_name("path") else {
                    continue;
                };
                let path = source.text_of(path).trim_matches(['"', '`']).to_owned();
                let name = match spec.child_by_field_name("name") {
                    Some(name) => source.text_of(name).to_owned(),
                    None => self
                        .by_path
                        .get(&path)
                        .map_or_else(|| default_name(&path), |&p| self.packages[p].name.clone()),
                };
                match name.as_str() {
                    "." => self.files[file].dots.push(path),
                    "_" => {}
                    _ => {
                        self.files[file].imports.insert(name, path);
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn declare(
        &mut self,
        package: PackageId,
        file: FileId,
        owner: Option<EntityId>,
        name: &str,
        kind: EntityKind,
        language_kind: &'static str,
        node: Node<'a>,
    ) -> EntityId {
        let parent = match owner {
            Some(owner) => self.entities[owner].path.clone(),
            None => self.packages[package].path.clone(),
        };
        let id = self.entities.len();
        self.entities.push(Entity {
            package,
            file,
            path: format!("{parent}.{name}"),
            name: name.to_owned(),
            kind,
            language_kind,
            node,
            owner,
            children: Vec::new(),
            constant: None,
        });
        match owner {
            Some(owner) => self.entities[owner].children.push(id),
            None if name != "_" => {
                self.packages[package].names.insert(name.to_owned(), id);
            }
            None => {}
        }
        id
    }

    /// Types, variables and constants.
    fn read_types(&mut self, package: PackageId, file: FileId) {
        let source = self.files[file].source;
        let Some(root) = source.root() else { return };
        for node in children(root) {
            match node.kind() {
                "type_declaration" => {
                    for spec in children(node) {
                        self.read_type(package, file, spec);
                    }
                }
                "var_declaration" => {
                    for spec in descend(node, "var_spec") {
                        for name in names(spec) {
                            self.declare(
                                package,
                                file,
                                None,
                                source.text_of(name),
                                EntityKind::Variable,
                                "var",
                                spec,
                            );
                        }
                    }
                }
                "const_declaration" => {
                    // A specification with no expressions repeats the one before it.
                    let mut last = None;
                    for (iota, spec) in descend(node, "const_spec").into_iter().enumerate() {
                        if spec.child_by_field_name("value").is_some() {
                            last = Some(spec);
                        }
                        let Some(expressions) = last else { continue };
                        for (index, name) in names(spec).into_iter().enumerate() {
                            let id = self.declare(
                                package,
                                file,
                                None,
                                source.text_of(name),
                                EntityKind::Constant,
                                "const",
                                spec,
                            );
                            self.entities[id].constant = Some(constants::Place {
                                specification: expressions,
                                index,
                                iota,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn read_type(&mut self, package: PackageId, file: FileId, spec: Node<'a>) {
        let source = self.files[file].source;
        let (Some(name), Some(ty)) = (
            spec.child_by_field_name("name"),
            spec.child_by_field_name("type"),
        ) else {
            return;
        };
        let name = source.text_of(name);
        let (kind, language_kind) = match (spec.kind(), ty.kind()) {
            ("type_alias", _) => (EntityKind::TypeAlias, "alias"),
            (_, "struct_type") => (EntityKind::Type, "struct"),
            (_, "interface_type") => (EntityKind::Type, "interface"),
            _ => (EntityKind::Type, "defined"),
        };
        let owner = self.declare(package, file, None, name, kind, language_kind, spec);
        if kind == EntityKind::TypeAlias {
            return;
        }
        match ty.kind() {
            "struct_type" => {
                for field in descend(ty, "field_declaration") {
                    let named = names(field);
                    if named.is_empty() {
                        if let Some(name) = field
                            .child_by_field_name("type")
                            .and_then(|t| embedded_name(source, t))
                        {
                            self.declare(
                                package,
                                file,
                                Some(owner),
                                &name,
                                EntityKind::Field,
                                "embedded",
                                field,
                            );
                        }
                    }
                    for name in named {
                        let name = source.text_of(name);
                        if name != "_" {
                            self.declare(
                                package,
                                file,
                                Some(owner),
                                name,
                                EntityKind::Field,
                                "field",
                                field,
                            );
                        }
                    }
                }
            }
            "interface_type" => {
                for method in children(ty)
                    .into_iter()
                    .filter(|n| n.kind() == "method_elem")
                {
                    if let Some(name) = method.child_by_field_name("name") {
                        self.declare(
                            package,
                            file,
                            Some(owner),
                            source.text_of(name),
                            EntityKind::Callable,
                            "interface-method",
                            method,
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn read_functions(&mut self, package: PackageId, file: FileId) {
        let source = self.files[file].source;
        let Some(root) = source.root() else { return };
        for node in children(root) {
            let Some(name) = node.child_by_field_name("name") else {
                continue;
            };
            let name = source.text_of(name);
            match node.kind() {
                "function_declaration" if name != "init" => {
                    self.declare(
                        package,
                        file,
                        None,
                        name,
                        EntityKind::Callable,
                        "func",
                        node,
                    );
                }
                "method_declaration" => {
                    let Some(receiver) = receiver_type(node) else {
                        continue;
                    };
                    let kind = if receiver.kind() == "pointer_type" {
                        "pointer-method"
                    } else {
                        "method"
                    };
                    let owner = embedded_name(source, receiver)
                        .and_then(|n| self.packages[package].names.get(&n).copied());
                    if let Some(owner) = owner {
                        self.declare(
                            package,
                            file,
                            Some(owner),
                            name,
                            EntityKind::Callable,
                            kind,
                            node,
                        );
                    }
                }
                _ => {}
            }
        }
    }

    fn key(&self, id: EntityId) -> EntityKey {
        let entity = &self.entities[id];
        let module = &self.modules[self.packages[entity.package].module];
        EntityKey {
            distribution: module.distribution.clone(),
            version: module.version.clone(),
            path: entity.path.clone(),
            kind: entity.kind,
        }
    }

    /// The key of a declaration in a package whose source is not in the analysis.
    fn external_key(&self, module: usize, package: &str, name: &str) -> EntityKey {
        let dependency = self.modules[module]
            .layout
            .dependencies
            .iter()
            .filter(|(path, _)| {
                package
                    .strip_prefix(path.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
            .max_by_key(|(path, _)| path.len())
            .map(|(_, key)| key);
        // A standard library path has no dot in its first element.
        let standard = !package.split('/').next().unwrap_or("").contains('.');
        EntityKey {
            distribution: match dependency {
                Some(key) => key.name.clone(),
                None if package == "C" => "cgo".to_owned(),
                None if standard => "std".to_owned(),
                None => package.to_owned(),
            },
            version: dependency
                .filter(|key| self.versioned.contains(&key.name))
                .and_then(|key| key.version.clone()),
            path: format!("{package}.{name}"),
            kind: EntityKind::External,
        }
    }

    fn members(&self, module: usize) -> Vec<ApiMember> {
        let mut paths: BTreeMap<EntityId, BTreeSet<String>> = BTreeMap::new();
        let mut out = Vec::new();
        for (index, package) in self.packages.iter().enumerate() {
            if package.module != module || package.name == "main" || is_internal(&package.path) {
                continue;
            }
            out.push(ApiMember {
                entity: EntityKey {
                    distribution: self.modules[module].distribution.clone(),
                    version: self.modules[module].version.clone(),
                    path: package.path.clone(),
                    kind: EntityKind::Module,
                },
                kind: EntityKind::Module,
                paths: vec![package.path.clone()],
                access: Access::All,
                signatures: vec![{
                    let mut signature = Signature::default();
                    signature.text(
                        SlotPath::part("package-name"),
                        SlotClass::Library,
                        package.name.clone(),
                    );
                    signature
                }],
            });
            for (&id, entity) in package
                .names
                .values()
                .map(|id| (id, &self.entities[*id]))
                .filter(|(_, e)| e.package == index && is_exported(&e.name))
            {
                paths.entry(id).or_default().insert(entity.path.clone());
                for &child in &entity.children {
                    let child_entity = &self.entities[child];
                    if is_exported(&child_entity.name) {
                        paths
                            .entry(child)
                            .or_default()
                            .insert(child_entity.path.clone());
                    }
                }
                for promoted in self.promoted(id) {
                    let name = &self.entities[promoted].name;
                    if is_exported(name) {
                        paths
                            .entry(promoted)
                            .or_default()
                            .insert(format!("{}.{name}", entity.path));
                    }
                }
            }
        }
        out.extend(paths.into_iter().map(|(id, paths)| {
            let key = self.key(id);
            // A member that another module declares has its signature there.
            let own = self.packages[self.entities[id].package].module == module;
            ApiMember {
                kind: key.kind,
                entity: key,
                paths: paths.into_iter().collect(),
                access: Access::All,
                signatures: own.then(|| self.signature(id)).into_iter().collect(),
            }
        }));
        out.sort_by(|a, b| a.entity.cmp(&b.entity));
        out
    }

    /// The type a type expression names, below pointers, type arguments and aliases.
    fn named_type(&self, file: FileId, node: Node<'a>) -> Named {
        let mut file = file;
        let mut node = node;
        for _ in 0..16 {
            let source = self.files[file].source;
            match node.kind() {
                "pointer_type" | "parenthesized_type" | "type_elem" => {
                    match children(node).first() {
                        Some(inner) => node = *inner,
                        None => return Named::Other,
                    }
                }
                "generic_type" => match node.child_by_field_name("type") {
                    Some(inner) => node = inner,
                    None => return Named::Other,
                },
                "type_identifier" | "qualified_type" => match self.find(file, source, node) {
                    Found::Entity(id) if self.entities[id].kind == EntityKind::TypeAlias => {
                        file = self.entities[id].file;
                        match self.entities[id].node.child_by_field_name("type") {
                            Some(target) => node = target,
                            None => return Named::Other,
                        }
                    }
                    Found::Entity(id) => return Named::Entity(id),
                    Found::External(package, name) => return Named::External(package, name),
                    Found::Predeclared(name) => return Named::Predeclared(name),
                    Found::Nothing => return Named::Other,
                },
                _ => return Named::Other,
            }
        }
        Named::Other
    }

    /// What a type name in a file denotes.
    fn find(&self, file: FileId, source: &Source<'_>, node: Node<'_>) -> Found {
        if node.kind() == "qualified_type" {
            let (Some(package), Some(name)) = (
                node.child_by_field_name("package"),
                node.child_by_field_name("name"),
            ) else {
                return Found::Nothing;
            };
            return self.find_in(file, source.text_of(package), source.text_of(name));
        }
        self.find_name(file, source.text_of(node))
    }

    fn find_name(&self, file: FileId, name: &str) -> Found {
        let package = &self.packages[self.files[file].package];
        if let Some(&id) = package.names.get(name) {
            return Found::Entity(id);
        }
        for dot in &self.files[file].dots {
            if let Some(&package) = self.by_path.get(dot) {
                if let Some(&id) = self.packages[package].names.get(name) {
                    if is_exported(name) {
                        return Found::Entity(id);
                    }
                }
            }
        }
        match types::predeclared(name) {
            Some(name) => Found::Predeclared(name),
            None => Found::Nothing,
        }
    }

    /// An exported name of an imported package.
    fn find_in(&self, file: FileId, package: &str, name: &str) -> Found {
        let Some(path) = self.files[file].imports.get(package) else {
            return Found::Nothing;
        };
        match self.by_path.get(path) {
            Some(&package) => match self.packages[package].names.get(name) {
                Some(&id) => Found::Entity(id),
                None => Found::Nothing,
            },
            None => Found::External(path.clone(), name.to_owned()),
        }
    }

    /// The fields and methods that embedding adds to a struct. The shallowest of one
    /// name wins, and two at one depth leave neither.
    fn promoted(&self, id: EntityId) -> Vec<EntityId> {
        let mut out = Vec::new();
        let mut taken: BTreeSet<&str> = self.entities[id]
            .children
            .iter()
            .map(|&c| self.entities[c].name.as_str())
            .collect();
        let mut seen = BTreeSet::from([id]);
        let mut level = vec![id];
        while !level.is_empty() {
            let mut next = Vec::new();
            for &owner in &level {
                for &field in &self.entities[owner].children {
                    let entity = &self.entities[field];
                    if entity.language_kind != "embedded" {
                        continue;
                    }
                    let Some(ty) = entity.node.child_by_field_name("type") else {
                        continue;
                    };
                    match self.named_type(entity.file, ty) {
                        Named::Entity(embedded) => {
                            if seen.insert(embedded) {
                                next.push(embedded);
                            }
                        }
                        Named::External(package, name) => self.gap(
                            self.packages[self.entities[id].package].module,
                            &self.entities[id].path,
                            GapReason::ExternalNames,
                            &format!("{package}.{name}"),
                        ),
                        // The method `Error` has no declaration to list.
                        Named::Predeclared("error") => self.gap(
                            self.packages[self.entities[id].package].module,
                            &self.entities[id].path,
                            GapReason::ExternalNames,
                            "error",
                        ),
                        _ => {}
                    }
                }
            }
            let mut found: BTreeMap<&str, Vec<EntityId>> = BTreeMap::new();
            for &embedded in &next {
                for &child in &self.entities[embedded].children {
                    found
                        .entry(&self.entities[child].name)
                        .or_default()
                        .push(child);
                }
            }
            for (name, ids) in found {
                if taken.insert(name) && ids.len() == 1 {
                    out.push(ids[0]);
                }
            }
            level = next;
        }
        out
    }

    fn signature(&self, id: EntityId) -> Signature {
        let entity = &self.entities[id];
        let node = entity.node;
        let mut out = Signature::default();
        out.text(
            SlotPath::part("language-kind"),
            SlotClass::Library,
            match entity.language_kind {
                // An embedded field differs by what it promotes, which membership
                // states, and a type by what is beneath it.
                "embedded" => "field",
                "pointer-method" => "method",
                "struct" | "interface" => "defined",
                kind => kind,
            },
        );
        let mut scope = Scope::new(self, entity.file);
        let root = SlotPath::default();
        match entity.language_kind {
            "func" | "interface-method" | "method" | "pointer-method" => {
                if let Some(owner) = entity
                    .owner
                    .filter(|_| entity.language_kind == "interface-method")
                {
                    scope.bind(self.entities[owner].node, "impl");
                }
                if let Some(receiver) = receiver_type(node) {
                    scope.bind_receiver(receiver);
                    out.typed(
                        SlotPath::part("receiver"),
                        SlotClass::DeclaredType,
                        scope.ty(receiver),
                    );
                }
                scope.bind(node, "item");
                scope.type_parameters(node, &root, &mut out);
                for (index, (name, ty)) in node
                    .child_by_field_name("parameters")
                    .map(|p| scope.parameters(p))
                    .unwrap_or_default()
                    .into_iter()
                    .enumerate()
                {
                    let path = SlotPath::part("parameters").index(index);
                    if let Some(name) = name {
                        out.shape(path.then("name"), name);
                    }
                    out.typed(path.then("type"), SlotClass::DeclaredType, ty);
                }
                if let Some(result) = node.child_by_field_name("result") {
                    out.typed(
                        SlotPath::part("returns"),
                        SlotClass::DeclaredType,
                        scope.result(result),
                    );
                }
            }
            "struct" | "interface" | "defined" => {
                scope.bind(node, "item");
                scope.type_parameters(node, &root, &mut out);
                self.bases(id, &scope, &mut out);
                match self.underlying(id, 0) {
                    Some(term) => {
                        out.typed(SlotPath::part("underlying"), SlotClass::DeclaredType, term)
                    }
                    None => out.unknown(SlotPath::part("underlying"), SlotClass::DeclaredType),
                }
            }
            "alias" => {
                scope.bind(node, "item");
                scope.type_parameters(node, &root, &mut out);
                if let Some(ty) = node.child_by_field_name("type") {
                    out.typed(
                        SlotPath::part("type"),
                        SlotClass::DeclaredType,
                        scope.ty(ty),
                    );
                }
            }
            "field" | "embedded" => {
                if let Some(owner) = entity.owner {
                    scope.bind(self.entities[owner].node, "impl");
                }
                if let Some(ty) = node.child_by_field_name("type") {
                    out.typed(
                        SlotPath::part("type"),
                        SlotClass::DeclaredType,
                        types::field_type(&scope, node, ty),
                    );
                }
                if let Some(tag) = node.child_by_field_name("tag") {
                    if let Some(tag) = constants::string(scope.source().text_of(tag)) {
                        out.shape(SlotPath::part("tag"), constants::json(&tag));
                    }
                }
            }
            "var" => match node.child_by_field_name("type") {
                Some(ty) => out.typed(
                    SlotPath::part("type"),
                    SlotClass::DeclaredType,
                    scope.ty(ty),
                ),
                None => out.unknown(SlotPath::part("type"), SlotClass::InferredType),
            },
            "const" => match constants::constant(self, id, 0) {
                Some(constant) => {
                    out.typed(
                        SlotPath::part("type"),
                        SlotClass::DeclaredType,
                        constant.type_term(),
                    );
                    match constant.value() {
                        Some(value) => {
                            out.text(SlotPath::part("value"), SlotClass::Value, value);
                        }
                        None => out.unknown(SlotPath::part("value"), SlotClass::Value),
                    }
                }
                None => {
                    let declared = entity
                        .constant
                        .as_ref()
                        .and_then(|p| p.specification.child_by_field_name("type"));
                    match declared {
                        Some(ty) => out.typed(
                            SlotPath::part("type"),
                            SlotClass::DeclaredType,
                            scope.ty(ty),
                        ),
                        None => out.unknown(SlotPath::part("type"), SlotClass::DeclaredType),
                    }
                    out.unknown(SlotPath::part("value"), SlotClass::Value);
                }
            },
            _ => {}
        }
        if is_flawed(node) {
            out.forget();
        }
        out
    }

    /// The full type beneath a defined type. `None` when it is a type of a package
    /// whose source is not in the analysis.
    fn underlying(&self, id: EntityId, depth: usize) -> Option<Term> {
        let entity = &self.entities[id];
        let ty = entity.node.child_by_field_name("type")?;
        let mut scope = Scope::new(self, entity.file);
        scope.bind(entity.node, "item");
        self.beneath(&scope, entity.file, ty, depth)
    }

    fn beneath(
        &self,
        scope: &Scope<'_, 'a>,
        file: FileId,
        ty: Node<'a>,
        depth: usize,
    ) -> Option<Term> {
        if depth > 16 {
            return None;
        }
        let head = match ty.kind() {
            "generic_type" => ty.child_by_field_name("type")?,
            "parenthesized_type" => {
                return self.beneath(scope, file, *children(ty).first()?, depth + 1)
            }
            _ => ty,
        };
        if !matches!(head.kind(), "type_identifier" | "qualified_type") {
            return Some(scope.ty(ty));
        }
        match self.find(file, self.files[file].source, head) {
            Found::Entity(id) => {
                let entity = &self.entities[id];
                let term = if entity.kind == EntityKind::TypeAlias {
                    let mut inner = Scope::new(self, entity.file);
                    inner.bind(entity.node, "item");
                    let target = entity.node.child_by_field_name("type")?;
                    self.beneath(&inner, entity.file, target, depth + 1)?
                } else {
                    self.underlying(id, depth + 1)?
                };
                let arguments: Vec<Term> = ty
                    .child_by_field_name("type_arguments")
                    .into_iter()
                    .flat_map(children)
                    .map(|a| scope.ty(a))
                    .collect();
                Some(types::substitute(term, &arguments))
            }
            Found::Predeclared("error") => Some(Term::text("interface { Error() string }")),
            Found::Predeclared(_) => Some(scope.ty(ty)),
            Found::External(..) | Found::Nothing => None,
        }
    }

    /// The interfaces of the context that a type embeds or implements.
    fn bases(&self, id: EntityId, scope: &Scope<'_, 'a>, out: &mut Signature) {
        let entity = &self.entities[id];
        let path = |term: &Term| {
            SlotPath::part("bases")
                .push(SlotSegment::Base {
                    base: TypeText(term.clone()),
                    self_type: None,
                })
                .then("type")
        };
        if entity.language_kind == "interface" {
            let Some(ty) = entity.node.child_by_field_name("type") else {
                return;
            };
            for element in children(ty).into_iter().filter(|n| n.kind() == "type_elem") {
                let parts = children(element);
                let [only] = parts.as_slice() else { continue };
                let is_interface = match self.named_type(entity.file, *only) {
                    Named::Entity(base) => self.entities[base].language_kind == "interface",
                    Named::External(..) => true,
                    Named::Predeclared(name) => matches!(name, "error" | "comparable"),
                    Named::Other => false,
                };
                if is_interface {
                    let term = scope.ty(*only);
                    out.typed(path(&term), SlotClass::DeclaredType, term);
                }
            }
            return;
        }
        let methods = self.methods(id);
        let interfaces = self.interfaces();
        let mut candidates: Vec<usize> = methods
            .methods
            .keys()
            .filter_map(|name| interfaces.by_method.get(name))
            .flatten()
            .chain(&interfaces.empty)
            .copied()
            .collect();
        candidates.sort_unstable();
        for candidate in candidates {
            let (other, needed) = &interfaces.all[candidate];
            let other = *other;
            let interface = &self.entities[other];
            let same_package = interface.package == entity.package;
            let has = |name: &str| {
                methods
                    .methods
                    .get(name)
                    .filter(|_| same_package || is_exported(name))
            };
            if !needed.methods.keys().all(|name| has(name).is_some()) {
                continue;
            }
            let term = Term::Name(NameRef::Entity {
                key: self.key(other),
                canonical: true,
                value: None,
            });
            let generic = [entity, interface]
                .iter()
                .any(|e| e.node.child_by_field_name("type_parameters").is_some());
            if needed.incomplete || generic {
                // The names agree, and what decides is not in the analysis.
                if !needed.methods.is_empty() {
                    out.unknown(path(&term), SlotClass::DeclaredType);
                }
            } else {
                let mut unequal = needed
                    .methods
                    .iter()
                    .filter_map(|(name, needed)| has(name).map(|own| (own, needed)))
                    .filter(|(own, needed)| own != needed)
                    .peekable();
                if unequal.peek().is_none() {
                    out.typed(path(&term), SlotClass::DeclaredType, term.clone());
                } else if unequal.all(|(own, needed)| self.has_alias(own) || self.has_alias(needed))
                {
                    out.unknown(path(&term), SlotClass::DeclaredType);
                }
            }
        }
    }

    fn interfaces(&self) -> &Interfaces {
        self.interfaces.get_or_init(|| {
            let mut out = Interfaces::default();
            for (id, entity) in self.entities.iter().enumerate() {
                if entity.language_kind != "interface" {
                    continue;
                }
                let Some(needed) = self.interface_methods(id, 0) else {
                    continue;
                };
                let index = out.all.len();
                match needed.methods.keys().next() {
                    Some(name) => out.by_method.entry(name.clone()).or_default().push(index),
                    None => out.empty.push(index),
                }
                out.all.push((id, needed));
            }
            out
        })
    }

    /// The method set of a pointer to a type.
    fn methods(&self, id: EntityId) -> Methods {
        let mut out = Methods::default();
        let own = self.entities[id].children.iter().copied();
        for method in own.chain(self.promoted(id)) {
            let entity = &self.entities[method];
            if entity.kind == EntityKind::Callable {
                out.methods
                    .insert(entity.name.clone(), self.method_type(method));
            }
        }
        out
    }

    /// The methods an interface needs. `None` for an interface that is a constraint.
    fn interface_methods(&self, id: EntityId, depth: usize) -> Option<Methods> {
        let entity = &self.entities[id];
        let mut out = Methods::default();
        for &method in &entity.children {
            out.methods
                .insert(self.entities[method].name.clone(), self.method_type(method));
        }
        let ty = entity.node.child_by_field_name("type")?;
        for element in children(ty).into_iter().filter(|n| n.kind() == "type_elem") {
            let parts = children(element);
            let [only] = parts.as_slice() else {
                return None;
            };
            match self.named_type(entity.file, *only) {
                Named::Entity(base)
                    if self.entities[base].language_kind == "interface" && depth < 16 =>
                {
                    let inherited = self.interface_methods(base, depth + 1)?;
                    out.methods.extend(inherited.methods);
                    out.incomplete |= inherited.incomplete;
                }
                Named::External(..) => out.incomplete = true,
                Named::Predeclared("error") => {
                    out.methods
                        .insert("Error".to_owned(), Term::text("() string"));
                }
                Named::Predeclared("any") => {}
                _ => return None,
            }
        }
        Some(out)
    }

    /// A type with each alias replaced by what it names. A generic alias stays.
    fn without_aliases(&self, term: Term, depth: usize) -> Term {
        match term {
            Term::Name(NameRef::Entity { ref key, .. })
                if key.kind == EntityKind::TypeAlias && depth < 16 =>
            {
                let target = self.ids.get(key).and_then(|&id| {
                    let entity = &self.entities[id];
                    let is_generic = entity.node.child_by_field_name("type_parameters").is_some();
                    let ty = entity.node.child_by_field_name("type")?;
                    (!is_generic).then(|| Scope::new(self, entity.file).ty(ty))
                });
                match target {
                    Some(target) => self.without_aliases(target, depth + 1),
                    None => term,
                }
            }
            Term::Sequence(items) => Term::Sequence(
                items
                    .into_iter()
                    .map(|item| self.without_aliases(item, depth))
                    .collect(),
            ),
            Term::Set {
                separator,
                mut items,
            } => {
                for item in &mut items {
                    let inner = std::mem::replace(&mut item.term, Term::text(""));
                    item.term = self.without_aliases(inner, depth);
                }
                Term::Set { separator, items }
            }
            term => term,
        }
    }

    /// Whether a type names an alias that [`Self::without_aliases`] leaves.
    fn has_alias(&self, term: &Term) -> bool {
        term.names().into_iter().any(
            |name| matches!(name, NameRef::Entity { key, .. } if key.kind == EntityKind::TypeAlias),
        )
    }

    /// A method's type as an interface compares it.
    fn method_type(&self, id: EntityId) -> Term {
        let entity = &self.entities[id];
        let mut scope = Scope::new(self, entity.file);
        if let Some(receiver) = receiver_type(entity.node) {
            scope.bind_receiver(receiver);
        }
        self.without_aliases(scope.function_type(entity.node), 0)
    }
}

#[derive(Default)]
struct Methods {
    methods: BTreeMap<String, Term>,
    /// Whether an interface of a package that is not in the analysis adds methods.
    incomplete: bool,
}

/// What a name denotes.
enum Found {
    Entity(EntityId),
    /// An import path and a name in it.
    External(String, String),
    Predeclared(&'static str),
    Nothing,
}

enum Named {
    Entity(EntityId),
    External(String, String),
    Predeclared(&'static str),
    Other,
}

/// The nodes of a kind below a declaration, through its lists.
fn descend<'t>(node: Node<'t>, kind: &str) -> Vec<Node<'t>> {
    let mut out = Vec::new();
    for child in children(node) {
        if child.kind() == kind {
            out.push(child);
        } else if child.kind().ends_with("_list") {
            out.extend(descend(child, kind));
        }
    }
    out
}

/// The names a specification declares.
fn names<'t>(node: Node<'t>) -> Vec<Node<'t>> {
    let mut cursor = node.walk();
    node.children_by_field_name("name", &mut cursor)
        .filter(|n| n.is_named())
        .collect()
}

fn receiver_type(method: Node<'_>) -> Option<Node<'_>> {
    let list = method.child_by_field_name("receiver")?;
    let mut ty = children(list).first()?.child_by_field_name("type")?;
    while ty.kind() == "parenthesized_type" {
        ty = *children(ty).first()?;
    }
    Some(ty)
}

/// The name of an embedded field: its type's name with no package, pointer or
/// arguments.
fn embedded_name(source: &Source<'_>, node: Node<'_>) -> Option<String> {
    match node.kind() {
        "type_identifier" => Some(source.text_of(node).to_owned()),
        "qualified_type" => embedded_name(source, node.child_by_field_name("name")?),
        "generic_type" => embedded_name(source, node.child_by_field_name("type")?),
        "pointer_type" | "parenthesized_type" => embedded_name(source, *children(node).first()?),
        _ => None,
    }
}

/// The name of a package that is not in the analysis, by the convention that it is
/// the last element of its path, without a major version.
fn default_name(path: &str) -> String {
    let mut elements = path.rsplit('/');
    let last = elements.next().unwrap_or(path);
    let is_version = last
        .strip_prefix('v')
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    let name = if is_version {
        elements.next().unwrap_or(last)
    } else {
        last
    };
    // `gopkg.in/yaml.v3` is `yaml`, and `go-cmp` style names vary.
    let name = name.split_once(".v").map_or(name, |(name, _)| name);
    name.trim_start_matches("go-").to_owned()
}

/// The expression of a file's `//go:build` line. Only blank lines and comments can come
/// before it.
fn build_constraint(text: &str) -> Option<&str> {
    let mut in_block = false;
    for line in text.lines() {
        let mut rest = line.trim();
        if !in_block {
            if let Some(expression) = rest.strip_prefix("//go:build ") {
                return Some(expression);
            }
        }
        while !rest.is_empty() {
            if in_block {
                let Some((_, after)) = rest.split_once("*/") else {
                    break;
                };
                in_block = false;
                rest = after.trim_start();
            } else if rest.starts_with("//") {
                break;
            } else {
                rest = rest.strip_prefix("/*")?;
                in_block = true;
            }
        }
    }
    None
}

type BuildTokens = std::iter::Peekable<std::vec::IntoIter<String>>;

fn build_tokens(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut word = String::new();
    for c in text.chars() {
        if c.is_alphanumeric() || c == '_' || c == '.' {
            word.push(c);
            continue;
        }
        if !word.is_empty() {
            out.push(std::mem::take(&mut word));
        }
        if !c.is_whitespace() {
            out.push(c.to_string());
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

fn build_or(tokens: &mut BuildTokens, layout: &GoModule) -> bool {
    let mut value = build_and(tokens, layout);
    while tokens.next_if(|t| t == "|").is_some() {
        tokens.next();
        value |= build_and(tokens, layout);
    }
    value
}

fn build_and(tokens: &mut BuildTokens, layout: &GoModule) -> bool {
    let mut value = build_not(tokens, layout);
    while tokens.next_if(|t| t == "&").is_some() {
        tokens.next();
        value &= build_not(tokens, layout);
    }
    value
}

fn build_not(tokens: &mut BuildTokens, layout: &GoModule) -> bool {
    match tokens.next().as_deref() {
        Some("!") => !build_not(tokens, layout),
        Some("(") => {
            let value = build_or(tokens, layout);
            tokens.next();
            value
        }
        Some(tag) => match tag.strip_prefix("go1.").and_then(|n| n.parse::<u32>().ok()) {
            Some(minor) => minor <= layout.release,
            None => layout.tags.contains(tag),
        },
        None => false,
    }
}
