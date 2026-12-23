---
product: beholder
title: Phase boundary and tiers
order: 12
---

Beholder separates analysis into two phases with a strict data dependency boundary. That boundary is what makes cached results portable across machines while keeping whole-repository metrics honest.

## Phase 1: pure per-file analysis

Phase 1 (`beholder::phase1::analyze`) takes one file's repository-relative path and UTF-8 content and produces a `FileAnalysis`:

- Tier 0 indentation density for every file.
- Tier 1 tree-sitter symbols, spans, nesting-weighted cognitive complexity, and structural `content_fingerprint` values for supported languages (Rust, Go, and TypeScript).
- Raw identifier occurrences and import records used as inputs to reference resolution.

Phase 1 never inspects another file, an absolute filesystem path, global Git configuration, or the wall clock. Two clones analyzing the same file bytes under the same configuration produce byte-identical phase 1 output, so phase 1 results are content-addressed by Git blob SHA-256 and reused independently across commits.

## Phase 2: whole-repository analysis

Phase 2 (`beholder::analysis::Phase2`) is a function of the complete phase 1 output for every file in scope:

- Cross-symbol reference resolution (`beholder::resolve`) and directed call/reference edges.
- Per-symbol fan-in, fan-out, and intra-file connected-component cohesion (`beholder::graph`).
- Within-language complexity percentiles (`complexity_percentile`).

Adding or removing any file can change references, degrees, or percentiles for symbols in untouched files. Phase 2 results therefore apply only to an exact file set and are never partially reused across differing file sets.

## Fingerprints and cache validity

`beholder::analysis::Fingerprint` captures `SCHEMA_VERSION`, `TOOL_VERSION`, the normalized `Config` fingerprint (including any `--only` / `selected_paths` selection), the compiled language table fingerprint (`lang::table_fingerprint`), and the repository-relative path rule (`PATH_RULES`). Phase 1 cache reuse checks each file independently by repository-relative path and Git blob SHA-256 hash under a matching fingerprint (for example, adding a new file after storing `HEAD` reuses the unchanged files and computes only the new file). Whole-analysis reuse (skipping phase 2 as well) requires the complete manifest to match: source commit, fingerprint, full file set, and every file content hash.

## Fan-in weighting and caveats

`beholder::risk::rank` combines a symbol's complexity delta with its fan-in, then assigns risk percentiles strictly within each language so raw complexity scores from different languages are never compared against each other.

- `FanInBasis::Damped` (the default) counts each distinct high-confidence resolved caller once plus `sqrt(low_confidence_resolved_callers)` so low-confidence name-collision matches do not crowd out real changes while still preserving signal from heuristic matches. Unresolved calls produce no edge and do not contribute to fan-in.
- `FanInBasis::Raw` counts every distinct resolved caller equally without damping (multiple calls from the same source symbol count once), useful for auditing and benchmarking.
- When a symbol carries `WeightCaveat::TraitMethodFanInUnreliable`, its fan-in is reported transparently rather than multiplied into its risk score because heuristic dispatch resolution on trait methods can point in the wrong direction.
- Every `Report` carries the resolver `Accuracy` measurement for each language present in the after revision (measured for Rust; explicitly reported as unknown where unmeasured). When a commit deletes the last file of a language, its symbols still appear in `changes` without a corresponding `accuracy` entry.

For exact signatures of these types, see [Rust library](rust-library.md). For user-facing CLI workflows, see [Overview](overview.md) and [Stored results](stored-results.md).
