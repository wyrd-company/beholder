// ---
// relationships:
//   validates: semantic-oracle-model
//   references: semantic-oracle-signatures
// ---
//! Controlled tests for the format-neutral semantic-oracle evaluator and SCIP adapter.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use beholder_semantic_oracle::eval::{
    evaluate, AdapterCapabilities, CorpusReport, EntityKeyObs, Observation, ObservationForm,
    ObservationSet, SignatureCapability, Site,
};
use beholder_semantic_oracle::locator::{Position, SourceText};
use beholder_semantic_oracle::parse_yaml;
use beholder_semantic_oracle::project::GitProject;
use beholder_semantic_oracle::scip_adapter::{
    adapt_index, convert_range, read_scip_file, scip_capabilities,
};
use protobuf::Message;
use scip::types::{
    symbol_information::Kind as ScipKind, Document, Index, Metadata, Occurrence, PositionEncoding,
    Relationship, SymbolInformation, SymbolRole, ToolInfo,
};
use serde_json::{json, Value};

fn site(path: &str, l1: usize, c1: usize, l2: usize, c2: usize) -> Site {
    Site::new(path, Position::new(l1, c1), Position::new(l2, c2), None)
}

fn id(s: &str) -> EntityKeyObs {
    EntityKeyObs::id(s)
}

fn minimal_dataset(language: &str, extra: Value) -> Value {
    let mut base = json!({
        "model": "semantic-oracle/1",
        "profile": format!("{language}/1"),
        "project": { "language": language, "name": "ctrl" },
        "documents": [
            {
                "path": "src/a.txt",
                "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "disposition": "indexed",
                "origin": "source",
                "members": [{ "unit": "u1" }]
            }
        ],
        "contexts": [{ "id": "c1", "parameters": {} }],
        "distributions": [{ "id": "d1", "kind": "crate", "name": "ctrl", "version": "0.1.0" }],
        "units": [{ "id": "u1", "kind": "lib", "name": "ctrl", "distribution": "d1", "package": "ctrl", "package-version": "0.1.0" }],
        "entities": [],
        "externals": [],
        "references": [],
        "relations": [],
        "public-api": { "members": [], "signatures": [] },
        "extensions": {}
    });
    if let (Some(b), Some(e)) = (base.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            b.insert(k.clone(), v.clone());
        }
    }
    base
}

fn caps_only(forms: &[ObservationForm]) -> AdapterCapabilities {
    AdapterCapabilities {
        forms: forms.iter().copied().collect(),
        ..AdapterCapabilities::default()
    }
}

fn caps_sig(sig: &[SignatureCapability]) -> AdapterCapabilities {
    AdapterCapabilities {
        forms: [ObservationForm::Signature].into_iter().collect(),
        signature: sig.iter().copied().collect(),
        ..AdapterCapabilities::default()
    }
}

fn run(
    dataset: &Value,
    caps: AdapterCapabilities,
    observations: Vec<Observation>,
) -> beholder_semantic_oracle::eval::EvaluationReport {
    evaluate(
        dataset,
        &ObservationSet {
            adapter: "test-adapter".to_owned(),
            context: "c1".to_owned(),
            capabilities: caps,
            observations,
        },
    )
    .expect("evaluation succeeds")
}

// ---------------------------------------------------------------------------
// Controlled relation, definition, public-api, and reference cases
// ---------------------------------------------------------------------------

#[test]
fn controlled_relations_wrong_target_and_ambiguous_multi_implements() {
    let ds = minimal_dataset(
        "rust",
        json!({
            "entities": [
                { "id": "A", "kind": "type", "name": "A", "path": "A", "unit": "u1", "definitions": [] },
                { "id": "B", "kind": "type", "name": "B", "path": "B", "unit": "u1", "definitions": [] },
                { "id": "C", "kind": "type", "name": "C", "path": "C", "unit": "u1", "definitions": [] },
                { "id": "D", "kind": "type", "name": "D", "path": "D", "unit": "u1", "definitions": [] }
            ],
            "relations": [
                { "kind": "inherits", "from": "A", "to": "B" }
            ]
        }),
    );
    let r = run(
        &ds,
        caps_only(&[ObservationForm::Relation]),
        vec![Observation::Relation {
            kind: "inherits".into(),
            from: id("A"),
            to: id("C"),
            name: None,
        }],
    );
    let rel = &r.groupings.by_fact_kind["relation"].counts;
    assert_eq!(rel.wrong_target, 1);
    assert_eq!(rel.missing, 0);
    assert_eq!(rel.unexpected, 0);

    // implements A->B, A->D observed A->C => unexpected A->C, missing A->B and A->D
    let ds2 = minimal_dataset(
        "rust",
        json!({
            "entities": ds["entities"],
            "relations": [
                { "kind": "implements", "from": "A", "to": "B" },
                { "kind": "implements", "from": "A", "to": "D" }
            ]
        }),
    );
    let r2 = run(
        &ds2,
        caps_only(&[ObservationForm::Relation]),
        vec![Observation::Relation {
            kind: "implements".into(),
            from: id("A"),
            to: id("C"),
            name: None,
        }],
    );
    let rel2 = &r2.groupings.by_fact_kind["relation"].counts;
    assert_eq!(rel2.unexpected, 1);
    assert_eq!(rel2.missing, 2);
    assert_eq!(rel2.wrong_target, 0);
}

#[test]
fn controlled_definitions_multi_site_duplicate_and_conflated() {
    let ds = minimal_dataset(
        "rust",
        json!({
            "entities": [
                {
                    "id": "E1", "kind": "type", "name": "E1", "path": "E1", "unit": "u1",
                    "definitions": [
                        { "at": { "path": "src/a.txt", "start": [1, 1], "end": [1, 3], "text": "E1" } },
                        { "at": { "path": "src/a.txt", "start": [2, 1], "end": [2, 3], "text": "E1" } }
                    ]
                }
            ]
        }),
    );
    let s1 = site("src/a.txt", 1, 1, 1, 3);
    let s2 = site("src/a.txt", 2, 1, 2, 3);

    let r_both = run(
        &ds,
        caps_only(&[ObservationForm::Definition]),
        vec![
            Observation::Definition {
                at: Some(s1.clone()),
                entity: id("E1"),
                out_of_profile: false,
            },
            Observation::Definition {
                at: Some(s2.clone()),
                entity: id("E1"),
                out_of_profile: false,
            },
        ],
    );
    assert_eq!(
        r_both.groupings.by_fact_kind["definition"].counts.matched,
        2
    );

    let r_dup = run(
        &ds,
        caps_only(&[ObservationForm::Definition]),
        vec![
            Observation::Definition {
                at: Some(s1.clone()),
                entity: id("E1"),
                out_of_profile: false,
            },
            Observation::Definition {
                at: Some(s1.clone()),
                entity: id("E1"),
                out_of_profile: false,
            },
        ],
    );
    let c = &r_dup.groupings.by_fact_kind["definition"].counts;
    assert_eq!((c.matched, c.duplicate, c.missing), (1, 1, 1));

    // Conflated site: two entities share S1; observation has unknown/wrong key at S1
    let ds_conflated = minimal_dataset(
        "rust",
        json!({
            "entities": [
                {
                    "id": "E1", "kind": "type", "name": "M", "path": "a::M", "unit": "u1",
                    "definitions": [{ "at": { "path": "src/a.txt", "start": [1, 1], "end": [1, 2], "text": "M" } }]
                },
                {
                    "id": "E2", "kind": "type", "name": "M", "path": "b::M", "unit": "u1",
                    "definitions": [{ "at": { "path": "src/a.txt", "start": [1, 1], "end": [1, 2], "text": "M" } }]
                }
            ]
        }),
    );
    let r_conf = run(
        &ds_conflated,
        caps_only(&[ObservationForm::Definition]),
        vec![Observation::Definition {
            at: Some(site("src/a.txt", 1, 1, 1, 2)),
            entity: EntityKeyObs::Project {
                unit: BTreeMap::new(),
                path: "M".into(),
                kind: None,
            },
            out_of_profile: false,
        }],
    );
    let cc = &r_conf.groupings.by_fact_kind["definition"].counts;
    assert_eq!((cc.wrong_target, cc.missing), (1, 2));
    assert!(r_conf
        .non_matched
        .iter()
        .any(|d| d.reason.as_deref() == Some("conflated")));
}

#[test]
fn controlled_public_api_paths_missing_and_wrong_value() {
    let ds = minimal_dataset(
        "rust",
        json!({
            "entities": [{ "id": "E1", "kind": "type", "name": "E1", "path": "E1", "unit": "u1", "definitions": [] }],
            "public-api": {
                "members": [{ "distribution": "d1", "entity": "E1", "paths": ["P1", "P2"], "access": "all" }],
                "signatures": []
            }
        }),
    );
    let r = run(
        &ds,
        caps_only(&[ObservationForm::PublicApiMember]),
        vec![Observation::PublicApiMember {
            distribution: "d1".into(),
            entity: id("E1"),
            path: "P1".into(),
            access: None,
        }],
    );
    let c = &r.groupings.by_fact_kind["public-api-member"].counts;
    assert_eq!((c.matched, c.missing), (1, 1));

    let ds_one = minimal_dataset(
        "rust",
        json!({
            "entities": ds["entities"],
            "public-api": {
                "members": [{ "distribution": "d1", "entity": "E1", "paths": ["P1"], "access": "all" }],
                "signatures": []
            }
        }),
    );
    let r2 = run(
        &ds_one,
        caps_only(&[ObservationForm::PublicApiMember]),
        vec![Observation::PublicApiMember {
            distribution: "d1".into(),
            entity: id("E1"),
            path: "P3".into(),
            access: None,
        }],
    );
    assert_eq!(
        r2.groupings.by_fact_kind["public-api-member"]
            .counts
            .wrong_value,
        1
    );
}

#[test]
fn controlled_references_multi_fact_roles_duplicates_and_dispositions() {
    let entities = json!([
        { "id": "F1", "kind": "callable", "name": "f1", "path": "f1", "unit": "u1", "definitions": [] },
        { "id": "F2", "kind": "callable", "name": "f2", "path": "f2", "unit": "u1", "definitions": [] },
        { "id": "T1", "kind": "type", "name": "T1", "path": "T1", "unit": "u1", "definitions": [] },
        { "id": "T2", "kind": "type", "name": "T2", "path": "T2", "unit": "u1", "definitions": [] },
        { "id": "T3", "kind": "type", "name": "T3", "path": "T3", "unit": "u1", "definitions": [] },
        { "id": "T5", "kind": "type", "name": "T5", "path": "T5", "unit": "u1", "definitions": [] },
        { "id": "T9", "kind": "type", "name": "T9", "path": "T9", "unit": "u1", "definitions": [] }
    ]);
    let s = site("src/a.txt", 5, 1, 5, 4);
    let loc = json!({ "path": "src/a.txt", "start": [5, 1], "end": [5, 4], "text": "ref" });

    // Multi-fact site: F1->T1 and F2->T2
    let ds = minimal_dataset(
        "rust",
        json!({
            "entities": entities,
            "references": [
                { "at": loc, "from": "F1", "target": "T1", "role": "read" },
                { "at": loc, "from": "F2", "target": "T2", "role": "read" }
            ]
        }),
    );
    let r1 = run(
        &ds,
        caps_only(&[ObservationForm::Reference]),
        vec![Observation::Reference {
            at: s.clone(),
            target: id("T1"),
            role: None,
            from: None,
            out_of_profile: false,
        }],
    );
    let c1 = &r1.groupings.by_fact_kind["reference"].counts;
    assert_eq!((c1.matched, c1.missing), (1, 1));

    let r2 = run(
        &ds,
        caps_only(&[ObservationForm::Reference]),
        vec![Observation::Reference {
            at: s.clone(),
            target: id("T3"),
            role: None,
            from: None,
            out_of_profile: false,
        }],
    );
    let c2 = &r2.groupings.by_fact_kind["reference"].counts;
    assert_eq!((c2.unexpected, c2.missing), (1, 2));
    assert!(r2
        .non_matched
        .iter()
        .any(|d| d.reason.as_deref() == Some("unattributed")));

    // Wrong role: call vs read
    let ds_role = minimal_dataset(
        "rust",
        json!({
            "entities": entities,
            "references": [{ "at": loc, "from": "F1", "target": "T1", "role": "call" }]
        }),
    );
    let r_role = run(
        &ds_role,
        caps_only(&[ObservationForm::Reference]),
        vec![Observation::Reference {
            at: s.clone(),
            target: id("T1"),
            role: Some("read".into()),
            from: Some(id("F1")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        r_role.groupings.by_fact_kind["reference"].counts.wrong_role,
        1
    );

    // Duplicate vs T1+T2 unexpected
    let ds_one = minimal_dataset(
        "rust",
        json!({
            "entities": entities,
            "references": [{ "at": loc, "from": "F1", "target": "T1", "role": "read" }]
        }),
    );
    let r_dup = run(
        &ds_one,
        caps_only(&[ObservationForm::Reference]),
        vec![
            Observation::Reference {
                at: s.clone(),
                target: id("T1"),
                role: Some("read".into()),
                from: Some(id("F1")),
                out_of_profile: false,
            },
            Observation::Reference {
                at: s.clone(),
                target: id("T1"),
                role: Some("read".into()),
                from: Some(id("F1")),
                out_of_profile: false,
            },
        ],
    );
    let cd = &r_dup.groupings.by_fact_kind["reference"].counts;
    assert_eq!((cd.matched, cd.duplicate), (1, 1));

    let r_extra = run(
        &ds_one,
        caps_only(&[ObservationForm::Reference]),
        vec![
            Observation::Reference {
                at: s.clone(),
                target: id("T1"),
                role: Some("read".into()),
                from: Some(id("F1")),
                out_of_profile: false,
            },
            Observation::Reference {
                at: s.clone(),
                target: id("T2"),
                role: Some("read".into()),
                from: Some(id("F1")),
                out_of_profile: false,
            },
        ],
    );
    let ce = &r_extra.groupings.by_fact_kind["reference"].counts;
    assert_eq!((ce.matched, ce.unexpected), (1, 1));

    // Indeterminate alongside resolved
    let ds_indet = minimal_dataset(
        "python",
        json!({
            "entities": entities,
            "references": [
                { "at": loc, "from": "F1", "target": "T1", "role": "read", "disposition": "resolved" },
                { "at": loc, "from": "F2", "role": "read", "disposition": "indeterminate" }
            ]
        }),
    );
    let r_ind1 = run(
        &ds_indet,
        caps_only(&[ObservationForm::Reference]),
        vec![Observation::Reference {
            at: s.clone(),
            target: id("T1"),
            role: None,
            from: Some(id("F1")),
            out_of_profile: false,
        }],
    );
    let ci1 = &r_ind1.groupings.by_fact_kind["reference"].counts;
    assert_eq!((ci1.matched, ci1.indeterminate), (1, 1));

    let r_ind2 = run(
        &ds_indet,
        caps_only(&[ObservationForm::Reference]),
        vec![Observation::Reference {
            at: s.clone(),
            target: id("T9"),
            role: None,
            from: None,
            out_of_profile: false,
        }],
    );
    let ci2 = &r_ind2.groupings.by_fact_kind["reference"].counts;
    assert_eq!((ci2.unexpected, ci2.missing, ci2.indeterminate), (1, 1, 1));
    assert!(r_ind2
        .non_matched
        .iter()
        .any(|d| d.reason.as_deref() == Some("unattributed")));

    // Nonexistent alongside resolved, and nonexistent alone
    let ds_nonex = minimal_dataset(
        "python",
        json!({
            "entities": entities,
            "references": [
                { "at": loc, "from": "F1", "target": "T1", "role": "read", "disposition": "resolved" },
                { "at": loc, "from": "F2", "role": "read", "disposition": "nonexistent" }
            ]
        }),
    );
    let r_nx1 = run(
        &ds_nonex,
        caps_only(&[ObservationForm::Reference]),
        vec![Observation::Reference {
            at: s.clone(),
            target: id("T1"),
            role: None,
            from: Some(id("F1")),
            out_of_profile: false,
        }],
    );
    assert_eq!(r_nx1.groupings.by_fact_kind["reference"].counts.matched, 2);

    let r_nx2 = run(
        &ds_nonex,
        caps_only(&[ObservationForm::Reference]),
        vec![Observation::Reference {
            at: s.clone(),
            target: id("T5"),
            role: None,
            from: Some(id("F2")),
            out_of_profile: false,
        }],
    );
    let cnx2 = &r_nx2.groupings.by_fact_kind["reference"].counts;
    assert_eq!((cnx2.wrong_target, cnx2.missing), (1, 1));

    let ds_nx_only = minimal_dataset(
        "python",
        json!({
            "entities": entities,
            "references": [
                { "at": loc, "from": "F2", "role": "read", "disposition": "nonexistent" }
            ]
        }),
    );
    let r_nx3 = run(
        &ds_nx_only,
        caps_only(&[ObservationForm::Reference]),
        vec![Observation::Reference {
            at: s.clone(),
            target: id("T5"),
            role: None,
            from: None,
            out_of_profile: false,
        }],
    );
    assert_eq!(
        r_nx3.groupings.by_fact_kind["reference"]
            .counts
            .wrong_target,
        1
    );

    // Candidates disposition
    let ds_cand = minimal_dataset(
        "python",
        json!({
            "entities": entities,
            "references": [
                { "at": loc, "from": "F1", "candidates": ["T1", "T2"], "role": "read", "disposition": "candidates" }
            ]
        }),
    );
    let r_c_ok = run(
        &ds_cand,
        caps_only(&[ObservationForm::Reference]),
        vec![Observation::Reference {
            at: s.clone(),
            target: id("T2"),
            role: Some("read".into()),
            from: Some(id("F1")),
            out_of_profile: false,
        }],
    );
    assert_eq!(r_c_ok.groupings.by_fact_kind["reference"].counts.matched, 1);
    let r_c_bad = run(
        &ds_cand,
        caps_only(&[ObservationForm::Reference]),
        vec![Observation::Reference {
            at: s,
            target: id("T3"),
            role: Some("read".into()),
            from: Some(id("F1")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        r_c_bad.groupings.by_fact_kind["reference"]
            .counts
            .wrong_target,
        1
    );
}

#[test]
fn controlled_stale_document_and_context_mismatch() {
    let ds = minimal_dataset(
        "rust",
        json!({
            "contexts": [
                { "id": "c1", "parameters": {} },
                { "id": "c2", "parameters": {} }
            ],
            "entities": [
                { "id": "E1", "kind": "callable", "name": "e1", "path": "e1", "unit": "u1", "contexts": ["c1"],
                  "definitions": [{ "at": { "path": "src/a.txt", "start": [1, 1], "end": [1, 3], "text": "e1" } }] },
                { "id": "E2", "kind": "callable", "name": "e2", "path": "e2", "unit": "u1", "contexts": ["c2"],
                  "definitions": [{ "at": { "path": "src/a.txt", "start": [2, 1], "end": [2, 3], "text": "e2" } }] }
            ]
        }),
    );

    // Context mismatch: observing E2 in c1 flags unexpected (context-mismatch)
    let r_ctx = run(
        &ds,
        caps_only(&[ObservationForm::Definition]),
        vec![
            Observation::Definition {
                at: Some(site("src/a.txt", 1, 1, 1, 3)),
                entity: id("E1"),
                out_of_profile: false,
            },
            Observation::Definition {
                at: Some(site("src/a.txt", 2, 1, 2, 3)),
                entity: id("E2"),
                out_of_profile: false,
            },
        ],
    );
    assert_eq!(r_ctx.groupings.by_fact_kind["definition"].counts.matched, 1);
    assert_eq!(
        r_ctx.groupings.by_fact_kind["definition"].counts.unexpected,
        1
    );
    assert!(r_ctx
        .non_matched
        .iter()
        .any(|d| d.reason.as_deref() == Some("context-mismatch")));

    // Stale document: SHA-256 mismatch moves facts and observations in src/a.txt to stale
    let r_stale = run(
        &ds,
        caps_only(&[ObservationForm::Document, ObservationForm::Definition]),
        vec![
            Observation::Document {
                path: "src/a.txt".into(),
                sha256: Some(
                    "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
                ),
            },
            Observation::Definition {
                at: Some(site("src/a.txt", 1, 1, 1, 3)),
                entity: id("E1"),
                out_of_profile: false,
            },
        ],
    );
    assert_eq!(r_stale.stale_documents, vec!["src/a.txt"]);
    let def_c = &r_stale.groupings.by_fact_kind["definition"].counts;
    assert_eq!(def_c.stale, 2); // 1 fact + 1 observation
    assert_eq!(def_c.matched, 0);
    assert_eq!(def_c.missing, 0);
}

// ---------------------------------------------------------------------------
// Controlled signature cases (all cases from semantic-oracle-signatures.yml)
// ---------------------------------------------------------------------------

#[test]
fn controlled_signatures_returns_unresolved_params_inferred_and_unstated() {
    let ds = minimal_dataset(
        "rust",
        json!({
            "entities": [
                { "id": "F", "kind": "callable", "name": "f", "path": "f", "unit": "u1", "definitions": [] },
                { "id": "Beta", "kind": "type", "name": "Beta", "path": "Beta", "unit": "u1", "definitions": [] }
            ],
            "public-api": {
                "members": [{ "distribution": "d1", "entity": "F", "paths": ["f"], "access": "all" }],
                "signatures": [{ "entity": "F", "returns": "u32" }]
            }
        }),
    );
    let all_sig = caps_sig(&[
        SignatureCapability::SignatureShape,
        SignatureCapability::SignatureDeclaredType,
        SignatureCapability::SignatureInferredType,
        SignatureCapability::SignatureValue,
        SignatureCapability::SignatureAutoTrait,
    ]);

    // returns: u32 matched
    let r1 = run(
        &ds,
        all_sig.clone(),
        vec![Observation::Signature {
            entity: id("F"),
            alternative: None,
            slot: "returns".into(),
            value: "u32".into(),
        }],
    );
    assert_eq!(r1.groupings.by_fact_kind["signature"].counts.matched, 1);
    assert_eq!(
        r1.groupings.by_slot_class["declared-type"].counts.matched,
        1
    );
    assert_eq!(r1.groupings.by_api_boundary["public-api"].counts.matched, 1);

    // returns: u32 vs u64 -> wrong-value
    let r2 = run(
        &ds,
        all_sig.clone(),
        vec![Observation::Signature {
            entity: id("F"),
            alternative: None,
            slot: "returns".into(),
            value: "u64".into(),
        }],
    );
    assert_eq!(r2.groupings.by_fact_kind["signature"].counts.wrong_value, 1);

    // returns: @{Beta} vs @?{Beta} -> wrong-value (unresolved)
    let ds_beta = minimal_dataset(
        "rust",
        json!({
            "entities": ds["entities"],
            "public-api": {
                "members": ds["public-api"]["members"],
                "signatures": [{ "entity": "F", "returns": "@{Beta}" }]
            }
        }),
    );
    let r3 = run(
        &ds_beta,
        all_sig.clone(),
        vec![Observation::Signature {
            entity: id("F"),
            alternative: None,
            slot: "returns".into(),
            value: "@?{Beta}".into(),
        }],
    );
    assert_eq!(r3.groupings.by_fact_kind["signature"].counts.wrong_value, 1);
    assert!(r3
        .non_matched
        .iter()
        .any(|d| d.reason.as_deref() == Some("unresolved")));

    // parameters a, b vs a only -> a matched, b missing on each slot
    let ds_params = minimal_dataset(
        "rust",
        json!({
            "entities": ds["entities"],
            "public-api": {
                "members": ds["public-api"]["members"],
                "signatures": [{
                    "entity": "F",
                    "parameters": [
                        { "name": "a", "type": "i32" },
                        { "name": "b", "type": "u32" }
                    ]
                }]
            }
        }),
    );
    let r4 = run(
        &ds_params,
        all_sig.clone(),
        vec![
            Observation::Signature {
                entity: id("F"),
                alternative: None,
                slot: "parameters[0].name".into(),
                value: "a".into(),
            },
            Observation::Signature {
                entity: id("F"),
                alternative: None,
                slot: "parameters[0].type".into(),
                value: "i32".into(),
            },
        ],
    );
    let c4 = &r4.groupings.by_fact_kind["signature"].counts;
    assert_eq!((c4.matched, c4.missing), (2, 2));

    // returns: {inferred: string}, adapter without signature-inferred-type -> unsupported
    let ds_inf = minimal_dataset(
        "typescript",
        json!({
            "entities": ds["entities"],
            "public-api": {
                "members": ds["public-api"]["members"],
                "signatures": [{ "entity": "F", "returns": { "inferred": "string" } }]
            }
        }),
    );
    let r5 = run(
        &ds_inf,
        caps_sig(&[SignatureCapability::SignatureDeclaredType]),
        vec![],
    );
    assert_eq!(r5.groupings.by_fact_kind["signature"].counts.unsupported, 1);
    assert_eq!(
        r5.groupings.by_slot_class["inferred-type"]
            .counts
            .unsupported,
        1
    );
    assert_eq!(r5.groupings.by_slot_class["inferred-type"].recall, None);

    // Python unstated returns and parameter type -> out-of-profile; extra parameter -> unexpected
    let ds_py = minimal_dataset(
        "python",
        json!({
            "entities": [{ "id": "F", "kind": "callable", "name": "f", "path": "f", "unit": "u1", "definitions": [] }],
            "public-api": {
                "members": [{ "distribution": "d1", "entity": "F", "paths": ["f"], "access": "all" }],
                "signatures": [{ "entity": "F", "parameters": [{ "name": "a" }] }]
            }
        }),
    );
    let r6 = run(
        &ds_py,
        all_sig,
        vec![
            Observation::Signature {
                entity: id("F"),
                alternative: None,
                slot: "parameters[0].name".into(),
                value: "a".into(),
            },
            Observation::Signature {
                entity: id("F"),
                alternative: None,
                slot: "parameters[0].type".into(),
                value: "int".into(),
            },
            Observation::Signature {
                entity: id("F"),
                alternative: None,
                slot: "returns".into(),
                value: "int".into(),
            },
            Observation::Signature {
                entity: id("F"),
                alternative: None,
                slot: "parameters[1].name".into(),
                value: "extra".into(),
            },
            Observation::Signature {
                entity: id("F"),
                alternative: None,
                slot: "parameters[1].type".into(),
                value: "str".into(),
            },
        ],
    );
    let c6 = &r6.groupings.by_fact_kind["signature"].counts;
    assert_eq!((c6.matched, c6.out_of_profile, c6.unexpected), (1, 2, 2));
}

#[test]
fn controlled_signatures_alternatives_bases_and_auto_traits() {
    let alt_a = site("src/a.txt", 2, 5, 2, 6);
    let alt_b = site("src/a.txt", 4, 5, 4, 6);
    let ds_alt = minimal_dataset(
        "python",
        json!({
            "entities": [{ "id": "F", "kind": "callable", "name": "f", "path": "f", "unit": "u1", "definitions": [] }],
            "public-api": {
                "members": [{ "distribution": "d1", "entity": "F", "paths": ["f"], "access": "all" }],
                "signatures": [{
                    "entity": "F",
                    "alternatives": [
                        { "at": { "path": "src/a.txt", "start": [2, 5], "end": [2, 6], "text": "f" }, "returns": "int" },
                        { "at": { "path": "src/a.txt", "start": [4, 5], "end": [4, 6], "text": "f" }, "returns": "str" }
                    ]
                }]
            }
        }),
    );
    let all_sig = caps_sig(&[
        SignatureCapability::SignatureShape,
        SignatureCapability::SignatureDeclaredType,
        SignatureCapability::SignatureInferredType,
        SignatureCapability::SignatureValue,
        SignatureCapability::SignatureAutoTrait,
    ]);

    // returns: int, no at -> A matched, B missing
    let r1 = run(
        &ds_alt,
        all_sig.clone(),
        vec![Observation::Signature {
            entity: id("F"),
            alternative: None,
            slot: "returns".into(),
            value: "int".into(),
        }],
    );
    let c1 = &r1.groupings.by_fact_kind["signature"].counts;
    assert_eq!((c1.matched, c1.missing), (1, 1));

    // returns: int at A, str at B -> 2 matched
    let r2 = run(
        &ds_alt,
        all_sig.clone(),
        vec![
            Observation::Signature {
                entity: id("F"),
                alternative: Some(alt_a.clone()),
                slot: "returns".into(),
                value: "int".into(),
            },
            Observation::Signature {
                entity: id("F"),
                alternative: Some(alt_b.clone()),
                slot: "returns".into(),
                value: "str".into(),
            },
        ],
    );
    assert_eq!(r2.groupings.by_fact_kind["signature"].counts.matched, 2);

    // returns: bytes, no at -> 1 unexpected, 2 missing
    let r3 = run(
        &ds_alt,
        all_sig.clone(),
        vec![Observation::Signature {
            entity: id("F"),
            alternative: None,
            slot: "returns".into(),
            value: "bytes".into(),
        }],
    );
    let c3 = &r3.groupings.by_fact_kind["signature"].counts;
    assert_eq!((c3.unexpected, c3.missing), (1, 2));

    // returns: int at A twice -> 1 matched, 1 duplicate, 1 missing
    let r4 = run(
        &ds_alt,
        all_sig.clone(),
        vec![
            Observation::Signature {
                entity: id("F"),
                alternative: Some(alt_a.clone()),
                slot: "returns".into(),
                value: "int".into(),
            },
            Observation::Signature {
                entity: id("F"),
                alternative: Some(alt_a),
                slot: "returns".into(),
                value: "int".into(),
            },
        ],
    );
    let c4 = &r4.groupings.by_fact_kind["signature"].counts;
    assert_eq!((c4.matched, c4.duplicate, c4.missing), (1, 1, 1));

    // Alternatives A and B both returns: int
    let ds_same = minimal_dataset(
        "python",
        json!({
            "entities": ds_alt["entities"],
            "public-api": {
                "members": ds_alt["public-api"]["members"],
                "signatures": [{
                    "entity": "F",
                    "alternatives": [
                        { "at": { "path": "src/a.txt", "start": [2, 5], "end": [2, 6], "text": "f" }, "returns": "int" },
                        { "at": { "path": "src/a.txt", "start": [4, 5], "end": [4, 6], "text": "f" }, "returns": "int" }
                    ]
                }]
            }
        }),
    );
    let r5 = run(
        &ds_same,
        all_sig.clone(),
        vec![
            Observation::Signature {
                entity: id("F"),
                alternative: None,
                slot: "returns".into(),
                value: "int".into(),
            },
            Observation::Signature {
                entity: id("F"),
                alternative: None,
                slot: "returns".into(),
                value: "int".into(),
            },
        ],
    );
    assert_eq!(r5.groupings.by_fact_kind["signature"].counts.matched, 2);

    let r6 = run(
        &ds_same,
        all_sig.clone(),
        vec![
            Observation::Signature {
                entity: id("F"),
                alternative: None,
                slot: "returns".into(),
                value: "int".into(),
            },
            Observation::Signature {
                entity: id("F"),
                alternative: None,
                slot: "returns".into(),
                value: "int".into(),
            },
            Observation::Signature {
                entity: id("F"),
                alternative: None,
                slot: "returns".into(),
                value: "int".into(),
            },
        ],
    );
    let c6 = &r6.groupings.by_fact_kind["signature"].counts;
    assert_eq!((c6.matched, c6.duplicate), (2, 1));

    // bases keyed by type: wrong where, wrong type, swapped position
    let ds_bases = minimal_dataset(
        "rust",
        json!({
            "entities": [
                { "id": "X", "kind": "type", "name": "X", "path": "X", "unit": "u1", "definitions": [] },
                { "id": "T", "kind": "type", "name": "T", "path": "T", "unit": "u1", "definitions": [] }
            ],
            "relations": [{ "kind": "implements", "from": "X", "to": "T" }],
            "public-api": {
                "members": [{ "distribution": "d1", "entity": "X", "paths": ["X"], "access": "all" }],
                "signatures": [{
                    "entity": "X",
                    "bases": [
                        { "type": "@{T}<u8>", "where": "W" },
                        { "type": "@{T}<u16>", "where": "W" }
                    ]
                }]
            }
        }),
    );
    let r_b1 = run(
        &ds_bases,
        all_sig.clone(),
        vec![
            Observation::Signature {
                entity: id("X"),
                alternative: None,
                slot: "bases[@{T}<u8>].type".into(),
                value: "@{T}<u8>".into(),
            },
            Observation::Signature {
                entity: id("X"),
                alternative: None,
                slot: "bases[@{T}<u8>].where".into(),
                value: "Z".into(),
            },
            Observation::Signature {
                entity: id("X"),
                alternative: None,
                slot: "bases[@{T}<u16>].type".into(),
                value: "@{T}<u16>".into(),
            },
            Observation::Signature {
                entity: id("X"),
                alternative: None,
                slot: "bases[@{T}<u16>].where".into(),
                value: "Z".into(),
            },
        ],
    );
    let cb1 = &r_b1.groupings.by_fact_kind["signature"].counts;
    assert_eq!((cb1.matched, cb1.wrong_value), (2, 2));

    // Relations-only adapter: relation matched, bases slots unsupported
    let r_rel_only = run(
        &ds_bases,
        caps_only(&[ObservationForm::Relation]),
        vec![Observation::Relation {
            kind: "implements".into(),
            from: id("X"),
            to: id("T"),
            name: None,
        }],
    );
    assert_eq!(
        r_rel_only.groupings.by_fact_kind["relation"].counts.matched,
        1
    );
    assert_eq!(
        r_rel_only.groupings.by_fact_kind["signature"]
            .counts
            .unsupported,
        4
    );

    // bases wrong type -> unexpected + missing
    let ds_b_one = minimal_dataset(
        "rust",
        json!({
            "entities": ds_bases["entities"],
            "public-api": {
                "members": ds_bases["public-api"]["members"],
                "signatures": [{ "entity": "X", "bases": [{ "type": "@{T}<u8>" }] }]
            }
        }),
    );
    let r_b2 = run(
        &ds_b_one,
        all_sig.clone(),
        vec![Observation::Signature {
            entity: id("X"),
            alternative: None,
            slot: "bases[@{T}<u16>].type".into(),
            value: "@{T}<u16>".into(),
        }],
    );
    let cb2 = &r_b2.groupings.by_fact_kind["signature"].counts;
    assert_eq!((cb2.unexpected, cb2.missing), (1, 1));

    // bases position swapped -> 2 wrong-value
    let ds_b_pos = minimal_dataset(
        "python",
        json!({
            "entities": ds_bases["entities"],
            "public-api": {
                "members": ds_bases["public-api"]["members"],
                "signatures": [{
                    "entity": "X",
                    "bases": [
                        { "type": "@{A}", "position": 0 },
                        { "type": "@{B}", "position": 1 }
                    ]
                }]
            }
        }),
    );
    let r_b3 = run(
        &ds_b_pos,
        all_sig.clone(),
        vec![
            Observation::Signature {
                entity: id("X"),
                alternative: None,
                slot: "bases[@{A}].type".into(),
                value: "@{A}".into(),
            },
            Observation::Signature {
                entity: id("X"),
                alternative: None,
                slot: "bases[@{A}].position".into(),
                value: "1".into(),
            },
            Observation::Signature {
                entity: id("X"),
                alternative: None,
                slot: "bases[@{B}].type".into(),
                value: "@{B}".into(),
            },
            Observation::Signature {
                entity: id("X"),
                alternative: None,
                slot: "bases[@{B}].position".into(),
                value: "0".into(),
            },
        ],
    );
    let cb3 = &r_b3.groupings.by_fact_kind["signature"].counts;
    assert_eq!((cb3.matched, cb3.wrong_value), (2, 2));

    // auto-traits: missing, unexpected, wrong condition, ordinals, unsupported
    let ds_at = minimal_dataset(
        "rust",
        json!({
            "entities": ds_bases["entities"],
            "public-api": {
                "members": ds_bases["public-api"]["members"],
                "signatures": [{ "entity": "X", "auto-traits": ["Send", "Sync"] }]
            }
        }),
    );
    let r_at1 = run(
        &ds_at,
        all_sig.clone(),
        vec![Observation::Signature {
            entity: id("X"),
            alternative: None,
            slot: "auto-traits[Send]".into(),
            value: "Send".into(),
        }],
    );
    let cat1 = &r_at1.groupings.by_slot_class["auto-trait"].counts;
    assert_eq!((cat1.matched, cat1.missing), (1, 1));

    let r_at_unsup = run(
        &ds_at,
        caps_sig(&[SignatureCapability::SignatureShape]),
        vec![],
    );
    assert_eq!(
        r_at_unsup.groupings.by_slot_class["auto-trait"]
            .counts
            .unsupported,
        2
    );

    let ds_at_cond = minimal_dataset(
        "rust",
        json!({
            "entities": ds_bases["entities"],
            "public-api": {
                "members": ds_bases["public-api"]["members"],
                "signatures": [{ "entity": "X", "auto-traits": ["Send when T: Send"] }]
            }
        }),
    );
    let r_at_cond = run(
        &ds_at_cond,
        all_sig.clone(),
        vec![Observation::Signature {
            entity: id("X"),
            alternative: None,
            slot: "auto-traits[Send]".into(),
            value: "Send".into(),
        }],
    );
    assert_eq!(
        r_at_cond.groupings.by_slot_class["auto-trait"]
            .counts
            .wrong_value,
        1
    );

    let ds_at_ord = minimal_dataset(
        "rust",
        json!({
            "entities": ds_bases["entities"],
            "public-api": {
                "members": ds_bases["public-api"]["members"],
                "signatures": [{ "entity": "X", "auto-traits": ["#0 Send", "#1 Send"] }]
            }
        }),
    );
    let r_at_ord = run(
        &ds_at_ord,
        all_sig,
        vec![Observation::Signature {
            entity: id("X"),
            alternative: None,
            slot: "auto-traits[#0 Send]".into(),
            value: "#0 Send".into(),
        }],
    );
    let cat_ord = &r_at_ord.groupings.by_slot_class["auto-trait"].counts;
    assert_eq!((cat_ord.matched, cat_ord.missing), (1, 1));
}

// ---------------------------------------------------------------------------
// SCIP position encoding and controlled SCIP index tests against `tally`
// ---------------------------------------------------------------------------

#[test]
fn scip_position_encoding_converts_utf8_utf16_and_utf32_accurately() {
    // Line 1: `let s = "é😀"; let x = 1;`
    // Scalars (1-based): `l`(1) `e`(2) `t`(3) ` `(4) `s`(5) ` `(6) `=`(7) ` `(8) `"`(9) `é`(10) `😀`(11) `"`(12) `;`(13) ` `(14) `l`(15) `e`(16) `t`(17) ` `(18) `x`(19)
    let line = "let s = \"é😀\"; let x = 1;";
    let src = SourceText::new(line);
    let x_byte = line.find('x').unwrap() as i32; // UTF-8 offset: 18 + 1(é extra) + 3(😀 extra) = 22
    let x_utf16: i32 = line[..line.find('x').unwrap()]
        .chars()
        .map(char::len_utf16)
        .sum::<usize>() as i32; // 18 + 1 (surrogate pair for 😀) = 19
    let x_utf32: i32 = line[..line.find('x').unwrap()].chars().count() as i32; // 18

    for (enc, start_col) in [
        (PositionEncoding::UTF8CodeUnitOffsetFromLineStart, x_byte),
        (PositionEncoding::UTF16CodeUnitOffsetFromLineStart, x_utf16),
        (PositionEncoding::UTF32CodeUnitOffsetFromLineStart, x_utf32),
    ] {
        let s = convert_range("a.rs", &[0, start_col, start_col + 1], enc, Some(&src))
            .expect("valid range");
        assert_eq!(s.start_line, 1);
        assert_eq!(s.start_col, 19, "encoding {enc:?}");
        assert_eq!(s.end_col, 20, "encoding {enc:?}");
        assert_eq!(s.text.as_deref(), Some("x"));
    }

    // Offset landing inside surrogate pair or multibyte UTF-8 sequence returns None.
    assert_eq!(
        convert_range(
            "a.rs",
            &[0, x_utf16 - 8, x_utf16], // inside 😀 surrogate pair (UTF-16 offset 11)
            PositionEncoding::UTF16CodeUnitOffsetFromLineStart,
            Some(&src),
        ),
        None
    );
    assert_eq!(
        convert_range(
            "a.rs",
            &[0, 10, 12], // mid-UTF8 byte of é
            PositionEncoding::UTF8CodeUnitOffsetFromLineStart,
            Some(&src),
        ),
        None
    );
}

#[test]
fn scip_adapter_evaluates_real_scip_binary_against_tally_fixture() {
    let fixture_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tally");
    let dataset_text = std::fs::read_to_string(fixture_dir.join("semantic-oracle.yml")).unwrap();
    let dataset = parse_yaml(&dataset_text).unwrap();
    let lib_rs = std::fs::read_to_string(fixture_dir.join("src/lib.rs")).unwrap();

    // Build a realistic SCIP protobuf index for `tally` (`src/lib.rs`).
    let mut index = Index::new();
    let mut meta = Metadata::new();
    let mut tool = ToolInfo::new();
    tool.name = "rust-analyzer".to_owned();
    tool.version = "0.0.0-test".to_owned();
    meta.tool_info = Some(tool).into();
    index.metadata = Some(meta).into();

    let mut doc = Document::new();
    doc.relative_path = "src/lib.rs".to_owned();
    doc.position_encoding = PositionEncoding::UTF8CodeUnitOffsetFromLineStart.into();
    doc.text = lib_rs.clone();

    let counter_sym = "rust-analyzer cargo tally 0.1.0 Counter#".to_owned();
    let make_sym = "rust-analyzer cargo tally 0.1.0 make().".to_owned();

    // Definition of Counter at line 1 col 12..19 (0-based: [0, 11, 18])
    let mut def_counter = Occurrence::new();
    def_counter.range = vec![0, 11, 18];
    def_counter.symbol = counter_sym.clone();
    def_counter.symbol_roles = SymbolRole::Definition as i32;
    doc.occurrences.push(def_counter);

    // Definition of make at line 3 col 8..12 (0-based: [2, 7, 11]), enclosing lines 3..5
    let mut def_make = Occurrence::new();
    def_make.range = vec![2, 7, 11];
    def_make.enclosing_range = vec![2, 0, 4, 1];
    def_make.symbol = make_sym.clone();
    def_make.symbol_roles = SymbolRole::Definition as i32;
    doc.occurrences.push(def_make);

    // Reference to Counter in return type at line 3 col 18..25 (0-based: [2, 17, 24])
    let mut ref_type = Occurrence::new();
    ref_type.range = vec![2, 17, 24];
    ref_type.symbol = counter_sym.clone();
    doc.occurrences.push(ref_type);

    // Reference to Counter in body at line 4 col 5..12 (0-based: [3, 4, 11])
    let mut ref_ctor = Occurrence::new();
    ref_ctor.range = vec![3, 4, 11];
    ref_ctor.symbol = counter_sym.clone();
    doc.occurrences.push(ref_ctor);

    // Body-local symbol occurrence (out-of-profile)
    let mut local_ref = Occurrence::new();
    local_ref.range = vec![3, 4, 5];
    local_ref.symbol = "local 0".to_owned();
    doc.occurrences.push(local_ref);

    let mut sym_counter = SymbolInformation::new();
    sym_counter.symbol = counter_sym.clone();
    sym_counter.kind = ScipKind::Struct.into();
    doc.symbols.push(sym_counter);

    let mut sym_make = SymbolInformation::new();
    sym_make.symbol = make_sym.clone();
    sym_make.kind = ScipKind::Function.into();
    doc.symbols.push(sym_make);

    index.documents.push(doc);

    // Write as a real binary .scip file and read it back via `read_scip_file`.
    let tmp = tempfile::NamedTempFile::new().unwrap();
    let bytes = index.write_to_bytes().unwrap();
    std::fs::write(tmp.path(), &bytes).unwrap();

    let git_proj = GitProject::open(&fixture_dir).ok();
    let files_ref = git_proj
        .as_ref()
        .map(|g| g as &dyn beholder_semantic_oracle::project::ProjectFiles);
    let obs = read_scip_file(tmp.path(), &dataset, "default", files_ref).unwrap();

    // SCIP adapter declares no signature capability!
    assert!(scip_capabilities().signature.is_empty());
    assert!(obs.capabilities.signature.is_empty());

    let report = evaluate(&dataset, &obs).unwrap();

    // Definitions: Counter + make matched; tally.crate (siteless) is missing (definition supported)
    let def_c = &report.groupings.by_fact_kind["definition"].counts;
    assert_eq!(def_c.matched, 2);
    assert_eq!(def_c.missing, 1);

    // References: both Counter refs matched; local 0 is out-of-profile
    let ref_c = &report.groupings.by_fact_kind["reference"].counts;
    assert_eq!(ref_c.matched, 2);
    assert_eq!(ref_c.out_of_profile, 1);
    assert_eq!(ref_c.missing, 0);

    // Signatures: 1 returns + 5 auto-traits = 6 unsupported (NEVER missing!)
    let sig_c = &report.groupings.by_fact_kind["signature"].counts;
    assert_eq!(sig_c.unsupported, 6);
    assert_eq!(sig_c.missing, 0);
    assert_eq!(report.groupings.by_fact_kind["signature"].recall, None);
    assert_eq!(
        report.groupings.by_slot_class["declared-type"]
            .counts
            .unsupported,
        1
    );
    assert_eq!(
        report.groupings.by_slot_class["auto-trait"]
            .counts
            .unsupported,
        5
    );

    // Public API members & visibility are unsupported for SCIP (not missing!)
    assert_eq!(
        report.groupings.by_fact_kind["public-api-member"]
            .counts
            .unsupported,
        3
    );
    assert_eq!(
        report.groupings.by_fact_kind["public-api-member"]
            .counts
            .missing,
        0
    );
    assert_eq!(
        report.groupings.by_fact_kind["declared-visibility"]
            .counts
            .unsupported,
        3
    );
    assert_eq!(
        report.groupings.by_fact_kind["effective-visibility"]
            .counts
            .unsupported,
        9
    );

    // Per-grouping macro inclusion/exclusion counts on single-project report (JSON + text)
    let sig_macro = &report.macro_groupings.by_fact_kind["signature"];
    assert_eq!(sig_macro.recall.mean, None);
    assert_eq!(sig_macro.recall.included_projects, 0);
    assert_eq!(sig_macro.recall.excluded_zero_denominator, 1);
    assert_eq!(sig_macro.precision.included_projects, 0);
    assert_eq!(sig_macro.precision.excluded_zero_denominator, 1);
    let def_macro = &report.macro_groupings.by_fact_kind["definition"];
    assert_eq!(def_macro.recall.included_projects, 1);
    assert_eq!(def_macro.recall.excluded_zero_denominator, 0);
    let report_json = report.to_json();
    assert_eq!(
        report_json["macro_groupings"]["by_fact_kind"]["signature"]["recall"]
            ["excluded_zero_denominator"],
        1
    );

    // Determinism check: running twice produces identical JSON and human-readable text.
    let report2 = evaluate(&dataset, &obs).unwrap();
    assert_eq!(report.to_json(), report2.to_json());
    let human = report.format_human();
    assert_eq!(human, report2.format_human());
    assert!(human.contains("no weighted aggregate"));
    assert!(
        human.contains("signature:") && human.contains("macro-recall=undefined (n=0, excluded=1)"),
        "expected per-group macro exclusions in text report:\n{human}"
    );

    // Verify rust-analyzer's real crate-root `crate/` file-spanning definition:
    // adding `rust-analyzer cargo tally 0.1.0 crate/` with range [0, 0, 5, 0]
    // normalizes to `tally` with `at: None`, matching `tally.crate` with
    // precision 1.0, recall 1.0, 0 missing, 0 unexpected, and all 22 unsupported preserved.
    let mut with_root_index = index.clone();
    let crate_sym = "rust-analyzer cargo tally 0.1.0 crate/".to_owned();
    let mut def_crate = Occurrence::new();
    def_crate.range = vec![0, 0, 5, 0];
    def_crate.symbol = crate_sym.clone();
    def_crate.symbol_roles = SymbolRole::Definition as i32;
    with_root_index.documents[0]
        .occurrences
        .insert(0, def_crate);
    let mut sym_crate = SymbolInformation::new();
    sym_crate.symbol = crate_sym;
    sym_crate.kind = ScipKind::Module.into();
    with_root_index.documents[0].symbols.insert(0, sym_crate);
    let with_root_obs = adapt_index(&with_root_index, &dataset, "default", files_ref).unwrap();
    let with_root_report = evaluate(&dataset, &with_root_obs).unwrap();
    let wr_def = &with_root_report.groupings.by_fact_kind["definition"];
    assert_eq!(wr_def.counts.matched, 3);
    assert_eq!(wr_def.counts.missing, 0);
    assert_eq!(wr_def.counts.unexpected, 0);
    assert_eq!(wr_def.precision, Some(1.0));
    assert_eq!(wr_def.recall, Some(1.0));
    let wr_ref = &with_root_report.groupings.by_fact_kind["reference"];
    assert_eq!(wr_ref.counts.matched, 2);
    assert_eq!(wr_ref.counts.missing, 0);
    assert_eq!(wr_ref.counts.unexpected, 0);
    assert_eq!(wr_ref.precision, Some(1.0));
    assert_eq!(wr_ref.recall, Some(1.0));
    let total_unsupported: usize = with_root_report
        .groupings
        .by_fact_kind
        .values()
        .map(|g| g.counts.unsupported)
        .sum();
    assert_eq!(total_unsupported, 22);

    // Verify failure case: missing reference + wrong target + stale document
    let mut bad_index = index.clone();
    bad_index.documents[0]
        .occurrences
        .retain(|o| o.range != vec![3, 4, 11]);
    bad_index.documents[0].occurrences[2].symbol = make_sym.clone(); // wrong target at [2, 17, 24]
    let bad_obs = adapt_index(&bad_index, &dataset, "default", files_ref).unwrap();
    let bad_report = evaluate(&dataset, &bad_obs).unwrap();
    let bad_ref = &bad_report.groupings.by_fact_kind["reference"].counts;
    assert_eq!(bad_ref.wrong_target, 1);
    assert_eq!(bad_ref.missing, 1);

    // Stale SCIP document text: keep all source lines intact so every occurrence converts
    // cleanly, producing 2 stale expected reference facts + 3 stale observed references = 5.
    let mut stale_index = index.clone();
    stale_index.documents[0].text = format!("{lib_rs}// stale trailing comment\n");
    let stale_obs = adapt_index(&stale_index, &dataset, "default", files_ref).unwrap();
    let stale_report = evaluate(&dataset, &stale_obs).unwrap();
    assert_eq!(stale_report.stale_documents, vec!["src/lib.rs"]);
    assert_eq!(
        stale_report.groupings.by_fact_kind["reference"]
            .counts
            .stale,
        5
    );
    assert_eq!(
        stale_report.groupings.by_fact_kind["definition"]
            .counts
            .stale,
        4
    );
}

#[test]
fn corpus_report_computes_unweighted_macro_mean_and_excludes_zero_denominators() {
    let ds_a = minimal_dataset(
        "rust",
        json!({
            "project": { "language": "rust", "name": "proj-a" },
            "entities": [{ "id": "E1", "kind": "type", "name": "E1", "path": "E1", "unit": "u1", "definitions": [] }],
            "public-api": {
                "members": [{ "distribution": "d1", "entity": "E1", "paths": ["E1"], "access": "all" }],
                "signatures": [{ "entity": "E1", "returns": "u32" }]
            }
        }),
    );
    let ds_b = minimal_dataset(
        "rust",
        json!({
            "project": { "language": "rust", "name": "proj-b" },
            "entities": [{ "id": "E1", "kind": "type", "name": "E1", "path": "E1", "unit": "u1", "definitions": [] }],
            "public-api": {
                "members": [{ "distribution": "d1", "entity": "E1", "paths": ["E1"], "access": "all" }],
                "signatures": []
            }
        }),
    );

    let sig_caps = caps_sig(&[SignatureCapability::SignatureDeclaredType]);
    let rep_a = run(
        &ds_a,
        sig_caps.clone(),
        vec![Observation::Signature {
            entity: id("E1"),
            alternative: None,
            slot: "returns".into(),
            value: "u32".into(),
        }],
    );
    let rep_b = run(&ds_b, sig_caps, vec![]);

    let corpus = CorpusReport::aggregate("test-adapter", vec![rep_a, rep_b]);
    // proj-a has 1/1 recall, proj-b has 0/0 denominator (excluded from macro mean!)
    assert_eq!(corpus.macro_rates.recall.included_projects, 1);
    assert_eq!(corpus.macro_rates.recall.excluded_zero_denominator, 1);
    assert_eq!(corpus.macro_rates.recall.mean, Some(1.0));
}

#[test]
fn scip_adapter_maps_implements_relationship() {
    let ds = minimal_dataset(
        "rust",
        json!({
            "entities": [
                { "id": "X", "kind": "type", "name": "X", "path": "ctrl::X", "unit": "u1", "definitions": [] },
                { "id": "T", "kind": "type", "name": "T", "path": "ctrl::T", "unit": "u1", "definitions": [] }
            ],
            "relations": [{ "kind": "implements", "from": "X", "to": "T" }]
        }),
    );

    let mut index = Index::new();
    let mut doc = Document::new();
    doc.relative_path = "src/a.txt".to_owned();
    let mut sym_x = SymbolInformation::new();
    sym_x.symbol = "rust-analyzer cargo ctrl 0.1.0 X#".to_owned();
    sym_x.kind = ScipKind::Struct.into();
    let mut rel = Relationship::new();
    rel.symbol = "rust-analyzer cargo ctrl 0.1.0 T#".to_owned();
    rel.is_implementation = true;
    sym_x.relationships.push(rel);
    doc.symbols.push(sym_x);
    index.documents.push(doc);

    let obs = adapt_index(&index, &ds, "c1", None).unwrap();
    let report = evaluate(&ds, &obs).unwrap();
    assert_eq!(report.groupings.by_fact_kind["relation"].counts.matched, 1);
}

#[test]
fn all_capabilities_helper_covers_all_common_forms() {
    let caps = AdapterCapabilities::all_common();
    assert!(caps.supports_form(ObservationForm::Definition));
    assert!(caps.supports_form(ObservationForm::Signature));
    assert!(
        caps.supports_signature_class(beholder_semantic_oracle::signature::SlotClass::AutoTrait)
    );
    let expected: BTreeSet<_> = [
        SignatureCapability::SignatureShape,
        SignatureCapability::SignatureDeclaredType,
        SignatureCapability::SignatureInferredType,
        SignatureCapability::SignatureValue,
        SignatureCapability::SignatureAutoTrait,
    ]
    .into_iter()
    .collect();
    assert_eq!(caps.signature, expected);
}

// ---------------------------------------------------------------------------
// Regression tests covering SCIP 0.10 typed ranges, profile equivalences,
// non-Rust SCIP symbols, visibility variants/within, signature capabilities,
// stale signature observations, and multi-context corpus aggregation.
// ---------------------------------------------------------------------------

fn load_spec_example(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/schema-examples")
        .join(name);
    let raw = std::fs::read_to_string(&path).expect("read spec example");
    parse_yaml(&raw).expect("parse spec example")
}

#[test]
fn scip_typed_ranges_enclosing_read_write_params_and_method_overrides() {
    use scip::types::{MultiLineRange, SingleLineRange};

    let fixture_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tally");
    let dataset =
        parse_yaml(&std::fs::read_to_string(fixture_dir.join("semantic-oracle.yml")).unwrap())
            .unwrap();

    let mut index = Index::new();
    let mut doc = Document::new();
    doc.relative_path = "src/lib.rs".into();
    doc.position_encoding = PositionEncoding::UTF8CodeUnitOffsetFromLineStart.into();

    let counter_sym = "rust-analyzer cargo tally 0.1.0 Counter#".to_owned();
    let make_sym = "rust-analyzer cargo tally 0.1.0 make().".to_owned();
    let param_sym = "rust-analyzer cargo tally 0.1.0 make().(x)".to_owned();

    // Counter def using ONLY SCIP 0.10 `single_line_range` (no legacy `range`)
    let mut def_counter = Occurrence::new();
    def_counter.symbol = counter_sym.clone();
    def_counter.symbol_roles = SymbolRole::Definition as i32;
    let mut slr = SingleLineRange::new();
    slr.line = 0;
    slr.start_character = 11;
    slr.end_character = 18;
    def_counter.set_single_line_range(slr);
    doc.occurrences.push(def_counter);

    // make def using `single_line_range` + `multi_line_enclosing_range`
    let mut def_make = Occurrence::new();
    def_make.symbol = make_sym.clone();
    def_make.symbol_roles = SymbolRole::Definition as i32;
    let mut make_slr = SingleLineRange::new();
    make_slr.line = 2;
    make_slr.start_character = 7;
    make_slr.end_character = 11;
    def_make.set_single_line_range(make_slr);
    let mut make_enc = MultiLineRange::new();
    make_enc.start_line = 2;
    make_enc.start_character = 0;
    make_enc.end_line = 4;
    make_enc.end_character = 1;
    def_make.set_multi_line_enclosing_range(make_enc);
    doc.occurrences.push(def_make);

    // Reference to Counter inside make using ONLY `single_line_range`
    let mut ref_counter = Occurrence::new();
    ref_counter.symbol = counter_sym.clone();
    let mut ref_slr = SingleLineRange::new();
    ref_slr.line = 2;
    ref_slr.start_character = 17;
    ref_slr.end_character = 24;
    ref_counter.set_single_line_range(ref_slr);
    doc.occurrences.push(ref_counter);

    // ReadAccess | WriteAccess reference -> `read-write`
    let mut rw_ref = Occurrence::new();
    rw_ref.symbol = counter_sym.clone();
    rw_ref.symbol_roles = (SymbolRole::ReadAccess as i32) | (SymbolRole::WriteAccess as i32);
    let mut rw_slr = SingleLineRange::new();
    rw_slr.line = 3;
    rw_slr.start_character = 4;
    rw_slr.end_character = 11;
    rw_ref.set_single_line_range(rw_slr);
    doc.occurrences.push(rw_ref);

    // Parameter definition (in scope, formatted as `tally::make::(x)`) + parameter reference (out-of-profile)
    let mut p_def = Occurrence::new();
    p_def.symbol = param_sym.clone();
    p_def.symbol_roles = SymbolRole::Definition as i32;
    let mut p_slr = SingleLineRange::new();
    p_slr.line = 2;
    p_slr.start_character = 12;
    p_slr.end_character = 13;
    p_def.set_single_line_range(p_slr);
    doc.occurrences.push(p_def);

    let mut p_ref = Occurrence::new();
    p_ref.symbol = param_sym.clone();
    let mut pr_slr = SingleLineRange::new();
    pr_slr.line = 3;
    pr_slr.start_character = 4;
    pr_slr.end_character = 5;
    p_ref.set_single_line_range(pr_slr);
    doc.occurrences.push(p_ref);

    let mut sym_c = SymbolInformation::new();
    sym_c.symbol = counter_sym;
    sym_c.kind = ScipKind::Struct.into();
    doc.symbols.push(sym_c);

    let mut sym_m = SymbolInformation::new();
    sym_m.symbol = make_sym;
    sym_m.kind = ScipKind::Function.into();
    // Method-to-method `is_implementation` -> `overrides`
    let mut rel_m = Relationship::new();
    rel_m.symbol = "rust-analyzer cargo tally 0.1.0 Trait#make().".into();
    rel_m.is_implementation = true;
    sym_m.relationships.push(rel_m);
    doc.symbols.push(sym_m);

    index.documents.push(doc);

    let git_proj = GitProject::open(&fixture_dir).ok();
    let files_ref = git_proj
        .as_ref()
        .map(|g| g as &dyn beholder_semantic_oracle::project::ProjectFiles);
    let obs = adapt_index(&index, &dataset, "default", files_ref).unwrap();

    // Verify typed_enclosing_range directly populated `from` on the reference
    let counter_ref = obs
        .observations
        .iter()
        .find_map(|o| match o {
            Observation::Reference { at, from, role, .. }
                if at.start_line == 3 && at.start_col == 18 =>
            {
                Some((from.clone(), role.clone()))
            }
            _ => None,
        })
        .expect("Counter reference extracted from single_line_range");
    assert!(
        matches!(counter_ref.0, Some(EntityKeyObs::Project { ref path, .. }) if path == "tally::make"),
        "expected enclosing from=tally::make, got {:?}",
        counter_ref.0
    );

    // Verify ReadAccess | WriteAccess -> Some("read-write")
    let rw = obs.observations.iter().find_map(|o| match o {
        Observation::Reference { at, role, .. } if at.start_line == 4 && at.start_col == 5 => {
            role.clone()
        }
        _ => None,
    });
    assert_eq!(rw.as_deref(), Some("read-write"));

    // Verify parameter descriptor formatting (`tally::make::(x)`) and ref `out_of_profile: true`
    assert!(obs.observations.iter().any(|o| matches!(
        o,
        Observation::Definition { entity: EntityKeyObs::Project { path, .. }, out_of_profile: false, .. }
            if path == "tally::make::(x)"
    )));
    assert!(obs.observations.iter().any(|o| matches!(
        o,
        Observation::Reference { target: EntityKeyObs::Project { path, .. }, out_of_profile: true, .. }
            if path == "tally::make::(x)"
    )));

    // Verify method `is_implementation` emitted `overrides` (not `implements`)
    assert!(obs.observations.iter().any(|o| matches!(
        o,
        Observation::Relation { kind, .. } if kind == "overrides"
    )));
    assert!(scip_capabilities().relation_kinds.contains("overrides"));

    let report = evaluate(&dataset, &obs).unwrap();
    assert_eq!(
        report.groupings.by_fact_kind["definition"].counts.matched,
        2
    );
}

#[test]
fn scip_typescript_non_rust_symbol_and_constructor_equivalence() {
    let ts_ds = load_spec_example("semantic-oracle-profile-typescript.example.yml");

    // 1. SCIP npm symbol for `@acme/geometry` in `src/shapes.ts` -> unit `src/shapes.ts`, path `"src/shapes.ts"#Circle`
    let mut index = Index::new();
    let mut doc = Document::new();
    doc.relative_path = "src/shapes.ts".into();
    doc.position_encoding = PositionEncoding::UTF32CodeUnitOffsetFromLineStart.into();
    let mut occ = Occurrence::new();
    occ.symbol = "scip-typescript npm @acme/geometry 0.1.0 `src/shapes.ts`/Circle#".into();
    occ.symbol_roles = SymbolRole::Definition as i32;
    // Circle definition in semantic-oracle-profile-typescript.example.yml: find its locator
    let circle = ts_ds["entities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == "shapes.Circle")
        .unwrap();
    let loc = &circle["definitions"][0]["at"];
    let l = loc["start"][0].as_i64().unwrap() as i32 - 1;
    let c1 = loc["start"][1].as_i64().unwrap() as i32 - 1;
    let c2 = loc["end"][1].as_i64().unwrap() as i32 - 1;
    occ.range = vec![l, c1, c2];
    doc.occurrences.push(occ);
    let mut sym = SymbolInformation::new();
    sym.symbol = "scip-typescript npm @acme/geometry 0.1.0 `src/shapes.ts`/Circle#".into();
    sym.kind = ScipKind::Class.into();
    doc.symbols.push(sym);
    index.documents.push(doc);

    let obs = adapt_index(&index, &ts_ds, "esm", None).unwrap();
    let report = evaluate(&ts_ds, &obs).unwrap();
    assert_eq!(
        report.groupings.by_fact_kind["definition"].counts.matched,
        1
    );

    // 2. Profile equivalence `typescript:constructor-for-class`: `construct` at shapes.Circle
    // targeting `shapes.Circle.constructor` is accepted as `matched` and counted in `equivalent`.
    let construct_ref = ts_ds["references"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["role"] == "construct" && r["target"] == "shapes.Circle")
        .unwrap();
    let cloc = &construct_ref["at"];
    let csite = site(
        cloc["path"].as_str().unwrap(),
        cloc["start"][0].as_u64().unwrap() as usize,
        cloc["start"][1].as_u64().unwrap() as usize,
        cloc["end"][0].as_u64().unwrap() as usize,
        cloc["end"][1].as_u64().unwrap() as usize,
    );
    let rep_eq = evaluate(
        &ts_ds,
        &ObservationSet {
            adapter: "ts-test".into(),
            context: "esm".into(),
            capabilities: caps_only(&[ObservationForm::Reference]),
            observations: vec![Observation::Reference {
                at: csite,
                target: id("shapes.Circle.constructor"),
                role: Some("construct".into()),
                from: None,
                out_of_profile: false,
            }],
        },
    )
    .unwrap();
    let rc = &rep_eq.groupings.by_fact_kind["reference"].counts;
    assert_eq!(rc.equivalent, 1);
    assert_eq!(rc.wrong_target, 0);
    let resolved_c = &rep_eq.groupings.by_disposition["resolved"].counts;
    assert_eq!(resolved_c.matched, 1);
    assert_eq!(resolved_c.equivalent, 1);

    // 3. Reference `basis` (`dynamic` vs `static`) populates `by_basis` and `format_human` prints origin & basis.
    assert!(rep_eq.groupings.by_basis.contains_key("dynamic"));
    assert!(rep_eq.groupings.by_basis.contains_key("static"));
    let human = rep_eq.format_human();
    assert!(human.contains("By origin:"));
    assert!(human.contains("By basis:"));
}

#[test]
fn versioned_external_normalization_and_definition_wrong_kind_and_raw_alt_span() {
    // 1. Versioned SCIP external (`core` 1.99.0 `core::fmt::Display`) matches unversioned dataset external.
    let rust_ds = load_spec_example("semantic-oracle-profile-rust.example.yml");
    let display_ref = rust_ds["references"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["target"] == "ext.core.fmt.Display")
        .unwrap();
    let loc = &display_ref["at"];
    let ref_site = site(
        loc["path"].as_str().unwrap(),
        loc["start"][0].as_u64().unwrap() as usize,
        loc["start"][1].as_u64().unwrap() as usize,
        loc["end"][0].as_u64().unwrap() as usize,
        loc["end"][1].as_u64().unwrap() as usize,
    );
    let rep = evaluate(
        &rust_ds,
        &ObservationSet {
            adapter: "scip-test".into(),
            context: "build".into(),
            capabilities: caps_only(&[ObservationForm::Reference]),
            observations: vec![Observation::Reference {
                at: ref_site,
                target: EntityKeyObs::External {
                    distribution: "core".into(),
                    version: Some("1.99.0".into()),
                    path: "core::fmt::Display".into(),
                    kind: Some("type".into()),
                },
                role: Some("import".into()),
                from: None,
                out_of_profile: false,
            }],
        },
    )
    .unwrap();
    assert_eq!(rep.groupings.by_fact_kind["reference"].counts.matched, 1);
    assert_eq!(
        rep.groupings.by_fact_kind["reference"].counts.wrong_target,
        0
    );

    // 2. Definition kind-only difference (`callable` vs `type`) -> `wrong_value` (not `wrong_target`).
    let ds = minimal_dataset(
        "rust",
        json!({
            "entities": [{
                "id": "E1",
                "kind": "type",
                "name": "r#type",
                "path": "ctrl::type",
                "unit": "u1",
                "definitions": [{ "at": { "path": "src/a.txt", "start": [1, 1], "end": [1, 7], "text": "r#type" } }]
            }]
        }),
    );
    let mut unit = BTreeMap::new();
    unit.insert("package".into(), "ctrl".into());
    unit.insert("package-version".into(), "0.1.0".into());
    let rep_kind = run(
        &ds,
        caps_only(&[ObservationForm::Definition]),
        vec![Observation::Definition {
            at: Some(site("src/a.txt", 1, 1, 1, 7)),
            entity: EntityKeyObs::Project {
                unit: unit.clone(),
                path: "ctrl::type".into(),
                kind: Some("callable".into()),
            },
            out_of_profile: false,
        }],
    );
    let dc = &rep_kind.groupings.by_fact_kind["definition"].counts;
    assert_eq!(dc.wrong_value, 1);
    assert_eq!(dc.wrong_target, 0);

    // 3. Rust raw identifier alternate span: `type` (col 3..7) matches `r#type` (col 1..7) as matched + equivalent.
    let rep_alt = run(
        &ds,
        caps_only(&[ObservationForm::Definition]),
        vec![Observation::Definition {
            at: Some(site("src/a.txt", 1, 3, 1, 7)),
            entity: EntityKeyObs::Project {
                unit,
                path: "ctrl::type".into(),
                kind: Some("type".into()),
            },
            out_of_profile: false,
        }],
    );
    let da = &rep_alt.groupings.by_fact_kind["definition"].counts;
    assert_eq!(da.matched, 1);
    assert_eq!(da.equivalent, 1);
}

#[test]
fn visibility_context_variants_and_within_qualifier_and_context_mismatch_identity() {
    // 1. Rust context-variant `effective-visibility` (`geometry.detail.Grid` in `build`: external=none)
    let rust_ds = load_spec_example("semantic-oracle-profile-rust.example.yml");
    let rep_ev = evaluate(
        &rust_ds,
        &ObservationSet {
            adapter: "vis-test".into(),
            context: "build".into(),
            capabilities: caps_only(&[ObservationForm::EffectiveVisibility]),
            observations: vec![Observation::EffectiveVisibility {
                entity: id("geometry.detail.Grid"),
                boundary: "external".into(),
                access: "none".into(),
                scope: None,
                within: None,
                value: None,
            }],
        },
    )
    .unwrap();
    let evc = &rep_ev.groupings.by_fact_kind["effective-visibility"].counts;
    assert_eq!(evc.matched, 1);
    assert_eq!(evc.unexpected, 0);

    // 2. Definition at unrelated site must NOT be flagged `context-mismatch`
    let rep_def_unrelated = evaluate(
        &rust_ds,
        &ObservationSet {
            adapter: "def-test".into(),
            context: "build".into(),
            capabilities: caps_only(&[ObservationForm::Definition]),
            observations: vec![Observation::Definition {
                at: Some(site("src/shapes.rs", 500, 2, 500, 5)),
                entity: id("geometry.shapes.Circle"),
                out_of_profile: false,
            }],
        },
    )
    .unwrap();
    let unexp_def = rep_def_unrelated
        .non_matched
        .iter()
        .find(|d| d.category == beholder_semantic_oracle::eval::Category::Unexpected)
        .unwrap();
    assert_ne!(unexp_def.reason.as_deref(), Some("context-mismatch"));

    // 3. C# `within` qualifier on `Geometry.Shape.Validate` (`project: {access: subtypes, within: [geometry-tests]}`)
    let cs_ds = load_spec_example("semantic-oracle-profile-csharp.example.yml");
    let rep_broad = evaluate(
        &cs_ds,
        &ObservationSet {
            adapter: "cs-vis".into(),
            context: "debug".into(),
            capabilities: caps_only(&[ObservationForm::EffectiveVisibility]),
            observations: vec![Observation::EffectiveVisibility {
                entity: id("Geometry.Shape.Validate"),
                boundary: "project".into(),
                access: "subtypes".into(),
                scope: None,
                within: None,
                value: None,
            }],
        },
    )
    .unwrap();
    assert_eq!(
        rep_broad.groupings.by_fact_kind["effective-visibility"]
            .counts
            .wrong_value,
        1
    );
    assert_eq!(
        rep_broad.groupings.by_fact_kind["effective-visibility"]
            .counts
            .matched,
        0
    );

    let rep_exact = evaluate(
        &cs_ds,
        &ObservationSet {
            adapter: "cs-vis".into(),
            context: "debug".into(),
            capabilities: caps_only(&[ObservationForm::EffectiveVisibility]),
            observations: vec![
                Observation::EffectiveVisibility {
                    entity: id("Geometry.Shape.Validate"),
                    boundary: "project".into(),
                    access: "subtypes".into(),
                    scope: None,
                    within: Some(vec!["geometry-tests".into()]),
                    value: None,
                },
                Observation::EffectiveVisibility {
                    entity: id("Geometry.Shape.Validate"),
                    boundary: "unit".into(),
                    access: String::new(),
                    scope: None,
                    within: None,
                    value: Some(
                        json!(["subtypes", {"access": "scoped", "scope": ["Geometry.Shape"]}]),
                    ),
                },
            ],
        },
    )
    .unwrap();
    assert_eq!(
        rep_exact.groupings.by_fact_kind["effective-visibility"]
            .counts
            .matched,
        2
    );
}

#[test]
fn signatures_unsupported_before_pairing_duplicate_class_unambiguous_alt_stale_and_value_cap() {
    // 1. Declared-type-only adapter MUST NOT get matched credit for TS inferred `shapes.makeShape.returns`.
    let ts_ds = load_spec_example("semantic-oracle-profile-typescript.example.yml");
    let rep_no_infer = evaluate(
        &ts_ds,
        &ObservationSet {
            adapter: "decl-only".into(),
            context: "esm".into(),
            capabilities: caps_sig(&[SignatureCapability::SignatureDeclaredType]),
            observations: vec![Observation::Signature {
                entity: id("shapes.makeShape"),
                alternative: None,
                slot: "returns".into(),
                value: "@{shapes.Circle}".into(),
            }],
        },
    )
    .unwrap();
    assert_eq!(
        rep_no_infer.groupings.by_slot_class["inferred-type"]
            .counts
            .matched,
        0
    );
    assert!(
        rep_no_infer.groupings.by_slot_class["inferred-type"]
            .counts
            .unsupported
            >= 1
    );

    // 2. Duplicate inferred signature keeps `inferred-type` slot class (not `declared-type`).
    let rep_dup_infer = evaluate(
        &ts_ds,
        &ObservationSet {
            adapter: "infer-cap".into(),
            context: "esm".into(),
            capabilities: caps_sig(&[SignatureCapability::SignatureInferredType]),
            observations: vec![
                Observation::Signature {
                    entity: id("shapes.makeShape"),
                    alternative: None,
                    slot: "returns".into(),
                    value: "@{shapes.Circle}".into(),
                },
                Observation::Signature {
                    entity: id("shapes.makeShape"),
                    alternative: None,
                    slot: "returns".into(),
                    value: "@{shapes.Circle}".into(),
                },
            ],
        },
    )
    .unwrap();
    assert_eq!(
        rep_dup_infer.groupings.by_slot_class["inferred-type"]
            .counts
            .matched,
        1
    );
    assert_eq!(
        rep_dup_infer.groupings.by_slot_class["inferred-type"]
            .counts
            .duplicate,
        1
    );
    assert_eq!(
        rep_dup_infer
            .groupings
            .by_slot_class
            .get("declared-type")
            .map_or(0, |b| b.counts.duplicate),
        0
    );

    // 3. Unambiguous key-pass pairing when 1 of 2 alternatives already matched (returns `int` + `str`,
    // observations `int` + `bytes` without `at` -> 1 matched + 1 wrong_value, 0 missing, 0 unexpected).
    let ds_alt = minimal_dataset(
        "python",
        json!({
            "entities": [{ "id": "F", "kind": "callable", "name": "f", "path": "ctrl.f", "unit": "u1", "definitions": [] }],
            "public-api": {
                "members": [{ "distribution": "d1", "entity": "F", "paths": ["ctrl.f"], "access": "all" }],
                "signatures": [{
                    "entity": "F",
                    "alternatives": [
                        { "at": { "path": "src/a.txt", "start": [1, 1], "end": [1, 5], "text": "def f" }, "returns": "int" },
                        { "at": { "path": "src/a.txt", "start": [3, 1], "end": [3, 5], "text": "def f" }, "returns": "str" }
                    ]
                }]
            }
        }),
    );
    let rep_alt = run(
        &ds_alt,
        caps_sig(&[SignatureCapability::SignatureDeclaredType]),
        vec![
            Observation::Signature {
                entity: id("F"),
                alternative: None,
                slot: "returns".into(),
                value: "int".into(),
            },
            Observation::Signature {
                entity: id("F"),
                alternative: None,
                slot: "returns".into(),
                value: "bytes".into(),
            },
        ],
    );
    let ac = &rep_alt.groupings.by_fact_kind["signature"].counts;
    assert_eq!(
        (ac.matched, ac.wrong_value, ac.missing, ac.unexpected),
        (1, 1, 0, 0)
    );

    // 4. Stale alternative observations are classified `stale` before pairing (excluded from precision).
    let rep_stale = run(
        &ds_alt,
        caps_sig(&[SignatureCapability::SignatureDeclaredType]),
        vec![
            Observation::Document {
                path: "src/a.txt".into(),
                sha256: Some(
                    "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
                ),
            },
            Observation::Signature {
                entity: id("F"),
                alternative: Some(site("src/a.txt", 1, 1, 1, 5)),
                slot: "returns".into(),
                value: "int".into(),
            },
        ],
    );
    let sc = &rep_stale.groupings.by_fact_kind["signature"].counts;
    assert_eq!(sc.stale, 3);
    assert_eq!(sc.unexpected, 0);
    assert_eq!(
        rep_stale.groupings.by_fact_kind["signature"].precision,
        None
    );

    // 5. P2 controlled coverage: signature-value + auto-trait extra Sync against expected [Send]
    let ds_val = minimal_dataset(
        "rust",
        json!({
            "entities": [
                { "id": "C", "kind": "constant", "name": "C", "path": "ctrl::C", "unit": "u1", "definitions": [] },
                { "id": "S", "kind": "type", "name": "S", "path": "ctrl::S", "unit": "u1", "definitions": [] }
            ],
            "public-api": {
                "members": [
                    { "distribution": "d1", "entity": "C", "paths": ["ctrl::C"], "access": "all" },
                    { "distribution": "d1", "entity": "S", "paths": ["ctrl::S"], "access": "all" }
                ],
                "signatures": [
                    { "entity": "C", "type": "u32", "value": "42" },
                    { "entity": "S", "auto-traits": ["Send"] }
                ]
            }
        }),
    );
    // Without SignatureValue capability -> value slot is unsupported (not missing)
    let rep_no_val = run(
        &ds_val,
        caps_sig(&[SignatureCapability::SignatureDeclaredType]),
        vec![Observation::Signature {
            entity: id("C"),
            alternative: None,
            slot: "type".into(),
            value: "u32".into(),
        }],
    );
    assert_eq!(
        rep_no_val.groupings.by_slot_class["declared-type"]
            .counts
            .matched,
        1
    );
    assert_eq!(
        rep_no_val.groupings.by_slot_class["value"]
            .counts
            .unsupported,
        1
    );
    assert_eq!(
        rep_no_val.groupings.by_slot_class["value"].counts.missing,
        0
    );

    // With SignatureValue + SignatureAutoTrait: match value=42, match Send, extra Sync -> unexpected
    let rep_val = run(
        &ds_val,
        caps_sig(&[
            SignatureCapability::SignatureValue,
            SignatureCapability::SignatureAutoTrait,
        ]),
        vec![
            Observation::Signature {
                entity: id("C"),
                alternative: None,
                slot: "value".into(),
                value: "42".into(),
            },
            Observation::Signature {
                entity: id("S"),
                alternative: None,
                slot: "auto-traits[Send]".into(),
                value: "Send".into(),
            },
            Observation::Signature {
                entity: id("S"),
                alternative: None,
                slot: "auto-traits[Sync]".into(),
                value: "Sync".into(),
            },
        ],
    );
    assert_eq!(rep_val.groupings.by_slot_class["value"].counts.matched, 1);
    assert_eq!(
        rep_val.groupings.by_slot_class["auto-trait"].counts.matched,
        1
    );
    assert_eq!(
        rep_val.groupings.by_slot_class["auto-trait"]
            .counts
            .unexpected,
        1
    );

    // Enabled-but-omitted assertions for both `SignatureInferredType` and `SignatureValue`.
    let rep_infer_missing = evaluate(
        &ts_ds,
        &ObservationSet {
            adapter: "infer-omitted".into(),
            context: "esm".into(),
            capabilities: caps_sig(&[SignatureCapability::SignatureInferredType]),
            observations: vec![],
        },
    )
    .unwrap();
    assert_eq!(
        rep_infer_missing.groupings.by_slot_class["inferred-type"]
            .counts
            .missing,
        2
    );
    assert_eq!(
        rep_infer_missing.groupings.by_slot_class["inferred-type"]
            .counts
            .unsupported,
        0
    );

    let rep_val_missing = run(
        &ds_val,
        caps_sig(&[SignatureCapability::SignatureValue]),
        vec![],
    );
    assert_eq!(
        rep_val_missing.groupings.by_slot_class["value"]
            .counts
            .missing,
        1
    );
    assert_eq!(
        rep_val_missing.groupings.by_slot_class["value"]
            .counts
            .unsupported,
        0
    );
}

#[test]
fn corpus_report_weights_multi_context_projects_equally() {
    let ds_a = minimal_dataset(
        "rust",
        json!({
            "project": { "language": "rust", "name": "proj-a" },
            "contexts": [{ "id": "c1", "parameters": {} }, { "id": "c2", "parameters": {} }],
            "entities": [
                { "id": "E1", "kind": "type", "name": "E1", "path": "ctrl::E1", "unit": "u1", "contexts": ["c1"], "definitions": [] },
                { "id": "E2", "kind": "type", "name": "E2", "path": "ctrl::E2", "unit": "u1", "contexts": ["c2"], "definitions": [] },
                { "id": "E3", "kind": "type", "name": "E3", "path": "ctrl::E3", "unit": "u1", "contexts": ["c2"], "definitions": [] },
                { "id": "E4", "kind": "type", "name": "E4", "path": "ctrl::E4", "unit": "u1", "contexts": ["c2"], "definitions": [] }
            ]
        }),
    );
    let ds_b = minimal_dataset(
        "rust",
        json!({
            "project": { "language": "rust", "name": "proj-b" },
            "entities": [
                { "id": "B1", "kind": "type", "name": "B1", "path": "ctrl::B1", "unit": "u1", "definitions": [] }
            ]
        }),
    );
    let caps = caps_only(&[ObservationForm::Definition]);
    // proj-a c1: 1/1 matched; proj-a c2: 0/3 matched -> proj-a combined = 1/4 = 0.25
    let r_a1 = evaluate(
        &ds_a,
        &ObservationSet {
            adapter: "a".into(),
            context: "c1".into(),
            capabilities: caps.clone(),
            observations: vec![Observation::Definition {
                at: None,
                entity: id("E1"),
                out_of_profile: false,
            }],
        },
    )
    .unwrap();
    let r_a2 = evaluate(
        &ds_a,
        &ObservationSet {
            adapter: "a".into(),
            context: "c2".into(),
            capabilities: caps.clone(),
            observations: vec![],
        },
    )
    .unwrap();
    // proj-b c1: 1/1 matched -> proj-b combined = 1.0
    let r_b1 = evaluate(
        &ds_b,
        &ObservationSet {
            adapter: "a".into(),
            context: "c1".into(),
            capabilities: caps,
            observations: vec![Observation::Definition {
                at: None,
                entity: id("B1"),
                out_of_profile: false,
            }],
        },
    )
    .unwrap();

    let corpus = CorpusReport::aggregate("a", vec![r_a1, r_a2, r_b1]);
    // Unweighted mean over 2 projects: (0.25 + 1.0) / 2 = 0.625 (NOT (1+0+1)/3 = 0.6667!)
    assert_eq!(corpus.macro_rates.recall.included_projects, 2);
    assert!((corpus.macro_rates.recall.mean.unwrap() - 0.625).abs() < 1e-9);
    let def_macro = &corpus.macro_by_fact_kind["definition"];
    assert_eq!(def_macro.recall.included_projects, 2);
    assert!((def_macro.recall.mean.unwrap() - 0.625).abs() < 1e-9);
}

#[test]
fn scip_dart_csharp_separators_foreign_package_and_encoding_diagnostics() {
    use beholder_semantic_oracle::scip_adapter::convert_range;

    // 1. Dart SCIP symbol (`::` separator) matches Dart example `package:geometry/src/shapes.dart::Circle`.
    let dart_ds = load_spec_example("semantic-oracle-profile-dart.example.yml");
    let dart_circle = dart_ds["entities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == "shapes.Circle")
        .unwrap();
    let dloc = &dart_circle["definitions"][0]["at"];
    let mut dart_idx = Index::new();
    let mut ddoc = Document::new();
    ddoc.relative_path = dloc["path"].as_str().unwrap().into();
    ddoc.position_encoding = PositionEncoding::UTF32CodeUnitOffsetFromLineStart.into();
    let mut docc = Occurrence::new();
    docc.symbol = "scip-dart pub geometry 1.4.0 `package:geometry/src/shapes.dart`/Circle#".into();
    docc.symbol_roles = SymbolRole::Definition as i32;
    docc.range = vec![
        dloc["start"][0].as_i64().unwrap() as i32 - 1,
        dloc["start"][1].as_i64().unwrap() as i32 - 1,
        dloc["end"][1].as_i64().unwrap() as i32 - 1,
    ];
    ddoc.occurrences.push(docc);
    let mut dsym = SymbolInformation::new();
    dsym.symbol = "scip-dart pub geometry 1.4.0 `package:geometry/src/shapes.dart`/Circle#".into();
    dsym.kind = ScipKind::Class.into();
    ddoc.symbols.push(dsym);
    dart_idx.documents.push(ddoc);

    let dart_obs = adapt_index(&dart_idx, &dart_ds, "vm", None).unwrap();
    let dart_rep = evaluate(&dart_ds, &dart_obs).unwrap();
    assert_eq!(
        dart_rep.groupings.by_fact_kind["definition"].counts.matched,
        1
    );
    assert_eq!(
        dart_rep.groupings.by_fact_kind["definition"]
            .counts
            .wrong_target,
        0
    );

    // 2. C# SCIP parameter symbol uses plain dot (`Geometry.Shape.Scale.factor`), not `.(factor)`.
    let cs_ds = load_spec_example("semantic-oracle-profile-csharp.example.yml");
    let cs_factor = cs_ds["entities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == "Geometry.Shape.Scale.factor")
        .unwrap();
    let cloc = &cs_factor["definitions"][0]["at"];
    let mut cs_idx = Index::new();
    let mut cdoc = Document::new();
    cdoc.relative_path = cloc["path"].as_str().unwrap().into();
    cdoc.position_encoding = PositionEncoding::UTF32CodeUnitOffsetFromLineStart.into();
    let mut cocc = Occurrence::new();
    cocc.symbol = "scip-dotnet nuget Geometry 1.0.0.0 Geometry/Shape#Scale().(factor)".into();
    cocc.symbol_roles = SymbolRole::Definition as i32;
    cocc.range = vec![
        cloc["start"][0].as_i64().unwrap() as i32 - 1,
        cloc["start"][1].as_i64().unwrap() as i32 - 1,
        cloc["end"][1].as_i64().unwrap() as i32 - 1,
    ];
    cdoc.occurrences.push(cocc);
    let mut csym = SymbolInformation::new();
    csym.symbol = "scip-dotnet nuget Geometry 1.0.0.0 Geometry/Shape#Scale().(factor)".into();
    csym.kind = ScipKind::Parameter.into();
    cdoc.symbols.push(csym);
    cs_idx.documents.push(cdoc);

    let cs_obs = adapt_index(&cs_idx, &cs_ds, "debug", None).unwrap();
    let cs_rep = evaluate(&cs_ds, &cs_obs).unwrap();
    assert_eq!(
        cs_rep.groupings.by_fact_kind["definition"].counts.matched,
        1
    );
    assert_eq!(
        cs_rep.groupings.by_fact_kind["definition"]
            .counts
            .wrong_target,
        0
    );

    // 3. Foreign package with same module path (`src/shapes.ts`) stays External (NOT project-local).
    let ts_ds = load_spec_example("semantic-oracle-profile-typescript.example.yml");
    let idx_ref = ts_ds["references"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["at"]["path"] == "src/index.ts" && r["target"] == "shapes.Circle")
        .unwrap();
    let rloc = &idx_ref["at"];
    let mut foreign_idx = Index::new();
    let mut fdoc = Document::new();
    fdoc.relative_path = "src/index.ts".into();
    fdoc.position_encoding = PositionEncoding::UTF32CodeUnitOffsetFromLineStart.into();
    let mut focc = Occurrence::new();
    focc.symbol = "scip-typescript npm foreign-lib 1.0.0 `src/shapes.ts`/Circle#".into();
    focc.range = vec![
        rloc["start"][0].as_i64().unwrap() as i32 - 1,
        rloc["start"][1].as_i64().unwrap() as i32 - 1,
        rloc["end"][1].as_i64().unwrap() as i32 - 1,
    ];
    fdoc.occurrences.push(focc);
    foreign_idx.documents.push(fdoc);

    let foreign_obs = adapt_index(&foreign_idx, &ts_ds, "esm", None).unwrap();
    assert!(foreign_obs.observations.iter().any(|o| matches!(
        o,
        Observation::Reference {
            target: EntityKeyObs::External { distribution, .. },
            ..
        } if distribution == "foreign-lib"
    )));
    let foreign_rep = evaluate(&ts_ds, &foreign_obs).unwrap();
    assert_eq!(
        foreign_rep.groupings.by_disposition["resolved"]
            .counts
            .matched,
        0
    );
    assert_eq!(
        foreign_rep.groupings.by_disposition["resolved"]
            .counts
            .wrong_target,
        1
    );

    // Same module path in the project's own package (`@acme/geometry`) resolves locally and matches.
    let mut local_idx = foreign_idx.clone();
    local_idx.documents[0].occurrences[0].symbol =
        "scip-typescript npm @acme/geometry 0.1.0 `src/shapes.ts`/Circle#".into();
    let local_obs = adapt_index(&local_idx, &ts_ds, "esm", None).unwrap();
    assert!(local_obs.observations.iter().any(|o| matches!(
        o,
        Observation::Reference {
            target: EntityKeyObs::Project { path, .. },
            ..
        } if path == "\"src/shapes.ts\"#Circle"
    )));
    let local_rep = evaluate(&ts_ds, &local_obs).unwrap();
    assert_eq!(
        local_rep.groupings.by_disposition["resolved"]
            .counts
            .matched,
        1
    );
    assert_eq!(
        local_rep.groupings.by_disposition["resolved"]
            .counts
            .wrong_target,
        0
    );

    // 4. `convert_range` requires source bytes for UTF-8/UTF-16/Unspecified, preserves UTF-32.
    assert_eq!(
        convert_range(
            "src/u.rs",
            &[0, 22, 23],
            PositionEncoding::UTF8CodeUnitOffsetFromLineStart,
            None
        ),
        None
    );
    assert_eq!(
        convert_range(
            "src/u.rs",
            &[0, 19, 20],
            PositionEncoding::UTF16CodeUnitOffsetFromLineStart,
            None
        ),
        None
    );
    assert_eq!(
        convert_range(
            "src/u.rs",
            &[0, 18, 19],
            PositionEncoding::UnspecifiedPositionEncoding,
            None
        ),
        None
    );
    let utf32 = convert_range(
        "src/u.rs",
        &[0, 18, 19],
        PositionEncoding::UTF32CodeUnitOffsetFromLineStart,
        None,
    )
    .expect("UTF-32 converts without source text");
    assert_eq!((utf32.start_col, utf32.end_col), (19, 20));

    // `adapt_index` returns an explicit diagnostic naming the document when UTF-8 lacks source.
    let mut no_src_idx = Index::new();
    let mut ns_doc = Document::new();
    ns_doc.relative_path = "src/missing_bytes.rs".into();
    ns_doc.position_encoding = PositionEncoding::UTF8CodeUnitOffsetFromLineStart.into();
    let mut ns_occ = Occurrence::new();
    ns_occ.symbol = "rust-analyzer cargo tally 0.1.0 Counter#".into();
    ns_occ.range = vec![0, 1, 5];
    ns_doc.occurrences.push(ns_occ);
    no_src_idx.documents.push(ns_doc);
    let err = adapt_index(&no_src_idx, &ts_ds, "esm", None).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("src/missing_bytes.rs") && msg.contains("requires source text"),
        "unexpected error: {msg}"
    );

    // 5. Invalid/out-of-bounds occurrence range produces an observable error (never silently dropped).
    let mut oob_idx = Index::new();
    let mut oob_doc = Document::new();
    oob_doc.relative_path = "src/oob.rs".into();
    oob_doc.position_encoding = PositionEncoding::UTF8CodeUnitOffsetFromLineStart.into();
    oob_doc.text = "fn a() {}\n".into();
    let mut oob_occ = Occurrence::new();
    oob_occ.symbol = "rust-analyzer cargo tally 0.1.0 Counter#".into();
    oob_occ.range = vec![99, 0, 5];
    oob_doc.occurrences.push(oob_occ);
    oob_idx.documents.push(oob_doc);
    let oob_err = adapt_index(&oob_idx, &ts_ds, "esm", None).unwrap_err();
    let oob_msg = oob_err.to_string();
    assert!(
        oob_msg.contains("src/oob.rs") && oob_msg.contains("invalid or out-of-bounds"),
        "unexpected error: {oob_msg}"
    );
}

#[test]
fn evaluator_round2_regressions_siteless_dup_alt_dart_receiver_equiv_caps_stale_python() {
    // 1. Site-less definition wrong-kind scores `wrong_value` (not missing + unexpected).
    let ds_siteless = minimal_dataset(
        "rust",
        json!({
            "entities": [{
                "id": "M",
                "kind": "module",
                "name": "ctrl",
                "path": "ctrl",
                "unit": "u1",
                "definitions": []
            }]
        }),
    );
    let mut u_map = BTreeMap::new();
    u_map.insert("package".into(), "ctrl".into());
    u_map.insert("package-version".into(), "0.1.0".into());
    let rep_siteless = run(
        &ds_siteless,
        caps_only(&[ObservationForm::Definition]),
        vec![Observation::Definition {
            at: None,
            entity: EntityKeyObs::Project {
                unit: u_map.clone(),
                path: "ctrl".into(),
                kind: Some("type".into()),
            },
            out_of_profile: false,
        }],
    );
    let dsl = &rep_siteless.groupings.by_fact_kind["definition"].counts;
    assert_eq!((dsl.wrong_value, dsl.missing, dsl.unexpected), (1, 0, 0));

    // 2. Repeated abbreviated definition span (`type` at col 3..7 for `r#type`) -> 1 matched, 1 duplicate, precision 1.0.
    let ds_raw = minimal_dataset(
        "rust",
        json!({
            "entities": [{
                "id": "E1",
                "kind": "type",
                "name": "r#type",
                "path": "ctrl::type",
                "unit": "u1",
                "definitions": [{ "at": { "path": "src/a.txt", "start": [1, 1], "end": [1, 7], "text": "r#type" } }]
            }]
        }),
    );
    let rep_raw_dup = run(
        &ds_raw,
        caps_only(&[ObservationForm::Definition]),
        vec![
            Observation::Definition {
                at: Some(site("src/a.txt", 1, 3, 1, 7)),
                entity: EntityKeyObs::Project {
                    unit: u_map.clone(),
                    path: "ctrl::type".into(),
                    kind: Some("type".into()),
                },
                out_of_profile: false,
            },
            Observation::Definition {
                at: Some(site("src/a.txt", 1, 3, 1, 7)),
                entity: EntityKeyObs::Project {
                    unit: u_map,
                    path: "ctrl::type".into(),
                    kind: Some("type".into()),
                },
                out_of_profile: false,
            },
        ],
    );
    let drd = &rep_raw_dup.groupings.by_fact_kind["definition"];
    assert_eq!(drd.counts.matched, 1);
    assert_eq!(drd.counts.duplicate, 1);
    assert_eq!(drd.counts.unexpected, 0);
    assert_eq!(drd.precision, Some(1.0));

    // 3. Dart unnamed `.new` vs named `.named` constructor equivalence.
    let ds_dart = minimal_dataset(
        "dart",
        json!({
            "entities": [
                { "id": "C", "kind": "type", "language-kind": "class", "name": "C", "path": "lib::C", "unit": "u1", "definitions": [] },
                { "id": "C.new", "kind": "callable", "language-kind": "constructor", "path": "lib::C.new", "unit": "u1", "parent": "C", "definitions": [] },
                { "id": "C.named", "kind": "callable", "language-kind": "constructor", "name": "named", "path": "lib::C.named", "unit": "u1", "parent": "C", "definitions": [] },
                { "id": "main", "kind": "callable", "language-kind": "function", "name": "main", "path": "lib::main", "unit": "u1", "definitions": [] }
            ],
            "references": [
                { "at": { "path": "src/a.txt", "start": [2, 1], "end": [2, 2], "text": "C" }, "from": "main", "target": "C.new", "role": "construct" },
                { "at": { "path": "src/a.txt", "start": [3, 3], "end": [3, 8], "text": "named" }, "from": "main", "target": "C.named", "role": "construct" }
            ]
        }),
    );
    let rep_dart = run(
        &ds_dart,
        caps_only(&[ObservationForm::Reference]),
        vec![
            Observation::Reference {
                at: site("src/a.txt", 2, 1, 2, 2),
                target: id("C"),
                role: Some("construct".into()),
                from: Some(id("main")),
                out_of_profile: false,
            },
            Observation::Reference {
                at: site("src/a.txt", 3, 3, 3, 8),
                target: id("C"),
                role: Some("construct".into()),
                from: Some(id("main")),
                out_of_profile: false,
            },
        ],
    );
    let drc = &rep_dart.groupings.by_fact_kind["reference"].counts;
    assert_eq!(drc.matched, 1);
    assert_eq!(drc.equivalent, 1);
    assert_eq!(drc.wrong_target, 1);

    // 4. Rust & C# override/impl equivalence requires receiver evidence; rejects other receiver and ambiguous calls.
    for lang in ["rust", "csharp"] {
        let ds_recv = minimal_dataset(
            lang,
            json!({
                "entities": [
                    { "id": "T", "kind": "type", "name": "T", "path": "T", "unit": "u1", "definitions": [] },
                    { "id": "T.f", "kind": "callable", "name": "f", "path": "T.f", "unit": "u1", "parent": "T", "definitions": [] },
                    { "id": "A", "kind": "type", "name": "A", "path": "A", "unit": "u1", "definitions": [] },
                    { "id": "A.f", "kind": "callable", "name": "f", "path": "A.f", "unit": "u1", "parent": "A", "definitions": [] },
                    { "id": "B", "kind": "type", "name": "B", "path": "B", "unit": "u1", "definitions": [] },
                    { "id": "B.f", "kind": "callable", "name": "f", "path": "B.f", "unit": "u1", "parent": "B", "definitions": [] },
                    { "id": "caller_a", "kind": "callable", "name": "caller_a", "path": "caller_a", "unit": "u1", "definitions": [] },
                    { "id": "caller_ambig", "kind": "callable", "name": "caller_ambig", "path": "caller_ambig", "unit": "u1", "definitions": [] }
                ],
                "relations": [
                    { "kind": "implements", "from": "A", "to": "T" },
                    { "kind": "implements", "from": "B", "to": "T" },
                    { "kind": "overrides", "from": "A.f", "to": "T.f" },
                    { "kind": "overrides", "from": "B.f", "to": "T.f" }
                ],
                "references": [
                    // Line 2 in caller_a: `A` constructed then `.f()` called on same line -> receiver is A
                    { "at": { "path": "src/a.txt", "start": [2, 1], "end": [2, 2], "text": "A" }, "from": "caller_a", "target": "A", "role": "construct" },
                    { "at": { "path": "src/a.txt", "start": [2, 5], "end": [2, 6], "text": "f" }, "from": "caller_a", "target": "T.f", "role": "call" },
                    // Line 5 in caller_ambig: no receiver evidence at all
                    { "at": { "path": "src/a.txt", "start": [5, 5], "end": [5, 6], "text": "f" }, "from": "caller_ambig", "target": "T.f", "role": "call" }
                ]
            }),
        );
        // Positive: receiver A -> A.f matches as equivalent
        let rep_pos = run(
            &ds_recv,
            caps_only(&[ObservationForm::Reference]),
            vec![Observation::Reference {
                at: site("src/a.txt", 2, 5, 2, 6),
                target: id("A.f"),
                role: Some("call".into()),
                from: Some(id("caller_a")),
                out_of_profile: false,
            }],
        );
        assert_eq!(
            rep_pos.groupings.by_fact_kind["reference"].counts.matched, 1,
            "{lang}"
        );
        assert_eq!(
            rep_pos.groupings.by_fact_kind["reference"]
                .counts
                .equivalent,
            1,
            "{lang}"
        );

        // Negative: receiver A -> B.f MUST be wrong_target (not equivalent!)
        let rep_neg = run(
            &ds_recv,
            caps_only(&[ObservationForm::Reference]),
            vec![Observation::Reference {
                at: site("src/a.txt", 2, 5, 2, 6),
                target: id("B.f"),
                role: Some("call".into()),
                from: Some(id("caller_a")),
                out_of_profile: false,
            }],
        );
        assert_eq!(
            rep_neg.groupings.by_fact_kind["reference"].counts.matched, 0,
            "{lang}"
        );
        assert_eq!(
            rep_neg.groupings.by_fact_kind["reference"]
                .counts
                .wrong_target,
            1,
            "{lang}"
        );

        // Ambiguous / un-evidenced call -> A.f MUST stay uncredited (wrong_target)
        let rep_ambig = run(
            &ds_recv,
            caps_only(&[ObservationForm::Reference]),
            vec![Observation::Reference {
                at: site("src/a.txt", 5, 5, 5, 6),
                target: id("A.f"),
                role: Some("call".into()),
                from: Some(id("caller_ambig")),
                out_of_profile: false,
            }],
        );
        assert_eq!(
            rep_ambig.groupings.by_fact_kind["reference"].counts.matched, 0,
            "{lang}"
        );
        assert_eq!(
            rep_ambig.groupings.by_fact_kind["reference"]
                .counts
                .wrong_target,
            1,
            "{lang}"
        );
    }

    // 5. Key pass reuses target equivalence: TS `shapes.Circle.constructor` with role `read` -> `wrong_role` (NOT `wrong_target`).
    let ts_ds = load_spec_example("semantic-oracle-profile-typescript.example.yml");
    let construct_ref = ts_ds["references"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["role"] == "construct" && r["target"] == "shapes.Circle")
        .unwrap();
    let cloc = &construct_ref["at"];
    let csite = site(
        cloc["path"].as_str().unwrap(),
        cloc["start"][0].as_u64().unwrap() as usize,
        cloc["start"][1].as_u64().unwrap() as usize,
        cloc["end"][0].as_u64().unwrap() as usize,
        cloc["end"][1].as_u64().unwrap() as usize,
    );
    let rep_wrole = evaluate(
        &ts_ds,
        &ObservationSet {
            adapter: "ts-role".into(),
            context: "esm".into(),
            capabilities: caps_only(&[ObservationForm::Reference]),
            observations: vec![Observation::Reference {
                at: csite.clone(),
                target: id("shapes.Circle.constructor"),
                role: Some("read".into()),
                from: None,
                out_of_profile: false,
            }],
        },
    )
    .unwrap();
    assert_eq!(
        rep_wrole.groupings.by_fact_kind["reference"]
            .counts
            .wrong_role,
        1
    );
    assert_eq!(
        rep_wrole.groupings.by_fact_kind["reference"]
            .counts
            .wrong_target,
        0
    );

    // 6. Undeclared reference roles/form are marked `unsupported` before pairing & disposition credit.
    // (a) `reference_roles` limited to `read`: role-less obs at `construct` site does NOT earn construct recall!
    let mut read_only_caps = caps_only(&[ObservationForm::Reference]);
    read_only_caps.reference_roles.insert("read".into());
    let rep_read_only = evaluate(
        &ts_ds,
        &ObservationSet {
            adapter: "read-only".into(),
            context: "esm".into(),
            capabilities: read_only_caps,
            observations: vec![Observation::Reference {
                at: csite,
                target: id("shapes.Circle"),
                role: None,
                from: None,
                out_of_profile: false,
            }],
        },
    )
    .unwrap();
    assert_eq!(
        rep_read_only.groupings.by_role["construct"].counts.matched,
        0
    );
    assert_eq!(rep_read_only.groupings.by_role["construct"].recall, None);
    assert!(
        rep_read_only.groupings.by_role["construct"]
            .counts
            .unsupported
            >= 1
    );
    assert_eq!(
        rep_read_only.groupings.by_fact_kind["reference"]
            .counts
            .unexpected,
        1
    );

    // (b) Only Signature form declared, no observations: `nonexistent` reference does NOT earn matched credit!
    let rep_sig_only = evaluate(
        &ts_ds,
        &ObservationSet {
            adapter: "sig-only".into(),
            context: "esm".into(),
            capabilities: caps_sig(&[SignatureCapability::SignatureDeclaredType]),
            observations: vec![],
        },
    )
    .unwrap();
    assert_eq!(
        rep_sig_only.groupings.by_fact_kind["reference"]
            .counts
            .matched,
        0
    );
    assert_eq!(
        rep_sig_only.groupings.by_fact_kind["reference"].recall,
        None
    );
    assert_eq!(
        rep_sig_only.groupings.by_fact_kind["reference"].precision,
        None
    );
    assert!(
        rep_sig_only.groupings.by_fact_kind["reference"]
            .counts
            .unsupported
            >= 1
    );

    // 7. `eval_relations` excludes located stale relations while keeping site-less structural relations eligible.
    let rust_ds = load_spec_example("semantic-oracle-profile-rust.example.yml");
    let rep_stale_rel = evaluate(
        &rust_ds,
        &ObservationSet {
            adapter: "rel-stale".into(),
            context: "build".into(),
            capabilities: caps_only(&[ObservationForm::Document, ObservationForm::Relation]),
            observations: vec![
                Observation::Document {
                    path: "src/shapes.rs".into(),
                    sha256: Some(
                        "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff".into(),
                    ),
                },
                // Relation established in stale `src/shapes.rs` -> stale (not matched!)
                Observation::Relation {
                    kind: "implements".into(),
                    from: id("geometry.shapes.Circle"),
                    to: id("geometry.shapes.Area"),
                    name: None,
                },
                // Structural relation without `at` -> remains eligible and matches!
                Observation::Relation {
                    kind: "overrides".into(),
                    from: id("geometry.shapes.Circle-as-Area.area"),
                    to: id("geometry.shapes.Area.area"),
                    name: None,
                },
            ],
        },
    )
    .unwrap();
    let rsc = &rep_stale_rel.groupings.by_fact_kind["relation"].counts;
    assert_eq!(rsc.matched, 1); // only structural `overrides`
    assert!(rsc.stale >= 3); // implements fact + inherits fact + implements obs
    assert_eq!(rsc.unexpected, 0);

    // 8. Python per-alternative unstated slots: `f(x)` at A vs `f(x: int)` at B.
    let ds_py_alt = minimal_dataset(
        "python",
        json!({
            "entities": [{ "id": "F", "kind": "callable", "name": "f", "path": "ctrl.f", "unit": "u1", "definitions": [] }],
            "public-api": {
                "members": [{ "distribution": "d1", "entity": "F", "paths": ["ctrl.f"], "access": "all" }],
                "signatures": [{
                    "entity": "F",
                    "alternatives": [
                        {
                            "at": { "path": "src/a.txt", "start": [1, 1], "end": [1, 5], "text": "def f" },
                            "parameters": [{ "name": "x" }]
                        },
                        {
                            "at": { "path": "src/a.txt", "start": [4, 1], "end": [4, 5], "text": "def f" },
                            "parameters": [{ "name": "x", "type": "int" }]
                        }
                    ]
                }]
            }
        }),
    );
    let site_a = site("src/a.txt", 1, 1, 1, 5);
    let rep_py_alt = run(
        &ds_py_alt,
        caps_sig(&[SignatureCapability::SignatureDeclaredType]),
        vec![
            // Existing unannotated parameter at A -> out-of-profile (excluded from precision)
            Observation::Signature {
                entity: id("F"),
                alternative: Some(site_a.clone()),
                slot: "parameters[0].type".into(),
                value: "int".into(),
            },
            // Extra parameter index 1 at A -> unexpected (penalizes precision)
            Observation::Signature {
                entity: id("F"),
                alternative: Some(site_a),
                slot: "parameters[1].type".into(),
                value: "str".into(),
            },
        ],
    );
    let pyc = &rep_py_alt.groupings.by_fact_kind["signature"].counts;
    assert_eq!(pyc.out_of_profile, 1);
    assert_eq!(pyc.unexpected, 1);
}

#[test]
fn evaluator_round3_regressions_scoped_npm_receiver_quotes_caps_and_stale_extensions() {
    // 1. Scoped npm distribution (`@acme/geometry`) vs unscoped foreign package matching project label (`geometry`) + dot-package fallback.
    let ts_ds = load_spec_example("semantic-oracle-profile-typescript.example.yml");
    let idx_ref = ts_ds["references"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["at"]["path"] == "src/index.ts" && r["target"] == "shapes.Circle")
        .unwrap();
    let rloc = &idx_ref["at"];
    let make_ts_index = |symbol: &str| {
        let mut index = Index::new();
        let mut doc = Document::new();
        doc.relative_path = "src/index.ts".into();
        doc.position_encoding = PositionEncoding::UTF32CodeUnitOffsetFromLineStart.into();
        let mut occ = Occurrence::new();
        occ.symbol = symbol.into();
        occ.range = vec![
            rloc["start"][0].as_i64().unwrap() as i32 - 1,
            rloc["start"][1].as_i64().unwrap() as i32 - 1,
            rloc["end"][1].as_i64().unwrap() as i32 - 1,
        ];
        doc.occurrences.push(occ);
        index.documents.push(doc);
        index
    };
    // Unscoped `geometry` must stay External (NOT local even though project.name == "geometry").
    let unscoped_obs = adapt_index(
        &make_ts_index("scip-typescript npm geometry 3.0.0 `src/shapes.ts`/Circle#"),
        &ts_ds,
        "esm",
        None,
    )
    .unwrap();
    assert!(unscoped_obs.observations.iter().any(|o| matches!(
        o,
        Observation::Reference {
            target: EntityKeyObs::External { distribution, .. },
            ..
        } if distribution == "geometry"
    )));
    let unscoped_rep = evaluate(&ts_ds, &unscoped_obs).unwrap();
    assert_eq!(
        unscoped_rep.groupings.by_disposition["resolved"]
            .counts
            .matched,
        0
    );
    assert_eq!(
        unscoped_rep.groupings.by_disposition["resolved"]
            .counts
            .wrong_target,
        1
    );
    // Dot-package fallback `.` still resolves to project unit `src/shapes.ts`.
    let dot_obs = adapt_index(
        &make_ts_index("scip-typescript npm . . `src/shapes.ts`/Circle#"),
        &ts_ds,
        "esm",
        None,
    )
    .unwrap();
    let dot_rep = evaluate(&ts_ds, &dot_obs).unwrap();
    assert_eq!(
        dot_rep.groupings.by_disposition["resolved"].counts.matched,
        1
    );

    // 2a. Rust `let b = B; let _ = A; b.f();` — preceding `A` on the same line is a separate statement
    // (gap == 4) and `from` constructs both B and A, so NEITHER A.f nor B.f gets equivalent credit.
    let ds_rust_stmt = minimal_dataset(
        "rust",
        json!({
            "entities": [
                { "id": "T", "kind": "type", "name": "T", "path": "T", "unit": "u1", "definitions": [] },
                { "id": "T.f", "kind": "callable", "name": "f", "path": "T.f", "unit": "u1", "parent": "T", "definitions": [] },
                { "id": "A", "kind": "type", "name": "A", "path": "A", "unit": "u1", "definitions": [] },
                { "id": "A.f", "kind": "callable", "name": "f", "path": "A.f", "unit": "u1", "parent": "A", "definitions": [] },
                { "id": "B", "kind": "type", "name": "B", "path": "B", "unit": "u1", "definitions": [] },
                { "id": "B.f", "kind": "callable", "name": "f", "path": "B.f", "unit": "u1", "parent": "B", "definitions": [] },
                { "id": "caller", "kind": "callable", "name": "caller", "path": "caller", "unit": "u1", "definitions": [] }
            ],
            "relations": [
                { "kind": "implements", "from": "A", "to": "T" },
                { "kind": "implements", "from": "B", "to": "T" },
                { "kind": "overrides", "from": "A.f", "to": "T.f" },
                { "kind": "overrides", "from": "B.f", "to": "T.f" }
            ],
            "references": [
                { "at": { "path": "src/a.txt", "start": [1, 9], "end": [1, 10], "text": "B" }, "from": "caller", "target": "B", "role": "construct" },
                { "at": { "path": "src/a.txt", "start": [2, 9], "end": [2, 10], "text": "A" }, "from": "caller", "target": "A", "role": "construct" },
                { "at": { "path": "src/a.txt", "start": [2, 14], "end": [2, 15], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
            ]
        }),
    );
    for candidate in ["A.f", "B.f"] {
        let rep = run(
            &ds_rust_stmt,
            caps_only(&[ObservationForm::Reference]),
            vec![Observation::Reference {
                at: site("src/a.txt", 2, 14, 2, 15),
                target: id(candidate),
                role: Some("call".into()),
                from: Some(id("caller")),
                out_of_profile: false,
            }],
        );
        assert_eq!(
            rep.groupings.by_fact_kind["reference"].counts.matched, 0,
            "uncertain receiver must not credit {candidate}"
        );
        assert_eq!(
            rep.groupings.by_fact_kind["reference"].counts.wrong_target,
            1
        );
    }

    // 2b. C# `new A().f()` where `construct` targets constructor `A..ctor` (even with B constructed earlier):
    // A.f matches as equivalent; B.f scores wrong_target.
    let ds_cs_ctor = minimal_dataset(
        "csharp",
        json!({
            "entities": [
                { "id": "T", "kind": "type", "name": "T", "path": "T", "unit": "u1", "definitions": [] },
                { "id": "T.f", "kind": "callable", "name": "f", "path": "T.f", "unit": "u1", "parent": "T", "definitions": [] },
                { "id": "A", "kind": "type", "name": "A", "path": "A", "unit": "u1", "definitions": [] },
                { "id": "A..ctor", "kind": "callable", "language-kind": "constructor", "name": ".ctor", "path": "A..ctor", "unit": "u1", "parent": "A", "definitions": [] },
                { "id": "A.f", "kind": "callable", "name": "f", "path": "A.f", "unit": "u1", "parent": "A", "definitions": [] },
                { "id": "B", "kind": "type", "name": "B", "path": "B", "unit": "u1", "definitions": [] },
                { "id": "B..ctor", "kind": "callable", "language-kind": "constructor", "name": ".ctor", "path": "B..ctor", "unit": "u1", "parent": "B", "definitions": [] },
                { "id": "B.f", "kind": "callable", "name": "f", "path": "B.f", "unit": "u1", "parent": "B", "definitions": [] },
                { "id": "caller", "kind": "callable", "name": "caller", "path": "caller", "unit": "u1", "definitions": [] }
            ],
            "relations": [
                { "kind": "inherits", "from": "A", "to": "T" },
                { "kind": "inherits", "from": "B", "to": "T" },
                { "kind": "overrides", "from": "A.f", "to": "T.f" },
                { "kind": "overrides", "from": "B.f", "to": "T.f" }
            ],
            "references": [
                { "at": { "path": "src/a.txt", "start": [1, 13], "end": [1, 14], "text": "B" }, "from": "caller", "target": "B..ctor", "role": "construct" },
                // `new A().f()`: `A` at 2:5..6, `().` is 3 chars, `f` at 2:9..10
                { "at": { "path": "src/a.txt", "start": [2, 5], "end": [2, 6], "text": "A" }, "from": "caller", "target": "A..ctor", "role": "construct" },
                { "at": { "path": "src/a.txt", "start": [2, 9], "end": [2, 10], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
            ]
        }),
    );
    let rep_cs_ok = run(
        &ds_cs_ctor,
        caps_only(&[ObservationForm::Reference]),
        vec![Observation::Reference {
            at: site("src/a.txt", 2, 9, 2, 10),
            target: id("A.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_cs_ok.groupings.by_fact_kind["reference"].counts.matched,
        1
    );
    assert_eq!(
        rep_cs_ok.groupings.by_fact_kind["reference"]
            .counts
            .equivalent,
        1
    );
    let rep_cs_wrong = run(
        &ds_cs_ctor,
        caps_only(&[ObservationForm::Reference]),
        vec![Observation::Reference {
            at: site("src/a.txt", 2, 9, 2, 10),
            target: id("B.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_cs_wrong.groupings.by_fact_kind["reference"]
            .counts
            .matched,
        0
    );
    assert_eq!(
        rep_cs_wrong.groupings.by_fact_kind["reference"]
            .counts
            .wrong_target,
        1
    );

    // 3. Quote-inclusive alternate spans for Go import, Dart export, and TypeScript export (while rejecting
    // expanded spans on non-string identifier sites like `Circle`).
    let go_ds = load_spec_example("semantic-oracle-profile-go.example.yml");
    let rep_go_q = evaluate(
        &go_ds,
        &ObservationSet {
            adapter: "go-q".into(),
            context: "linux".into(),
            capabilities: caps_only(&[ObservationForm::Reference]),
            observations: vec![Observation::Reference {
                at: site("shapes.go", 3, 8, 3, 15),
                target: id("ext.embed"),
                role: Some("import".into()),
                from: Some(id("geometry")),
                out_of_profile: false,
            }],
        },
    )
    .unwrap();
    assert_eq!(
        rep_go_q.groupings.by_fact_kind["reference"].counts.matched,
        1
    );
    assert_eq!(
        rep_go_q.groupings.by_fact_kind["reference"]
            .counts
            .equivalent,
        1
    );
    assert_eq!(
        rep_go_q.groupings.by_fact_kind["reference"]
            .counts
            .unexpected,
        0
    );

    let dart_ds = load_spec_example("semantic-oracle-profile-dart.example.yml");
    let rep_dart_q = evaluate(
        &dart_ds,
        &ObservationSet {
            adapter: "dart-q".into(),
            context: "vm".into(),
            capabilities: caps_only(&[ObservationForm::Reference]),
            observations: vec![Observation::Reference {
                at: site("lib/geometry.dart", 1, 8, 1, 25),
                target: id("shapes-library"),
                role: Some("export".into()),
                from: Some(id("geometry-library")),
                out_of_profile: false,
            }],
        },
    )
    .unwrap();
    assert_eq!(
        rep_dart_q.groupings.by_fact_kind["reference"]
            .counts
            .matched,
        1
    );
    assert_eq!(
        rep_dart_q.groupings.by_fact_kind["reference"]
            .counts
            .equivalent,
        1
    );

    let rep_ts_q = evaluate(
        &ts_ds,
        &ObservationSet {
            adapter: "ts-q".into(),
            context: "esm".into(),
            capabilities: caps_only(&[ObservationForm::Reference]),
            observations: vec![
                // Valid quote-inclusive module specifier string at src/index.ts:1:30..44 (vs 31..43)
                Observation::Reference {
                    at: site("src/index.ts", 1, 30, 1, 44),
                    target: id("shapes"),
                    role: Some("export".into()),
                    from: Some(id("index")),
                    out_of_profile: false,
                },
                // Invalid expanded span on identifier `Circle` at src/index.ts:1:9..17 (vs 10..16) -> unexpected!
                Observation::Reference {
                    at: site("src/index.ts", 1, 9, 1, 17),
                    target: id("shapes.Circle"),
                    role: Some("export".into()),
                    from: Some(id("index")),
                    out_of_profile: false,
                },
            ],
        },
    )
    .unwrap();
    assert_eq!(
        rep_ts_q.groupings.by_disposition["resolved"].counts.matched,
        1
    );
    assert_eq!(
        rep_ts_q.groupings.by_disposition["resolved"]
            .counts
            .equivalent,
        1
    );
    assert_eq!(
        rep_ts_q.groupings.by_fact_kind["reference"]
            .counts
            .unexpected,
        1
    );

    // 4. Capability checks run BEFORE pairing for ALL forms (relations, memberships, definitions,
    // declared/effective visibility, public API members, extensions).
    let rust_ds = load_spec_example("semantic-oracle-profile-rust.example.yml");
    let mut impl_only_caps = caps_only(&[ObservationForm::Relation]);
    impl_only_caps.relation_kinds.insert("implements".into());
    let mut pin_key = BTreeMap::new();
    pin_key.insert("entity".into(), json!("geometry.Pin"));
    let mut pin_vals = BTreeMap::new();
    pin_vals.insert("macro".into(), json!("geometry.marker"));
    pin_vals.insert(
        "invocation".into(),
        json!({"path": "src/lib.rs", "start": [21, 1], "end": [21, 7], "text": "marker"}),
    );
    let rep_undeclared = evaluate(
        &rust_ds,
        &ObservationSet {
            adapter: "impl-only".into(),
            context: "build".into(),
            capabilities: impl_only_caps,
            observations: vec![
                // Restricted relation kind `overrides` (not in `implements`)
                Observation::Relation {
                    kind: "overrides".into(),
                    from: id("geometry.shapes.Circle-as-Area.area"),
                    to: id("geometry.shapes.Area.area"),
                    name: None,
                },
                // Undeclared forms
                Observation::Membership {
                    path: "src/shapes.rs".into(),
                    unit: beholder_semantic_oracle::eval::UnitKeyObs::Id("geometry-lib".into()),
                },
                Observation::Definition {
                    at: Some(site("src/shapes.rs", 7, 12, 7, 18)),
                    entity: id("geometry.shapes.Circle"),
                    out_of_profile: false,
                },
                Observation::DeclaredVisibility {
                    entity: id("geometry.shapes.Circle"),
                    value: "pub".into(),
                },
                Observation::EffectiveVisibility {
                    entity: id("geometry.shapes.Circle"),
                    boundary: "external".into(),
                    access: "all".into(),
                    scope: None,
                    within: None,
                    value: None,
                },
                Observation::PublicApiMember {
                    distribution: "geometry".into(),
                    entity: id("geometry.shapes.Circle"),
                    path: "geometry::shapes::Circle".into(),
                    access: Some("all".into()),
                },
                Observation::Extension {
                    kind: "rust:macro-expansion".into(),
                    key: pin_key.clone(),
                    values: pin_vals.clone(),
                },
            ],
        },
    )
    .unwrap();
    assert_eq!(
        rep_undeclared.groupings.by_role["overrides"].counts.matched,
        0
    );
    assert_eq!(
        rep_undeclared.groupings.by_role["overrides"]
            .counts
            .unsupported,
        2
    );
    for form in [
        "membership",
        "definition",
        "declared-visibility",
        "effective-visibility",
        "public-api-member",
        "extension",
    ] {
        assert_eq!(
            rep_undeclared.groupings.by_fact_kind[form].counts.matched, 0,
            "undeclared form `{form}` must not earn matched credit"
        );
        assert!(
            rep_undeclared.groupings.by_fact_kind[form]
                .counts
                .unsupported
                >= 1,
            "undeclared form `{form}` facts must be unsupported"
        );
    }

    // 5. `eval_extensions` marks located facts & observations in stale documents as `stale`
    // before pairing, while keeping site-less extensions (`rust:reachable-unnameable`) eligible.
    let mut ext_caps = caps_only(&[ObservationForm::Document, ObservationForm::Extension]);
    ext_caps.extensions.insert("rust:macro-expansion".into());
    ext_caps
        .extensions
        .insert("rust:reachable-unnameable".into());
    let rep_stale_ext = evaluate(
        &rust_ds,
        &ObservationSet {
            adapter: "ext-stale".into(),
            context: "build".into(),
            capabilities: ext_caps,
            observations: vec![
                Observation::Document {
                    path: "src/lib.rs".into(),
                    sha256: Some(
                        "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee".into(),
                    ),
                },
                Observation::Extension {
                    kind: "rust:macro-expansion".into(),
                    key: pin_key,
                    values: pin_vals,
                },
            ],
        },
    )
    .unwrap();
    let me = &rep_stale_ext.groupings.by_role["rust:macro-expansion"].counts;
    assert_eq!(me.stale, 3); // 2 facts (lines 21 & 22) + 1 obs
    assert_eq!(me.matched, 0);
    assert_eq!(me.missing, 0);
    assert_eq!(me.unexpected, 0);
    // Site-less `rust:reachable-unnameable` stays eligible (missing, NOT stale).
    let ru = &rep_stale_ext.groupings.by_role["rust:reachable-unnameable"].counts;
    assert_eq!(ru.stale, 0);
    assert!(ru.missing >= 1);

    // 6. Exact npm package identity: `@acme/geo_tools` vs distinct `@acme/geo-tools`.
    let mut ts_us_ds = ts_ds.clone();
    ts_us_ds["distributions"][0]["name"] = json!("@acme/geo_tools");
    let us_ok_obs = adapt_index(
        &make_ts_index("scip-typescript npm @acme/geo_tools 3.0.0 `src/shapes.ts`/Circle#"),
        &ts_us_ds,
        "esm",
        None,
    )
    .unwrap();
    let us_ok_rep = evaluate(&ts_us_ds, &us_ok_obs).unwrap();
    assert_eq!(
        us_ok_rep.groupings.by_disposition["resolved"]
            .counts
            .matched,
        1
    );

    let hyphen_obs = adapt_index(
        &make_ts_index("scip-typescript npm @acme/geo-tools 3.0.0 `src/shapes.ts`/Circle#"),
        &ts_us_ds,
        "esm",
        None,
    )
    .unwrap();
    assert!(hyphen_obs.observations.iter().any(|o| matches!(
        o,
        Observation::Reference {
            target: EntityKeyObs::External { distribution, .. },
            ..
        } if distribution == "@acme/geo-tools"
    )));
    let hyphen_rep = evaluate(&ts_us_ds, &hyphen_obs).unwrap();
    assert_eq!(
        hyphen_rep.groupings.by_disposition["resolved"]
            .counts
            .matched,
        0
    );
    assert_eq!(
        hyphen_rep.groupings.by_disposition["resolved"]
            .counts
            .wrong_target,
        1
    );

    // 7. Direct receiver selection with preceding B construction:
    // (a) Rust unit struct `A.f()` (construct at 2:1..2, call at 2:3..4) -> A.f equivalent, B.f wrong_target.
    let mut ds_rust_direct = ds_rust_stmt.clone();
    ds_rust_direct["references"] = json!([
        { "at": { "path": "src/a.txt", "start": [1, 9], "end": [1, 10], "text": "B" }, "from": "caller", "target": "B", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [2, 1], "end": [2, 2], "text": "A" }, "from": "caller", "target": "A", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [2, 3], "end": [2, 4], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
    ]);
    let rep_rust_direct_ok = run(
        &ds_rust_direct,
        caps_only(&[ObservationForm::Reference]),
        vec![Observation::Reference {
            at: site("src/a.txt", 2, 3, 2, 4),
            target: id("A.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_rust_direct_ok.groupings.by_fact_kind["reference"]
            .counts
            .matched,
        1
    );
    assert_eq!(
        rep_rust_direct_ok.groupings.by_fact_kind["reference"]
            .counts
            .equivalent,
        1
    );
    let rep_rust_direct_wrong = run(
        &ds_rust_direct,
        caps_only(&[ObservationForm::Reference]),
        vec![Observation::Reference {
            at: site("src/a.txt", 2, 3, 2, 4),
            target: id("B.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_rust_direct_wrong.groupings.by_fact_kind["reference"]
            .counts
            .wrong_target,
        1
    );

    // (b) C# `new A(1).f()`, `new A(new B()).f()`, `new A(42).f()`, and `new A();b.f()`:
    // Balanced-delimiter source scanning selects `A` for nested/argument constructors
    // and rejects `B` / separate statements, while without source files nested/4-col gaps
    // stay safely uncredited (never falsely crediting constructor arguments).
    struct MemFiles(BTreeMap<String, Vec<u8>>);
    impl beholder_semantic_oracle::project::ProjectFiles for MemFiles {
        fn tracked(&self) -> anyhow::Result<Vec<String>> {
            Ok(self.0.keys().cloned().collect())
        }

        fn read(&self, path: &str) -> anyhow::Result<Option<Vec<u8>>> {
            Ok(self.0.get(path).cloned())
        }
    }
    let eval_with_src = |ds: &serde_json::Value,
                         src: &str,
                         obs: Vec<Observation>|
     -> beholder_semantic_oracle::eval::EvaluationReport {
        let mut map = BTreeMap::new();
        map.insert("src/a.txt".to_owned(), src.as_bytes().to_vec());
        let files = MemFiles(map);
        beholder_semantic_oracle::eval::evaluate_with_files(
            ds,
            &ObservationSet {
                adapter: "controlled".into(),
                context: "c1".into(),
                capabilities: caps_only(&[ObservationForm::Reference]),
                observations: obs,
            },
            Some(&files),
        )
        .unwrap()
    };

    // (b1) C# `new A(1).f()` with source text -> A.f matched + equivalent, B.f wrong_target.
    let mut ds_cs_arg = ds_cs_ctor.clone();
    ds_cs_arg["references"] = json!([
        { "at": { "path": "src/a.txt", "start": [1, 13], "end": [1, 14], "text": "B" }, "from": "caller", "target": "B..ctor", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [2, 5], "end": [2, 6], "text": "A" }, "from": "caller", "target": "A..ctor", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [2, 10], "end": [2, 11], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
    ]);
    let cs_arg_src = "var b = new B();\nnew A(1).f();\n";
    let rep_cs_arg_ok = eval_with_src(
        &ds_cs_arg,
        cs_arg_src,
        vec![Observation::Reference {
            at: site("src/a.txt", 2, 10, 2, 11),
            target: id("A.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_cs_arg_ok.groupings.by_fact_kind["reference"]
            .counts
            .matched,
        1
    );
    assert_eq!(
        rep_cs_arg_ok.groupings.by_fact_kind["reference"]
            .counts
            .equivalent,
        1
    );
    let rep_cs_arg_wrong = eval_with_src(
        &ds_cs_arg,
        cs_arg_src,
        vec![Observation::Reference {
            at: site("src/a.txt", 2, 10, 2, 11),
            target: id("B.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_cs_arg_wrong.groupings.by_fact_kind["reference"]
            .counts
            .wrong_target,
        1
    );

    // (b2) C# nested constructor `new A(new B()).f();`:
    // With source -> A.f matched + equivalent, B.f wrong_target.
    // Without source -> neither A.f nor B.f receives false credit.
    let mut ds_cs_nested = ds_cs_ctor.clone();
    ds_cs_nested["references"] = json!([
        { "at": { "path": "src/a.txt", "start": [1, 5], "end": [1, 6], "text": "A" }, "from": "caller", "target": "A..ctor", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [1, 11], "end": [1, 12], "text": "B" }, "from": "caller", "target": "B..ctor", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [1, 16], "end": [1, 17], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
    ]);
    let nested_src = "new A(new B()).f();\n";
    let rep_nested_a = eval_with_src(
        &ds_cs_nested,
        nested_src,
        vec![Observation::Reference {
            at: site("src/a.txt", 1, 16, 1, 17),
            target: id("A.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_nested_a.groupings.by_fact_kind["reference"]
            .counts
            .matched,
        1
    );
    assert_eq!(
        rep_nested_a.groupings.by_fact_kind["reference"]
            .counts
            .equivalent,
        1
    );

    let rep_nested_b = eval_with_src(
        &ds_cs_nested,
        nested_src,
        vec![Observation::Reference {
            at: site("src/a.txt", 1, 16, 1, 17),
            target: id("B.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_nested_b.groupings.by_fact_kind["reference"]
            .counts
            .matched,
        0
    );
    assert_eq!(
        rep_nested_b.groupings.by_fact_kind["reference"]
            .counts
            .wrong_target,
        1
    );

    // Without source files, `new A(new B()).f()` MUST NOT credit B.f (stays uncredited).
    let rep_nested_nosrc_b = run(
        &ds_cs_nested,
        caps_only(&[ObservationForm::Reference]),
        vec![Observation::Reference {
            at: site("src/a.txt", 1, 16, 1, 17),
            target: id("B.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_nested_nosrc_b.groupings.by_fact_kind["reference"]
            .counts
            .matched,
        0
    );
    assert_eq!(
        rep_nested_nosrc_b.groupings.by_fact_kind["reference"]
            .counts
            .wrong_target,
        1
    );

    // (b3) Identical spans disambiguated by source: `new A(42).f();` vs `new A();b.f();`
    let mut ds_cs_42 = ds_cs_ctor.clone();
    ds_cs_42["references"] = json!([
        { "at": { "path": "src/a.txt", "start": [1, 13], "end": [1, 14], "text": "B" }, "from": "caller", "target": "B..ctor", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [2, 5], "end": [2, 6], "text": "A" }, "from": "caller", "target": "A..ctor", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [2, 11], "end": [2, 12], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
    ]);
    let rep_42 = eval_with_src(
        &ds_cs_42,
        "var b = new B();\nnew A(42).f();\n",
        vec![Observation::Reference {
            at: site("src/a.txt", 2, 11, 2, 12),
            target: id("A.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(rep_42.groupings.by_fact_kind["reference"].counts.matched, 1);
    assert_eq!(
        rep_42.groupings.by_fact_kind["reference"].counts.equivalent,
        1
    );

    let rep_sep_stmt = eval_with_src(
        &ds_cs_42,
        "var b = new B();\nnew A();b.f();\n",
        vec![Observation::Reference {
            at: site("src/a.txt", 2, 11, 2, 12),
            target: id("A.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_sep_stmt.groupings.by_fact_kind["reference"]
            .counts
            .matched,
        0
    );
    assert_eq!(
        rep_sep_stmt.groupings.by_fact_kind["reference"]
            .counts
            .wrong_target,
        1
    );

    // (b4) Parenthesized `(new A(new B())).f()` vs explicit cast `((T)new A(new B())).f()` and `((A)x).f()`:
    // Uncast parenthesized expression credits `A.f`; cast to `T` makes `T` the static type and rejects `A.f` & `B.f`.
    let mut ds_cs_paren = ds_cs_ctor.clone();
    ds_cs_paren["references"] = json!([
        { "at": { "path": "src/a.txt", "start": [1, 6], "end": [1, 7], "text": "A" }, "from": "caller", "target": "A..ctor", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [1, 12], "end": [1, 13], "text": "B" }, "from": "caller", "target": "B..ctor", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [1, 18], "end": [1, 19], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
    ]);
    let rep_paren_a = eval_with_src(
        &ds_cs_paren,
        "(new A(new B())).f();\n",
        vec![Observation::Reference {
            at: site("src/a.txt", 1, 18, 1, 19),
            target: id("A.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_paren_a.groupings.by_fact_kind["reference"]
            .counts
            .matched,
        1
    );
    assert_eq!(
        rep_paren_a.groupings.by_fact_kind["reference"]
            .counts
            .equivalent,
        1
    );

    let mut ds_cs_cast_t = ds_cs_ctor.clone();
    ds_cs_cast_t["references"] = json!([
        { "at": { "path": "src/a.txt", "start": [1, 3], "end": [1, 4], "text": "T" }, "from": "caller", "target": "T", "role": "type" },
        { "at": { "path": "src/a.txt", "start": [1, 9], "end": [1, 10], "text": "A" }, "from": "caller", "target": "A..ctor", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [1, 15], "end": [1, 16], "text": "B" }, "from": "caller", "target": "B..ctor", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [1, 21], "end": [1, 22], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
    ]);
    for candidate in ["A.f", "B.f"] {
        let rep_cast = eval_with_src(
            &ds_cs_cast_t,
            "((T)new A(new B())).f();\n",
            vec![Observation::Reference {
                at: site("src/a.txt", 1, 21, 1, 22),
                target: id(candidate),
                role: Some("call".into()),
                from: Some(id("caller")),
                out_of_profile: false,
            }],
        );
        assert_eq!(
            rep_cast.groupings.by_fact_kind["reference"].counts.matched, 0,
            "cast to T must not credit {candidate}"
        );
        assert_eq!(
            rep_cast.groupings.by_fact_kind["reference"]
                .counts
                .wrong_target,
            1
        );
    }

    // Cast to `A`: `((A)x).f()` has static receiver type `A` -> credits `A.f`, rejects `B.f`.
    let mut ds_cs_cast_a = ds_cs_ctor.clone();
    ds_cs_cast_a["references"] = json!([
        { "at": { "path": "src/a.txt", "start": [1, 3], "end": [1, 4], "text": "A" }, "from": "caller", "target": "A", "role": "type" },
        { "at": { "path": "src/a.txt", "start": [1, 8], "end": [1, 9], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
    ]);
    let rep_cast_a = eval_with_src(
        &ds_cs_cast_a,
        "((A)x).f();\n",
        vec![Observation::Reference {
            at: site("src/a.txt", 1, 8, 1, 9),
            target: id("A.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_cast_a.groupings.by_fact_kind["reference"]
            .counts
            .matched,
        1
    );
    assert_eq!(
        rep_cast_a.groupings.by_fact_kind["reference"]
            .counts
            .equivalent,
        1
    );

    // Extra parens around cast operand `((T)(new A(new B()))).f()` and control-flow
    // header `if (cond) new A(new B()).f();`:
    let mut ds_cs_cast_t_paren = ds_cs_ctor.clone();
    ds_cs_cast_t_paren["references"] = json!([
        { "at": { "path": "src/a.txt", "start": [1, 3], "end": [1, 4], "text": "T" }, "from": "caller", "target": "T", "role": "type" },
        { "at": { "path": "src/a.txt", "start": [1, 10], "end": [1, 11], "text": "A" }, "from": "caller", "target": "A..ctor", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [1, 16], "end": [1, 17], "text": "B" }, "from": "caller", "target": "B..ctor", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [1, 23], "end": [1, 24], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
    ]);
    let rep_cast_t_paren = eval_with_src(
        &ds_cs_cast_t_paren,
        "((T)(new A(new B()))).f();\n",
        vec![Observation::Reference {
            at: site("src/a.txt", 1, 23, 1, 24),
            target: id("A.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_cast_t_paren.groupings.by_fact_kind["reference"]
            .counts
            .wrong_target,
        1
    );

    let mut ds_cs_if = ds_cs_ctor.clone();
    ds_cs_if["references"] = json!([
        { "at": { "path": "src/a.txt", "start": [1, 15], "end": [1, 16], "text": "A" }, "from": "caller", "target": "A..ctor", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [1, 21], "end": [1, 22], "text": "B" }, "from": "caller", "target": "B..ctor", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [1, 26], "end": [1, 27], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
    ]);
    let rep_if = eval_with_src(
        &ds_cs_if,
        "if (cond) new A(new B()).f();\n",
        vec![Observation::Reference {
            at: site("src/a.txt", 1, 26, 1, 27),
            target: id("A.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(rep_if.groupings.by_fact_kind["reference"].counts.matched, 1);
    assert_eq!(
        rep_if.groupings.by_fact_kind["reference"].counts.equivalent,
        1
    );

    // (b5) Nested casts: `((T)(A)x).f()` and `((T)(x as A)).f()` have outermost static
    // receiver `T`, so `A.f` must be rejected (`wrong_target`), while `(x as A).f()` credits `A.f`.
    let mut ds_nested_cast = ds_cs_ctor.clone();
    ds_nested_cast["references"] = json!([
        { "at": { "path": "src/a.txt", "start": [1, 3], "end": [1, 4], "text": "T" }, "from": "caller", "target": "T", "role": "type" },
        { "at": { "path": "src/a.txt", "start": [1, 6], "end": [1, 7], "text": "A" }, "from": "caller", "target": "A", "role": "type" },
        { "at": { "path": "src/a.txt", "start": [1, 11], "end": [1, 12], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
    ]);
    let rep_nested_cast = eval_with_src(
        &ds_nested_cast,
        "((T)(A)x).f();\n",
        vec![Observation::Reference {
            at: site("src/a.txt", 1, 11, 1, 12),
            target: id("A.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_nested_cast.groupings.by_fact_kind["reference"]
            .counts
            .wrong_target,
        1
    );

    let mut ds_nested_as = ds_cs_ctor.clone();
    ds_nested_as["references"] = json!([
        { "at": { "path": "src/a.txt", "start": [1, 3], "end": [1, 4], "text": "T" }, "from": "caller", "target": "T", "role": "type" },
        { "at": { "path": "src/a.txt", "start": [1, 11], "end": [1, 12], "text": "A" }, "from": "caller", "target": "A", "role": "type" },
        { "at": { "path": "src/a.txt", "start": [1, 15], "end": [1, 16], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
    ]);
    let rep_nested_as = eval_with_src(
        &ds_nested_as,
        "((T)(x as A)).f();\n",
        vec![Observation::Reference {
            at: site("src/a.txt", 1, 15, 1, 16),
            target: id("A.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_nested_as.groupings.by_fact_kind["reference"]
            .counts
            .wrong_target,
        1
    );

    let mut ds_plain_as = ds_cs_ctor.clone();
    ds_plain_as["references"] = json!([
        { "at": { "path": "src/a.txt", "start": [1, 7], "end": [1, 8], "text": "A" }, "from": "caller", "target": "A", "role": "type" },
        { "at": { "path": "src/a.txt", "start": [1, 10], "end": [1, 11], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
    ]);
    let rep_plain_as = eval_with_src(
        &ds_plain_as,
        "(x as A).f();\n",
        vec![Observation::Reference {
            at: site("src/a.txt", 1, 10, 1, 11),
            target: id("A.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_plain_as.groupings.by_fact_kind["reference"]
            .counts
            .equivalent,
        1
    );

    // (b6) Conditional / null-coalescing outside vs inside receiver:
    // Outside (`cond ? new A().f() : 0`, `cond ? 0 : new A().f()`, `x ?? new A().f()`):
    // credits `A.f` and rejects `B.f`.
    // Inside (`(cond ? x : new A()).f()`, `(x ?? new A()).f()`):
    // opaque receiver, rejects `A.f`.
    for (src, a_col, f_col) in [
        ("var n = cond ? new A().f() : 0;\n", 20usize, 24usize),
        ("var n = cond ? 0 : new A().f();\n", 24, 28),
        ("var n = x ?? new A().f();\n", 18, 22),
    ] {
        let mut ds_branch = ds_cs_ctor.clone();
        ds_branch["references"] = json!([
            { "at": { "path": "src/a.txt", "start": [1, a_col], "end": [1, a_col + 1], "text": "A" }, "from": "caller", "target": "A..ctor", "role": "construct" },
            { "at": { "path": "src/a.txt", "start": [1, f_col], "end": [1, f_col + 1], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
        ]);
        let rep_ok = eval_with_src(
            &ds_branch,
            src,
            vec![Observation::Reference {
                at: site("src/a.txt", 1, f_col, 1, f_col + 1),
                target: id("A.f"),
                role: Some("call".into()),
                from: Some(id("caller")),
                out_of_profile: false,
            }],
        );
        assert_eq!(
            rep_ok.groupings.by_fact_kind["reference"].counts.equivalent, 1,
            "expected A.f credit for `{src}`"
        );
        let rep_wrong = eval_with_src(
            &ds_branch,
            src,
            vec![Observation::Reference {
                at: site("src/a.txt", 1, f_col, 1, f_col + 1),
                target: id("B.f"),
                role: Some("call".into()),
                from: Some(id("caller")),
                out_of_profile: false,
            }],
        );
        assert_eq!(
            rep_wrong.groupings.by_fact_kind["reference"]
                .counts
                .wrong_target,
            1,
            "expected B.f rejection for `{src}`"
        );
    }

    for (src, a_col, f_col) in [
        ("(cond ? x : new A()).f();\n", 17usize, 22usize),
        ("(x ?? new A()).f();\n", 11, 16),
    ] {
        let mut ds_in_recv = ds_cs_ctor.clone();
        ds_in_recv["references"] = json!([
            { "at": { "path": "src/a.txt", "start": [1, a_col], "end": [1, a_col + 1], "text": "A" }, "from": "caller", "target": "A..ctor", "role": "construct" },
            { "at": { "path": "src/a.txt", "start": [1, f_col], "end": [1, f_col + 1], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
        ]);
        let rep_opaque = eval_with_src(
            &ds_in_recv,
            src,
            vec![Observation::Reference {
                at: site("src/a.txt", 1, f_col, 1, f_col + 1),
                target: id("A.f"),
                role: Some("call".into()),
                from: Some(id("caller")),
                out_of_profile: false,
            }],
        );
        assert_eq!(
            rep_opaque.groupings.by_fact_kind["reference"]
                .counts
                .wrong_target,
            1,
            "expected A.f rejection for opaque receiver `{src}`"
        );
    }

    // (b7) Rust unary borrow and deref receivers: `(&A).f()`, `(&mut A).f()`,
    // and `let a = &A; (*a).f();` select `A.f` and reject unrelated `B.f`,
    // while binary `(x & A).f()` remains opaque and rejects `A.f`.
    for (src, a_col, f_col) in [
        ("(&A).f();\n", 3usize, 6usize),
        ("(&mut A).f();\n", 7, 10),
        ("let a = &A; (*a).f();\n", 10, 18),
    ] {
        let mut ds_rs = ds_rust_direct.clone();
        ds_rs["references"] = json!([
            { "at": { "path": "src/a.txt", "start": [1, a_col], "end": [1, a_col + 1], "text": "A" }, "from": "caller", "target": "A", "role": "construct" },
            { "at": { "path": "src/a.txt", "start": [1, f_col], "end": [1, f_col + 1], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
        ]);
        let rep_a = eval_with_src(
            &ds_rs,
            src,
            vec![Observation::Reference {
                at: site("src/a.txt", 1, f_col, 1, f_col + 1),
                target: id("A.f"),
                role: Some("call".into()),
                from: Some(id("caller")),
                out_of_profile: false,
            }],
        );
        assert_eq!(
            rep_a.groupings.by_fact_kind["reference"].counts.equivalent, 1,
            "expected A.f credit for Rust `{src}`"
        );
        let rep_b = eval_with_src(
            &ds_rs,
            src,
            vec![Observation::Reference {
                at: site("src/a.txt", 1, f_col, 1, f_col + 1),
                target: id("B.f"),
                role: Some("call".into()),
                from: Some(id("caller")),
                out_of_profile: false,
            }],
        );
        assert_eq!(
            rep_b.groupings.by_fact_kind["reference"]
                .counts
                .wrong_target,
            1,
            "expected B.f rejection for Rust `{src}`"
        );
    }

    let mut ds_rs_bin = ds_rust_direct.clone();
    ds_rs_bin["references"] = json!([
        { "at": { "path": "src/a.txt", "start": [1, 6], "end": [1, 7], "text": "A" }, "from": "caller", "target": "A", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [1, 9], "end": [1, 10], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
    ]);
    let rep_rs_bin = eval_with_src(
        &ds_rs_bin,
        "(x & A).f();\n",
        vec![Observation::Reference {
            at: site("src/a.txt", 1, 9, 1, 10),
            target: id("A.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_rs_bin.groupings.by_fact_kind["reference"]
            .counts
            .wrong_target,
        1,
        "binary bitwise AND must remain opaque"
    );

    // (b8) Rust Deref wrapper vs proven reference: `(*A(B)).f()` and `fn caller(a: A) { (*a).f(); }`
    // must NOT credit `A.f` (since `*` can invoke `Deref<Target = B>`), while `(*&A).f()`,
    // `let a = &A; (*a).f();`, and `fn caller(a: &A) { (*a).f(); }` still credit `A.f`.
    let mut ds_rs_deref_wrap = ds_rust_direct.clone();
    ds_rs_deref_wrap["references"] = json!([
        { "at": { "path": "src/a.txt", "start": [1, 3], "end": [1, 4], "text": "A" }, "from": "caller", "target": "A", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [1, 5], "end": [1, 6], "text": "B" }, "from": "caller", "target": "B", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [1, 9], "end": [1, 10], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
    ]);
    let rep_deref_wrap = eval_with_src(
        &ds_rs_deref_wrap,
        "(*A(B)).f();\n",
        vec![Observation::Reference {
            at: site("src/a.txt", 1, 9, 1, 10),
            target: id("A.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_deref_wrap.groupings.by_fact_kind["reference"]
            .counts
            .wrong_target,
        1,
        "dereferencing wrapper `(*A(B)).f()` must not credit A.f"
    );

    let mut ds_rs_reborrow_wrap = ds_rust_direct.clone();
    ds_rs_reborrow_wrap["references"] = json!([
        { "at": { "path": "src/a.txt", "start": [1, 4], "end": [1, 5], "text": "A" }, "from": "caller", "target": "A", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [1, 6], "end": [1, 7], "text": "B" }, "from": "caller", "target": "B", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [1, 10], "end": [1, 11], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
    ]);
    let rep_reborrow_wrap = eval_with_src(
        &ds_rs_reborrow_wrap,
        "(&*A(B)).f();\n",
        vec![Observation::Reference {
            at: site("src/a.txt", 1, 10, 1, 11),
            target: id("A.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_reborrow_wrap.groupings.by_fact_kind["reference"]
            .counts
            .wrong_target,
        1,
        "re-borrowing dereferenced wrapper `(&*A(B)).f()` must not credit A.f"
    );

    let mut ds_rs_param_val = ds_rust_direct.clone();
    ds_rs_param_val["references"] = json!([
        { "at": { "path": "src/a.txt", "start": [1, 14], "end": [1, 15], "text": "A" }, "from": "caller", "target": "A", "role": "type" },
        { "at": { "path": "src/a.txt", "start": [1, 24], "end": [1, 25], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
    ]);
    let rep_param_val = eval_with_src(
        &ds_rs_param_val,
        "fn caller(a: A) { (*a).f(); }\n",
        vec![Observation::Reference {
            at: site("src/a.txt", 1, 24, 1, 25),
            target: id("A.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_param_val.groupings.by_fact_kind["reference"]
            .counts
            .wrong_target,
        1,
        "dereferencing non-reference parameter `fn caller(a: A) {{ (*a).f(); }}` must not credit A.f"
    );

    let mut ds_rs_param_ref = ds_rust_direct.clone();
    ds_rs_param_ref["references"] = json!([
        { "at": { "path": "src/a.txt", "start": [1, 15], "end": [1, 16], "text": "A" }, "from": "caller", "target": "A", "role": "type" },
        { "at": { "path": "src/a.txt", "start": [1, 25], "end": [1, 26], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
    ]);
    let rep_param_ref = eval_with_src(
        &ds_rs_param_ref,
        "fn caller(a: &A) { (*a).f(); }\n",
        vec![Observation::Reference {
            at: site("src/a.txt", 1, 25, 1, 26),
            target: id("A.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_param_ref.groupings.by_fact_kind["reference"]
            .counts
            .equivalent,
        1,
        "dereferencing reference parameter `fn caller(a: &A) {{ (*a).f(); }}` should credit A.f"
    );

    let mut ds_rs_deref_borrow = ds_rust_direct.clone();
    ds_rs_deref_borrow["references"] = json!([
        { "at": { "path": "src/a.txt", "start": [1, 4], "end": [1, 5], "text": "A" }, "from": "caller", "target": "A", "role": "construct" },
        { "at": { "path": "src/a.txt", "start": [1, 7], "end": [1, 8], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
    ]);
    let rep_deref_borrow = eval_with_src(
        &ds_rs_deref_borrow,
        "(*&A).f();\n",
        vec![Observation::Reference {
            at: site("src/a.txt", 1, 7, 1, 8),
            target: id("A.f"),
            role: Some("call".into()),
            from: Some(id("caller")),
            out_of_profile: false,
        }],
    );
    assert_eq!(
        rep_deref_borrow.groupings.by_fact_kind["reference"]
            .counts
            .equivalent,
        1,
        "dereferencing immediate borrow `(*&A).f()` should credit A.f"
    );

    // (b9) Rust lexical shadowing, block exit, and function pointer parameters:
    // - `fn caller(a: &A) { let a = (*a).f(); }` -> `a` is still `&A` during initializer -> credits `A.f`
    // - `fn caller(a: A) { let a = &(*a).f(); }` -> `a` is still `A` (wrapper) -> rejects `A.f`
    // - `fn caller(a: A) { { let a = &a; } (*a).f(); }` -> inner block exited -> rejects `A.f`
    // - `fn caller(a: &A, cb: fn()) { (*a).f(); }` -> `fn()` param does not erase `a: &A` -> credits `A.f`
    for (src, a_col, f_col, expect_equiv) in [
        (
            "fn caller(a: &A) { let a = (*a).f(); }\n",
            15usize,
            33usize,
            true,
        ),
        ("fn caller(a: A) { let a = &(*a).f(); }\n", 14, 33, false),
        (
            "fn caller(a: A) { { let a = &a; } (*a).f(); }\n",
            14,
            40,
            false,
        ),
        ("fn caller(a: &A, cb: fn()) { (*a).f(); }\n", 15, 35, true),
        (
            "fn caller<F: Fn() -> bool>(a: &A, cb: F) { if cb() { (*a).f(); } }\n",
            32,
            59,
            true,
        ),
        ("fn caller(a: &A) -> [u8; 1] { (*a).f() }\n", 15, 36, true),
        (
            "export!(fn caller(a: &A) -> [u8; 1] { (*a).f() });\n",
            23,
            44,
            true,
        ),
        (
            "const JSON: &str = r#\"{\"open\":\"(\"}\"#; fn caller(a: &A) { (*a).f(); }\n",
            55,
            65,
            true,
        ),
    ] {
        let mut ds_rs_scope = ds_rust_direct.clone();
        ds_rs_scope["references"] = json!([
            { "at": { "path": "src/a.txt", "start": [1, a_col], "end": [1, a_col + 1], "text": "A" }, "from": "caller", "target": "A", "role": "type" },
            { "at": { "path": "src/a.txt", "start": [1, f_col], "end": [1, f_col + 1], "text": "f" }, "from": "caller", "target": "T.f", "role": "call" }
        ]);
        let rep_scope = eval_with_src(
            &ds_rs_scope,
            src,
            vec![Observation::Reference {
                at: site("src/a.txt", 1, f_col, 1, f_col + 1),
                target: id("A.f"),
                role: Some("call".into()),
                from: Some(id("caller")),
                out_of_profile: false,
            }],
        );
        if expect_equiv {
            assert_eq!(
                rep_scope.groupings.by_fact_kind["reference"]
                    .counts
                    .equivalent,
                1,
                "expected A.f credit for `{src}`"
            );
        } else {
            assert_eq!(
                rep_scope.groupings.by_fact_kind["reference"]
                    .counts
                    .wrong_target,
                1,
                "expected A.f rejection for `{src}`"
            );
        }
    }
}
