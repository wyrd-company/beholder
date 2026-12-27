---
product: beholder
title: Installation
order: 2
install: true
---

Install the `beholder` command-line tool with Homebrew, Cargo, or npm.

## Homebrew

Homebrew installs a prebuilt binary on macOS Apple Silicon and Linux:

```sh
brew install wyrd-company/tools/beholder
```

## Cargo

Building from source with Cargo requires Rust 1.90 or later:

```sh
cargo install beholder-cli
```

## npm

The npm package installs a launcher together with the matching platform binary package (`@wyrd-company/beholder-linux-x64`, `@wyrd-company/beholder-linux-arm64`, `@wyrd-company/beholder-darwin-arm64`, or `@wyrd-company/beholder-win32-x64`) through `optionalDependencies` with no `postinstall` script, so it works with both `npm` and `pnpm`. Leave optional dependencies enabled so the matching platform package is installed alongside the launcher:

```sh
npm install --global @wyrd-company/beholder
```

## Verify the installation

Confirm that `beholder` is on your `PATH`:

```sh
beholder --version
beholder --help
```

![Terminal screenshot of beholder --version and beholder --help listing the available subcommands.](assets/install.png)

In the terminal output, `beholder --version` prints the installed version and `beholder --help` lists the available analysis, reporting, and store subcommands.

Follow [Getting started](getting-started.md) to run your first index, delta, and ranked report.
