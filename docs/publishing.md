---
relationships:
  references:
    - github-action
    - install
---

# Publishing

Pull requests run `task check`, Intentional version and release-model checks (`intentional check`), the semantic-oracle corpus check, and Beholder reports. Linux x86_64 and arm64, macOS, and Windows test the locked workspace with Rust 1.90 and run the npm launcher tests. Formatting and Clippy use the stable Rust toolchain. Local minimum-version checks must select Cargo, rustc, and rustdoc from the same Rust 1.90 toolchain; selecting Cargo alone does not select its compiler. CLI archive builds, crate packaging, smoke tests, and crate publication pin Rust/Cargo 1.101.0 in `build.yml`, `smoke.yml`, and `publish-crates-io.yml`.

Releases run through the `wyrd-company/intentional-release` workflow chain (`version.yml`, `release.yml`, `build.yml`, `smoke.yml`, `abandon.yml`, and `publish-*.yml`) configured by `.github/intentional/plan.json` and `.intentional/release-model.json`. Pushing a plain version tag or a `beholder-docs@*` tag directly does not trigger publication.

When `CI` succeeds on `main`, `version.yml` cuts a release if pending intents exist and no release is currently in flight: it runs `intentional apply`, refreshes `Cargo.lock` with `cargo update --workspace`, commits the version update directly to `main`, creates the release tags atomically with the `intentional-release/in-flight` branch mark, and dispatches `release.yml` with the computed release plan. `version.yml` also accepts manual `workflow_dispatch` on `main` (for example after a prior release finishes or is abandoned).

`release.yml` orchestrates building, smoke-testing, and publishing a claimed release. Manual `workflow_dispatch` on `release.yml` takes a `plan` JSON input and runs the full publication pipeline for that claimed release; it is not build-only. For a `beholder` release, `build.yml` builds the four supported archive targets (Linux x86_64, Linux arm64 cross-compiled on `ubuntu-latest`, macOS arm64, and Windows x86_64), writes `SHA256SUMS`, and packs the four npm platform binary packages plus the `@wyrd-company/beholder` launcher via `./.github/actions/build-npm`. `smoke.yml` then verifies the staged CLI archives (executing Linux arm64 on a native `ubuntu-26.04-arm` runner), Cargo packaging, Homebrew formula, and the staged npm packages across Linux, macOS, and Windows with both `npm` and `pnpm` before publication.

After `smoke.yml` passes, `release.yml` publishes the channels declared in `.github/intentional/plan.json`:

- GitHub Release (`publish-github-release.yml`): creates or verifies the immutable GitHub Release with all four archives and `SHA256SUMS` using the workflow `GITHUB_TOKEN`.
- crates.io (`publish-crates-io.yml`): publishes `beholder`, then `beholder-cli`, using OIDC Trusted Publishing bound to `wyrd-company/beholder` and `release.yml` (no long-lived `CARGO_REGISTRY_TOKEN` secret).
- npm (`publish-npm.yml`): publishes the four platform binary packages (`@wyrd-company/beholder-linux-x64`, `@wyrd-company/beholder-linux-arm64`, `@wyrd-company/beholder-darwin-arm64`, and `@wyrd-company/beholder-win32-x64`), waits until npm serves each platform tarball, and then publishes `@wyrd-company/beholder` using OIDC Trusted Publishing bound to `wyrd-company/beholder` and `release.yml` (no long-lived `NPM_TOKEN` secret). Because npm tarballs are built from the staged CLI archives in `build.yml`, the npm target has no `github-release` dependency.
- Homebrew (`publish-homebrew.yml`, after `github-release`): renders and publishes `Formula/beholder.rb` to `wyrd-company/homebrew-tools` using `FORMULAE_PUBLISH_KEY`.
- GitHub Action major tag (`publish-github-action-major-tag.yml`): updates the floating major tag only for stable `1.0` and later releases; `0.x` releases and prereleases skip this target in `.github/actions/intentional-release/release-targets.jq`.

Each channel verifies matching published content on retry and rejects conflicting content. `abandon.yml` handles cancelling or clearing a stuck in-flight release.

## First-publication prerequisite for npm platform packages

npm requires a package to exist on `registry.npmjs.org` before OIDC Trusted Publishing can be configured (`npm trust`), and npm expires a trusted publisher configuration if it is not used within 2 days. Because `publish-npm.yml` publishes the four platform packages (`@wyrd-company/beholder-linux-x64`, `@wyrd-company/beholder-linux-arm64`, `@wyrd-company/beholder-darwin-arm64`, and `@wyrd-company/beholder-win32-x64`) before `@wyrd-company/beholder`, and agents do not hold npmjs.com credentials, an operator must complete the npmjs.com bootstrap and trusted-publisher setup for all four platform packages before cutting the first release that publishes them:

1. Publish an initial public bootstrap version (for example `0.0.0` with `npm publish --access public`) for each new scoped platform package so the package name exists on `registry.npmjs.org`.
2. Configure GitHub Actions OIDC Trusted Publishing for each of the four platform packages, bound to repository `wyrd-company/beholder` and workflow `release.yml`, with direct `npm publish` permission enabled: either enable `npm publish` under Allowed actions on npmjs.com or pass `--allow-publish` with `npm trust github` (for example `npm trust github @wyrd-company/beholder-linux-x64 --repo wyrd-company/beholder --file release.yml --allow-publish`). Direct publish permission is required because `publish-npm.yml` runs `npm publish` directly; a stage-only binding cannot authorize it.
3. Cut and run the release within 2 days of configuring Trusted Publishing so the first automated `publish-npm.yml` run exercises the trust binding before npm expires it.

Public documentation lives in `docs/user/`: its `docs.yml` and pages are what wyrd.foo publishes. Every other folder under `docs/` is private.

Documentation publishes to wyrd.foo through `publish-docs.yml`, which calls the commit-pinned `wyrd-company/wyrd.foo` reusable workflow. In the release chain, `release.yml` calls `publish-docs.yml` as the `docs` release hook via `workflow_call` after `github-release` completes whenever the release includes `beholder-docs`; the release hook publishes by default. `publish-docs.yml` also supports manual `workflow_dispatch` with a `ref` (a tag or commit), which defaults to `dry-run: true` and requires clearing `dry-run` to publish live. A publishing run deploys all of the repository's products from the files at that `ref` using `WYRD_TOOLS_DOCS_PUBLISHER_APP_ID` and `WYRD_TOOLS_DOCS_PUBLISHER_PRIVATE_KEY`. To publish a docs-only update, record an intent for `beholder-docs` and merge to `main` so `version.yml` cuts the `beholder-docs@*` release and `release.yml` runs the `docs` hook.
