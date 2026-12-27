#!/usr/bin/env node

import { execFileSync } from "node:child_process";
import { createHash, timingSafeEqual } from "node:crypto";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { devNull, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const NPM_DIR = join(REPO_ROOT, "npm");
const LAUNCHER_NAME = "@wyrd-company/beholder";
const MAX_EXECUTABLE_BYTES = 128 * 1024 * 1024;

export const PLATFORM_TARGETS = Object.freeze([
  {
    packageName: "@wyrd-company/beholder-linux-x64",
    os: "linux",
    cpu: "x64",
    asset: "beholder-linux-x86_64.tar.gz",
    entry: "beholder-linux-x86_64/beholder",
    executable: "beholder",
  },
  {
    packageName: "@wyrd-company/beholder-linux-arm64",
    os: "linux",
    cpu: "arm64",
    asset: "beholder-linux-arm64.tar.gz",
    entry: "beholder-linux-arm64/beholder",
    executable: "beholder",
  },
  {
    packageName: "@wyrd-company/beholder-darwin-arm64",
    os: "darwin",
    cpu: "arm64",
    asset: "beholder-macos-arm64.tar.gz",
    entry: "beholder-macos-arm64/beholder",
    executable: "beholder",
  },
  {
    packageName: "@wyrd-company/beholder-win32-x64",
    os: "win32",
    cpu: "x64",
    asset: "beholder-windows-x86_64.zip",
    entry: "beholder-windows-x86_64/beholder.exe",
    executable: "beholder.exe",
  },
]);

function parseArgs(argv) {
  const args = {};
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i];
    if (
      flag === "--version" ||
      flag === "--output-directory" ||
      flag === "--files-directory"
    ) {
      const value = argv[i + 1];
      if (!value) throw new Error(`missing value for ${flag}`);
      args[flag.slice(2)] = value;
      i += 1;
    } else {
      throw new Error(`unexpected argument: ${flag}`);
    }
  }
  for (const key of ["version", "output-directory", "files-directory"]) {
    if (!args[key]) throw new Error(`missing required option --${key}`);
  }
  return args;
}

function parseChecksum(contents, asset) {
  const matches = [];
  for (const line of contents.split(/\r?\n/)) {
    const match = /^([a-fA-F0-9]{64})\s+\*?(.+)$/.exec(line.trim());
    if (match && match[2] === asset) {
      matches.push(match[1].toLowerCase());
    }
  }
  if (matches.length !== 1) {
    throw new Error(`SHA256SUMS must contain exactly one checksum for ${asset}`);
  }
  return matches[0];
}

function verifyChecksum(file, expected) {
  const actual = createHash("sha256").update(readFileSync(file)).digest("hex");
  if (!timingSafeEqual(Buffer.from(actual), Buffer.from(expected))) {
    throw new Error(`SHA-256 checksum mismatch for ${file}`);
  }
}

function extractBinary(archive, entry) {
  if (archive.endsWith(".tar.gz")) {
    return execFileSync("tar", ["-xOzf", archive, entry], {
      maxBuffer: MAX_EXECUTABLE_BYTES,
    });
  }
  if (archive.endsWith(".zip")) {
    try {
      return execFileSync("unzip", ["-p", archive, entry], {
        maxBuffer: MAX_EXECUTABLE_BYTES,
      });
    } catch (error) {
      if (error.code !== "ENOENT") throw error;
      return execFileSync("bsdtar", ["-xOf", archive, entry], {
        maxBuffer: MAX_EXECUTABLE_BYTES,
      });
    }
  }
  throw new Error(`unsupported archive format: ${archive}`);
}

function tarballName(packageName, version) {
  return `${packageName.replace(/^@/, "").replace("/", "-")}-${version}.tgz`;
}

function npmPack(packageDir, outputDir) {
  const npm = process.platform === "win32" ? "npm.cmd" : "npm";
  execFileSync(
    npm,
    [
      "pack",
      "--pack-destination",
      outputDir,
      "--ignore-scripts",
      `--userconfig=${devNull}`,
    ],
    {
      cwd: packageDir,
      stdio: "inherit",
      shell: process.platform === "win32",
    },
  );
}

export function buildNpmPackages({ version, outputDirectory, filesDirectory }) {
  const outputDir = resolve(outputDirectory);
  const filesDir = resolve(filesDirectory);
  mkdirSync(outputDir, { recursive: true });

  const checksumsPath = join(filesDir, "SHA256SUMS");
  if (!existsSync(checksumsPath)) {
    throw new Error(`missing SHA256SUMS in ${filesDir}`);
  }
  const checksums = readFileSync(checksumsPath, "utf8");

  const launcherManifest = JSON.parse(
    readFileSync(join(NPM_DIR, "package.json"), "utf8"),
  );
  if (launcherManifest.name !== LAUNCHER_NAME) {
    throw new Error(
      `expected launcher package ${LAUNCHER_NAME}, found ${launcherManifest.name}`,
    );
  }

  const workDir = mkdtempSync(join(tmpdir(), "beholder-build-npm-"));
  try {
    for (const target of PLATFORM_TARGETS) {
      const archive = join(filesDir, target.asset);
      if (!existsSync(archive)) {
        throw new Error(`missing release archive ${archive}`);
      }
      verifyChecksum(archive, parseChecksum(checksums, target.asset));

      const binaryBytes = extractBinary(archive, target.entry);
      if (!Buffer.isBuffer(binaryBytes) || binaryBytes.length === 0) {
        throw new Error(`extracted binary ${target.entry} is empty`);
      }

      const stageDir = join(workDir, `${target.os}-${target.cpu}`);
      const binDir = join(stageDir, "bin");
      mkdirSync(binDir, { recursive: true });

      const binPath = join(binDir, target.executable);
      writeFileSync(binPath, binaryBytes, { mode: 0o755 });
      if (process.platform !== "win32") {
        chmodSync(binPath, 0o755);
      }

      copyFileSync(join(NPM_DIR, "LICENSE"), join(stageDir, "LICENSE"));

      const platformManifest = {
        name: target.packageName,
        version,
        description: `Platform binary for ${LAUNCHER_NAME} (${target.os}/${target.cpu}).`,
        homepage: launcherManifest.homepage,
        repository: launcherManifest.repository,
        license: launcherManifest.license,
        os: [target.os],
        cpu: [target.cpu],
        files: ["LICENSE", `bin/${target.executable}`],
        publishConfig: launcherManifest.publishConfig,
      };
      writeFileSync(
        join(stageDir, "package.json"),
        `${JSON.stringify(platformManifest, null, 2)}\n`,
      );

      npmPack(stageDir, outputDir);
    }

    const launcherStageDir = join(workDir, "launcher");
    mkdirSync(join(launcherStageDir, "bin"), { recursive: true });
    copyFileSync(join(NPM_DIR, "LICENSE"), join(launcherStageDir, "LICENSE"));
    copyFileSync(
      join(NPM_DIR, "README.md"),
      join(launcherStageDir, "README.md"),
    );
    copyFileSync(
      join(NPM_DIR, "bin", "beholder.js"),
      join(launcherStageDir, "bin", "beholder.js"),
    );
    if (process.platform !== "win32") {
      chmodSync(join(launcherStageDir, "bin", "beholder.js"), 0o755);
    }

    const optionalDependencies = {};
    for (const target of PLATFORM_TARGETS) {
      optionalDependencies[target.packageName] = version;
    }
    const stagedLauncherManifest = {
      ...launcherManifest,
      version,
      optionalDependencies,
    };
    writeFileSync(
      join(launcherStageDir, "package.json"),
      `${JSON.stringify(stagedLauncherManifest, null, 2)}\n`,
    );

    npmPack(launcherStageDir, outputDir);

    const expectedTarballs = [
      ...PLATFORM_TARGETS.map((target) =>
        tarballName(target.packageName, version),
      ),
      tarballName(LAUNCHER_NAME, version),
    ];
    for (const file of expectedTarballs) {
      const fullPath = join(outputDir, file);
      if (!existsSync(fullPath)) {
        throw new Error(`expected packed tarball was not written: ${file}`);
      }
    }
    return expectedTarballs;
  } finally {
    rmSync(workDir, { recursive: true, force: true });
  }
}

if (resolve(process.argv[1] || "") === fileURLToPath(import.meta.url)) {
  const args = parseArgs(process.argv.slice(2));
  buildNpmPackages({
    version: args.version,
    outputDirectory: args["output-directory"],
    filesDirectory: args["files-directory"],
  });
}
