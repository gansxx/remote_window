#!/usr/bin/env node
import { execSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const args = process.argv.slice(2);
const apply = args.includes("--apply");
const dryRun = args.includes("--dry-run");
const ghOutIdx = args.indexOf("--github-output");
const ghOutPath = ghOutIdx >= 0 ? args[ghOutIdx + 1] : null;
const setVerIdx = args.indexOf("--set-version");
const forcedVersion = setVerIdx >= 0 ? args[setVerIdx + 1] : null;

function parseSemver(str) {
  const m = String(str).trim().match(/^v?(\d+)\.(\d+)\.(\d+)$/);
  if (!m) return null;
  return [Number(m[1]), Number(m[2]), Number(m[3])];
}

function cmpSemver(a, b) {
  for (let i = 0; i < 3; i++) {
    if (a[i] !== b[i]) return a[i] - b[i];
  }
  return 0;
}

function maxTagSemver() {
  try {
    const out = execSync("git tag -l v*", { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });
    let best = null;
    for (const line of out.split(/\r?\n/)) {
      const parsed = parseSemver(line);
      if (parsed && (!best || cmpSemver(parsed, best) > 0)) {
        best = parsed;
      }
    }
    return best;
  } catch {
    return null;
  }
}

const cargoPath = path.resolve("Cargo.toml");
const cargoLockPath = path.resolve("Cargo.lock");
const gradlePath = path.resolve("android/app/build.gradle.kts");
const winuiCsprojPath = path.resolve("winui/RemoteWindow.WinUI/RemoteWindow.WinUI.csproj");

const cargoText = fs.readFileSync(cargoPath, "utf8");
const cargoMatch = cargoText.match(/^version\s*=\s*"([^"]+)"/m);
const cargoVer = cargoMatch ? parseSemver(cargoMatch[1]) : [0, 1, 0];

const gradleText = fs.readFileSync(gradlePath, "utf8");
const gradleVerMatch = gradleText.match(/versionName\s*=\s*"([^"]+)"/);
const gradleCodeMatch = gradleText.match(/versionCode\s*=\s*(\d+)/);
const gradleVer = gradleVerMatch ? parseSemver(gradleVerMatch[1]) : [0, 1, 0];
const currentCode = gradleCodeMatch ? Number(gradleCodeMatch[1]) : 1;

let nextSemver;
if (forcedVersion) {
  nextSemver = parseSemver(forcedVersion);
  if (!nextSemver) {
    throw new Error(`Invalid --set-version value: ${forcedVersion}`);
  }
} else {
  const candidates = [cargoVer, gradleVer, maxTagSemver()].filter(Boolean);
  let highest = candidates[0] || [0, 1, 0];
  for (const c of candidates) {
    if (cmpSemver(c, highest) > 0) highest = c;
  }
  nextSemver = [highest[0], highest[1], highest[2] + 1];
}

const version = `${nextSemver[0]}.${nextSemver[1]}.${nextSemver[2]}`;
const tag = `v${version}`;
const computedCode = nextSemver[0] * 10000 + nextSemver[1] * 100 + nextSemver[2];
const versionCode = Math.max(currentCode + (forcedVersion ? 0 : 1), computedCode);

if (apply) {
  const newCargo = cargoText.replace(/^version\s*=\s*"[^"]+"/m, `version = "${version}"`);
  fs.writeFileSync(cargoPath, newCargo, "utf8");

  if (fs.existsSync(cargoLockPath)) {
    const cargoLockText = fs.readFileSync(cargoLockPath, "utf8");
    const newCargoLock = cargoLockText.replace(
      /(\[\[package\]\]\r?\nname = "remote_window"\r?\nversion = )"[^"]+"/,
      `$1"${version}"`
    );
    fs.writeFileSync(cargoLockPath, newCargoLock, "utf8");
  }

  let newGradle = gradleText.replace(/versionName\s*=\s*"[^"]+"/, `versionName = "${version}"`);
  newGradle = newGradle.replace(/versionCode\s*=\s*\d+/, `versionCode = ${versionCode}`);
  fs.writeFileSync(gradlePath, newGradle, "utf8");

  if (fs.existsSync(winuiCsprojPath)) {
    const csprojText = fs.readFileSync(winuiCsprojPath, "utf8");
    const newCsproj = csprojText.replace(/<Version>[^<]+<\/Version>/, `<Version>${version}</Version>`);
    fs.writeFileSync(winuiCsprojPath, newCsproj, "utf8");
  }
}

if (ghOutPath) {
  fs.appendFileSync(ghOutPath, `version=${version}\ntag=${tag}\nversion_code=${versionCode}\n`, "utf8");
}

console.log(JSON.stringify({ version, tag, versionCode, applied: apply, dryRun }));
