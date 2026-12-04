#!/usr/bin/env node
/**
 * Collects Tauri Windows build artifacts (NSIS setup, MSI installer, portable ZIP)
 * into `release-artifacts/` with normalized filenames and a `SHA256SUMS.txt` manifest.
 */

import { execFileSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, "..");

const version = fs.readFileSync(path.join(ROOT, "VERSION"), "utf8").trim();
const releaseDir = path.join(ROOT, "src-tauri", "target", "release");
const bundleDir = path.join(releaseDir, "bundle");
const outDir = path.join(ROOT, "release-artifacts");
const stagingDir = path.join(outDir, "_portable_staging");

function findFirstByExt(dir, ext) {
  if (!fs.existsSync(dir)) return null;
  const entries = fs.readdirSync(dir);
  const match = entries.find((f) => f.toLowerCase().endsWith(ext.toLowerCase()));
  return match ? path.join(dir, match) : null;
}

function sha256File(filePath) {
  const hash = crypto.createHash("sha256");
  hash.update(fs.readFileSync(filePath));
  return hash.digest("hex");
}

function main() {
  const exePath = path.join(releaseDir, "weread-ai-companion.exe");
  if (!fs.existsSync(exePath)) {
    throw new Error(`Release binary not found at ${exePath}. Run 'npm run build:release' first.`);
  }

  fs.rmSync(outDir, { recursive: true, force: true });
  fs.mkdirSync(outDir, { recursive: true });

  const artifacts = [];

  // 1. NSIS Installer (.exe)
  const nsisSrc = findFirstByExt(path.join(bundleDir, "nsis"), ".exe");
  if (nsisSrc) {
    const destName = `WeRead-AI-Companion_${version}_x64-setup.exe`;
    const dest = path.join(outDir, destName);
    fs.copyFileSync(nsisSrc, dest);
    artifacts.push(dest);
  }

  // 2. MSI Installer (.msi)
  const msiSrc = findFirstByExt(path.join(bundleDir, "msi"), ".msi");
  if (msiSrc) {
    const destName = `WeRead-AI-Companion_${version}_x64.msi`;
    const dest = path.join(outDir, destName);
    fs.copyFileSync(msiSrc, dest);
    artifacts.push(dest);
  }

  // 3. Portable ZIP (single-exe + README, no installer required)
  fs.mkdirSync(stagingDir, { recursive: true });
  fs.copyFileSync(exePath, path.join(stagingDir, "weread-ai-companion.exe"));
  const readmePath = path.join(ROOT, "README.md");
  if (fs.existsSync(readmePath)) {
    fs.copyFileSync(readmePath, path.join(stagingDir, "README.md"));
  }
  const portableName = `WeRead-AI-Companion_${version}_x64-portable.zip`;
  const portablePath = path.join(outDir, portableName);

  if (process.platform === "win32") {
    execFileSync(
      "powershell.exe",
      [
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        `Compress-Archive -Path '${stagingDir}\\*' -DestinationPath '${portablePath}' -Force`,
      ],
      { stdio: "inherit" },
    );
  } else {
    execFileSync("zip", ["-j", "-r", portablePath, stagingDir], { stdio: "inherit" });
  }
  fs.rmSync(stagingDir, { recursive: true, force: true });
  artifacts.push(portablePath);

  // 4. SHA256SUMS.txt
  const checksumLines = artifacts.map((filePath) => {
    const digest = sha256File(filePath);
    return `${digest}  ${path.basename(filePath)}`;
  });
  const sumsPath = path.join(outDir, "SHA256SUMS.txt");
  fs.writeFileSync(sumsPath, checksumLines.join("\n") + "\n", "utf8");
  artifacts.push(sumsPath);

  console.log(`\nPackaged release artifacts for v${version} in ${outDir}:`);
  for (const filePath of artifacts) {
    const sizeMb = (fs.statSync(filePath).size / (1024 * 1024)).toFixed(2);
    console.log(`  - ${path.basename(filePath)} (${sizeMb} MB)`);
  }
}

main();
