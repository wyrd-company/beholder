---
product: beholder
title: Select files to index
order: 3
---

Limit Beholder to specific subtrees or ignore generated files using `--only` on the command line or `beholder.toml` at the repository root.

## Configure repository-wide rules with `beholder.toml`

Create `beholder.toml` at the repository root to set persistent ignore and inclusion rules layered on top of `.gitignore`. Download the sample [beholder-config.toml](examples/beholder-config.toml) or copy it directly:

```toml
# Place this file at the repository root as beholder.toml.
ignored_extensions = ["lock", "snap"]
ignored_paths = ["generated/", "vendor/"]
only_paths = ["src/", "crates/"]
```

`ignored_extensions` skips matching file extensions without a leading dot. `ignored_paths` skips any repository-relative path containing one of the listed substrings. When `only_paths` is non-empty, Beholder analyzes only repository-relative paths containing at least one listed substring.

Beholder also applies the repository's `.gitignore` files when reading a working tree or Git revision. Individual `.gitignore` lines with invalid UTF-8 or unparseable patterns are skipped while valid rules continue to apply.

## Narrow one `beholder index` run with `--only`

Repeat `--only` to select exact repository-relative files or directory subtrees without modifying `beholder.toml`:

```sh
beholder index --only src/lib --only tests/example.rs --out-dir /tmp/beholder-selected
```

To inspect the highest indentation-density files from the selected set:

```sh
jq -r '[.density, .path] | @tsv' /tmp/beholder-selected/files.jsonl | sort -n --reverse | awk '$1 >= 50'
```

![Terminal recording showing beholder index with --only and beholder.toml limiting the indexed files in files.jsonl.](assets/select-files.gif)

In the recording, `beholder index --only src/lib` indexes only the selected subtree, and adding `beholder.toml` skips the ignored generated file on subsequent runs.

## Selection rules and trade-offs

- Selectors are always relative to the repository root, even when invoked from a subdirectory. Leading `./`, repeated `/`, and trailing `/` are normalized. Absolute paths, backslashes, `..`, empty selectors, and root-only selectors are rejected.
- Matching is case-sensitive on complete path components: `src/lib` matches `src/lib` and `src/lib/mod.rs`, never `src/library`.
- Multiple `--only` selectors form a union; if nothing matches, Beholder succeeds with empty JSONL output.
- Git ignores, infrastructure exclusions, and `beholder.toml` rules (`ignored_extensions`, `ignored_paths`, `only_paths`) remain in effect alongside `--only`.
- `--only` cannot be combined with `--store`, because a partial selection cannot replace a full stored index. Selection is included in the configuration fingerprint, so `--use-store` reuses cached results only when the selection matches.
- Graph edges, fan-in/fan-out counts, complexity percentiles, and risk rankings are computed over the selected file set; references pointing outside the selection can remain unresolved. Tier 0 `density` remains a per-file score independent of the selected set.

See [Command line](command-line.md#beholder-index) for all `beholder index` flags.
