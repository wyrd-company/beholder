//! Assesses each pair of neighbouring releases of the crates in a directory, such as a
//! Cargo registry's `src` directory.
//!
//! A release that SemVer calls compatible should have no known break. One that this
//! flags is a break that its authors shipped or a wrong verdict, and a person decides
//! which. The library's rules change with what this finds, so it is a tool for their
//! authors and not a test.
//!
//! ```text
//! cargo run --release -p beholder --example api_releases -- ~/.cargo/registry/src/<registry> [crate...]
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use beholder::analysis::{Fingerprint, Phase2};
use beholder::api::{
    assess, snapshot, ApiChange, ApiSnapshot, ContextSpec, DistributionKey, DistributionSpec,
    Edition, Layout, RustCrate, Verdict,
};
use beholder::Analysis;

/// A crate version's numbers and its directory name.
type Release = (Vec<u64>, String);

fn read_sources(root: &Path, directory: &Path, out: &mut BTreeMap<String, String>) {
    for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            read_sources(root, &path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let relative = path.strip_prefix(root).ok().and_then(Path::to_str);
            if let (Some(relative), Ok(contents)) = (relative, std::fs::read_to_string(&path)) {
                out.insert(relative.replace('\\', "/"), contents);
            }
        }
    }
}

/// The public API of a crate with every feature enabled.
fn read_release(root: &Path) -> Option<ApiSnapshot> {
    let manifest: toml::Table = std::fs::read_to_string(root.join("Cargo.toml"))
        .ok()?
        .parse()
        .ok()?;
    let package = manifest.get("package")?;
    let name = package.get("name")?.as_str()?;
    let library = manifest.get("lib");
    let text = |key: &str| {
        library
            .and_then(|l| l.get(key))
            .and_then(toml::Value::as_str)
    };
    let mut layout = RustCrate::new(
        text("name").unwrap_or(name).replace('-', "_"),
        text("path").unwrap_or("src/lib.rs"),
    );
    layout.edition = match package.get("edition").and_then(toml::Value::as_str) {
        None | Some("2015") => Edition::E2015,
        Some("2018") => Edition::E2018,
        Some("2021") => Edition::E2021,
        _ => Edition::E2024,
    };
    layout.proc_macro = library
        .and_then(|l| l.get("proc-macro"))
        .and_then(toml::Value::as_bool)
        .unwrap_or(false);
    let features = manifest.get("features").and_then(toml::Value::as_table);
    let targets = manifest.get("target").and_then(toml::Value::as_table);
    let tables = std::iter::once(&manifest).chain(
        targets
            .into_iter()
            .flat_map(|t| t.values().filter_map(toml::Value::as_table)),
    );
    let mut enabled: BTreeSet<&String> = features.into_iter().flat_map(toml::Table::keys).collect();
    for dependencies in tables.filter_map(|t| t.get("dependencies")?.as_table()) {
        for (name, dependency) in dependencies {
            enabled.insert(name);
            let package = dependency.get("package").and_then(toml::Value::as_str);
            layout.dependencies.insert(
                name.replace('-', "_"),
                DistributionKey::new(package.unwrap_or(name), None),
            );
        }
    }
    layout
        .cfg
        .extend(enabled.into_iter().map(|f| format!("feature=\"{f}\"")));

    let mut sources = BTreeMap::new();
    read_sources(root, root.join(&layout.root).parent()?, &mut sources);
    if !sources.contains_key(&layout.root) {
        return None;
    }
    // A snapshot reads only the source, and the rest of an analysis takes longer.
    let analysis = Analysis {
        fingerprint: Fingerprint::new(&beholder::Config::default()),
        files: Vec::new(),
        phase2: Phase2::default(),
        sources,
    };
    let context = ContextSpec {
        id: "all-features".into(),
        revision: root.file_name()?.to_str()?.to_owned(),
        distributions: vec![DistributionSpec {
            key: DistributionKey::new(name, None),
            layout: Layout::Rust(layout),
        }],
    };
    Some(snapshot(&analysis, &context))
}

fn is_compatible(before: &[u64], after: &[u64]) -> bool {
    // The first number that is not zero decides, as Cargo reads versions.
    let decisive = before.iter().position(|n| *n != 0).unwrap_or(2);
    before[..=decisive] == after[..=decisive]
}

/// Every compatible pair of neighbouring releases.
fn pairs(directory: &Path, only: &BTreeSet<String>) -> Vec<(String, String)> {
    let mut releases: BTreeMap<String, Vec<Release>> = BTreeMap::new();
    for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Some((krate, version)) = name.rsplit_once('-') else {
            continue;
        };
        // A prerelease has a part that is no number.
        let numbers: Result<Vec<u64>, _> = version.split('.').map(str::parse).collect();
        let Ok(numbers) = numbers else { continue };
        if numbers.len() == 3 && (only.is_empty() || only.contains(krate)) {
            releases
                .entry(krate.to_owned())
                .or_default()
                .push((numbers, name));
        }
    }
    let mut out = Vec::new();
    for releases in releases.values_mut() {
        releases.sort();
        for pair in releases.windows(2) {
            if is_compatible(&pair[0].0, &pair[1].0) {
                out.push((pair[0].1.clone(), pair[1].1.clone()));
            }
        }
    }
    out
}

fn describe(change: &ApiChange) -> String {
    let value = |value: &Option<beholder::api::Value>| {
        value
            .as_ref()
            .map_or("none".to_owned(), ToString::to_string)
    };
    match change {
        ApiChange::MemberAdded { member } => format!("+ {}", member.entity),
        ApiChange::MemberRemoved { member } => format!("- {}", member.entity),
        ApiChange::PathRemoved { path, .. } => format!("- {path}"),
        ApiChange::SlotChanged {
            member,
            slot,
            before,
            after,
        } => format!("{member} {slot}: {} -> {}", value(before), value(after)),
        other => format!("{other:?}"),
    }
}

fn main() {
    let mut arguments = std::env::args().skip(1);
    let Some(directory) = arguments.next() else {
        eprintln!("usage: api_releases DIRECTORY [CRATE...]");
        std::process::exit(2);
    };
    let directory = Path::new(&directory);
    let pairs = pairs(directory, &arguments.collect());
    let next = AtomicUsize::new(0);
    // The pairs with no known break, those with one, and those that no manifest or
    // library describes.
    let counts = Mutex::new((0, 0, 0));
    let work = || {
        while let Some((before, after)) = pairs.get(next.fetch_add(1, Ordering::Relaxed)) {
            let (Some(old), Some(new)) = (
                read_release(&directory.join(before)),
                read_release(&directory.join(after)),
            ) else {
                if let Ok(mut counts) = counts.lock() {
                    counts.2 += 1;
                }
                continue;
            };
            let assessment = assess(&old, &new);
            let breaks: Vec<String> = assessment
                .distributions
                .iter()
                .flat_map(|d| &d.judgements)
                .filter(|j| j.verdict == Verdict::Breaking)
                .map(|j| format!("  {} | {}\n", describe(&j.change), j.reason))
                .collect();
            if let Ok(mut counts) = counts.lock() {
                if breaks.is_empty() {
                    counts.0 += 1;
                } else {
                    counts.1 += 1;
                    print!("{before} -> {after}\n{}", breaks.concat());
                }
            }
        }
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(work);
        }
    });
    let (clean, flagged, unread) = counts.into_inner().unwrap_or_default();
    println!("{clean} with no known break, {flagged} with one, {unread} not read");
}
