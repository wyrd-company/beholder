// ---
// relationships:
//   references: semantic-oracle-model
// ---
//! The `semantic-oracle` binary against a git repository built with `git`.
//!
//! The fixture project is copied below the repository root, so the tests
//! also cover a project root that is not the working tree root.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use serde_json::Value;

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../beholder-semantic-oracle/tests/fixtures/tally"
);
const FILES: [&str; 4] = [
    "Cargo.toml",
    "README.md",
    "src/lib.rs",
    "semantic-oracle.yml",
];

struct Repo {
    dir: tempfile::TempDir,
}

impl Repo {
    /// A repository with the fixture project at `projects/tally`, tracked.
    fn new() -> Self {
        let repo = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        repo.git(&["init", "-q"]);
        for file in FILES {
            let to = repo.project().join(file);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(Path::new(FIXTURE).join(file), &to).unwrap();
        }
        repo.git(&["add", "."]);
        repo
    }

    fn project(&self) -> PathBuf {
        self.dir.path().join("projects/tally")
    }

    fn git(&self, args: &[&str]) {
        let status = Command::new("git")
            .args(args)
            .current_dir(self.dir.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?}");
    }

    fn write(&self, path: &str, contents: &str) {
        std::fs::write(self.project().join(path), contents).unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_semantic-oracle"))
            .args(args)
            .current_dir(self.dir.path())
            .output()
            .expect("run semantic-oracle")
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn lines(output: &Output) -> Vec<Value> {
    stdout(output)
        .lines()
        .map(|line| serde_json::from_str(line).expect("a JSON line"))
        .collect()
}

#[test]
fn a_valid_dataset_passes_with_one_summary_line() {
    let repo = Repo::new();
    let output = repo.run(&["validate", "projects/tally"]);
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    assert_eq!(
        stdout(&output),
        "{\"summary\":{\"errors\":0,\"warnings\":0}}\n"
    );
    let output = repo.run(&["validate", "projects/tally/semantic-oracle.yml"]);
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn a_shifted_source_file_fails_with_stale_locators() {
    let repo = Repo::new();
    repo.write(
        "src/lib.rs",
        "\npub struct Counter;\n\npub fn make() -> Counter {\n    Counter\n}\n",
    );
    let output = repo.run(&["validate", "projects/tally"]);
    assert_eq!(output.status.code(), Some(1));
    let lines = lines(&output);
    assert_eq!(lines.len(), 2, "{}", stdout(&output));
    assert_eq!(lines[0]["rule"], "model:locator-stale");
    assert_eq!(lines[0]["at"], "/documents/2/sha256");
    assert_eq!(lines[0]["severity"], "error");
    assert_eq!(lines[1]["summary"]["errors"], 1);
}

#[test]
fn only_tracked_files_need_inventory_entries() {
    let repo = Repo::new();
    repo.write("notes.txt", "scratch\n");
    let output = repo.run(&["validate", "projects/tally"]);
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));

    repo.git(&["add", "projects/tally/notes.txt"]);
    let output = repo.run(&["validate", "projects/tally"]);
    assert_eq!(output.status.code(), Some(1));
    let lines = lines(&output);
    assert_eq!(lines[0]["rule"], "model:document-inventory");
    assert_eq!(
        lines[0]["message"],
        "tracked file `notes.txt` has no inventory entry"
    );
}

#[test]
fn locate_prints_a_locator_or_lists_the_occurrences() {
    let repo = Repo::new();
    let project = repo.project();
    let project = project.to_str().unwrap();
    let output = repo.run(&[
        "locate",
        "src/lib.rs",
        "Counter",
        "--line",
        "3",
        "--project",
        project,
    ]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        stdout(&output),
        "{path: src/lib.rs, start: [3, 18], end: [3, 25], text: Counter}\n"
    );

    let output = repo.run(&["locate", "src/lib.rs", "Counter", "--project", project]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "semantic-oracle: src/lib.rs: the text occurs at [1, 12], [3, 18], [4, 5]\n"
    );
}

#[test]
fn inventory_lists_tracked_files_with_their_classification() {
    let repo = Repo::new();
    repo.write("CHANGES.md", "none\n");
    repo.git(&["add", "projects/tally/CHANGES.md"]);
    let output = repo.run(&["inventory", "projects/tally"]);
    assert_eq!(output.status.code(), Some(0));
    let text = stdout(&output);
    let paths: Vec<&str> = text
        .lines()
        .filter_map(|line| line.strip_prefix("  - path: "))
        .collect();
    assert_eq!(
        paths,
        ["CHANGES.md", "Cargo.toml", "README.md", "src/lib.rs"]
    );
    assert!(text.contains("  - path: CHANGES.md\n    sha256: "));
    assert!(text.contains("    # new: needs a disposition\n"));
    assert!(text.contains("    disposition: out-of-profile\n    reason: documentation\n"));
}

#[test]
fn unreadable_input_exits_2_and_bad_yaml_is_a_finding() {
    let repo = Repo::new();
    let output = repo.run(&["validate", "projects/none"]);
    assert_eq!(output.status.code(), Some(2));

    repo.write("semantic-oracle.yml", "model: [unclosed\n");
    let output = repo.run(&["validate", "projects/tally"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(lines(&output)[0]["rule"], "model:yaml");
}

/// Paths git stores as bytes: a backslash in a directory name, a sibling
/// file name that is not UTF-8, and a link target that is not UTF-8.
// macOS and Windows file systems reject file names that are not UTF-8.
#[cfg(target_os = "linux")]
#[test]
fn inventory_reads_paths_and_links_as_git_stores_them() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(dir.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "-q"]);
    let project = dir.path().join("fix\\ture");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("a.txt"), "a\n").unwrap();
    std::os::unix::fs::symlink(OsStr::from_bytes(b"bad-\xff"), project.join("link")).unwrap();
    std::fs::write(dir.path().join(OsStr::from_bytes(b"bad-\xff")), "x\n").unwrap();
    git(&["add", "."]);

    let output = Command::new(env!("CARGO_BIN_EXE_semantic-oracle"))
        .args(["inventory", "fix\\ture"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = stdout(&output);
    let paths: Vec<&str> = text
        .lines()
        .filter_map(|line| line.strip_prefix("  - path: "))
        .collect();
    assert_eq!(paths, ["a.txt", "link"]);
}

/// A project directory whose name is not UTF-8 still lists its files.
// macOS and Windows file systems reject file names that are not UTF-8.
#[cfg(target_os = "linux")]
#[test]
fn inventory_opens_a_project_whose_directory_name_is_not_utf8() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(dir.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "-q"]);
    let name = OsStr::from_bytes(b"proj-\xff");
    std::fs::create_dir_all(dir.path().join(name)).unwrap();
    std::fs::write(dir.path().join(name).join("a"), "a\n").unwrap();
    git(&["add", "."]);
    let output = Command::new(env!("CARGO_BIN_EXE_semantic-oracle"))
        .arg("inventory")
        .arg(name)
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout(&output).contains("  - path: a\n"));
}

/// `audit` lists each slot no report states as unchecked, passes, and never
/// counts it as agreed; a report moves a slot to agreed or to an error.
#[test]
fn audit_reads_compiler_reports_and_lists_unchecked_slots() {
    let repo = Repo::new();
    let lines = |output: &std::process::Output| -> Vec<Value> {
        stdout(output)
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    };
    let output = repo.run(&["audit", "projects/tally"]);
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    let found = lines(&output);
    let unchecked = found
        .iter()
        .filter(|l| l["severity"] == "unchecked")
        .count();
    assert!(unchecked > 0);
    let summary = &found.last().unwrap()["summary"];
    assert_eq!(summary["agreed"], 0);
    assert_eq!(summary["unchecked"], unchecked);

    let report = |returns: &str| {
        let path = repo.dir.path().join("report.json");
        let body = serde_json::json!({
            "format": "semantic-oracle-compiler-report/1",
            "language": "rust",
            "context": "default",
            "tool": {"name": "rustdoc", "version": "test"},
            "release": "1.99.1",
            "covers": ["returns"],
            "members": [{"path": "tally::make", "slots": {"returns": returns}, "unstated": []}],
        });
        fs::write(&path, body.to_string()).unwrap();
        path.display().to_string()
    };
    let path = report("@{tally::Counter}");
    let output = repo.run(&["audit", "projects/tally", "--report", &path]);
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    assert_eq!(lines(&output).last().unwrap()["summary"]["agreed"], 1);

    let path = report("u32");
    let output = repo.run(&["audit", "projects/tally", "--report", &path]);
    assert_eq!(output.status.code(), Some(1), "{}", stdout(&output));
    assert!(lines(&output)
        .iter()
        .any(|l| l["rule"] == "profile:signature-compiler" && l["severity"] == "error"));
}

/// A report that is not JSON stops the command.
#[test]
fn audit_rejects_an_unreadable_report() {
    let repo = Repo::new();
    let path = repo.dir.path().join("report.json");
    fs::write(&path, "not json").unwrap();
    let output = repo.run(&[
        "audit",
        "projects/tally",
        "--report",
        path.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn evaluate_accepts_scip_and_observations_in_json_and_text() {
    use protobuf::Message;
    use scip::types::{
        symbol_information::Kind as ScipKind, Document, Index, Metadata, Occurrence,
        PositionEncoding, SymbolInformation, SymbolRole, TextEncoding, ToolInfo,
    };

    let repo = Repo::new();
    let mut index = Index::new();
    let mut meta = Metadata::new();
    let mut tool = ToolInfo::new();
    tool.name = "rust-analyzer".into();
    tool.version = "test".into();
    meta.tool_info = Some(tool).into();
    meta.text_document_encoding = TextEncoding::UTF8.into();
    index.metadata = Some(meta).into();

    let mut doc = Document::new();
    doc.relative_path = "src/lib.rs".into();
    doc.position_encoding = PositionEncoding::UTF8CodeUnitOffsetFromLineStart.into();

    let counter_sym = "rust-analyzer cargo tally 0.1.0 Counter#".to_owned();
    let make_sym = "rust-analyzer cargo tally 0.1.0 make().".to_owned();

    let occ = |sym: &str, range: Vec<i32>, roles: i32| {
        let mut o = Occurrence::new();
        o.symbol = sym.to_owned();
        o.range = range;
        o.symbol_roles = roles;
        o
    };

    // Counter def [0, 11..18], make def [2, 7..11] (enclosing lines 2..4), Counter refs [2, 17..24] and [3, 4..11]
    doc.occurrences.push(occ(
        &counter_sym,
        vec![0, 11, 18],
        SymbolRole::Definition as i32,
    ));
    let mut make_def = occ(&make_sym, vec![2, 7, 11], SymbolRole::Definition as i32);
    make_def.enclosing_range = vec![2, 0, 4, 1];
    doc.occurrences.push(make_def);
    doc.occurrences.push(occ(&counter_sym, vec![2, 17, 24], 0));
    doc.occurrences.push(occ(&counter_sym, vec![3, 4, 11], 0));

    let mut sym_counter = SymbolInformation::new();
    sym_counter.symbol = counter_sym;
    sym_counter.kind = ScipKind::Struct.into();
    doc.symbols.push(sym_counter);

    let mut sym_make = SymbolInformation::new();
    sym_make.symbol = make_sym;
    sym_make.kind = ScipKind::Function.into();
    doc.symbols.push(sym_make);

    index.documents.push(doc);

    let scip_path = repo.dir.path().join("tally.scip");
    fs::write(&scip_path, index.write_to_bytes().unwrap()).unwrap();

    // JSON output from SCIP input
    let output = repo.run(&[
        "evaluate",
        "projects/tally",
        "--context",
        "default",
        "--scip",
        scip_path.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid JSON report");
    assert_eq!(report["project"], "tally");
    assert_eq!(report["adapter"], "scip:rust-analyzer@test");
    assert_eq!(
        report["groupings"]["by_fact_kind"]["definition"]["counts"]["matched"],
        2
    );
    assert_eq!(
        report["groupings"]["by_fact_kind"]["definition"]["counts"]["missing"],
        1
    );
    assert_eq!(
        report["groupings"]["by_fact_kind"]["reference"]["counts"]["matched"],
        2
    );
    assert_eq!(
        report["groupings"]["by_fact_kind"]["signature"]["counts"]["unsupported"],
        6
    );
    assert_eq!(
        report["groupings"]["by_fact_kind"]["signature"]["counts"]["missing"],
        0
    );

    // Human-readable output from SCIP input
    let text_out = repo.run(&[
        "evaluate",
        "projects/tally",
        "--context",
        "default",
        "--scip",
        scip_path.to_str().unwrap(),
        "--format",
        "text",
    ]);
    assert_eq!(text_out.status.code(), Some(0));
    let rendered = stdout(&text_out);
    assert!(rendered.contains(
        "Semantic-Oracle Evaluation: tally (rust) [context: default, adapter: scip:rust-analyzer@test]"
    ));
    assert!(rendered.contains("signature"));
    assert!(rendered.contains("unsupported"));

    // Observations JSON input
    let obs_path = repo.dir.path().join("observations.json");
    let obs_json = serde_json::json!({
        "adapter": "custom-test",
        "context": "default",
        "capabilities": {
            "forms": ["definition", "reference", "signature"],
            "signature": ["signature-declared-type"]
        },
        "observations": []
    });
    fs::write(&obs_path, obs_json.to_string()).unwrap();

    let obs_out = repo.run(&[
        "evaluate",
        "projects/tally",
        "--context",
        "default",
        "--observations",
        obs_path.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(
        obs_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&obs_out.stderr)
    );
    let obs_report: Value = serde_json::from_slice(&obs_out.stdout).unwrap();
    assert_eq!(obs_report["adapter"], "custom-test");
    // Signature declared-type is supported (1 missing: tally::make returns),
    // while auto-traits is unsupported (5 unsupported: tally::Counter auto-traits).
    assert_eq!(
        obs_report["groupings"]["by_fact_kind"]["signature"]["counts"]["missing"],
        1
    );
    assert_eq!(
        obs_report["groupings"]["by_fact_kind"]["signature"]["counts"]["unsupported"],
        5
    );

    // Mismatched context in observation file must be rejected with both context IDs.
    let wrong_ctx_path = repo.dir.path().join("wrong-ctx.json");
    let wrong_ctx_json = serde_json::json!({
        "adapter": "custom-test",
        "context": "wrong-context",
        "capabilities": { "forms": ["definition"] },
        "observations": []
    });
    fs::write(&wrong_ctx_path, wrong_ctx_json.to_string()).unwrap();
    let mismatch_out = repo.run(&[
        "evaluate",
        "projects/tally",
        "--context",
        "default",
        "--observations",
        wrong_ctx_path.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(mismatch_out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&mismatch_out.stderr);
    assert!(stderr.contains("wrong-context"), "{stderr}");
    assert!(stderr.contains("default"), "{stderr}");
}

/// Only Git lists the files that `--beholder` reads, so without it there is no result
/// to grade.
#[test]
fn evaluate_with_beholder_needs_a_git_repository() {
    let dir = tempfile::tempdir().unwrap();
    for file in FILES {
        let to = dir.path().join(file);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(Path::new(FIXTURE).join(file), &to).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_semantic-oracle"))
        .args(["evaluate", ".", "--context", "default", "--beholder"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(
        message.contains("needs a project in a Git repository"),
        "{message}"
    );
}
