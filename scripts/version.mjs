#!/usr/bin/env node
/**
 * Version management & GitHub Actions release resolver for WeRead AI Companion.
 *
 * Single source of truth: root `VERSION` file (SemVer, e.g. `0.1.0` or `0.2.0-beta.1`).
 * Syncs across:
 *   - VERSION
 *   - package.json
 *   - package-lock.json (root & packages[""])
 *   - src-tauri/tauri.conf.json
 *   - src-tauri/Cargo.toml
 *   - src-tauri/Cargo.lock (root crate entry)
 *
 * Usage:
 *   node scripts/version.mjs get
 *   node scripts/version.mjs bump <patch|minor|major|x.y.z[-prerelease]>
 *   node scripts/version.mjs sync [--version <x.y.z>] [--quiet]
 *   node scripts/version.mjs check
 *   node scripts/version.mjs resolve-ci
 */

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, "..");

const PATHS = {
  version: path.join(ROOT, "VERSION"),
  packageJson: path.join(ROOT, "package.json"),
  packageLock: path.join(ROOT, "package-lock.json"),
  tauriConf: path.join(ROOT, "src-tauri", "tauri.conf.json"),
  cargoToml: path.join(ROOT, "src-tauri", "Cargo.toml"),
  cargoLock: path.join(ROOT, "src-tauri", "Cargo.lock"),
};

const SEMVER_RE = /^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?$/;
const ZERO_SHA = /^0+$/;

function assertValidSemver(v, label = "version") {
  const trimmed = String(v ?? "").trim();
  if (!SEMVER_RE.test(trimmed)) {
    throw new Error(
      `Invalid ${label} "${trimmed}". Expected SemVer like 0.1.0 or 0.2.0-beta.1.`,
    );
  }
  return trimmed;
}

function readText(filePath) {
  return fs.readFileSync(filePath, "utf8");
}

function writeIfChanged(filePath, nextContent) {
  const prev = fs.existsSync(filePath) ? fs.readFileSync(filePath, "utf8") : null;
  if (prev === nextContent) return false;
  fs.writeFileSync(filePath, nextContent, "utf8");
  return true;
}

function readVersionFile() {
  if (!fs.existsSync(PATHS.version)) {
    return null;
  }
  return assertValidSemver(readText(PATHS.version), "VERSION");
}

function readPackageJsonVersion() {
  const pkg = JSON.parse(readText(PATHS.packageJson));
  return assertValidSemver(pkg.version, "package.json version");
}

function readTauriConfVersion() {
  const conf = JSON.parse(readText(PATHS.tauriConf));
  return assertValidSemver(conf.version, "src-tauri/tauri.conf.json version");
}

function readCargoTomlVersion() {
  const toml = readText(PATHS.cargoToml);
  const pkgSectionMatch = toml.match(/\[package\][\s\S]*?(?=\r?\n\[|$)/);
  if (!pkgSectionMatch) {
    throw new Error("Could not find [package] section in src-tauri/Cargo.toml");
  }
  const verMatch = pkgSectionMatch[0].match(/^version\s*=\s*"([^"]+)"/m);
  if (!verMatch) {
    throw new Error("Could not find version in [package] of src-tauri/Cargo.toml");
  }
  return assertValidSemver(verMatch[1], "src-tauri/Cargo.toml version");
}

function updatePackageJson(version) {
  const raw = readText(PATHS.packageJson);
  const eol = raw.includes("\r\n") ? "\r\n" : "\n";
  const next = raw.replace(
    /("version"\s*:\s*)"[^"]+"/,
    `$1"${version}"`,
  );
  if (next === raw && readPackageJsonVersion() !== version) {
    throw new Error("Failed to update version in package.json");
  }
  return writeIfChanged(PATHS.packageJson, next.endsWith("\n") ? next : next + eol);
}

function updatePackageLock(version) {
  if (!fs.existsSync(PATHS.packageLock)) return false;
  const raw = readText(PATHS.packageLock);
  const eol = raw.includes("\r\n") ? "\r\n" : "\n";
  const data = JSON.parse(raw);
  let changed = false;
  if (data.version !== version) {
    data.version = version;
    changed = true;
  }
  if (data.packages && data.packages[""] && data.packages[""].version !== version) {
    data.packages[""].version = version;
    changed = true;
  }
  if (!changed) return false;
  const serialized = JSON.stringify(data, null, 2).replace(/\n/g, eol) + eol;
  return writeIfChanged(PATHS.packageLock, serialized);
}

function updateTauriConf(version) {
  const raw = readText(PATHS.tauriConf);
  const next = raw.replace(
    /("version"\s*:\s*)"[^"]+"/,
    `$1"${version}"`,
  );
  if (next === raw && readTauriConfVersion() !== version) {
    throw new Error("Failed to update version in src-tauri/tauri.conf.json");
  }
  return writeIfChanged(PATHS.tauriConf, next);
}

function updateCargoToml(version) {
  const raw = readText(PATHS.cargoToml);
  const next = raw.replace(
    /(\[package\][\s\S]*?^version\s*=\s*)"[^"]+"/m,
    `$1"${version}"`,
  );
  if (next === raw && readCargoTomlVersion() !== version) {
    throw new Error("Failed to update version in src-tauri/Cargo.toml");
  }
  return writeIfChanged(PATHS.cargoToml, next);
}

function updateCargoLock(version) {
  if (!fs.existsSync(PATHS.cargoLock)) return false;
  const raw = readText(PATHS.cargoLock);
  const next = raw.replace(
    /(\[\[package\]\]\r?\nname = "weread-ai-companion"\r?\nversion = )"[^"]+"/,
    `$1"${version}"`,
  );
  return writeIfChanged(PATHS.cargoLock, next);
}

function syncAll(targetVersion, quiet = false) {
  const version = assertValidSemver(targetVersion);
  const changed = [];

  if (writeIfChanged(PATHS.version, `${version}\n`)) changed.push("VERSION");
  if (updatePackageJson(version)) changed.push("package.json");
  if (updatePackageLock(version)) changed.push("package-lock.json");
  if (updateTauriConf(version)) changed.push("src-tauri/tauri.conf.json");
  if (updateCargoToml(version)) changed.push("src-tauri/Cargo.toml");
  if (updateCargoLock(version)) changed.push("src-tauri/Cargo.lock");

  if (!quiet) {
    if (changed.length > 0) {
      console.log(`Synced version ${version} -> ${changed.join(", ")}`);
    } else {
      console.log(`All version files already synced at ${version}`);
    }
  }
  return version;
}

function computeBumpedVersion(current, spec) {
  const match = assertValidSemver(current).match(SEMVER_RE);
  let major = Number(match[1]);
  let minor = Number(match[2]);
  let patch = Number(match[3]);

  if (spec === "patch") {
    patch += 1;
    return `${major}.${minor}.${patch}`;
  }
  if (spec === "minor") {
    minor += 1;
    patch = 0;
    return `${major}.${minor}.${patch}`;
  }
  if (spec === "major") {
    major += 1;
    minor = 0;
    patch = 0;
    return `${major}.${minor}.${patch}`;
  }

  // Strip optional leading 'v' (e.g. v0.2.0 -> 0.2.0)
  const cleaned = String(spec ?? "").trim().replace(/^v/i, "");
  return assertValidSemver(cleaned, "target version");
}

function checkAll() {
  const versions = {
    VERSION: readVersionFile(),
    "package.json": readPackageJsonVersion(),
    "src-tauri/tauri.conf.json": readTauriConfVersion(),
    "src-tauri/Cargo.toml": readCargoTomlVersion(),
  };

  if (!versions.VERSION) {
    throw new Error("Root VERSION file is missing.");
  }

  const expected = versions.VERSION;
  const mismatches = Object.entries(versions).filter(([, v]) => v !== expected);
  if (mismatches.length > 0) {
    console.error("Version mismatch detected across repository files:");
    for (const [file, v] of Object.entries(versions)) {
      console.error(`  ${file}: ${v}`);
    }
    console.error("Run `npm run version:sync` (or `npm run version:bump -- <version>`) to fix.");
    process.exit(1);
  }
  console.log(`Version check passed: ${expected}`);
}

function gitOutput(args) {
  try {
    return execFileSync("git", args, { cwd: ROOT, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
  } catch {
    return "";
  }
}

function readVersionAtCommit(sha, relPath) {
  if (!sha || ZERO_SHA.test(sha)) return null;
  const content = gitOutput(["show", `${sha}:${relPath}`]);
  if (!content) return null;
  if (relPath === "VERSION") {
    return SEMVER_RE.test(content.trim()) ? content.trim() : null;
  }
  if (relPath === "package.json") {
    try {
      const parsed = JSON.parse(content);
      return SEMVER_RE.test(String(parsed.version ?? "").trim())
        ? String(parsed.version).trim()
        : null;
    } catch {
      return null;
    }
  }
  return null;
}

function remoteTagExists(tag) {
  const remoteOut = gitOutput(["ls-remote", "--tags", "origin", `refs/tags/${tag}`]);
  if (remoteOut.length > 0) return true;
  const localOut = gitOutput(["tag", "--list", tag]);
  return localOut === tag;
}

function resolveCi() {
  const eventName = process.env.GITHUB_EVENT_NAME || "push";
  const beforeSha = process.env.BEFORE_SHA || "";
  const forceRelease = String(process.env.FORCE_RELEASE || "").toLowerCase() === "true";

  const curVersionFile = readVersionFile();
  const curPkgVersion = readPackageJsonVersion();
  const prevVersionFile = readVersionAtCommit(beforeSha, "VERSION");
  const prevPkgVersion = readVersionAtCommit(beforeSha, "package.json");

  let resolved = curVersionFile || curPkgVersion;
  let source = curVersionFile ? "VERSION" : "package.json";

  if (curVersionFile && prevVersionFile && curVersionFile !== prevVersionFile) {
    resolved = curVersionFile;
    source = "VERSION (changed)";
  } else if (prevPkgVersion && curPkgVersion !== prevPkgVersion && curVersionFile === prevVersionFile) {
    // Support developers who bump package.json directly without touching VERSION.
    resolved = curPkgVersion;
    source = "package.json (changed)";
    console.warn(
      `::warning::package.json version changed (${prevPkgVersion} -> ${curPkgVersion}) while VERSION stayed ${curVersionFile}. Using ${curPkgVersion}; consider using 'npm run version:bump' next time.`,
    );
  }

  resolved = assertValidSemver(resolved, "resolved CI version");
  const tag = `v${resolved}`;
  const isPrerelease = resolved.includes("-");
  const tagExists = remoteTagExists(tag);

  let shouldRelease = false;
  let reason = "";

  if (eventName === "workflow_dispatch") {
    shouldRelease = forceRelease || !tagExists;
    reason = shouldRelease
      ? forceRelease
        ? `Manual dispatch with force_release=true for ${tag}`
        : `Manual dispatch and tag ${tag} does not exist yet`
      : `Tag ${tag} already exists (set force_release=true to rebuild & re-upload)`;
  } else if (!tagExists) {
    shouldRelease = true;
    reason = `New version ${resolved} detected from ${source} (tag ${tag} does not exist yet)`;
  } else {
    shouldRelease = false;
    reason = `Version ${resolved} already released (tag ${tag} exists)`;
  }

  const result = {
    version: resolved,
    tag,
    is_prerelease: isPrerelease,
    tag_exists: tagExists,
    should_release: shouldRelease,
    source,
    reason,
  };

  console.log(JSON.stringify(result, null, 2));

  const ghOutput = process.env.GITHUB_OUTPUT;
  if (ghOutput) {
    const lines = [
      `version=${result.version}`,
      `tag=${result.tag}`,
      `is_prerelease=${result.is_prerelease}`,
      `tag_exists=${result.tag_exists}`,
      `should_release=${result.should_release}`,
      `reason=${result.reason}`,
    ];
    fs.appendFileSync(ghOutput, lines.join("\n") + "\n", "utf8");
  }
}

function main() {
  const [cmd, ...rest] = process.argv.slice(2);
  switch (cmd) {
    case "get": {
      console.log(readVersionFile() || readPackageJsonVersion());
      break;
    }
    case "bump": {
      const spec = rest[0];
      if (!spec) {
        console.error("Usage: node scripts/version.mjs bump <patch|minor|major|x.y.z[-prerelease]>");
        process.exit(1);
      }
      const current = readVersionFile() || readPackageJsonVersion();
      const next = computeBumpedVersion(current, spec);
      syncAll(next, false);
      console.log(`Bumped version: ${current} -> ${next}`);
      break;
    }
    case "sync": {
      const quiet = rest.includes("--quiet");
      const verIdx = rest.indexOf("--version");
      const explicit = verIdx >= 0 ? rest[verIdx + 1] : null;
      const target = explicit || readVersionFile() || readPackageJsonVersion();
      syncAll(target, quiet);
      break;
    }
    case "check": {
      checkAll();
      break;
    }
    case "resolve-ci": {
      resolveCi();
      break;
    }
    default: {
      console.error(
        "Usage: node scripts/version.mjs <get|bump|sync|check|resolve-ci>",
      );
      process.exit(1);
    }
  }
}

main();
