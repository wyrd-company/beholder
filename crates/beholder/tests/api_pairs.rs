//! `compare` on controlled before-and-after pairs.
//!
//! `fixtures/api-pairs.toml` holds each pair with a consumer of it. Whether the
//! consumer breaks is what its compiler says: `scripts/check-api-pairs.py` runs
//! them. The first pairs are those of
//! `docs/evidence/semantic-oracle-signatures/representation_test.py`.

use std::collections::BTreeMap;

use beholder::api::{
    compare, snapshot, ApiChange, ApiDelta, ApiSnapshot, ContextSpec, DistributionKey,
    DistributionSpec, Edition, GoModule, Layout, RustCrate, TypeScriptPackage,
};
use beholder::walk::SourceFile;
use serde::Deserialize;

#[derive(Deserialize)]
struct Pairs {
    pair: Vec<Pair>,
}

#[derive(Deserialize)]
struct Pair {
    id: String,
    language: String,
    before: String,
    after: String,
    /// Whether the signature contract states a different fact, with a source for
    /// every slot.
    compare: String,
    /// The changes the library reports.
    #[serde(default)]
    changes: Vec<String>,
    /// The slots the library cannot compare.
    #[serde(default)]
    unknown: Vec<String>,
}

fn snap(pair: &Pair, text: &str) -> Option<ApiSnapshot> {
    let mut files = BTreeMap::new();
    let layout = match pair.language.as_str() {
        "rust" => {
            files.insert("lib.rs", text);
            Layout::Rust(RustCrate {
                edition: Edition::E2024,
                ..RustCrate::new("lib", "lib.rs")
            })
        }
        "go" => {
            files.insert("lib/lib.go", text);
            Layout::Go(GoModule::new("m", ""))
        }
        "typescript" => {
            files.insert("lib.ts", text);
            files.insert("a.ts", "export interface Thing { a: string }\n");
            files.insert("b.ts", "export interface Thing { b: number }\n");
            Layout::TypeScript(TypeScriptPackage::new("lib", "lib.ts"))
        }
        _ => return None,
    };
    let files: Vec<SourceFile> = files
        .into_iter()
        .map(|(path, contents)| SourceFile {
            path: path.to_owned(),
            contents: contents.to_owned(),
        })
        .collect();
    let analysis = beholder::analysis::run(&files, &beholder::Config::default());
    Some(snapshot(
        &analysis,
        &ContextSpec {
            id: "default".into(),
            revision: "r".to_owned(),
            distributions: vec![DistributionSpec {
                key: DistributionKey::new("lib", None),
                layout,
            }],
        },
    ))
}

fn changes(delta: &ApiDelta) -> (Vec<String>, Vec<String>) {
    let mut changes = Vec::new();
    let mut unknown = Vec::new();
    for change in delta.distributions.iter().flat_map(|d| &d.changes) {
        match change {
            ApiChange::MemberAdded { member } => changes.push(format!("+ {}", member.entity)),
            ApiChange::MemberRemoved { member } => changes.push(format!("- {}", member.entity)),
            ApiChange::PathAdded { member, path } => {
                changes.push(format!("{member} +path {path}"));
            }
            ApiChange::PathRemoved { member, path } => {
                changes.push(format!("{member} -path {path}"));
            }
            ApiChange::AccessChanged { member, .. } => changes.push(format!("{member} access")),
            ApiChange::SlotChanged {
                member,
                slot,
                before,
                after,
            } => {
                let text = |v: &Option<beholder::api::Value>| {
                    v.as_ref().map_or("none".to_owned(), ToString::to_string)
                };
                changes.push(format!(
                    "{member} {slot}: {} -> {}",
                    text(before),
                    text(after)
                ));
            }
            ApiChange::SlotUnknown { member, slot } => unknown.push(format!("{member} {slot}")),
        }
    }
    (changes, unknown)
}

#[test]
fn compare_reports_what_changed() {
    let pairs: Pairs = toml::from_str(include_str!("fixtures/api-pairs.toml")).unwrap();
    let mut wrong = Vec::new();
    let mut compared = 0;
    for pair in &pairs.pair {
        let (Some(before), Some(after)) = (snap(pair, &pair.before), snap(pair, &pair.after))
        else {
            continue;
        };
        compared += 1;
        let (changes, unknown) = changes(&compare(&before, &after));
        if changes != pair.changes || unknown != pair.unknown {
            wrong.push(format!(
                "{}:{} ({})\nchanges = {changes:#?}\nunknown = {unknown:#?}",
                pair.language, pair.id, pair.compare
            ));
        }
        let (changes, _) = self::changes(&compare(&before, &before));
        assert!(changes.is_empty(), "{}: {changes:?}", pair.id);
    }
    assert!(compared > 0);
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}
