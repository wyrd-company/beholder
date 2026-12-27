#!/usr/bin/env node

"use strict";

const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn } = require("node:child_process");

const FORWARDED_SIGNALS = ["SIGINT", "SIGTERM", "SIGHUP"];

const PLATFORM_PACKAGES = Object.freeze({
  "linux/x64": {
    packageName: "@wyrd-company/beholder-linux-x64",
    executable: "bin/beholder",
  },
  "linux/arm64": {
    packageName: "@wyrd-company/beholder-linux-arm64",
    executable: "bin/beholder",
  },
  "darwin/arm64": {
    packageName: "@wyrd-company/beholder-darwin-arm64",
    executable: "bin/beholder",
  },
  "win32/x64": {
    packageName: "@wyrd-company/beholder-win32-x64",
    executable: "bin/beholder.exe",
  },
});

function selectPlatform(platform = process.platform, arch = process.arch) {
  return PLATFORM_PACKAGES[`${platform}/${arch}`] || null;
}

function resolveExecutable(options = {}) {
  const platform = options.platform || process.platform;
  const arch = options.arch || process.arch;
  const target = selectPlatform(platform, arch);
  if (!target) {
    throw new Error(
      `unsupported platform ${platform}/${arch}; install beholder-cli with Cargo or build Beholder from source`,
    );
  }
  const resolve = options.resolve || require.resolve;
  let manifestPath;
  try {
    manifestPath = resolve(`${target.packageName}/package.json`);
  } catch {
    throw new Error(
      `platform package ${target.packageName} is not installed; reinstall @wyrd-company/beholder or install beholder-cli with Cargo`,
    );
  }
  return path.join(path.dirname(manifestPath), target.executable);
}

function run(argv = process.argv.slice(2), options = {}) {
  const processObject = options.processObject || process;
  const reportError = options.error || console.error;
  const exists = options.exists || fs.existsSync;
  const spawnProcess = options.spawn || spawn;

  let binary = options.binary;
  if (!binary) {
    try {
      binary = resolveExecutable(options);
    } catch (error) {
      reportError(`beholder: ${error.message}`);
      processObject.exitCode = 1;
      return null;
    }
  }

  if (!exists(binary)) {
    reportError(
      "beholder: native executable is missing; reinstall @wyrd-company/beholder or install beholder-cli with Cargo",
    );
    processObject.exitCode = 1;
    return null;
  }

  const child = spawnProcess(binary, argv, { argv0: "beholder", stdio: "inherit" });
  const handlers = new Map();
  const cleanup = () => {
    for (const [signal, handler] of handlers) {
      processObject.removeListener(signal, handler);
    }
  };

  if ((options.platform || process.platform) !== "win32") {
    for (const signal of FORWARDED_SIGNALS) {
      const handler = () => child.kill(signal);
      handlers.set(signal, handler);
      processObject.on(signal, handler);
    }
  }

  child.once("error", (error) => {
    cleanup();
    reportError(`beholder: ${error.message}`);
    processObject.exitCode = 1;
  });
  child.once("exit", (code, signal) => {
    cleanup();
    if (signal) {
      const number = os.constants.signals[signal];
      processObject.exitCode = number ? 128 + number : 1;
    } else {
      processObject.exitCode = code ?? 1;
    }
  });
  return child;
}

if (require.main === module) {
  run();
}

module.exports = {
  FORWARDED_SIGNALS,
  PLATFORM_PACKAGES,
  resolveExecutable,
  run,
  selectPlatform,
};
