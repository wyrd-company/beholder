---
relationships:
  references:
    - github-action
    - install
---

# Publishing

Pull requests run `task ci`, Intentional checks and Beholder reports. Linux
x86_64 and arm64, macOS and Windows test the locked workspace with Rust 1.90
and run the npm launcher tests. Formatting and Clippy use the stable Rust toolchain.
Local minimum-version checks must select Cargo, rustc and rustdoc from the same
Rust 1.90 toolchain; selecting Cargo alone does not select its compiler.
Release builds and crate publication use Rust 1.100.1.

The Release workflow accepts manual dispatch for a build-only run. It runs the
CI workflow against the selected commit, then checks
manifest version agreement, builds the four supported archive targets and
retains the archives as workflow artifacts. The Linux arm64 archive is executed
on a native arm64 runner before the GitHub Release job can start. It does not
require publication
credentials or publish packages. A manually selected tag also runs build-only.

A plain Semantic Versioning tag push starts publication. Intentional manages
versions, changelog entries and release tags. The tag must agree with Cargo and
npm versions and have a matching changelog section.

The workflow creates or verifies the GitHub Release with all four archives and
`SHA256SUMS`. The repository must enable immutable releases so that the release
and its assets can be verified. Only after that job succeeds do the three
package channels run:

- crates.io: `beholder`, followed by `beholder-cli`;
- npm: `@wyrd-company/beholder`;
- Homebrew: `wyrd-company/tools/beholder`.

Each channel verifies matching published content on a retry and rejects
conflicting content. Clean-client jobs install the published CLI through each
channel. Release runs for the same Git ref execute in sequence.

Publication requires the configured `CARGO_REGISTRY_TOKEN`,
`FORMULAE_PUBLISH_KEY` and `NPM_TOKEN` secrets. Values remain in GitHub Actions.
The GitHub Release job uses the workflow token.

Public documentation lives in `docs/user/`: its `docs.yml` and its pages are
what wyrd.foo publishes. Every other folder under `docs/` is private.

Documentation publishes to wyrd.foo through the wyrd.foo reusable workflow,
`publish-docs.yml` at its `2.3.0` release (pinned by commit), called by the
Publish docs workflow. A plain push to `main` does not publish. Publish docs
runs when:

- the Release workflow succeeds for a pushed version tag, so the GitHub
  Release the publisher reads exists;
- a `beholder-docs@*` tag is pushed;
- it is dispatched by hand with a `ref` (a tag or a commit).

Every run publishes all of the repository's products from the files at the
ref. A docs-only change releases through the `beholder-docs` unit: record an
intent for it, apply, and push the `beholder-docs@*` tag. A docs tag pushed in
the same push as a version tag can run before the GitHub Release exists and
fail; the run for the version tag, after the Release workflow, then publishes.
Runs for the repository execute in sequence. They use
`WYRD_TOOLS_DOCS_PUBLISHER_APP_ID` and
`WYRD_TOOLS_DOCS_PUBLISHER_PRIVATE_KEY`.
