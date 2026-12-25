//! The public API of a Rust library crate, from source.
//!
//! [`model`] builds the module tree of each crate with the context's `cfg`
//! applied, [`resolve`] follows names through `use` declarations, globs, the extern
//! prelude and the standard prelude, [`types`] writes types in canonical spelling,
//! and [`signature`] states each entity's slots.

mod attributes;
mod model;
mod resolve;
mod signature;
mod standard;
mod types;
mod values;

use std::collections::{BTreeMap, BTreeSet};

use super::source::Sources;
use super::{Access, ApiMember, DistributionApi, DistributionKey, EntityKind};
use model::{EntityId, World};
use resolve::{Namespace, Target};

/// A Rust edition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Edition {
    E2015,
    E2018,
    E2021,
    E2024,
}

impl Edition {
    pub(super) fn year(self) -> u16 {
        match self {
            Self::E2015 => 2015,
            Self::E2018 => 2018,
            Self::E2021 => 2021,
            Self::E2024 => 2024,
        }
    }
}

/// A library or procedural macro crate, as its manifest and the build command
/// configure it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustCrate {
    /// The crate name, which starts every consumer path.
    pub name: String,
    /// The repository-relative path of the crate root, such as `src/lib.rs`.
    pub root: String,
    pub edition: Edition,
    /// Whether the manifest sets `proc-macro = true`.
    pub proc_macro: bool,
    /// Every option that is set, as `rustc --cfg` spells it: `unix`, `test`,
    /// `feature="serde"`. An option that is not here is not set, so this includes
    /// what the target sets ([`rust_target_cfg`]) and what a build script sets.
    pub cfg: BTreeSet<String>,
    /// The distribution of each dependency, by the name the crate uses for it.
    pub dependencies: BTreeMap<String, DistributionKey>,
}

impl RustCrate {
    /// A 2021 edition crate with no dependencies, for `x86_64-unknown-linux-gnu`.
    pub fn new(name: impl Into<String>, root: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            root: root.into(),
            edition: Edition::E2021,
            proc_macro: false,
            cfg: rust_target_cfg("x86_64-unknown-linux-gnu"),
            dependencies: BTreeMap::new(),
        }
    }
}

/// The options that a target triple sets, for the common targets, with the default
/// processor and panic strategy.
pub fn rust_target_cfg(triple: &str) -> BTreeSet<String> {
    let mut parts = triple.split('-');
    let arch = parts.next().unwrap_or_default();
    let mut out = BTreeSet::new();
    let mut set = |key: &str, value: &str| {
        out.insert(format!("{key}=\"{value}\""));
    };
    let arch = match arch {
        "i586" | "i686" => "x86",
        arch if arch.starts_with("armv") || arch == "thumbv7em" => "arm",
        arch => arch,
    };
    set("target_arch", arch);
    set("target_endian", "little");
    set(
        "target_pointer_width",
        if matches!(arch, "x86" | "arm" | "wasm32") {
            "32"
        } else {
            "64"
        },
    );
    // The widths of the atomic types, and what the target's baseline processor has.
    let is_wide = !matches!(arch, "x86" | "arm" | "wasm32");
    for width in ["8", "16", "32", "ptr"] {
        set("target_has_atomic", width);
    }
    if is_wide || matches!(arch, "x86" | "wasm32") {
        set("target_has_atomic", "64");
    }
    if arch == "aarch64" {
        set("target_feature", "neon");
    }
    if matches!(arch, "x86" | "x86_64") {
        for feature in ["fxsr", "sse", "sse2"] {
            set("target_feature", feature);
        }
    }
    set("panic", if arch == "wasm32" { "abort" } else { "unwind" });
    let os = [
        ("linux", "linux"),
        ("darwin", "macos"),
        ("windows", "windows"),
        ("android", "android"),
        ("freebsd", "freebsd"),
        ("ios", "ios"),
        ("wasi", "wasi"),
    ]
    .into_iter()
    .find(|(part, _)| triple.contains(part))
    .map_or("unknown", |(_, os)| os);
    set("target_os", os);
    for env in ["gnu", "musl", "msvc"] {
        if triple.contains(env) {
            set("target_env", env);
        }
    }
    let vendor = triple
        .split('-')
        .nth(1)
        .filter(|vendor| matches!(*vendor, "apple" | "pc"))
        .unwrap_or("unknown");
    set("target_vendor", vendor);
    match os {
        "windows" => {
            set("target_family", "windows");
            out.insert("windows".to_owned());
        }
        "unknown" | "wasi" => {
            if arch == "wasm32" {
                set("target_family", "wasm");
            }
        }
        _ => {
            set("target_family", "unix");
            out.insert("unix".to_owned());
        }
    }
    out
}

/// Whether a standard library path is the one definition of a type or a trait.
pub(super) fn is_standard_definition(path: &str) -> bool {
    standard::is_definition(path)
}

pub(super) fn extract(
    sources: &Sources<'_>,
    crates: &[(DistributionKey, &RustCrate)],
    versioned: &BTreeSet<String>,
) -> Vec<DistributionApi> {
    let world = World::build(sources, crates, versioned);
    let mut out: Vec<DistributionApi> = crates
        .iter()
        .enumerate()
        .map(|(index, (key, _))| DistributionApi {
            key: key.clone(),
            language: "rust".to_owned(),
            members: members(&world, index),
            gaps: {
                let mut gaps: Vec<_> = world.crates[index].gaps.borrow().clone();
                gaps.sort();
                gaps.dedup();
                gaps
            },
        })
        .collect();
    super::expose(&mut out, &|key| {
        let &id = world.ids.get(key)?;
        let mut parts = vec![(String::new(), signature::of(&world, id))];
        for &child in &world.entities[id].children {
            let entity = &world.entities[child];
            if entity.is_exported() {
                parts.push((entity.name.clone(), signature::of(&world, child)));
            }
        }
        Some(parts)
    });
    out
}

/// Every entity a downstream crate can name, with its paths.
fn members(world: &World<'_>, crate_index: usize) -> Vec<ApiMember> {
    let krate = &world.crates[crate_index];
    let Some(root) = krate.root else {
        return Vec::new();
    };
    let mut walk = Walk {
        world,
        crate_index,
        paths: BTreeMap::new(),
        external: BTreeMap::new(),
        count: 0,
        exports: BTreeMap::new(),
    };
    if krate.layout.proc_macro {
        // A procedural macro crate exports its macros and nothing else.
        walk.add(root, &krate.layout.name);
        for (id, entity) in world.entities.iter().enumerate() {
            if entity.crate_index == crate_index && entity.language_kind.starts_with("proc-macro") {
                walk.add(id, &format!("{}::{}", krate.layout.name, entity.name));
            }
        }
    } else {
        walk.module(root, &krate.layout.name, &mut Vec::new());
    }

    if walk.is_full() {
        world.gap(
            crate_index,
            &krate.layout.name,
            super::GapReason::TooManyPaths,
            "modules that re-export each other",
        );
    }

    let mut members: Vec<ApiMember> = walk
        .paths
        .into_iter()
        .map(|(id, paths)| {
            let key = world.key(id);
            ApiMember {
                kind: key.kind,
                paths: paths.into_iter().collect(),
                access: Access::All,
                // An entity that another distribution declares has its signature
                // there.
                signatures: (world.entities[id].crate_index == crate_index)
                    .then(|| signature::of(world, id))
                    .filter(|signature| !signature.slots.is_empty())
                    .into_iter()
                    .collect(),
                entity: key,
            }
        })
        .collect();
    members.extend(walk.external.into_iter().map(|(key, paths)| ApiMember {
        kind: EntityKind::External,
        entity: key,
        paths: paths.into_iter().collect(),
        access: Access::All,
        signatures: Vec::new(),
    }));
    members.sort_by(|a, b| a.entity.cmp(&b.entity));
    // Implementations for several instances of a type can each declare an item of one
    // name, and the path is the same.
    members.dedup_by(|other, kept| {
        let same = other.entity == kept.entity;
        if same {
            kept.signatures.append(&mut other.signatures);
            kept.paths.append(&mut other.paths);
            kept.paths.sort();
            kept.paths.dedup();
        }
        same
    });
    members
}

/// The walk from the crate root through the names a downstream crate can use.
struct Walk<'w, 'a> {
    world: &'w World<'a>,
    crate_index: usize,
    paths: BTreeMap<EntityId, BTreeSet<String>>,
    external: BTreeMap<super::EntityKey, BTreeSet<String>>,
    /// How many paths the walk has found.
    count: usize,
    exports: BTreeMap<usize, Vec<(String, Target)>>,
}

impl Walk<'_, '_> {
    fn is_full(&self) -> bool {
        super::has_too_many_paths(self.count, self.paths.len() + self.external.len())
    }

    fn add(&mut self, id: EntityId, path: &str) {
        self.count += 1;
        self.paths.entry(id).or_default().insert(path.to_owned());
    }

    /// Adds a module and what it exports. `open` holds the modules the path has
    /// passed, so that a cycle of re-exports ends.
    fn module(&mut self, id: EntityId, path: &str, open: &mut Vec<EntityId>) {
        if open.contains(&id) || self.is_full() {
            return;
        }
        self.add(id, path);
        let Some(module) = self.world.entities[id].module_of_itself else {
            return;
        };
        open.push(id);
        let exports = self
            .exports
            .entry(module)
            .or_insert_with(|| self.world.exports(module))
            .clone();
        for (name, target) in exports {
            self.target(target, &format!("{path}::{name}"), open);
        }
        open.pop();
    }

    fn target(&mut self, target: Target, path: &str, open: &mut Vec<EntityId>) {
        match target {
            Target::Entity(id) => self.entity(id, path, open),
            Target::External { path: of, .. } => {
                let key = self.world.external_key(self.crate_index, &of);
                self.external
                    .entry(key)
                    .or_default()
                    .insert(path.to_owned());
            }
            Target::Primitive(_) => {}
        }
    }

    fn entity(&mut self, id: EntityId, path: &str, open: &mut Vec<EntityId>) {
        let entity = &self.world.entities[id];
        if entity.module_of_itself.is_some() {
            return self.module(id, path, open);
        }
        self.add(id, path);
        // Through an alias, a consumer names the type's own items.
        let owner = if entity.kind == EntityKind::TypeAlias && entity.language_kind == "type" {
            match self.world.aliased(id) {
                Some(target) => target,
                None => return,
            }
        } else {
            id
        };
        let alias = owner != id;
        for &child in &self.world.entities[owner].children {
            let item = &self.world.entities[child];
            if !item.is_exported() || (alias && item.kind == EntityKind::Field) {
                continue;
            }
            let path = format!("{path}::{}", item.name);
            self.add(child, &path);
            for &field in &item.children {
                self.add(
                    field,
                    &format!("{path}::{}", self.world.entities[field].name),
                );
            }
        }
    }
}

impl World<'_> {
    /// The names a module exports to other crates, each with what it denotes.
    fn exports(&self, module: usize) -> Vec<(String, Target)> {
        let mut out = Vec::new();
        for (name, targets) in self.exported_names(module) {
            for target in targets {
                out.push((name.clone(), target));
            }
        }
        out
    }

    /// The nominal type that an alias names, when its definition is a path.
    fn aliased(&self, alias: EntityId) -> Option<EntityId> {
        let mut id = alias;
        for _ in 0..16 {
            let entity = &self.entities[id];
            let node = entity.node?;
            let target = node.child_by_field_name("type")?;
            let target = match target.kind() {
                "generic_type" => target.child_by_field_name("type")?,
                _ => target,
            };
            let segments = types::path_segments(entity.source?, target)?;
            let found = self.resolve(entity.module, &segments, Namespace::Type)?;
            let Target::Entity(found) = found else {
                return None;
            };
            if self.entities[found].kind == EntityKind::Type {
                return Some(found);
            }
            if self.entities[found].language_kind != "type" {
                return None;
            }
            id = found;
        }
        None
    }
}
