---
product: beholder
title: Use stored results from Rust
order: 11
---

Reuse cached analysis from `refs/beholder/index` and render multiple review surfaces from a single ranked report in Rust.

## Reuse and update the Git store

Open a `Store` from an existing `gix::Repository` and pass `Some(&store)` into `compare_revisions_detailed`. Beholder reuses stored phase 1 and phase 2 results whose `Fingerprint` matches the active configuration, recomputes anything missing or stale, and appends newly generated results to `refs/beholder/index`:

```rust
use anyhow::{Context, Result};
use beholder::delta::compare_revisions_detailed;
use beholder::risk::{self, FanInBasis, DEFAULT_THRESHOLD};
use beholder::{Config, Store};

pub fn report_with_store(before: &str, after: &str) -> Result<risk::Report> {
    let repo = gix::discover(".")?;
    let workdir = repo.workdir().context("repository must have a working tree")?;
    let config = Config::load(workdir)?;
    let store = Store::open(&repo);

    let comparison = compare_revisions_detailed(&repo, before, after, &config, Some(&store))?;
    Ok(risk::rank(
        before,
        after,
        &comparison.delta,
        &comparison.before,
        &comparison.after,
        FanInBasis::Damped,
        DEFAULT_THRESHOLD,
    ))
}
```

To analyze a working tree with cached phase 1 results without writing to the store, open a phase 1 cache with `store.phase1_cache(&Fingerprint::new(&config))` and pass it to `beholder::analysis::run_with_cache`.

## Render SARIF and Markdown from one report

Add `serde_json` (`cargo add serde_json`) if your crate does not already depend on it, then compute `risk::Report` once and pass it to each renderer you need:

```rust
use anyhow::Result;
use beholder::{markdown, risk, sarif};

pub fn render_surfaces(report: &risk::Report) -> Result<(String, Option<String>)> {
    let sarif_json = serde_json::to_string_pretty(&sarif::render(report))?;
    let comment = markdown::render(report);
    Ok((sarif_json, comment))
}
```

`markdown::render` returns `None` when no changed symbol crosses `report.threshold_percentile` so a review surface stays silent. Call `markdown::render_quiet` instead when replacing an existing sticky comment that would otherwise still describe an older push.

See [Rust library](rust-library.md) for the full signatures of [`beholder::store`](rust-library.md#beholderstore), [`beholder::sarif`](rust-library.md#beholdersarif), and [`beholder::markdown`](rust-library.md#beholdermarkdown).
