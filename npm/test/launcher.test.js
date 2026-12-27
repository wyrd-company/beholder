"use strict";

const assert = require("node:assert/strict");
const { EventEmitter } = require("node:events");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawnSync } = require("node:child_process");
const test = require("node:test");

const launcher = require("../bin/beholder.js");

function fakeProcess() {
  const processObject = new EventEmitter();
  processObject.exitCode = undefined;
  return processObject;
}

test("selectPlatform maps supported targets and rejects unsupported ones", () => {
  assert.deepEqual(launcher.selectPlatform("linux", "x64"), {
    packageName: "@wyrd-company/beholder-linux-x64",
    executable: "bin/beholder",
  });
  assert.deepEqual(launcher.selectPlatform("linux", "arm64"), {
    packageName: "@wyrd-company/beholder-linux-arm64",
    executable: "bin/beholder",
  });
  assert.deepEqual(launcher.selectPlatform("darwin", "arm64"), {
    packageName: "@wyrd-company/beholder-darwin-arm64",
    executable: "bin/beholder",
  });
  assert.deepEqual(launcher.selectPlatform("win32", "x64"), {
    packageName: "@wyrd-company/beholder-win32-x64",
    executable: "bin/beholder.exe",
  });
  assert.equal(launcher.selectPlatform("freebsd", "x64"), null);
});

test("resolveExecutable finds platform binary via module resolution", () => {
  const binary = launcher.resolveExecutable({
    platform: "linux",
    arch: "x64",
    resolve: (specifier) => {
      assert.equal(specifier, "@wyrd-company/beholder-linux-x64/package.json");
      return "/node_modules/@wyrd-company/beholder-linux-x64/package.json";
    },
  });
  assert.equal(binary, path.join("/node_modules/@wyrd-company/beholder-linux-x64", "bin/beholder"));
});

test("launcher fails non-zero when platform package is missing", () => {
  const processObject = fakeProcess();
  const errors = [];
  const child = launcher.run([], {
    platform: "linux",
    arch: "x64",
    resolve: () => {
      const error = new Error("Cannot find module");
      error.code = "MODULE_NOT_FOUND";
      throw error;
    },
    error: (message) => errors.push(message),
    processObject,
  });
  assert.equal(child, null);
  assert.equal(processObject.exitCode, 1);
  assert.match(errors[0], /@wyrd-company\/beholder-linux-x64 is not installed/);
});

test("launcher fails non-zero on unsupported platforms", () => {
  const processObject = fakeProcess();
  const errors = [];
  const child = launcher.run([], {
    platform: "freebsd",
    arch: "x64",
    error: (message) => errors.push(message),
    processObject,
  });
  assert.equal(child, null);
  assert.equal(processObject.exitCode, 1);
  assert.match(errors[0], /unsupported platform freebsd\/x64/);
});

test("launcher fails with actionable output when resolved executable is absent", () => {
  const processObject = fakeProcess();
  const errors = [];
  const child = launcher.run([], {
    binary: "/missing/bin/beholder",
    error: (message) => errors.push(message),
    exists: () => false,
    processObject,
  });
  assert.equal(child, null);
  assert.equal(processObject.exitCode, 1);
  assert.match(errors[0], /reinstall @wyrd-company\/beholder/);
});

test("launcher forwards arguments and inherited standard streams", () => {
  const processObject = fakeProcess();
  const child = new EventEmitter();
  child.kill = () => true;
  let invocation;
  launcher.run(["status", "--json"], {
    binary: "/package/bin/beholder",
    exists: () => true,
    platform: "linux",
    processObject,
    spawn: (...args) => {
      invocation = args;
      return child;
    },
  });
  assert.deepEqual(invocation, [
    "/package/bin/beholder",
    ["status", "--json"],
    { argv0: "beholder", stdio: "inherit" },
  ]);
  child.emit("exit", 23, null);
  assert.equal(processObject.exitCode, 23);
});

test("launcher forwards supported signals and preserves signal exit status", () => {
  const processObject = fakeProcess();
  const child = new EventEmitter();
  const signals = [];
  child.kill = (signal) => signals.push(signal);
  launcher.run([], {
    binary: "/package/bin/beholder",
    exists: () => true,
    platform: "linux",
    processObject,
    spawn: () => child,
  });
  processObject.emit("SIGTERM");
  assert.deepEqual(signals, ["SIGTERM"]);
  child.emit("exit", null, "SIGTERM");
  assert.equal(processObject.exitCode, 143);
  assert.equal(processObject.listenerCount("SIGTERM"), 0);
});

test("launcher reports native spawn errors", () => {
  const processObject = fakeProcess();
  const errors = [];
  const child = new EventEmitter();
  child.kill = () => true;
  launcher.run([], {
    binary: "/package/bin/beholder.exe",
    error: (message) => errors.push(message),
    exists: () => true,
    platform: "win32",
    processObject,
    spawn: () => child,
  });
  child.emit("error", new Error("cannot execute"));
  assert.equal(processObject.exitCode, 1);
  assert.match(errors[0], /cannot execute/);
});

test("launcher resolves sibling platform package in a real node_modules layout and exits non-zero when removed", (t) => {
  const target = launcher.selectPlatform(process.platform, process.arch);
  if (!target || process.platform === "win32") {
    t.skip("requires a supported POSIX platform");
    return;
  }

  const root = fs.mkdtempSync(path.join(os.tmpdir(), "beholder-launcher-"));
  try {
    const launcherDir = path.join(root, "node_modules", "@wyrd-company", "beholder");
    const platformDir = path.join(root, "node_modules", ...target.packageName.split("/"));
    fs.mkdirSync(path.join(launcherDir, "bin"), { recursive: true });
    fs.mkdirSync(path.join(platformDir, "bin"), { recursive: true });

    fs.copyFileSync(
      path.resolve(__dirname, "../bin/beholder.js"),
      path.join(launcherDir, "bin/beholder.js"),
    );
    fs.writeFileSync(
      path.join(launcherDir, "package.json"),
      JSON.stringify({ name: "@wyrd-company/beholder", version: "0.2.2" }),
    );
    fs.writeFileSync(
      path.join(platformDir, "package.json"),
      JSON.stringify({ name: target.packageName, version: "0.2.2" }),
    );

    const binaryPath = path.join(platformDir, target.executable);
    fs.writeFileSync(binaryPath, "#!/bin/sh\nprintf 'args:%s\\n' \"$*\"\n", { mode: 0o755 });
    fs.chmodSync(binaryPath, 0o755);

    const ok = spawnSync(
      process.execPath,
      [path.join(launcherDir, "bin/beholder.js"), "--version", "extra"],
      { encoding: "utf8" },
    );
    assert.equal(ok.status, 0, ok.stderr);
    assert.equal(ok.stdout.trim(), "args:--version extra");

    fs.rmSync(platformDir, { recursive: true, force: true });
    const missing = spawnSync(
      process.execPath,
      [path.join(launcherDir, "bin/beholder.js"), "--version"],
      { encoding: "utf8" },
    );
    assert.notEqual(missing.status, 0);
    assert.match(missing.stderr, new RegExp(target.packageName.replace("/", "\\/")));
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
