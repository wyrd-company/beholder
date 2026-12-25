//! Name resolution: what a path in a module denotes.

use std::collections::{BTreeMap, BTreeSet};

use super::model::{EntityId, Import, ModuleId, Visibility, World};
use super::{standard, types, Edition};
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

/// The lookups in progress, so that an import that leads to itself ends.
type Stack = Vec<(ModuleId, Namespace, String)>;

impl World<'_> {
    /// What a path written in a module denotes.
    pub fn resolve(
        &self,
        module: ModuleId,
        path: &[String],
        namespace: Namespace,
    ) -> Option<Target> {
        self.resolve_path(module, path, namespace, false, &mut Vec::new())
    }

    fn resolve_path(
        &self,
        module: ModuleId,
        path: &[String],
        namespace: Namespace,
        import: bool,
        stack: &mut Stack,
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
                .in_module(root, name, at(index), module, stack)
                .or_else(|| self.external_crate(crate_index, name));
            index += 1;
        } else if index == 0 {
            target = self.lexical(module, &path[0], at(0), stack);
            index = 1;
        }

        let mut target = target?;
        for (index, name) in path.iter().enumerate().skip(index) {
            target = self.step(&target, name, at(index), module, stack)?;
        }
        Some(target)
    }

    /// A name with no path before it.
    fn lexical(
        &self,
        module: ModuleId,
        name: &str,
        namespace: Namespace,
        stack: &mut Stack,
    ) -> Option<Target> {
        if let Some(found) = self.in_module(module, name, namespace, module, stack) {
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
                self.resolve_path(module, &glob.path, Namespace::Type, true, &mut Vec::new()),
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
        stack: &mut Stack,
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
                    return self.in_module(module, name, namespace, from, stack);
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
        stack: &mut Stack,
    ) -> Option<Target> {
        let key = (module, namespace, name.to_owned());
        if stack.contains(&key) {
            return None;
        }
        stack.push(key);
        let found = self.lookup(module, name, namespace, from, stack);
        stack.pop();
        found
    }

    fn lookup(
        &self,
        module: ModuleId,
        name: &str,
        namespace: Namespace,
        from: ModuleId,
        stack: &mut Stack,
    ) -> Option<Target> {
        let scope = &self.modules[module];
        if let Some(items) = scope.items.get(&(namespace, name.to_owned())) {
            return items.first().copied().map(Target::Entity);
        }
        for import in scope.imports.iter().filter(|i| i.name == name) {
            if let Some(found) = self.imported(module, import, namespace, stack) {
                return Some(found);
            }
        }
        for glob in &scope.globs {
            let Some(target) = self.resolve_path(module, &glob.path, Namespace::Type, true, stack)
            else {
                continue;
            };
            match &target {
                Target::Entity(id) => {
                    if let Some(source) = self.entities[*id].module_of_itself {
                        let found = self.in_module(source, name, namespace, from, stack);
                        if found.is_some() && self.is_visible(source, name, namespace, from) {
                            return found;
                        }
                    } else if let Some(found) = self.step(&target, name, namespace, from, stack) {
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
        stack: &mut Stack,
    ) -> Option<Target> {
        self.resolve_path(module, &import.path, namespace, true, stack)
    }

    /// Every name of a module with what it denotes. `exported` takes only what
    /// other crates can name.
    pub fn names(
        &self,
        module: ModuleId,
        exported: bool,
        open: &mut Vec<ModuleId>,
    ) -> BTreeMap<String, BTreeSet<Target>> {
        let mut out: BTreeMap<String, BTreeSet<Target>> = BTreeMap::new();
        // The names, by namespace, that a wildcard does not add.
        let mut explicit: BTreeSet<(Namespace, String)> = BTreeSet::new();
        if open.contains(&module) {
            return out;
        }
        open.push(module);
        let scope = &self.modules[module];
        let shown = |visibility: Visibility| !exported || visibility == Visibility::Public;
        for ((namespace, name), ids) in &scope.items {
            explicit.insert((*namespace, name.clone()));
            if let Some(&id) = ids.first() {
                if shown(self.entities[id].visibility) {
                    out.entry(name.clone())
                        .or_default()
                        .insert(Target::Entity(id));
                }
            }
        }
        let owner = &self.entities[scope.entity];
        for import in &scope.imports {
            let mut found = false;
            for namespace in NAMESPACES {
                let Some(target) = self.imported(module, import, namespace, &mut Vec::new()) else {
                    continue;
                };
                found = true;
                explicit.insert((namespace, import.name.clone()));
                // An external path resolves in every namespace.
                if shown(import.visibility) && self.is_importable(&target) {
                    out.entry(import.name.clone()).or_default().insert(target);
                }
            }
            if !found && exported && shown(import.visibility) {
                self.gap(
                    owner.crate_index,
                    &owner.path,
                    GapReason::UnresolvedExport,
                    &import.path.join("::"),
                );
            }
        }
        for glob in scope.globs.iter().filter(|g| shown(g.visibility)) {
            let target =
                self.resolve_path(module, &glob.path, Namespace::Type, true, &mut Vec::new());
            match target {
                Some(Target::Entity(id)) => {
                    let entity = &self.entities[id];
                    let added: Vec<(String, Target)> = match entity.module_of_itself {
                        Some(source) => self
                            .names(source, exported, open)
                            .into_iter()
                            .flat_map(|(name, targets)| {
                                targets.into_iter().map(move |t| (name.clone(), t))
                            })
                            .collect(),
                        None => entity
                            .children
                            .iter()
                            .filter(|&&c| self.entities[c].kind == EntityKind::EnumMember)
                            .map(|&c| (self.entities[c].name.clone(), Target::Entity(c)))
                            .collect(),
                    };
                    for (name, target) in added {
                        if !explicit.contains(&(self.namespace(&target), name.clone())) {
                            out.entry(name).or_default().insert(target);
                        }
                    }
                }
                Some(Target::External { path, .. }) if exported => {
                    self.gap(
                        owner.crate_index,
                        &owner.path,
                        GapReason::ExternalNames,
                        &path,
                    );
                }
                None if exported => self.gap(
                    owner.crate_index,
                    &owner.path,
                    GapReason::UnresolvedExport,
                    &format!("{}::*", glob.path.join("::")),
                ),
                _ => {}
            }
        }
        open.pop();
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
    /// one the context declares.
    pub fn implemented_type(&self, implementation: usize) -> Option<EntityId> {
        let block = &self.implementations[implementation];
        let node = block.node.child_by_field_name("type")?;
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
