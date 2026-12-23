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

    // Determinism check: running twice produces identical JSON and human-readable text.
    let report2 = evaluate(&dataset, &obs).unwrap();
    assert_eq!(report.to_json(), report2.to_json());
    assert_eq!(report.format_human(), report2.format_human());
    assert!(report.format_human().contains("no weighted aggregate"));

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

    // Stale SCIP document text
    let mut stale_index = index.clone();
    stale_index.documents[0].text = "// stale modified content\n".to_owned();
    let stale_obs = adapt_index(&stale_index, &dataset, "default", files_ref).unwrap();
    let stale_report = evaluate(&dataset, &stale_obs).unwrap();
    assert_eq!(stale_report.stale_documents, vec!["src/lib.rs"]);
    assert!(
        stale_report.groupings.by_fact_kind["reference"]
            .counts
            .stale
            >= 2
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
