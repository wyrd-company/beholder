---
product: beholder
title: GitHub Action
order: 4
---

Run Beholder on pull requests to upload SARIF annotations and maintain one sticky pull request comment, and optionally publish stored analysis after `main` CI succeeds.

## Report on pull requests

Save [beholder-pr-workflow.yml](examples/beholder-pr-workflow.yml) as `.github/workflows/beholder.yml`:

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
        uses: wyrd-company/beholder@0.2.0
        with:
          publish-index: false
      - uses: github/codeql-action/upload-sarif@v4
        with:
          sarif_file: ${{ steps.beholder.outputs.sarif }}
```

`contents: read` lets the action fetch source commits and stored results, `pull-requests: write` lets it maintain one sticky comment, and `security-events: write` lets GitHub accept the uploaded SARIF file.

The action stays silent when no changed symbol crosses the risk threshold. If a comment from an earlier push exists, it updates that comment so it no longer describes stale code. Beholder reports structural risk without gating the build.

![Terminal screenshot of beholder report --format markdown showing the sticky pull request comment table rendered by the GitHub Action.](assets/github-action.png)

In the Markdown output the action posts as a sticky pull request comment, the table lists each risky changed symbol, its location, change kind, complexity delta, and fan-in, followed by the resolver accuracy note.

For fork pull requests, `GITHUB_TOKEN` is read-only. Set `comment: false` and skip SARIF upload when write permissions are unavailable; the action still writes JSON and SARIF files as step outputs. Do not use `pull_request_target` to run untrusted pull request code with write access.

## Publish stored results after `main` CI

To warm `refs/beholder/index` after `main` CI succeeds, save [beholder-publish-index.yml](examples/beholder-publish-index.yml) as `.github/workflows/beholder-index.yml`:

```yaml
name: Publish Beholder index

on:
  workflow_run:
    workflows: [CI]
    types: [completed]
    branches: [main]

permissions:
  contents: write

concurrency:
  group: beholder-index
  cancel-in-progress: false

jobs:
  index:
    if: >-
      github.event.workflow_run.conclusion == 'success' && github.event.workflow_run.event == 'push' && github.event.workflow_run.head_branch == 'main' && github.event.workflow_run.head_repository.full_name == github.repository
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
        with:
          ref: ${{ github.event.workflow_run.head_sha }}
          fetch-depth: 0
      - uses: wyrd-company/beholder@0.2.0
        with:
          mode: index
          publish-index: 'true'
```

`mode: index` runs `beholder index --store --use-store` on the tested `main` commit without requiring `base` or `head`, and leaves report outputs empty. The action script pushes `refs/beholder/index` without forcing; if another writer published first, it fetches the remote tip, runs `beholder store --rebuild-onto`, and retries. See [Stored results](stored-results.md) for how the custom Git ref works.
