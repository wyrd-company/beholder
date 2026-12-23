# Beholder

Beholder is a structural index of a codebase that answers two questions: what is risky, and what depends on what. It owns code analysis in the Wyrd Company toolkit, shipping as a Rust library (`beholder`), a command-line tool (`beholder-cli`), an npm launcher (`@wyrd-company/beholder`), and a GitHub Action.

## Why this exists

- Beholder CLI and GitHub Action provide complexity and risk reports that understand code structure beyond indent and line counts.
- Refinery consumes code relationship graphs so users do not hand-author every dependency relationship.
- Intentional needs a programmatic way to validate whether a change breaks a public API while authors still choose major, minor, or patch.
- Dependency analysis needs call stacks exercised across third-party libraries so upgrades and advisories can be evaluated before acting.

## Outcomes

- Every design decision serves all consumers of the `beholder` library, not only the CLI.
- Phase 1 analysis is a pure function of one file's repository-relative path and bytes, making per-file results content-addressable and deterministic across machines.
- Analysis degrades across tiers explicitly and never silently; every result declares its tier and measurement error bar.
- Metrics remain views over the structural index, never an aggregate score, maintainability grade, or build gate.
- Stored results travel through ordinary Git refs (`refs/beholder/index`) without a hosted index service.

## Glossary

- [Tier](docs/terms/tier.yml): the analysis depth that produced a result (0 indentation density, 1 tree-sitter symbols and complexity, 2 resolved references).
- [Phase 1](docs/terms/phase-1.yml): a pure function of one file's repository-relative path and content.
- [Phase 2](docs/terms/phase-2.yml): a function of the complete phase 1 output for every file in scope.
- [Public API](docs/terms/public-api.yml): the members of a distribution in a context and the signature of each member.
- [Public API member](docs/terms/public-api-member.yml): an entity that an external consumer can name.
- [Signature](docs/terms/signature.yml): the facts about a member's declaration that a consumer depends on, beyond its name.
- [Fixture project](docs/terms/fixture-project.yml): a sample project in `wyrd-company/beholder-fixtures`, mounted on demand at `fixtures/`.
- [Semantic-oracle dataset](docs/terms/semantic-oracle-dataset.yml): a fixture project's `semantic-oracle.yml` stating the facts a correct indexer finds in it.
- [Semantic-oracle contract](docs/terms/semantic-oracle-contract.yml): `docs/specifications/semantic-oracle-model.yml`, the language profiles beside it, and their JSON Schemas.
- [Semantic-oracle pilot](docs/terms/semantic-oracle-pilot.yml): a dataset used to calibrate the semantic-oracle contract.
- [Semantic-oracle evaluator](docs/terms/semantic-oracle-evaluator.yml): the comparison engine that grades an indexer's observations against semantic-oracle datasets.

## Orient

```tree
.
├── action.yml                          # Composite GitHub Action for PR reporting and index publication
├── crates/
│   ├── beholder/                       # Core Rust library: index, analysis, delta, report, and Git store
│   ├── beholder-cli/                   # Command-line interface crate
│   ├── beholder-oracle/                # Measures heuristic resolver accuracy against an external reference index
│   ├── beholder-semantic-oracle/       # Unpublished semantic-oracle schemas, validation, audit, and evaluator
│   └── beholder-semantic-oracle-cli/   # Unpublished semantic-oracle CLI (`semantic-oracle`)
├── docs/
│   ├── specifications/                 # Semantic-oracle model, language profiles, and JSON Schemas
│   ├── technical-designs/              # Semantic-oracle technical designs
│   ├── terms/                          # Canonical glossary term definitions
│   └── user/                           # Public documentation published to wyrd.foo
├── fixtures/                           # On-demand submodule for wyrd-company/beholder-fixtures (`task fixtures:init`)
├── npm/                                # Public npm launcher package (`@wyrd-company/beholder`)
└── scripts/                            # Action shell helpers, release scripts, brand generators, and oracle tools
```

- Checks: `task check` (alias `task ci`). [CONTRIBUTING.md](CONTRIBUTING.md) lists focused test, formatting, and semantic-oracle tasks.
- Do not edit `CHANGELOG.md`, tags, or projected manifest versions by hand; Intentional owns them (without a `v` prefix). Record user-facing changes with `intentional add`.
- Do not edit fixture project source under `fixtures/` or `crates/beholder-semantic-oracle/tests/fixtures/` to make validation pass; datasets pin exact file digests and locators.

## Thar be Dragons

- Phase 1 must never read machine-local state (absolute paths, global git excludes, `.git/info/exclude`, parent `.gitignore` files, or wall clock) or another file's content.
- Language support is data: tree-sitter query files plus a language table entry following `docs/adding-a-language.md`. Do not add per-language code paths in the analyzer.
- Keep `crates/beholder-cli` limited to CLI concerns; put analysis and domain behavior in `crates/beholder`.
- Oracle facts come only from source, build configuration, and language specifications (with compiler checks only as specified in `docs/technical-designs/semantic-oracle-signatures.yml`), never from SCIP, Beholder, or another evaluated indexer.
- `beholder-semantic-oracle` and `beholder-semantic-oracle-cli` are unpublished (`publish = false`); they are not release units and take no Intentional intent.
- `crates/beholder-oracle` measures heuristic resolver accuracy against an external reference index and is unrelated to the `beholder-semantic-oracle` crates.
