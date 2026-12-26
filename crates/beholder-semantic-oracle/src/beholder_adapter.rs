// ---
// relationships:
//   implements: semantic-oracle-model
//   references: semantic-oracle-signatures
// ---
//! Observations from Beholder's own public API snapshot.
//!
//! The adapter runs [`beholder::api::snapshot`] over a project's source and maps
//! [`ApiSnapshot::observations`](beholder::api::ApiSnapshot::observations) to the
//! model's keys, so that an evaluation grades the data that a consumer of the library
//! receives. It adds and corrects nothing.
//!
//! The library takes a context's configuration from its caller, so the adapter binds
//! it: from the project's manifests, and from the dataset's contexts and units for what a build
//! command decides. Those are inputs to the library and no result of it. A TypeScript
//! package's entry modules come from the dataset's `typescript:entry` facts, because
//! module resolution selects them. No other entity, and no reference, membership or
//! signature of the dataset reaches the library.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result};
use beholder::api::{
    self, go_target_tags, rust_target_cfg, ApiObservation, ContextId, ContextSpec, DistributionKey,
    DistributionSpec, Edition, EntityKey, EntityKind, GoModule, Layout, ModuleMode, NameRef,
    RustCrate, TypeScriptEntry, TypeScriptPackage, TypeText,
};
use beholder::walk::SourceFile;
use serde_json::Value;

use crate::eval::{
    AdapterCapabilities, EntityKeyObs, Observation, ObservationForm, ObservationSet,
    SignatureCapability,
};
use crate::project::ProjectFiles;

/// What Beholder can state about a language.
///
/// It has a source for a declaration's shape, its written types and its constant
/// values. It has none for an inferred type or an auto trait. A language with no
/// extractor supports nothing.
pub fn beholder_capabilities(language: &str) -> AdapterCapabilities {
    if !api::SUPPORTED_LANGUAGES.contains(&language) {
        return AdapterCapabilities::default();
    }
    AdapterCapabilities {
        forms: BTreeSet::from([ObservationForm::PublicApiMember, ObservationForm::Signature]),
        signature: BTreeSet::from([
            SignatureCapability::SignatureShape,
            SignatureCapability::SignatureDeclaredType,
            SignatureCapability::SignatureValue,
        ]),
        ..AdapterCapabilities::default()
    }
}

/// Observes a project's public API with Beholder, in one context of its dataset.
pub fn observe(dataset: &Value, context: &str, files: &dyn ProjectFiles) -> Result<ObservationSet> {
    let language = dataset
        .pointer("/project/language")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let mut out = ObservationSet {
        adapter: format!("beholder@{}", beholder::TOOL_VERSION),
        context: context.to_owned(),
        capabilities: beholder_capabilities(language),
        observations: Vec::new(),
    };
    let distributions = match language {
        "rust" => rust_distributions(dataset, context, files)?,
        "go" => go_distributions(dataset, context, files)?,
        "typescript" => typescript_distributions(dataset, context)?,
        _ => return Ok(out),
    };

    let mut sources = Vec::new();
    for path in files.tracked()? {
        if beholder::lang::for_path(&path).is_none_or(|l| l.id != language) {
            continue;
        }
        if let Some(contents) = files
            .read(&path)?
            .and_then(|bytes| String::from_utf8(bytes).ok())
        {
            sources.push(SourceFile { path, contents });
        }
    }
    let analysis = beholder::analysis::run(&sources, &beholder::Config::default());
    let snapshot = api::snapshot(
        &analysis,
        &ContextSpec {
            id: ContextId(context.to_owned()),
            revision: "worktree".to_owned(),
            distributions: distributions.iter().map(|(_, spec)| spec.clone()).collect(),
        },
    );

    let ids = Ids::new(dataset, context);
    let distribution_ids: BTreeMap<&DistributionKey, &str> = distributions
        .iter()
        .map(|(id, spec)| (&spec.key, id.as_str()))
        .collect();
    for observation in snapshot.observations() {
        out.observations.push(match observation {
            ApiObservation::PublicApiMember {
                distribution,
                entity,
                path,
                access,
            } => Observation::PublicApiMember {
                distribution: distribution_ids[distribution].to_owned(),
                entity: ids.entity(entity),
                path: path.to_owned(),
                access: Some(
                    match access {
                        api::Access::All => "all",
                        api::Access::Subtypes => "subtypes",
                    }
                    .to_owned(),
                ),
            },
            ApiObservation::Signature {
                entity,
                slot,
                value,
                ..
            } => Observation::Signature {
                entity: ids.entity(entity),
                alternative: None,
                slot: slot.with_text(&|text| ids.text(text)),
                value: match value {
                    api::Value::Text(text) => text.clone(),
                    api::Value::Type(text) => ids.text(text),
                },
            },
        });
    }
    Ok(out)
}

/// The dataset's ids by the keys the library uses.
struct Ids {
    project: BTreeMap<(String, Option<String>, String, String), Vec<String>>,
    external: BTreeMap<String, Vec<(String, String)>>,
}

impl Ids {
    fn new(dataset: &Value, context: &str) -> Self {
        let distributions: BTreeMap<&str, (&str, Option<&str>)> = array(dataset, "distributions")
            .filter_map(|d| {
                Some((
                    d.get("id")?.as_str()?,
                    (
                        d.get("name")?.as_str()?,
                        d.get("version").and_then(Value::as_str),
                    ),
                ))
            })
            .collect();
        // An entity with no contexts of its own holds in those of its unit.
        let units: BTreeMap<&str, (&str, Option<&str>)> = array(dataset, "units")
            .filter(|u| in_context(u, context))
            .filter_map(|u| {
                let distribution = u.get("distribution")?.as_str()?;
                Some((u.get("id")?.as_str()?, *distributions.get(distribution)?))
            })
            .collect();
        let mut ids = Self {
            project: BTreeMap::new(),
            external: BTreeMap::new(),
        };
        for entity in array(dataset, "entities").filter(|e| in_context(e, context)) {
            let text = |key: &str| entity.get(key).and_then(Value::as_str);
            let (Some(id), Some(path), Some(kind), Some(unit)) =
                (text("id"), text("path"), text("kind"), text("unit"))
            else {
                continue;
            };
            let Some((name, version)) = units.get(unit) else {
                continue;
            };
            ids.project
                .entry((
                    (*name).to_owned(),
                    version.map(str::to_owned),
                    path.to_owned(),
                    kind.to_owned(),
                ))
                .or_default()
                .push(id.to_owned());
        }
        for external in array(dataset, "externals") {
            let text = |key: &str| external.get(key).and_then(Value::as_str);
            if let (Some(id), Some(path), Some(kind)) = (text("id"), text("path"), text("kind")) {
                ids.external
                    .entry(path.to_owned())
                    .or_default()
                    .push((kind.to_owned(), id.to_owned()));
            }
        }
        ids
    }

    fn id(&self, key: &EntityKey) -> Option<&str> {
        if key.kind == EntityKind::External {
            // The library does not know what an external name declares. Where a macro
            // has the name of a type, a signature names the type.
            let found = self.external.get(&key.path)?;
            return found
                .iter()
                .find(|(kind, _)| kind != "macro")
                .or(found.first())
                .map(|(_, id)| id.as_str());
        }
        let mut found = self
            .project
            .iter()
            .filter(|((name, version, path, kind), _)| {
                *name == key.distribution
                    && (key.version.is_none() || *version == key.version)
                    && *path == key.path
                    && kind == key.kind.as_str()
            })
            .flat_map(|(_, ids)| ids);
        let id = found.next()?;
        // Two entities of one key are two declarations that the key cannot tell apart.
        found.next().is_none().then_some(id.as_str())
    }

    fn entity(&self, key: &EntityKey) -> EntityKeyObs {
        match self.id(key) {
            Some(id) => EntityKeyObs::id(id),
            None if key.kind == EntityKind::External => EntityKeyObs::External {
                distribution: key.distribution.clone(),
                version: key.version.clone(),
                path: key.path.clone(),
                kind: None,
            },
            None => EntityKeyObs::Project {
                unit: BTreeMap::new(),
                path: key.path.clone(),
                kind: Some(key.kind.as_str().to_owned()),
            },
        }
    }

    fn text(&self, text: &TypeText) -> String {
        text.with_names(&|name| match name {
            NameRef::Entity { key, .. } => {
                format!("@{{{}}}", self.id(key).unwrap_or(&key.path))
            }
            NameRef::Unresolved(written) => format!("@?{{{written}}}"),
        })
    }
}

fn array<'v>(value: &'v Value, key: &str) -> impl Iterator<Item = &'v Value> {
    value
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

/// Whether a record holds in a context. A record with no `contexts` holds in all.
fn in_context(record: &Value, context: &str) -> bool {
    match record.get("contexts").and_then(Value::as_array) {
        Some(contexts) => contexts.iter().any(|c| c.as_str() == Some(context)),
        None => true,
    }
}

/// An attribute that has one value, or a value for each list of contexts.
fn attribute<'v>(record: &'v Value, key: &str, context: &str) -> Option<&'v Value> {
    let value = record.get(key)?;
    let variants = value
        .as_array()
        .filter(|items| items.iter().any(|i| i.get("contexts").is_some()));
    match variants {
        Some(items) => items.iter().find(|i| in_context(i, context))?.get("value"),
        None => Some(value),
    }
}

/// Each distribution of a context with its dataset id, for Rust.
fn rust_distributions(
    dataset: &Value,
    context: &str,
    files: &dyn ProjectFiles,
) -> Result<Vec<(String, DistributionSpec)>> {
    let parameters = array(dataset, "contexts")
        .find(|c| c.get("id").and_then(Value::as_str) == Some(context))
        .and_then(|c| c.get("parameters"))
        .with_context(|| format!("the dataset has no context `{context}`"))?;
    let manifests = CargoManifests::read(files)?;
    let ids: BTreeMap<&str, &Value> = array(dataset, "distributions")
        .filter_map(|d| Some((d.get("id")?.as_str()?, d)))
        .collect();

    let mut out = Vec::new();
    for unit in array(dataset, "units").filter(|u| in_context(u, context)) {
        let text = |key: &str| unit.get(key).and_then(Value::as_str);
        let Some(id) = text("distribution") else {
            continue;
        };
        let (Some(package), Some(name)) = (text("package"), text("name")) else {
            continue;
        };
        let version = ids
            .get(id)
            .and_then(|d| d.get("version"))
            .and_then(Value::as_str);
        let Some((directory, manifest)) = manifests.package(package, version) else {
            continue;
        };
        let root = manifest
            .get("lib")
            .and_then(|lib| lib.get("path"))
            .and_then(toml::Value::as_str)
            .unwrap_or("src/lib.rs");

        let mut cfg = rust_target_cfg(
            parameters
                .get("target")
                .and_then(Value::as_str)
                .unwrap_or("x86_64-unknown-linux-gnu"),
        );
        let mode = attribute(unit, "mode", context)
            .or(parameters.get("mode"))
            .and_then(Value::as_str);
        match mode {
            Some("test") => cfg.insert("test".to_owned()),
            Some("doc") => cfg.insert("doc".to_owned()),
            Some("doctest") => cfg.insert("doctest".to_owned()),
            _ => false,
        };
        if !matches!(
            parameters.get("profile").and_then(Value::as_str),
            Some("release" | "bench")
        ) {
            cfg.insert("debug_assertions".to_owned());
        }
        cfg.extend(
            array(parameters, "cfg")
                .filter_map(Value::as_str)
                .map(str::to_owned),
        );
        cfg.extend(
            attribute(unit, "features", context)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|feature| format!("feature=\"{feature}\"")),
        );
        out.push((
            id.to_owned(),
            DistributionSpec {
                key: DistributionKey::new(package, version),
                layout: Layout::Rust(RustCrate {
                    name: name.to_owned(),
                    root: join(directory, root),
                    edition: match text("edition") {
                        Some("2015") => Edition::E2015,
                        Some("2018") => Edition::E2018,
                        Some("2021") => Edition::E2021,
                        _ => Edition::E2024,
                    },
                    proc_macro: text("kind") == Some("proc-macro"),
                    cfg,
                    dependencies: manifests.dependencies(directory, manifest),
                }),
            },
        ));
    }
    Ok(out)
}

/// Each package of a context with its dataset id, for TypeScript.
///
/// The entry modules come from the dataset's `typescript:entry` facts, because the
/// library takes them from its caller: `package.json` and the compiler's module
/// resolution select them.
fn typescript_distributions(
    dataset: &Value,
    context: &str,
) -> Result<Vec<(String, DistributionSpec)>> {
    let selected = array(dataset, "contexts")
        .find(|c| c.get("id").and_then(Value::as_str) == Some(context))
        .with_context(|| format!("the dataset has no context `{context}`"))?;
    let entities: BTreeMap<&str, &Value> = array(dataset, "entities")
        .filter_map(|e| Some((e.get("id")?.as_str()?, e)))
        .collect();
    let facts = dataset
        .pointer("/extensions/typescript:entry")
        .and_then(Value::as_array);
    // Specifier and path of each `paths` option.
    let paths: Vec<(String, String)> = selected
        .pointer("/parameters/options/paths")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(specifier, targets)| {
            let target = targets.as_array()?.first()?.as_str()?;
            Some((specifier.clone(), join("", target)))
        })
        .collect();

    let mut out = Vec::new();
    for distribution in array(dataset, "distributions").filter(|d| in_context(d, context)) {
        let text = |key: &str| distribution.get(key).and_then(Value::as_str);
        let (Some(id), Some(name)) = (text("id"), text("name")) else {
            continue;
        };
        let mut entries = Vec::new();
        for fact in facts
            .into_iter()
            .flatten()
            .filter(|f| in_context(f, context))
        {
            let text = |key: &str| fact.get(key).and_then(Value::as_str);
            if text("distribution") != Some(id) {
                continue;
            }
            let Some(module) = text("module").and_then(|m| entities.get(m)) else {
                continue;
            };
            let path = module.get("path").and_then(Value::as_str).unwrap_or("");
            let ambient = path.starts_with("ambient:");
            let file = if ambient {
                module
                    .pointer("/definitions/0/at/path")
                    .and_then(Value::as_str)
                    .unwrap_or("")
            } else {
                path.trim_matches('"')
            };
            let specifier = text("specifier").map_or_else(
                || {
                    format!(
                        "{name}{}",
                        text("subpath").unwrap_or("").trim_start_matches('.')
                    )
                },
                str::to_owned,
            );
            entries.push(TypeScriptEntry {
                mode: if text("mode") == Some("require") {
                    ModuleMode::Require
                } else {
                    ModuleMode::Import
                },
                specifier,
                file: file.to_owned(),
                ambient,
            });
        }
        out.push((
            id.to_owned(),
            DistributionSpec {
                key: DistributionKey::new(name, text("version")),
                layout: Layout::TypeScript(TypeScriptPackage {
                    entries,
                    paths: paths.clone(),
                }),
            },
        ));
    }
    Ok(out)
}

/// Each module of a context with its dataset id, for Go.
fn go_distributions(
    dataset: &Value,
    context: &str,
    files: &dyn ProjectFiles,
) -> Result<Vec<(String, DistributionSpec)>> {
    let parameters = array(dataset, "contexts")
        .find(|c| c.get("id").and_then(Value::as_str) == Some(context))
        .and_then(|c| c.get("parameters"))
        .with_context(|| format!("the dataset has no context `{context}`"))?;
    let parameter = |key: &str| parameters.get(key).and_then(Value::as_str);
    // Module path, version by required module path, by directory.
    let mut modules: BTreeMap<String, (String, BTreeMap<String, String>)> = BTreeMap::new();
    for path in files.tracked()? {
        let directory = match path.strip_suffix("go.mod") {
            Some("") => "",
            Some(directory) if directory.ends_with('/') => directory.trim_end_matches('/'),
            _ => continue,
        };
        let text = files
            .read(&path)?
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .unwrap_or_default();
        let mut name = None;
        let mut required = BTreeMap::new();
        for line in text.lines() {
            let line = line.split("//").next().unwrap_or("").trim();
            if let Some(module) = line.strip_prefix("module ") {
                name = Some(module.trim().trim_matches('"').to_owned());
                continue;
            }
            let mut words = line.trim_start_matches("require ").split_whitespace();
            if let (Some(module), Some(version), None) = (words.next(), words.next(), words.next())
            {
                if version.starts_with('v') {
                    required.insert(module.to_owned(), version.to_owned());
                }
            }
        }
        if let Some(name) = name {
            modules.insert(directory.to_owned(), (name, required));
        }
    }

    let mut tags = go_target_tags(
        parameter("goos").unwrap_or("linux"),
        parameter("goarch").unwrap_or("amd64"),
    );
    if parameters.get("cgo").and_then(Value::as_bool) == Some(false) {
        tags.remove("cgo");
    }
    tags.extend(
        array(parameters, "tags")
            .filter_map(Value::as_str)
            .map(str::to_owned),
    );
    let release = parameter("release")
        .and_then(|r| r.trim_start_matches("go").strip_prefix("1."))
        .and_then(|minor| minor.split('.').next()?.parse().ok());

    let mut out = Vec::new();
    for distribution in array(dataset, "distributions").filter(|d| in_context(d, context)) {
        let text = |key: &str| distribution.get(key).and_then(Value::as_str);
        let (Some(id), Some(name)) = (text("id"), text("name")) else {
            continue;
        };
        let Some((directory, (_, required))) = modules.iter().find(|(_, (n, _))| n == name) else {
            continue;
        };
        let mut layout = GoModule::new(name, directory.clone());
        layout.nested = modules
            .keys()
            .filter(|other| {
                *other != directory
                    && (directory.is_empty() || other.starts_with(&format!("{directory}/")))
            })
            .cloned()
            .collect();
        layout.tags = tags.clone();
        layout.release = release.unwrap_or(layout.release);
        layout.dependencies = required
            .iter()
            .map(|(module, version)| (module.clone(), DistributionKey::new(module, Some(version))))
            .collect();
        out.push((
            id.to_owned(),
            DistributionSpec {
                key: DistributionKey::new(name, text("version")),
                layout: Layout::Go(layout),
            },
        ));
    }
    Ok(out)
}

/// The Cargo manifests of a project, by directory.
struct CargoManifests(BTreeMap<String, toml::Table>);

impl CargoManifests {
    fn read(files: &dyn ProjectFiles) -> Result<Self> {
        let mut out = BTreeMap::new();
        for path in files.tracked()? {
            let directory = match path.strip_suffix("Cargo.toml") {
                Some("") => "",
                Some(directory) if directory.ends_with('/') => directory.trim_end_matches('/'),
                _ => continue,
            };
            let text = files
                .read(&path)?
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .unwrap_or_default();
            let table = text
                .parse()
                .with_context(|| format!("parse the manifest {path}"))?;
            out.insert(directory.to_owned(), table);
        }
        Ok(Self(out))
    }

    fn package(&self, name: &str, version: Option<&str>) -> Option<(&str, &toml::Table)> {
        let mut found = self
            .0
            .iter()
            .filter(|(_, m)| package(m, "name") == Some(name))
            .collect::<Vec<_>>();
        if found.len() > 1 {
            found.retain(|(_, m)| package(m, "version") == version);
        }
        found.first().map(|(d, m)| (d.as_str(), *m))
    }

    /// The distribution of each dependency, by the name the crate uses for it.
    fn dependencies(
        &self,
        directory: &str,
        manifest: &toml::Table,
    ) -> BTreeMap<String, DistributionKey> {
        let mut out = BTreeMap::new();
        for table in ["dependencies", "dev-dependencies"] {
            let Some(table) = manifest.get(table).and_then(toml::Value::as_table) else {
                continue;
            };
            for (name, dependency) in table {
                // `name.workspace = true` is what a workspace root says it is.
                let inherited = dependency
                    .get("workspace")
                    .and_then(toml::Value::as_bool)
                    .unwrap_or(false);
                let (from, dependency) = self
                    .0
                    .iter()
                    .filter(|_| inherited)
                    .find_map(|(directory, root)| {
                        let dependency = root.get("workspace")?.get("dependencies")?.get(name)?;
                        Some((directory.as_str(), dependency))
                    })
                    .unwrap_or((directory, dependency));
                let package_name = dependency
                    .get("package")
                    .and_then(toml::Value::as_str)
                    .unwrap_or(name);
                let local = dependency
                    .get("path")
                    .and_then(toml::Value::as_str)
                    .and_then(|path| self.0.get(&join(from, path)));
                let version = local.and_then(|m| package(m, "version")).or_else(|| {
                    dependency
                        .get("version")
                        .or(Some(dependency))
                        .and_then(toml::Value::as_str)
                });
                // A renamed dependency has its new name in source. Any other has the
                // name of its library.
                let library = local
                    .filter(|_| dependency.get("package").is_none())
                    .and_then(|m| m.get("lib")?.get("name")?.as_str())
                    .unwrap_or(name);
                out.insert(
                    library.replace('-', "_"),
                    DistributionKey::new(package_name, version),
                );
            }
        }
        out
    }
}

fn package<'m>(manifest: &'m toml::Table, key: &str) -> Option<&'m str> {
    manifest.get("package")?.get(key)?.as_str()
}

/// Joins a directory and a relative path, resolving `.` and `..`.
fn join(directory: &str, relative: &str) -> String {
    let mut segments: Vec<&str> = directory.split('/').filter(|s| !s.is_empty()).collect();
    for segment in relative.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            segment => segments.push(segment),
        }
    }
    segments.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Manifests;

    impl ProjectFiles for Manifests {
        fn tracked(&self) -> Result<Vec<String>> {
            Ok(["pkg", "pkg/inner", "pkg2"]
                .map(|directory| format!("{directory}/go.mod"))
                .to_vec())
        }

        fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
            let directory = path.trim_end_matches("/go.mod");
            Ok(Some(format!("module m/{directory}\n").into_bytes()))
        }
    }

    #[test]
    fn a_go_module_is_nested_only_below_the_other_one() {
        let dataset = json!({
            "contexts": [{"id": "c", "parameters": {}}],
            "distributions": [{"id": "one", "name": "m/pkg"}],
        });
        let found = go_distributions(&dataset, "c", &Manifests).unwrap();
        let [(_, distribution)] = found.as_slice() else {
            panic!("one distribution: {found:?}");
        };
        let Layout::Go(module) = &distribution.layout else {
            panic!("a Go module: {distribution:?}");
        };
        let nested: Vec<&String> = module.nested.iter().collect();
        assert_eq!(nested, ["pkg/inner"]);
    }
}
