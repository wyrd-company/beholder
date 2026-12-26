//! Beholder's own snapshot, graded.

use std::path::Path;

use anyhow::Result;
use beholder_semantic_oracle::{
    beholder_adapter::{beholder_capabilities, observe},
    eval::{evaluate, Observation},
    parse_yaml,
    project::ProjectFiles,
};
use serde_json::{json, Value};

/// The files of the `tally` fixture.
struct Tally;

impl ProjectFiles for Tally {
    fn tracked(&self) -> Result<Vec<String>> {
        Ok(vec!["Cargo.toml".to_owned(), "src/lib.rs".to_owned()])
    }

    fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        Ok(Some(std::fs::read(directory().join(path))?))
    }
}

fn directory() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tally")
}

fn dataset() -> Value {
    let text = std::fs::read_to_string(directory().join("semantic-oracle.yml")).unwrap();
    parse_yaml(&text).unwrap()
}

fn counts(dataset: &Value, form: &str) -> Value {
    let observations = observe(dataset, "default", &Tally).unwrap();
    let report = evaluate(dataset, &observations).unwrap().to_json();
    report["groupings"]["by_fact_kind"][form]["counts"].clone()
}

#[test]
fn members_and_written_signatures_match_and_auto_traits_are_unsupported() {
    let dataset = dataset();
    let members = counts(&dataset, "public-api-member");
    assert_eq!(members["matched"], json!(3), "{members}");
    let signatures = counts(&dataset, "signature");
    assert_eq!(signatures["matched"], json!(1), "{signatures}");
    assert_eq!(signatures["unsupported"], json!(5), "{signatures}");
    for counts in [members, signatures] {
        for wrong in ["missing", "unexpected", "wrong_value", "duplicate"] {
            assert_eq!(counts[wrong], json!(0), "{wrong}: {counts}");
        }
    }
}

#[test]
fn a_wrong_answer_key_does_not_match() {
    let mut dataset = dataset();
    dataset["public-api"]["signatures"][0]["returns"] = json!("u8");
    let signatures = counts(&dataset, "signature");
    assert_eq!(signatures["wrong_value"], json!(1), "{signatures}");
}

#[test]
fn a_language_without_an_extractor_is_unsupported() {
    for language in ["python", "csharp", "dart"] {
        assert_eq!(beholder_capabilities(language), Default::default());
    }
    let mut dataset = dataset();
    dataset["project"]["language"] = json!("python");
    let observations = observe(&dataset, "default", &Tally).unwrap();
    assert!(observations.observations.is_empty());
}

/// Files by path.
struct Files(Vec<(&'static str, &'static str)>);

impl ProjectFiles for Files {
    fn tracked(&self) -> Result<Vec<String>> {
        Ok(self.0.iter().map(|(path, _)| (*path).to_owned()).collect())
    }

    fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        let found = self.0.iter().find(|(at, _)| *at == path);
        Ok(found.map(|(_, text)| text.as_bytes().to_vec()))
    }
}

fn observed_paths(dataset: &Value, files: &Files) -> Vec<String> {
    let mut out: Vec<String> = observe(dataset, "default", files)
        .unwrap()
        .observations
        .into_iter()
        .filter_map(|observation| match observation {
            Observation::PublicApiMember {
                distribution, path, ..
            } => Some(format!("{distribution} {path}")),
            _ => None,
        })
        .collect();
    out.sort();
    out
}

#[test]
fn each_go_module_has_its_own_directory() {
    let dataset = json!({
        "project": {"language": "go"},
        "contexts": [{"id": "default", "parameters": {"goos": "linux", "goarch": "amd64"}}],
        "distributions": [
            {"id": "one", "name": "example.com/pkg"},
            {"id": "two", "name": "example.com/pkg2"},
            {"id": "inner", "name": "example.com/pkg/inner"},
        ],
    });
    let files = Files(vec![
        ("pkg/go.mod", "module example.com/pkg\n"),
        ("pkg/a.go", "package pkg\nfunc A() {}\n"),
        ("pkg/inner/go.mod", "module example.com/pkg/inner\n"),
        ("pkg/inner/c.go", "package inner\nfunc C() {}\n"),
        ("pkg2/go.mod", "module example.com/pkg2\n"),
        ("pkg2/b.go", "package pkg2\nfunc B() {}\n"),
    ]);
    assert_eq!(
        observed_paths(&dataset, &files),
        [
            "inner example.com/pkg/inner",
            "inner example.com/pkg/inner.C",
            "one example.com/pkg",
            "one example.com/pkg.A",
            "two example.com/pkg2",
            "two example.com/pkg2.B",
        ]
    );
}

#[test]
fn a_typescript_package_has_the_entries_of_the_dataset() {
    let dataset = json!({
        "project": {"language": "typescript"},
        "contexts": [{"id": "default"}],
        "distributions": [{"id": "one", "name": "p"}],
        "entities": [{"id": "sub", "path": "\"src/sub.ts\"", "kind": "module"}],
        "extensions": {"typescript:entry": [
            {"distribution": "one", "module": "sub", "subpath": "./sub", "mode": "import"},
        ]},
    });
    let files = Files(vec![
        ("src/sub.ts", "export const x: number = 1;\n"),
        ("src/other.ts", "export const y: number = 1;\n"),
    ]);
    assert_eq!(
        observed_paths(&dataset, &files),
        ["one import:p/sub", "one import:p/sub#x"]
    );
}

#[test]
fn a_context_that_the_dataset_does_not_have_is_an_error() {
    for language in ["rust", "go", "typescript"] {
        let dataset = json!({"project": {"language": language}, "contexts": []});
        let error = observe(&dataset, "default", &Files(Vec::new())).unwrap_err();
        assert!(
            error.to_string().contains("no context"),
            "{language}: {error}"
        );
    }
}
