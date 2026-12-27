# @wyrd-company/beholder

The npm launcher for [beholder](https://github.com/wyrd-company/beholder), a structural index of a codebase that answers two questions: what is risky, and what depends on what.

```sh
npm install --global @wyrd-company/beholder
beholder --help
```

Installing this package installs the matching platform binary package (`@wyrd-company/beholder-linux-x64`, `@wyrd-company/beholder-linux-arm64`, `@wyrd-company/beholder-darwin-arm64`, or `@wyrd-company/beholder-win32-x64`) through `optionalDependencies` with no `postinstall` script, so it works with both `npm` and `pnpm`. The `beholder` command is a thin launcher that resolves that platform package and forwards its arguments, its streams, and its signals to the native executable.

Linux and macOS on arm64, Linux and Windows on x86_64 are supported. Anywhere else, install the CLI from source with `cargo install beholder-cli`.
