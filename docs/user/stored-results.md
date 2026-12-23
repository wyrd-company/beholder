---
product: beholder
title: Stored results
order: 5
---

Beholder stores generated analysis in `refs/beholder/index`, an ordinary custom Git ref outside `refs/heads/*`. Results travel with Git and need no workspace clutter or hosted index service.

## Inspect and populate the local store

Write analysis for a clean `HEAD` commit to `refs/beholder/index`:

```sh
beholder index --store --use-store
```

List recent commits on the local stored-index ref:

```sh
beholder store
beholder store --limit 10
```

```text
ref:     refs/beholder/index
refspec: +refs/beholder/*:refs/beholder/*
tip:     <index-sha>
<index-sha> <- source <head-sha> (beholder <version>)
```

![Terminal recording showing beholder index --store --use-store populating refs/beholder/index, beholder store printing the ref tip and source commit, and beholder index --use-store reusing cached phase 1 results.](assets/stored-results.gif)

In the recording, `beholder index --store --use-store` writes the index commit, `beholder store` prints the ref name, refspec, current tip, and `<index-sha> <- source <head-sha> (beholder <version>)` history line, and a follow-up `beholder index --use-store` reuses the cached phase 1 results.

`beholder index --use-store` reuses valid cached phase 1 results without writing to `refs/beholder/index`; add `--store` (`beholder index --store --use-store`) to write the completed analysis to the ref. By contrast, `beholder delta --use-store` and `beholder report --use-store` both reuse cached results and append newly generated revision analyses to `refs/beholder/index`.

## Fetch and publish the ref

Fetch the ref using Beholder, keeping local index commits replayed on top of what was fetched:

```sh
beholder store --fetch origin
```

Beholder never pushes. Publish the ref with Git without overwriting another writer:

```sh
git push origin refs/beholder/index:refs/beholder/index
```

To fetch or mirror the ref directly with Git (for example when credentials are configured through URL-scoped `http.<url>.extraHeader`, which `actions/checkout` uses and `beholder store --fetch` does not read):

```sh
git fetch origin +refs/beholder/*:refs/beholder/*
```

## Reconcile concurrent writers

Local ref updates use compare-and-swap. When `git push origin refs/beholder/index:refs/beholder/index` is rejected because another writer published first, fetch their tip, rebuild your local index commits onto it, and push again:

```sh
git fetch --refmap= origin refs/beholder/index
beholder store --rebuild-onto "$(git rev-parse FETCH_HEAD)"
git push origin refs/beholder/index:refs/beholder/index
```

The [GitHub Action](github-action.md#publish-stored-results-after-main-ci) performs this fetch, rebuild, and retry automatically without force-pushing.

## Index commit layout

Each index commit records the source commit it describes as its first parent and the preceding index commit as its second parent (the first index commit has only the source parent). Its tree holds:

```text
meta.json                 fingerprint and source commit
phase1/<repo path>.json   one phase 1 result per analyzed file
phase2.json               whole-repository phase 2 analysis
```

Content addresses and symbol fingerprints use SHA-256 encoded as 64 lowercase hexadecimal characters. File hashes match Git blob framing (`blob <byte length>\0` followed by file bytes).

Stored results are a derived cache, never source of truth. Beholder verifies the source commit, schema and tool versions, configuration fingerprint, language table, file set, and content hashes before reuse; missing or stale results are recomputed automatically. See [Phase boundary and tiers](phase-boundary-and-tiers.md) for how cache invalidation works, and [Command line](command-line.md#beholder-store) for all `beholder store` flags.
