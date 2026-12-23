[![CI](https://github.com/wyrd-company/beholder/actions/workflows/ci.yml/badge.svg)](https://github.com/wyrd-company/beholder/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/wyrd-company/beholder)](https://github.com/wyrd-company/beholder/releases)
[![Crates.io](https://img.shields.io/crates/v/beholder)](https://crates.io/crates/beholder)
[![npm](https://img.shields.io/npm/v/%40wyrd-company%2Fbeholder)](https://www.npmjs.com/package/@wyrd-company/beholder)
[![Docs](https://img.shields.io/badge/docs-wyrd.foo-blue)](https://wyrd.foo/docs/beholder)

<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/user/assets/brand/logo-dark.svg">
    <img alt="beholder" src="docs/user/assets/brand/logo-light.svg" height="96">
  </picture>
</h1>

Structural code index: symbols, complexity, and change-scoped risk.

Beholder answers two questions about a codebase: what is risky, and what depends on what. Metrics are views over the index, not an aggregate maintainability grade or a build gate.

![Terminal recording showing beholder index, beholder delta, and beholder report ranking a changed Rust function by complexity delta and fan-in.](docs/user/assets/demo.gif)

In the recording, `beholder index` writes `symbols.jsonl`, `files.jsonl`, and `edges.jsonl` for a repository, `beholder delta HEAD~1 HEAD` emits the changed symbols between two commits, and `beholder report HEAD~1 HEAD` ranks the riskiest changed symbol first.

## Features

- **Symbol-level index across tiers:** Tier 0 computes indentation density for every file; tier 1 parses symbols, line ranges, and nesting-weighted cognitive complexity with tree-sitter (Rust, Go, and TypeScript); tier 2 resolves cross-symbol references and carries explicit accuracy measurements. Every result declares its tier and degrades explicitly.
- **Separate fan-in, fan-out, and cohesion:** Tracks callers and callees independently and partitions intra-file symbol graphs into connected components.
- **Revision deltas and percentile risk ranking:** Compares any two Git revisions by stable symbol identity, weighting complexity change by fan-in and ranking percentiles within each language so riskiest edits surface first without an aggregate score.
- **Git-native stored results:** Stores deterministic per-file phase 1 and whole-repository phase 2 results in `refs/beholder/index` without a hosted service or workspace clutter, fetching via pure-Rust `gix` and reconciling concurrent writers with compare-and-swap.
- **Machine-first outputs and review surfaces:** Emits deterministic JSONL, JSON reports, SARIF annotations, Markdown pull request comments, and a composite GitHub Action that maintains one sticky comment and stays silent below threshold.

## Install

Homebrew (macOS Apple Silicon and Linux):

```sh
brew install wyrd-company/tools/beholder
```

Cargo (requires Rust 1.90 or later):

```sh
cargo install beholder-cli
```

npm launcher:

```sh
npm install --global @wyrd-company/beholder
```

Rust library (`Cargo.toml`):

```toml
[dependencies]
beholder = "0.1"
```

## Quickstart

Run Beholder inside any Git repository with at least two commits:

```sh
beholder index
beholder delta HEAD~1 HEAD
beholder report HEAD~1 HEAD
```

`beholder index` writes `symbols.jsonl`, `files.jsonl`, and `edges.jsonl` at the repository root. `beholder delta` prints changed symbols as JSON Lines, and `beholder report` ranks touched symbols from highest risk percentile down.

To run Beholder on pull requests, save this workflow as `.github/workflows/beholder.yml`:

```yaml
name: beholder

on:
  pull_request:

permissions:
  contents: read
  pull-requests: write
  security-events: write

jobs:
  report:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0
      - id: beholder
        uses: wyrd-company/beholder@0.1.1
        with:
          publish-index: false
      - uses: github/codeql-action/upload-sarif@v4
        with:
          sarif_file: ${{ steps.beholder.outputs.sarif }}
```

Read the full [documentation on wyrd.foo](https://wyrd.foo/docs/beholder) for the overview, installation options, command usage, GitHub Action setup, and stored-results workflows.

## Credits

- [tree-sitter](https://tree-sitter.github.io/tree-sitter/) for incremental, error-recovering syntax parsing.
- [gitoxide (`gix`)](https://github.com/GitoxideLabs/gitoxide) for pure-Rust Git object, revision, and transport operations.
- [SCIP](https://github.com/sourcegraph/scip) for the external semantic index format used in resolver accuracy and semantic-oracle evaluation.
- [Intentional](https://github.com/wyrd-company/intentional) for release versioning and changelog generation.
