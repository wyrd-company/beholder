# Changelog

## 0.1.1

### Features

- Restructure published user documentation with audience and kind navigation, CLI and Rust library tutorials, downloadable examples, and generated CLI and Rust library reference pages.

### Fixes

- Update tree-sitter recovery for files with syntax errors and refresh stored analysis produced by the previous parser.
- Require Rust 1.90 or later to build Beholder from source.
- Select exact files and directory subtrees with repeated index --only options while preserving ignore exclusions and isolating partial results from full stored indexes.
- Publish the public docs from docs/user in the wyrd.foo v2 format, with install methods per platform, highlights and a report capture.
