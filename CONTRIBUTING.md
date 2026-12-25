# Contributing to Beholder

## Reporting an issue

Open an issue at [wyrd-company/beholder](https://github.com/wyrd-company/beholder/issues). Describe what you ran, what you expected, and what happened, and include the output of `beholder --version`.

## Setting up

Install Rust 1.90 or later with the `rustfmt` and `clippy` components, Node.js (for the `npm/` launcher tests), Python 3.11 or later (for `tomllib` and script tests), [Task](https://taskfile.dev), [Lefthook](https://lefthook.dev), [rumdl](https://rumdl.dev), [ryl](https://github.com/owenlamont/ryl), `cargo-deny`, [actionlint](https://github.com/rhysd/actionlint), [ShellCheck](https://www.shellcheck.net), [yq](https://github.com/mikefarah/yq) v4, and [jq](https://jqlang.org).

Install the Git hooks and pre-fetch the full multi-platform locked Cargo dependency graph (required for the offline `cargo deny --frozen` policy check) from the repository root:

```sh
lefthook install
cargo fetch --locked
```

Check out the optional fixture corpus submodule when working on semantic-oracle datasets or evaluation:

```sh
task fixtures:init
```

## Making a change

Branch from `main`, unless the work belongs to an epic that has its own branch. Write commits as [Conventional Commits](https://www.conventionalcommits.org), which the `commit-msg` hook checks. Keep each commit focused on one logical change in a passing state.

For any user-facing change to the `beholder` CLI, Rust library, npm launcher, GitHub Action, or published documentation under `docs/user/`, add an [Intentional](https://github.com/wyrd-company/intentional) change intent and commit it with the change:

```sh
intentional add --release-unit beholder:minor --message "Describe the user-visible change."
```

Use `--release-unit beholder-docs:patch` when the change affects only `docs/user/`. Unpublished internal crates (`beholder-semantic-oracle`, `beholder-semantic-oracle-cli`, `beholder-oracle`) take no intent. Never edit `CHANGELOG.md`, tags, or manifest versions by hand.

Open a pull request targeting the branch you started from. Describe why the change is needed, how you verified it, and link the issue it addresses. An independent reviewer approves every pull request before merge.

## Checking a change

Run the main CI gate locally before pushing (the cross-platform Rust 1.90 matrix, the API change pairs and the optional semantic-oracle corpus submodule run in separate CI jobs):

```sh
task check
```

Useful focused tasks:

```sh
task format                 # Format Rust, Markdown, and YAML files
task docs:generate          # Regenerate CLI and Rust library reference pages in docs/user/
task lint                   # Run formatting checks, clippy, cargo-deny, rumdl, ryl, and workflow/script lints
task test                   # Run the full Cargo workspace test suite
task test:npm               # Run the npm launcher test suite
task test:api-pairs         # Check with compilers that each API change pair breaks its consumer or does not
task test:oracle-schema     # Validate semantic-oracle schemas, examples, and CLI tests
task test:action            # Exercise the GitHub Action shell helpers
task release:check          # Run version consistency and packaging dry runs
```

Run a single Rust test with `cargo test --locked -p <crate> <test_name>`. List all repository tasks with `task`.

## Recording the terminal captures

The published terminal recordings (`docs/user/assets/demo.gif`, `docs/user/assets/select-files.gif`, `docs/user/assets/stored-results.gif`) and screenshots (`docs/user/assets/report.png`, `docs/user/assets/install.png`, `docs/user/assets/github-action.png`) are generated with [VHS](https://github.com/charmbracelet/vhs) from the matching tapes under `docs/demo/`. Regenerate them whenever CLI output changes:

```sh
task demo
```
