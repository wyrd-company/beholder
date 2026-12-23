---
product: beholder
title: Overview
order: 6
---

Beholder is a structural index of a codebase that answers two questions: what is risky, and what depends on what. Metrics are views over that index, never an aggregate maintainability grade or a build gate.

The index records symbols, nesting-weighted cognitive complexity, reference relationships, and intra-file cohesion. Delta mode compares two Git revisions by stable symbol identity rather than line numbers, and risk ranking weights complexity change by fan-in within each language so reviewers see the changes most worth inspecting first.

## Analysis tiers

Every result declares the tier that produced it and degrades explicitly:

- **Tier 0 — indentation density:** Works for every file without a grammar.
- **Tier 1 — tree-sitter:** Adds symbol boundaries, line ranges, and nesting-weighted cognitive complexity for Rust, Go, and TypeScript.
- **Tier 2 — resolved references:** Resolves cross-symbol references heuristically from imports and identifier occurrences, or consumes an external resolved index.

For files with syntax errors, tier 1 uses the structure the parser can recover. Parser updates can change which symbols and references Beholder reports for malformed files; when the tool or language table changes, Beholder recomputes stored analysis on demand.

Heuristic resolver accuracy has been measured for Rust. Go and TypeScript resolution have not yet been measured, so Beholder reports their accuracy explicitly as unknown.

## What Beholder does not do

Beholder does not collapse a codebase into a single maintainability score, fail a CI build on a threshold, or require a hosted index service. Its primary outputs are deterministic and machine-readable, and review surfaces render that same report for people.

To try Beholder on a repository, start with [Getting started](getting-started.md). For the underlying phase 1 and phase 2 design and fan-in weighting model, see [Phase boundary and tiers](phase-boundary-and-tiers.md).
