---
beholder: minor
---

Add public API snapshots, comparison and breaking-change verdicts to the Rust library. `beholder::api::snapshot` states the members and signatures of a Rust crate, a Go module or a TypeScript package, `beholder::api::compare` reports what changed between two snapshots, and `beholder::api::assess` says which changes break a consumer and what the check cannot see.
