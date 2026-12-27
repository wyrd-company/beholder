"use strict";

const assert = require("node:assert/strict");
const os = require("node:os");
const path = require("node:path");
const { spawnSync } = require("node:child_process");
const test = require("node:test");

test("npm pack contains only the pnpm-compatible public launcher contract", () => {
  const packageRoot = path.resolve(__dirname, "..");
  const metadata = require(path.join(packageRoot, "package.json"));
  assert.equal(metadata.name, "@wyrd-company/beholder");
  assert.equal(metadata.license, "Apache-2.0");
  assert.equal(metadata.repository.url, "git+https://github.com/wyrd-company/beholder.git");
  assert.equal(metadata.engines.node, ">=18");
  assert.deepEqual(metadata.bin, { beholder: "bin/beholder.js" });
  assert.equal(metadata.scripts?.postinstall, undefined);
  assert.deepEqual(metadata.optionalDependencies, {
    "@wyrd-company/beholder-linux-x64": metadata.version,
    "@wyrd-company/beholder-linux-arm64": metadata.version,
    "@wyrd-company/beholder-darwin-arm64": metadata.version,
    "@wyrd-company/beholder-win32-x64": metadata.version,
  });
  assert.deepEqual(metadata.publishConfig, {
    access: "public",
    registry: "https://registry.npmjs.org",
  });
  const result = spawnSync(
    process.platform === "win32" ? "npm.cmd" : "npm",
    ["pack", "--dry-run", "--json", "--ignore-scripts", `--userconfig=${os.devNull}`],
    { cwd: packageRoot, encoding: "utf8", shell: process.platform === "win32" },
  );
  assert.equal(result.status, 0, result.stderr);
  const [packed] = JSON.parse(result.stdout);
  assert.equal(packed.name, "@wyrd-company/beholder");
  assert.deepEqual(
    packed.files.map((file) => file.path).sort(),
    ["LICENSE", "README.md", "bin/beholder.js", "package.json"],
  );
});
