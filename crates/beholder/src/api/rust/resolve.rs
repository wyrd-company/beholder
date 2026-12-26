//! Name resolution: what a path in a module denotes.

use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Node;

use super::model::{EntityId, Implementation, Import, ModuleId, Visibility, World};
use super::{standard, types, Edition};
use crate::api::source::children;
use crate::api::{EntityKind, GapReason};

/// The namespaces that separate a type, a function and a macro of one name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(super) enum Namespace {
    #[default]
    Type,
    Value,
    Macro,
}

const NAMESPACES: [Namespace; 3] = [Namespace::Type, Namespace::Value, Namespace::Macro];

/// What a path denotes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Target {
    Entity(EntityId),
    /// An item of a crate whose source is not in the analysis.
    External {
        path: String,
        canonical: bool,
    },
    Primitive(String),
}

pub(super) const PRIMITIVES: &[&str] = &[
    "bool", "char", "f128", "f16", "f32", "f64", "i128", "i16", "i32", "i64", "i8", "isize", "str",
    "u128", "u16", "u32", "u64", "u8", "usize",
];

/// How many lookups can wait for each other. A name that needs more stays unresolved.
const MAX_DEPTH: usize = 128;

/// One lookup, by the module that asks.
type Lookup = (ModuleId, Namespace, String, ModuleId);

/// The lookups of one question.
#[derive(Default)]
struct Search {
    /// The ones in progress, so that an import that leads to itself ends.
    active: Vec<Lookup>,
    /// The answers. Wildcards that lead to each other reach one module on many ways,
    /// and each way has the same answer.
    known: BTreeMap<Lookup, Option<Target>>,
}

/// The names that a module exports.
#[derive(Default)]
struct Exports {
    names: BTreeMap<String, BTreeSet<Target>>,
    /// The names, by namespace, that a wildcard does not add.
    explicit: BTreeSet<(Namespace, String)>,
    /// The modules whose names a wildcard adds.
    wildcards: Vec<ModuleId>,
}

impl World<'_> {
    /// What a path written in a module denotes.
    pub fn resolve(
        &self,
        module: ModuleId,
        path: &[String],
        namespace: Namespace,
    ) -> Option<Target> {
        let key = (module, path.to_vec(), namespace);
        if let Some(known) = self.resolved.borrow().get(&key) {
            return known.clone();
        }
        let found = self.resolve_path(module, path, namespace, false, &mut Search::default());
        self.resolved.borrow_mut().insert(key, found.clone());
        found
    }

    fn resolve_path(
        &self,
        module: ModuleId,
        path: &[String],
        namespace: Namespace,
        import: bool,
        search: &mut Search,
    ) -> Option<Target> {
        let crate_index = self.modules[module].crate_index;
        let edition = self.crates[crate_index].layout.edition;
        let last = path.len().checked_sub(1)?;
        let at = |index: usize| {
            if index == last {
                namespace
            } else {
                Namespace::Type
            }
        };

        let mut index = 0;
        // Before 2018 an import's path starts at the crate root.
        let mut relative = import && edition == Edition::E2015;
        let mut target = None;
        match path[0].as_str() {
            "" => {
                index = 1;
                relative = edition == Edition::E2015;
                if !relative {
                    target = self.external_crate(crate_index, path.get(1)?);
                    index = 2;
                }
            }
            "crate" | "$crate" => {
                relative = false;
                index = 1;
                target = self.crates[crate_index].root.map(Target::Entity);
            }
            "self" => {
                relative = false;
                index = 1;
                target = Some(Target::Entity(self.modules[module].entity));
            }
            "super" => {
                relative = false;
                let mut at = module;
                while path.get(index).is_some_and(|s| s == "super") {
                    at = self.modules[at].parent?;
                    index += 1;
                }
                target = Some(Target::Entity(self.modules[at].entity));
            }
            _ => {}
        }
        if relative {
            let root = self.entities[self.crates[crate_index].root?].module;
            let name = path.get(index)?;
            target = self
                .in_module(root, name, at(index), module, search)
                .or_else(|| self.external_crate(crate_index, name));
            index += 1;
        } else if index == 0 {
            // An import that names a crate needs no other module's wildcards. A
            // wildcard that adds the same name would be an error.
            target = (import && last > 0 && !self.declares(module, &path[0]))
                .then(|| self.external_crate(crate_index, &path[0]))
                .flatten()
                .or_else(|| self.lexical(module, &path[0], at(0), search));
            index = 1;
        }

        let mut target = target?;
        for (index, name) in path.iter().enumerate().skip(index) {
            target = self.step(&target, name, at(index), module, search)?;
        }
        Some(target)
    }

    /// Whether a module declares or imports a name by itself.
    fn declares(&self, module: ModuleId, name: &str) -> bool {
        let scope = &self.modules[module];
        scope.imports.iter().any(|import| import.name == name)
            || scope
                .items
                .contains_key(&(Namespace::Type, name.to_owned()))
    }

    /// A name with no path before it.
    fn lexical(
        &self,
        module: ModuleId,
        name: &str,
        namespace: Namespace,
        search: &mut Search,
    ) -> Option<Target> {
        if let Some(found) = self.in_module(module, name, namespace, module, search) {
            return Some(found);
        }
        let crate_index = self.modules[module].crate_index;
        if namespace == Namespace::Type {
            if let Some(found) = self.external_crate(crate_index, name) {
                return Some(found);
            }
        }
        let edition = self.crates[crate_index].layout.edition.year();
        if let Some(path) = standard::prelude(name, edition) {
            return Some(Target::External {
                path,
                canonical: !self.has_external_glob(module),
            });
        }
        (namespace == Namespace::Type && PRIMITIVES.contains(&name))
            .then(|| Target::Primitive(name.to_owned()))
    }

    /// Whether a wildcard brings names into a module that the library cannot list,
    /// so that a prelude name can be another one.
    fn has_external_glob(&self, module: ModuleId) -> bool {
        self.modules[module].globs.iter().any(|glob| {
            matches!(
                self.resolve_path(module, &glob.path, Namespace::Type, true, &mut Search::default()),
                Some(Target::External { path, .. })
                    if !standard::CRATES.contains(&path.split("::").next().unwrap_or(""))
            )
        })
    }

    /// A crate by the name another crate has for it.
    fn external_crate(&self, from: usize, name: &str) -> Option<Target> {
        let krate = &self.crates[from];
        // A crate that also builds inside the standard library lists `core` as a
        // dependency, and it is still `core`.
        if standard::CRATES.contains(&name) {
            return Some(Target::External {
                path: name.to_owned(),
                canonical: true,
            });
        }
        if let Some(dependency) = krate.layout.dependencies.get(name) {
            if let Some(&index) = self.by_distribution.get(dependency) {
                if let Some(root) = self.crates[index].root {
                    return Some(Target::Entity(root));
                }
            }
            return Some(Target::External {
                path: name.to_owned(),
                canonical: true,
            });
        }
        // `extern crate a as b;` in the crate root names the crate everywhere.
        let root = self.entities[krate.root?].module;
        let renamed = self.modules[root]
            .imports
            .iter()
            .find(|i| i.name == name && i.path.len() == 2 && i.path[0].is_empty())?;
        (renamed.path[1] != name)
            .then(|| self.external_crate(from, &renamed.path[1]))
            .flatten()
    }

    /// The item of a name inside what a path has reached.
    fn step(
        &self,
        target: &Target,
        name: &str,
        namespace: Namespace,
        from: ModuleId,
        search: &mut Search,
    ) -> Option<Target> {
        match target {
            Target::External { path, .. } => {
                let path = format!("{path}::{name}");
                let segments: Vec<String> = path.split("::").map(str::to_owned).collect();
                if standard::CRATES.contains(&segments[0].as_str()) {
                    // `std::u32::MAX` and `std::primitive::u32`.
                    if segments.len() == 3 && segments[1] == "primitive" {
                        return Some(Target::Primitive(name.to_owned()));
                    }
                    let (path, canonical) = standard::definition(&segments);
                    return Some(Target::External { path, canonical });
                }
                Some(Target::External {
                    path,
                    canonical: false,
                })
            }
            Target::Primitive(primitive) => Some(Target::External {
                path: format!("{primitive}::{name}"),
                canonical: true,
            }),
            Target::Entity(id) => {
                let entity = &self.entities[*id];
                if let Some(module) = entity.module_of_itself {
                    return self.in_module(module, name, namespace, from, search);
                }
                let owner = if entity.language_kind == "type" {
                    self.aliased(*id)?
                } else {
                    *id
                };
                self.entities[owner]
                    .children
                    .iter()
                    .copied()
                    .find(|&child| {
                        let child = &self.entities[child];
                        child.name == name && child.kind != EntityKind::Field
                    })
                    .map(Target::Entity)
            }
        }
    }

    /// A name that a module declares or imports, as code in `from` sees it.
    fn in_module(
        &self,
        module: ModuleId,
        name: &str,
        namespace: Namespace,
        from: ModuleId,
        search: &mut Search,
    ) -> Option<Target> {
        let key = (module, namespace, name.to_owned(), from);
        if search.active.contains(&key) || search.active.len() > MAX_DEPTH {
            return None;
        }
        if let Some(known) = search.known.get(&key) {
            return known.clone();
        }
        search.active.push(key.clone());
        let found = self.lookup(module, name, namespace, from, search);
        search.active.pop();
        search.known.insert(key, found.clone());
        found
    }

    fn lookup(
        &self,
        module: ModuleId,
        name: &str,
        namespace: Namespace,
        from: ModuleId,
        search: &mut Search,
    ) -> Option<Target> {
        let scope = &self.modules[module];
        if let Some(items) = scope.items.get(&(namespace, name.to_owned())) {
            return items.first().copied().map(Target::Entity);
        }
        for import in scope.imports.iter().filter(|i| i.name == name) {
            if let Some(found) = self.imported(module, import, namespace, search) {
                return Some(found);
            }
        }
        for (index, glob) in scope.globs.iter().enumerate() {
            let known = self.wildcards.borrow().get(&(module, index)).cloned();
            let target = known.or_else(|| {
                let found = self.resolve_path(module, &glob.path, Namespace::Type, true, search)?;
                self.wildcards
                    .borrow_mut()
                    .insert((module, index), found.clone());
                Some(found)
            });
            let Some(target) = target else {
                continue;
            };
            match &target {
                Target::Entity(id) => {
                    if let Some(source) = self.entities[*id].module_of_itself {
                        let found = self.in_module(source, name, namespace, from, search);
                        if found.is_some() && self.is_visible(source, name, namespace, from) {
                            return found;
                        }
                    } else if let Some(found) = self.step(&target, name, namespace, from, search) {
                        return Some(found);
                    }
                }
                Target::External { path, .. } => {
                    // The standard library's modules are known well enough to look
                    // a listed name up in them.
                    let segments: Vec<String> =
                        path.split("::").chain([name]).map(str::to_owned).collect();
                    if standard::CRATES.contains(&segments[0].as_str())
                        && standard::is_listed(&segments)
                    {
                        let (path, canonical) = standard::definition(&segments);
                        return Some(Target::External { path, canonical });
                    }
                }
                Target::Primitive(_) => {}
            }
        }
        None
    }

    /// Whether code in `from` can see a module's own binding of a name.
    fn is_visible(
        &self,
        module: ModuleId,
        name: &str,
        namespace: Namespace,
        from: ModuleId,
    ) -> bool {
        let mut at = Some(from);
        while let Some(inside) = at {
            if inside == module {
                return true;
            }
            at = self.modules[inside].parent;
        }
        let least = if self.modules[module].crate_index == self.modules[from].crate_index {
            Visibility::Restricted
        } else {
            Visibility::Public
        };
        let scope = &self.modules[module];
        if let Some(items) = scope.items.get(&(namespace, name.to_owned())) {
            return items
                .iter()
                .any(|&id| self.entities[id].visibility >= least);
        }
        let imports: Vec<&Import> = scope.imports.iter().filter(|i| i.name == name).collect();
        if !imports.is_empty() {
            return imports.iter().any(|i| i.visibility >= least);
        }
        scope.globs.iter().any(|g| g.visibility >= least)
    }

    fn imported(
        &self,
        module: ModuleId,
        import: &Import,
        namespace: Namespace,
        search: &mut Search,
    ) -> Option<Target> {
        self.resolve_path(module, &import.path, namespace, true, search)
    }

    /// Every name that a module exports to other crates, with what it denotes.
    pub fn exported_names(&self, module: ModuleId) -> BTreeMap<String, BTreeSet<Target>> {
        // Wildcards can lead to each other, so each module that they reach starts with
        // its own names and takes the others' until nothing changes.
        let mut reached: BTreeMap<ModuleId, Exports> = BTreeMap::new();
        let mut open = vec![module];
        while let Some(at) = open.pop() {
            if reached.contains_key(&at) {
                continue;
            }
            let exports = self.own_exports(at);
            open.extend(&exports.wildcards);
            reached.insert(at, exports);
        }
        loop {
            let mut additions: Vec<(ModuleId, String, Target)> = Vec::new();
            for (&at, exports) in &reached {
                for from in &exports.wildcards {
                    for (name, targets) in &reached[from].names {
                        for target in targets {
                            let hides = exports
                                .explicit
                                .contains(&(self.namespace(target), name.clone()));
                            let known = exports.names.get(name).is_some_and(|t| t.contains(target));
                            if !hides && !known {
                                additions.push((at, name.clone(), target.clone()));
                            }
                        }
                    }
                }
            }
            if additions.is_empty() {
                break;
            }
            for (at, name, target) in additions {
                if let Some(exports) = reached.get_mut(&at) {
                    exports.names.entry(name).or_default().insert(target);
                }
            }
        }
        let Some(mut exports) = reached.remove(&module) else {
            return BTreeMap::new();
        };
        // A name that two wildcards give two items is an error where it is used.
        for (name, targets) in &mut exports.names {
            for namespace in NAMESPACES {
                let is_wildcard = !exports.explicit.contains(&(namespace, name.clone()));
                let count = targets
                    .iter()
                    .filter(|t| self.namespace(t) == namespace)
                    .count();
                if is_wildcard && count > 1 {
                    targets.retain(|t| self.namespace(t) != namespace);
                }
            }
        }
        exports.names.retain(|_, targets| !targets.is_empty());
        exports.names
    }

    /// What a module's own items, imports and wildcards of an enum export.
    fn own_exports(&self, module: ModuleId) -> Exports {
        let mut out = Exports::default();
        let scope = &self.modules[module];
        let is_public = |visibility: Visibility| visibility == Visibility::Public;
        for ((namespace, name), ids) in &scope.items {
            out.explicit.insert((*namespace, name.clone()));
            if let Some(&id) = ids.first() {
                if is_public(self.entities[id].visibility) {
                    out.names
                        .entry(name.clone())
                        .or_default()
                        .insert(Target::Entity(id));
                }
            }
        }
        let owner = &self.entities[scope.entity];
        for import in &scope.imports {
            let mut found = false;
            for namespace in NAMESPACES {
                let target = self.imported(module, import, namespace, &mut Search::default());
                let Some(target) = target else {
                    continue;
                };
                found = true;
                out.explicit.insert((namespace, import.name.clone()));
                // An external path resolves in every namespace.
                if is_public(import.visibility) && self.is_importable(&target) {
                    out.names
                        .entry(import.name.clone())
                        .or_default()
                        .insert(target);
                }
            }
            if !found && is_public(import.visibility) {
                self.gap(
                    owner.crate_index,
                    &owner.path,
                    GapReason::UnresolvedExport,
                    &import.path.join("::"),
                );
            }
        }
        for glob in scope.globs.iter().filter(|g| is_public(g.visibility)) {
            let target = self.resolve_path(
                module,
                &glob.path,
                Namespace::Type,
                true,
                &mut Search::default(),
            );
            match target {
                Some(Target::Entity(id)) => {
                    let entity = &self.entities[id];
                    if let Some(source) = entity.module_of_itself {
                        out.wildcards.push(source);
                        continue;
                    }
                    for &child in &entity.children {
                        let child_entity = &self.entities[child];
                        let key = (Namespace::Type, child_entity.name.clone());
                        if child_entity.kind == EntityKind::EnumMember
                            && !out.explicit.contains(&key)
                        {
                            out.names
                                .entry(child_entity.name.clone())
                                .or_default()
                                .insert(Target::Entity(child));
                        }
                    }
                }
                Some(Target::External { path, .. }) => {
                    self.gap(
                        owner.crate_index,
                        &owner.path,
                        GapReason::ExternalNames,
                        &path,
                    );
                }
                Some(Target::Primitive(_)) => {}
                None => self.gap(
                    owner.crate_index,
                    &owner.path,
                    GapReason::UnresolvedExport,
                    &format!("{}::*", glob.path.join("::")),
                ),
            }
        }
        out
    }

    /// A `use` of a type's or a trait's item exports nothing but a variant.
    fn is_importable(&self, target: &Target) -> bool {
        match target {
            Target::Entity(id) => {
                let entity = &self.entities[*id];
                entity.kind == EntityKind::EnumMember
                    || entity
                        .parent
                        .is_none_or(|p| self.entities[p].module_of_itself.is_some())
            }
            Target::External { .. } => true,
            Target::Primitive(_) => false,
        }
    }

    fn namespace(&self, target: &Target) -> Namespace {
        match target {
            Target::Entity(id) => match self.entities[*id].kind {
                EntityKind::Callable | EntityKind::Constant | EntityKind::Variable => {
                    Namespace::Value
                }
                EntityKind::Macro => Namespace::Macro,
                _ => Namespace::Type,
            },
            _ => Namespace::Type,
        }
    }

    /// The type entity that an `impl` block is written for, when it is a path to
    /// one the context declares. The one of `impl dyn Trait` is the trait.
    pub fn implemented_type(&self, implementation: usize) -> Option<EntityId> {
        let block = &self.implementations[implementation];
        let node = block.node.child_by_field_name("type")?;
        if block.node.child_by_field_name("trait").is_some() {
            return self.implemented_head(block, node);
        }
        // `dyn Send + Trait` reads as `(dyn Send) + Trait`. One of them at most is a trait
        // of the crate that is no auto trait.
        let mut open = vec![node];
        while let Some(node) = open.pop() {
            match node.kind() {
                // `(dyn Trait)` reads as a tuple.
                "bounded_type" | "tuple_type" => open.extend(children(node)),
                "dynamic_type" => open.extend(node.child_by_field_name("trait")),
                "higher_ranked_trait_bound" => open.extend(node.child_by_field_name("type")),
                "lifetime" => {}
                _ => {
                    if let Some(id) = self.implemented_head(block, node) {
                        return Some(id);
                    }
                }
            }
        }
        None
    }

    /// The type entity that a path names in the header of an `impl` block.
    fn implemented_head(&self, block: &Implementation<'_>, node: Node<'_>) -> Option<EntityId> {
        let head = match node.kind() {
            "generic_type" => node.child_by_field_name("type")?,
            _ => node,
        };
        let segments = types::path_segments(block.source, head)?;
        // `impl T` for a type parameter of the block is an implementation for
        // every type.
        if segments.len() == 1 {
            let binders = types::parameter_names(block.source, block.node);
            if binders.contains(&segments[0]) {
                return None;
            }
        }
        let Target::Entity(id) = self.resolve(block.module, &segments, Namespace::Type)? else {
            return None;
        };
        match self.entities[id].kind {
            EntityKind::Type => Some(id),
            EntityKind::TypeAlias => self.aliased(id),
            _ => None,
        }
    }
}
