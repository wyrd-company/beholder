---
product: beholder
title: Rust library tutorial
order: 10
---

In this tutorial we build a small Rust program that uses the `beholder` crate to compare two Git revisions of a repository, rank the touched symbols by structural risk, and print the ranked report. It takes about five minutes.

Before we start, make sure you have Rust 1.90 or later installed and a local Git repository with at least two commits to inspect.

## Create a binary crate

First we create a new Cargo project beside the two-commit `beholder-demo` repository from [Getting started](getting-started.md) and add `beholder` 0.2, `gix` 0.90, and `anyhow`:

```sh
cargo new beholder-consumer
cd beholder-consumer
cargo add beholder@0.2 gix@0.90 anyhow
```

## Compare two revisions and rank risk

Now we replace `src/main.rs` with a program that discovers the repository, loads `beholder.toml` if present, compares `HEAD~1` against `HEAD`, and ranks every touched symbol:

```rust
use anyhow::{Context, Result};
use beholder::delta::compare_revisions_detailed;
use beholder::risk::{self, FanInBasis, DEFAULT_THRESHOLD};
use beholder::Config;

fn main() -> Result<()> {
    let repo = gix::discover(".")?;
    let workdir = repo.workdir().context("repository must have a working tree")?;
    let config = Config::load(workdir)?;

    let comparison = compare_revisions_detailed(&repo, "HEAD~1", "HEAD", &config, None)?;
    let report = risk::rank(
        "HEAD~1",
        "HEAD",
        &comparison.delta,
        &comparison.before,
        &comparison.after,
        FanInBasis::Damped,
        DEFAULT_THRESHOLD,
    );

    println!("Touched symbols: {}", report.changes.len());
    print!("{}", risk::render(&report));
    Ok(())
}
```

`compare_revisions_detailed` returns both the before and after [`Analysis`](rust-library.md#beholderanalysis) values alongside the [`Delta`](rust-library.md#beholderdelta). `risk::rank` needs both analyses because surviving symbols take their fan-in from the `after` graph while deleted symbols take theirs from `before`. See [Phase boundary and tiers](phase-boundary-and-tiers.md) for why.

## Run against a Git repository

Because `cargo new` initializes a repository with no commits, we run our binary from the sibling two-commit `beholder-demo` repository using `--manifest-path`:

```sh
cd ../beholder-demo
cargo run --manifest-path ../beholder-consumer/Cargo.toml
```

We see the count of touched symbols followed by the same ranked report text that `beholder report HEAD~1 HEAD` prints:

```text
Touched symbols: 1
HEAD~1..HEAD  1 changed symbols, 1 above the 80th percentile  [damped fan-in]

 1. clamp src/lib.rs:1-12
    Modified · complexity +4 (2 -> 6) · fan-in 1 (0 stated)
```

## Where to go next

- Reuse cached phase 1 results and render SARIF or Markdown in [Use stored results from Rust](use-stored-results-from-rust.md).
- Understand the phase 1 / phase 2 boundary, fingerprints, and fan-in damping in [Phase boundary and tiers](phase-boundary-and-tiers.md).
- Look up every public module, struct, enum, trait, and function in [Rust library](rust-library.md).
