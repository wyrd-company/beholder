//! `compare` on controlled before-and-after pairs.
//!
//! `fixtures/api-pairs.toml` holds each pair with a consumer of it. Whether the
//! consumer breaks is what its compiler says: `scripts/check-api-pairs.py` runs
//! them. The first pairs are those of
//! `docs/evidence/semantic-oracle-signatures/representation_test.py`.

use std::collections::BTreeMap;

use beholder::api::{
    assess, compare, snapshot, ApiChange, ApiDelta, ApiSnapshot, ContextSpec, DistributionKey,
    DistributionSpec, Edition, GoModule, Layout, Limit, Outcome, RustCrate, TypeScriptPackage,
    Verdict,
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
    /// Whether the change breaks the consumer.
    breaks: bool,
    /// Whether the ecosystem does not count such a break, as a `Limit::Convention`
    /// says.
    #[serde(default)]
    convention: bool,
    /// Whether the library is known to miss the break without saying so.
    #[serde(default)]
    known_wrong: bool,
    /// Whether the library proves a break.
    verdict: Option<Outcome>,
    /// Whether the signature contract states a different fact, with a source for
    /// every slot. Only the pairs of the signature design state it, with the
    /// changes that the library reports.
    compare: Option<String>,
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
        let Some(expected) = &pair.compare else {
            continue;
        };
        compared += 1;
        let (changes, unknown) = changes(&compare(&before, &after));
        if changes != pair.changes || unknown != pair.unknown {
            wrong.push(format!(
                "{}:{} ({})\nchanges = {changes:#?}\nunknown = {unknown:#?}",
                pair.language, pair.id, expected
            ));
        }
        let (changes, _) = self::changes(&compare(&before, &before));
        assert!(changes.is_empty(), "{}: {changes:?}", pair.id);
    }
    assert!(compared > 0);
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// Every Rust type has an unknown `auto-traits` slot, and no pair but the ones about
/// auto traits may count on it.
fn is_expected_limit(pair: &Pair, change: &ApiChange) -> bool {
    let is_about_auto_traits = pair.compare.is_some();
    matches!(change, ApiChange::SlotUnknown { slot, .. } if slot.root() == "auto-traits")
        && !is_about_auto_traits
}

/// The library says "breaking" only for a change that breaks the consumer, and a
/// comparison that it decides in full, with no gap, only for one that does not.
#[test]
fn a_verdict_agrees_with_the_consumer() {
    let pairs: Pairs = toml::from_str(include_str!("fixtures/api-pairs.toml")).unwrap();
    let mut wrong = Vec::new();
    let mut judged = 0;
    for pair in &pairs.pair {
        let (Some(before), Some(after)) = (snap(pair, &pair.before), snap(pair, &pair.after))
        else {
            continue;
        };
        judged += 1;
        let assessment = assess(&before, &after);
        let [distribution] = assessment.distributions.as_slice() else {
            panic!("{}: one distribution", pair.id);
        };
        let undecided = distribution
            .judgements
            .iter()
            .any(|j| j.verdict == Verdict::Unknown && !is_expected_limit(pair, &j.change));
        let is_known_break = distribution.outcome == Outcome::KnownBreak;
        let false_break = is_known_break && !pair.breaks;
        let has_gap = distribution
            .limits
            .iter()
            .any(|limit| matches!(limit, Limit::Gap { .. }));
        let is_clear = !is_known_break && !undecided && !has_gap;
        let is_missed = is_clear && pair.breaks && !pair.convention;
        // A miss that is fixed has to lose its mark.
        let false_clear = is_missed != pair.known_wrong;
        if false_break || false_clear || pair.verdict != Some(distribution.outcome) {
            let judgements: Vec<String> = distribution
                .judgements
                .iter()
                .map(|j| {
                    let delta = ApiDelta {
                        distributions: vec![],
                        ..assessment.delta.clone()
                    };
                    let mut one = assessment.delta.distributions[0].clone();
                    one.changes = vec![j.change.clone()];
                    let (changes, unknown) = changes(&ApiDelta {
                        distributions: vec![one],
                        ..delta
                    });
                    format!(
                        "  {:?} {}: {}",
                        j.verdict,
                        [changes, unknown].concat().join(""),
                        j.reason
                    )
                })
                .collect();
            wrong.push(format!(
                "{}{}:{} breaks={} outcome={:?}\n{}",
                if false_break || false_clear {
                    "WRONG "
                } else {
                    ""
                },
                pair.language,
                pair.id,
                pair.breaks,
                distribution.outcome,
                judgements.join("\n")
            ));
        }
    }
    assert!(judged > 0);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
