---
product: beholder
title: Getting started
order: 1
---

In this tutorial we create a small Git repository, index its symbols, make a code change that adds branching logic, and read a ranked risk report from the command line. It takes about five minutes.

Before we start, install `beholder` ([Installation](install.md)) and verify that `beholder --version` runs in your terminal.

![Terminal recording showing beholder index, beholder delta, and beholder report ranking a changed Rust function by complexity delta and fan-in.](assets/demo.gif)

In this separate example recording (`score`, complexity `+8` at the default 80th-percentile threshold), we run `beholder index`, `beholder delta HEAD~1 HEAD`, and `beholder report HEAD~1 HEAD`. The walkthrough below builds a fresh `clamp` repository step by step so you can run each command yourself.

## Create a sample repository

First we create a fresh directory with a small Rust file and commit it:

```sh
mkdir beholder-demo && cd beholder-demo
git init -q
git config user.name "Demo Author"
git config user.email "demo@example.com"
mkdir -p src
cat <<'EOF' > src/lib.rs
pub fn clamp(value: i32, limit: i32) -> i32 {
    if value > limit { limit } else { value }
}

pub fn score(value: i32) -> i32 {
    clamp(value, 100)
}
EOF
git add src/lib.rs
git commit -q -m "Initial implementation"
```

## Index the working tree

Now we index the repository:

```sh
beholder index --out-dir .beholder-out
```

Beholder writes `symbols.jsonl`, `files.jsonl`, and `edges.jsonl` into `.beholder-out`. Inspect the indexed symbols:

```sh
cat .beholder-out/symbols.jsonl
```

We see one JSON record per function (`clamp` and `score`), each with its stable symbol `id`, `language`, line span, and `cognitive_complexity`. Because `score` calls `clamp`, `edges.jsonl` records a resolved reference from `score` to `clamp`. See [Overview](overview.md) for how tiers and metrics work.

## Make a change and compute a delta

Now we update `clamp` to handle negative bounds and edge cases, adding nested branches, and commit the change:

```sh
cat <<'EOF' > src/lib.rs
pub fn clamp(value: i32, limit: i32) -> i32 {
    if limit <= 0 {
        return 0;
    }
    if value < 0 {
        if value < -limit {
            return -limit;
        }
        return value;
    }
    if value > limit { limit } else { value }
}

pub fn score(value: i32) -> i32 {
    clamp(value, 100)
}
EOF
git add src/lib.rs
git commit -q -m "Handle negative bounds in clamp"
```

Now we ask Beholder which symbols changed between the two commits:

```sh
beholder delta HEAD~1 HEAD
```

We see one JSON Line reporting `clamp` as `modified` with its `complexity_delta`. Notice that `score` does not appear: its body and complexity did not change even though its line numbers shifted. Beholder matches symbols by stable identity rather than line numbers.

## Read the ranked report

Now we rank the touched symbols by structural risk:

```sh
beholder report HEAD~1 HEAD --threshold 0
```

```text
HEAD~1..HEAD  1 changed symbols, 1 above the 0th percentile  [damped fan-in]

 1. clamp src/lib.rs:1-12
    Modified · complexity +4 (2 -> 6) · fan-in 1 (0 stated)

fan-in for rust comes from a heuristic resolver measured at precision 0.79-0.87, recall 0.87-0.97
```

We see `clamp` listed with its complexity increase (`+4`, from `2` to `6`), its fan-in from `score`, and the Rust heuristic resolver accuracy bar. Passing `--threshold 0` shows every changed symbol with a positive risk score meeting the 0th-percentile cutoff in text output (zero-score changes are omitted from text; pass `--format json` to inspect every changed symbol including zero-score changes). The default threshold is the 80th percentile so larger changes surface only the riskiest edits.

![Terminal screenshot of beholder report HEAD~1 HEAD --threshold 0 ranking clamp with complexity +4 and fan-in 1.](assets/report.png)

In the report output, the header states the revision range, changed symbol count, percentile cutoff, and fan-in basis, and each row shows the symbol name, file and line span, change kind, complexity delta, and fan-in count so reviewers know where to look first.

## Render review surfaces from one report

When a workflow needs multiple formats, generate the JSON report once and render each surface from it:

```sh
beholder report HEAD~1 HEAD --format json > report.json
beholder render --from report.json --format sarif > beholder.sarif
beholder render --from report.json --format markdown > comment.md
```

## Where to go next

- Filter which files Beholder indexes in [Select files to index](select-files.md).
- Run Beholder automatically on pull requests in [GitHub Action](github-action.md).
- Reuse analysis across runs with [Stored results](stored-results.md) (if you continue in this sample repository, move or remove `.beholder-out/` and the rendered report files first so `HEAD` is clean).
- Look up every subcommand and option in [Command line](command-line.md).
