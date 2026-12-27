# Changelog

Every released version has a section here, and the release workflow reads the
section matching the tag as that release's notes. A tag with no section does not
release.

## 0.2.3

### Fixes

- Deliver the @wyrd-company/beholder npm CLI through platform-specific optionalDependencies packages with no postinstall script so installation works with both npm and pnpm.

## 0.2.2

### Features

- Add public API snapshots, comparison and breaking-change verdicts to the Rust library. `beholder::api::snapshot` states the members and signatures of a Rust crate, a Go module or a TypeScript package, `beholder::api::compare` reports what changed between two snapshots, and `beholder::api::assess` says which changes break a consumer and what the check cannot see.

## 0.2.1

### Fixes

- Fix Windows x86_64 downloads so Beholder runs without installing the Microsoft Visual C++ Redistributable.

## 0.2.0

### Breaking

- Beholder reads and writes git through gix, a pure Rust library, instead of libgit2, so a build no longer compiles the libgit2 C library. `beholder store --fetch REMOTE` fetches the stored index over ssh, https or a local path and keeps local index commits on top of what it fetched. `beholder store --rebuild-onto TIP` rebuilds local index commits on the tip that won a push race. Beholder does not push: publish with `git push` without `+`. After a rejected push, the action's publish step rebuilds on the winning tip instead of re-running the report, and any other push failure stops the step. For library users, `Store` and the revision helpers take `gix::Repository` and `gix::ObjectId`, `Store::push` is removed, and `Store::fetch` returns `Reconciled`. Indexes stored by earlier versions read back unchanged and keep their object ids.

### Features

- Default the GitHub Action to reporting without publication. Add explicit index mode for publishing checked-out commits after successful CI without base/head or a report.
- Require Rust 1.90 or later to build Beholder from source.
- Select exact files and directory subtrees with repeated index --only options while preserving ignore exclusions and isolating partial results from full stored indexes.

### Fixes

- Declare macOS Apple Silicon requirement in the Homebrew formula so tapping wyrd-company/tools succeeds on Linux and Intel macOS.
- Update tree-sitter recovery for files with syntax errors and refresh stored analysis produced by the previous parser.
- Keep valid .gitignore rules in working trees and committed revisions when individual lines contain invalid UTF-8 or malformed patterns. Align trailing spaces, bare negation and character class matching more closely with Git.
- Upgrade the parser runtime while preserving symbol identities and stored analysis records.
- Upgrade SHA-256 hashing while preserving stored lowercase addresses and symbol fingerprints.
- Verify Linux ARM64 archives and minimum-Rust compatibility on Ubuntu 26.04 ARM64.

## 0.1.1

### Fixes

- Publish documentation independently of releases, validate changes across supported platforms, and keep manual release builds separate from GitHub, Cargo, npm and Homebrew publication.

## 0.1.0

### Breaking

- Analyze every repository file with tier 0 indentation density, with tier 1 symbol analysis for Rust, Go, and TypeScript. Report cognitive complexity, references, cohesion, and change-scoped risk through portable Git-backed reuse and JSONL, SARIF, and gitpr output. Rust reference edges carry a measured precision and recall error bar; Go and TypeScript report accuracy as not measured.

### Features

- Install beholder from crates.io, npm, the Homebrew tap, or platform archives.
- Report pull request risk through a GitHub Action with one updated comment, SARIF output, threshold-based silence, and shared index reuse across runs.

### Fixes

- Publish Beholder documentation on wyrd.foo with every release.
