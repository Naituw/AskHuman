#!/usr/bin/env node
// Enforce cross-language, build-profile, import-graph, manifest-version, and doc-link invariants
// that were previously maintained only as unstructured prose in AGENTS.md / docs/.

import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { execFileSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { checkVocabKotlin } from "./gen-session-mark-vocab-kotlin.mjs";
import { syncMobileWeb } from "./sync-mobile-web.mjs";
import { checkVocabSwift } from "./gen-session-mark-vocab-swift.mjs";
import { checkPublicHygiene } from "./lint-public-hygiene.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
export const REPO_ROOT = path.resolve(HERE, "..");

function walkFiles(dir, predicate, out = []) {
  if (!existsSync(dir)) return out;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      walkFiles(full, predicate, out);
    } else if (predicate(full)) {
      out.push(full);
    }
  }
  return out;
}

// 1. Quick-reply limit constants must match between Rust config.rs and TypeScript quickReplies.ts.
export function checkQuickReplyConstants(root = REPO_ROOT) {
  const rs = readFileSync(path.join(root, "src-tauri/src/config.rs"), "utf8");
  const ts = readFileSync(path.join(root, "src/views/settings/quickReplies.ts"), "utf8");

  const errors = [];
  for (const name of ["QUICK_REPLIES_MAX", "QUICK_REPLY_MAX_CHARS"]) {
    const rsMatch = new RegExp(`pub const ${name}:\\s*usize\\s*=\\s*(\\d+);`).exec(rs);
    const tsMatch = new RegExp(`export const ${name}\\s*=\\s*(\\d+);`).exec(ts);
    if (!rsMatch) {
      errors.push(`missing Rust constant ${name} in src-tauri/src/config.rs`);
      continue;
    }
    if (!tsMatch) {
      errors.push(`missing TS constant ${name} in src/views/settings/quickReplies.ts`);
      continue;
    }
    if (rsMatch[1] !== tsMatch[1]) {
      errors.push(
        `constant ${name} drifted: Rust=${rsMatch[1]} vs TS=${tsMatch[1]}`
      );
    }
  }
  return errors;
}

// 2. Every objc2-* framework crate in src-tauri/Cargo.toml must disable default features to avoid
//    Cargo feature unification pulling in hundreds of unused AppKit/Foundation headers.
export function checkObjc2DefaultFeatures(cargoTomlText) {
  const errors = [];
  for (const line of cargoTomlText.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (trimmed.startsWith("#")) continue;
    const m = /^(objc2-[a-z0-9-]+)\s*=\s*(.+)$/.exec(trimmed);
    if (!m) continue;
    const [, crateName, rhs] = m;
    if (!/default-features\s*=\s*false/.test(rhs)) {
      errors.push(
        `${crateName} in src-tauri/Cargo.toml must set default-features = false`
      );
    }
  }
  return errors;
}

// 3. Every normal non-proc-macro runtime dependency of ah-preview must have opt-level = 3 in
//    [profile.release.package] so image preview encoding does not silently regress 15x.
export function parseAhPreviewRuntimeDeps(cargoTreeDepthOutput) {
  const deps = new Set();
  let skipDepth = null;
  for (const rawLine of cargoTreeDepthOutput.split(/\r?\n/)) {
    const line = rawLine.trim();
    const m = /^(\d+)(.+)$/.exec(line);
    if (!m) continue;
    const depth = Number(m[1]);
    const rest = m[2].trim();
    if (skipDepth !== null && depth > skipDepth) {
      continue;
    }
    skipDepth = null;
    if (rest.includes("(proc-macro)")) {
      skipDepth = depth;
      continue;
    }
    const name = rest.split(/\s+/)[0];
    if (name) deps.add(name);
  }
  return deps;
}

export function parseReleasePackageOpt3(cargoTomlText) {
  const m = /\[profile\.release\.package\]([\s\S]*?)(?:\n\[|$)/.exec(cargoTomlText);
  if (!m) return new Set();
  const out = new Set();
  for (const line of m[1].split(/\r?\n/)) {
    const pm = /^\s*([A-Za-z0-9_-]+)\s*=\s*\{\s*opt-level\s*=\s*3\s*\}/.exec(line);
    if (pm) out.add(pm[1]);
  }
  return out;
}

export function checkAhPreviewOptLevel(root = REPO_ROOT) {
  const cargoToml = readFileSync(path.join(root, "src-tauri/Cargo.toml"), "utf8");
  const opt3 = parseReleasePackageOpt3(cargoToml);
  const tree = execFileSync(
    "cargo",
    [
      "tree",
      "--manifest-path",
      path.join(root, "src-tauri/Cargo.toml"),
      "-p",
      "ah-preview",
      "--edges",
      "normal",
      "--prefix",
      "depth",
      "--format",
      "{p}",
    ],
    { encoding: "utf8" }
  );
  const runtimeDeps = parseAhPreviewRuntimeDeps(tree);
  const missing = [...runtimeDeps].filter((d) => !opt3.has(d)).sort();
  if (missing.length > 0) {
    return [
      `ah-preview runtime dependencies missing from [profile.release.package] opt-level = 3: ${missing.join(", ")}`,
    ];
  }
  return [];
}

// 4. Every static invoke("...") call in production src/ must match a command registered in
//    src-tauri/src/app/invoke.rs.
export function checkTauriCommandParity(root = REPO_ROOT) {
  const invokeRs = readFileSync(path.join(root, "src-tauri/src/app/invoke.rs"), "utf8")
    .split("#[cfg(test)]")[0];
  const registered = new Set();
  for (const m of invokeRs.matchAll(/crate::[A-Za-z0-9_:]+::([a-z0-9_]+)\s*,/g)) {
    registered.add(m[1]);
  }

  const srcDir = path.join(root, "src");
  const prodFiles = walkFiles(srcDir, (full) => {
    const rel = path.relative(srcDir, full).replaceAll("\\", "/");
    if (rel.startsWith("prototype/")) return false;
    if (!/\.(?:ts|vue)$/.test(rel)) return false;
    if (/\.(?:test|spec|testkit)\./.test(rel)) return false;
    return true;
  });

  const errors = [];
  for (const file of prodFiles) {
    const text = readFileSync(file, "utf8");
    const rel = path.relative(root, file).replaceAll("\\", "/");
    for (const m of text.matchAll(/\binvoke(?:<[^>]*>)?\(\s*['"]([a-z0-9_]+)['"]/g)) {
      const cmd = m[1];
      if (!registered.has(cmd)) {
        errors.push(`${rel} invokes unregistered Tauri command "${cmd}"`);
      }
    }
  }
  return errors;
}

// 5. Production frontend files under src/ must never import test, testkit, or prototype modules.
export function checkProductionImportGraph(root = REPO_ROOT) {
  const srcDir = path.join(root, "src");
  const prodFiles = walkFiles(srcDir, (full) => {
    const rel = path.relative(srcDir, full).replaceAll("\\", "/");
    if (rel.startsWith("prototype/")) return false;
    if (!/\.(?:ts|tsx|js|mjs|vue)$/.test(rel)) return false;
    if (/\.(?:test|spec|testkit)\./.test(rel)) return false;
    return true;
  });

  const errors = [];
  const importRe = /(?:from|import)\s+['"]([^'"]+)['"]|import\(\s*['"]([^'"]+)['"]\s*\)/g;
  for (const file of prodFiles) {
    const text = readFileSync(file, "utf8");
    const rel = path.relative(root, file).replaceAll("\\", "/");
    for (const m of text.matchAll(importRe)) {
      const spec = m[1] || m[2] || "";
      if (
        /\.(?:test|spec|testkit)(?:\.[a-z]+)?$/.test(spec) ||
        /(?:^|\/)prototype(?:\/|$)/.test(spec)
      ) {
        errors.push(`${rel} imports non-production module "${spec}"`);
      }
    }
  }
  return errors;
}

// 6. All version manifests synced by scripts/bump-version.mjs must declare the same version.
export function checkManifestVersions(root = REPO_ROOT) {
  const readJson = (rel) => JSON.parse(readFileSync(path.join(root, rel), "utf8"));
  const cargoToml = readFileSync(path.join(root, "src-tauri/Cargo.toml"), "utf8");
  const cargoMatch = /\[package\][\s\S]*?\nversion\s*=\s*"([^"]+)"/.exec(cargoToml);
  const cargoVersion = cargoMatch ? cargoMatch[1] : null;

  const pkg = readJson("package.json");
  const tauri = readJson("src-tauri/tauri.conf.json");
  const npmMain = readJson("packaging/npm/humaninloop/package.json");
  const platformPkgs = [
    ["@humaninloop/darwin-arm64", "packaging/npm/platforms/darwin-arm64/package.json"],
    ["@humaninloop/darwin-x64", "packaging/npm/platforms/darwin-x64/package.json"],
    ["@humaninloop/win32-x64", "packaging/npm/platforms/win32-x64/package.json"],
    ["@humaninloop/linux-x64", "packaging/npm/platforms/linux-x64/package.json"],
  ];

  const expected = pkg.version;
  const errors = [];
  if (cargoVersion !== expected) {
    errors.push(`src-tauri/Cargo.toml version (${cargoVersion}) != package.json (${expected})`);
  }
  if (tauri.version !== expected) {
    errors.push(`src-tauri/tauri.conf.json version (${tauri.version}) != package.json (${expected})`);
  }
  if (npmMain.version !== expected) {
    errors.push(
      `packaging/npm/humaninloop/package.json version (${npmMain.version}) != package.json (${expected})`
    );
  }
  for (const [depName, rel] of platformPkgs) {
    const sub = readJson(rel);
    if (sub.version !== expected) {
      errors.push(`${rel} version (${sub.version}) != package.json (${expected})`);
    }
    const locked = npmMain.optionalDependencies?.[depName];
    if (locked !== expected) {
      errors.push(
        `packaging/npm/humaninloop/package.json optionalDependencies.${depName} (${locked}) != ${expected}`
      );
    }
  }
  const androidGradlePath = path.join(root, "android/app/build.gradle.kts");
  if (existsSync(androidGradlePath)) {
    const gradleText = readFileSync(androidGradlePath, "utf8");
    const gradleMatch = /^val\s+defaultVersionName\s*=\s*"([^"]+)"/m.exec(gradleText);
    const androidVersion = gradleMatch ? gradleMatch[1] : null;
    if (androidVersion !== expected) {
      errors.push(
        `android/app/build.gradle.kts defaultVersionName (${androidVersion}) != package.json (${expected})`
      );
    } else {
      const m = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-[0-9A-Za-z.]+)?$/.exec(androidVersion);
      if (!m || Number(m[1]) > 209 || Number(m[2]) > 99 || Number(m[3]) > 99) {
        errors.push(
          `android/app/build.gradle.kts defaultVersionName (${androidVersion}) exceeds Android versionCode bounds`
        );
      }
    }
  }
  return errors;
}

// 7. Markdown links / repo-relative doc references inside AGENTS.md and .agents/skills/**/*.md
//    must point to files that exist on disk.
export function checkAgentDocLinks(root = REPO_ROOT) {
  const candidates = [];
  const rootAgents = path.join(root, "AGENTS.md");
  if (existsSync(rootAgents)) candidates.push(rootAgents);
  walkFiles(path.join(root, ".agents/skills"), (full) => full.endsWith(".md"), candidates);

  const errors = [];
  const mdLinkRe = /\[[^\]]+\]\(([^)#\s]+)(?:#[^)]+)?\)/g;
  for (const file of candidates) {
    const text = readFileSync(file, "utf8");
    const relFile = path.relative(root, file).replaceAll("\\", "/");
    for (const m of text.matchAll(mdLinkRe)) {
      const target = m[1];
      if (/^(?:https?:|mailto:|file:)/.test(target)) continue;
      const resolved = path.resolve(path.dirname(file), target);
      if (!existsSync(resolved)) {
        errors.push(`${relFile} has dead link "${target}"`);
      }
    }
  }
  return errors;
}

// 8. The iOS app deploys to iOS 17, and below iOS 18.4 a few Swift-only WebKit conveniences (the async and `Result` forms
//    of `evaluateJavaScript(_:in:contentWorld:)`, `callAsyncJavaScript`, `createPDF`, `find`, ...) are symbols of
//    `libswiftWebKit.dylib`. The iOS 18.4+ systems no longer have that library, so an app that links it stops at launch
//    there ("Library not loaded: /usr/lib/swift/libswiftWebKit.dylib"). The Objective-C spellings, whose handler takes
//    `(value, error)`, are fine (`__evaluateJavaScript(_:inFrame:in:completionHandler:)` is the one with a content world).
const WEBKIT_OVERLAY_USES = [
  [/\bcallAsyncJavaScript\b/, "callAsyncJavaScript"],
  [/\bcreateWebArchiveData\b/, "createWebArchiveData"],
  [/\bcreatePDF\s*\(/, "createPDF"],
  [/\.pdf\s*\(\s*configuration\b/, "pdf(configuration:)"],
  [/\bWKFind(?:Configuration|Result)\b/, "WKWebView.find"],
  [/\bWKPDFConfiguration\b/, "WKPDFConfiguration"],
  [/\bproxyConfigurations\b/, "proxyConfigurations"],
  [/\bevaluateJavaScript\s*\([^)]*\bcontentWorld\s*:/, "evaluateJavaScript(_:in:contentWorld:)"],
  [
    /\bevaluateJavaScript\s*\([^)]*\bin\s*:[^)]*\bin\s*:[^)]*\)\s*\{\s*\w+\s+in\b/,
    "the Result handler of evaluateJavaScript(_:in:in:)",
  ],
];

export function checkIosWebKitOverlay(root = REPO_ROOT) {
  const files = walkFiles(path.join(root, "ios/AskHuman"), (full) => full.endsWith(".swift"));
  const packages = path.join(root, "ios/Packages");
  if (existsSync(packages)) {
    for (const entry of readdirSync(packages, { withFileTypes: true })) {
      if (!entry.isDirectory()) continue;
      walkFiles(path.join(packages, entry.name, "Sources"), (full) => full.endsWith(".swift"), files);
    }
  }
  const errors = [];
  for (const file of files) {
    const rel = path.relative(root, file).replaceAll("\\", "/");
    const lines = readFileSync(file, "utf8").split(/\r?\n/).map((line) => line.replace(/\/\/.*$/, ""));
    const text = lines.join("\n");
    for (const [pattern, name] of WEBKIT_OVERLAY_USES) {
      const found = pattern.exec(text);
      if (!found) continue;
      const line = text.slice(0, found.index).split("\n").length;
      errors.push(
        `${rel}:${line} uses ${name}, which links libswiftWebKit.dylib (missing from iOS 18.4+); call the Objective-C form instead (see the note above checkIosWebKitOverlay)`
      );
    }
  }
  return errors;
}

// 8. The environment variables AskHuman retired may be named only where they are refused: the checkpoint at the
//    process entry (the single list this check reads) and the scripts that prove that refusal against a real
//    process or a real Agent. Anywhere else a mention means something still writes, reads or documents them,
//    and the instance would again be named in two places (the command line and the environment).
const RETIRED_ENV_SOURCE = "src-tauri/src/development/retired_env.rs";
const RETIRED_ENV_PROOFS = new Set([
  RETIRED_ENV_SOURCE,
  "scripts/system-home-routing-smoke.mjs",
  "scripts/real-agent-routing-e2e.mjs",
]);
const RETIRED_ENV_SCAN_LIMIT_BYTES = 4 * 1024 * 1024;

export function parseRetiredEnvNames(rustText) {
  const list = /const RETIRED:\s*\[&str;\s*\d+\]\s*=\s*\[([^\]]*)\]/.exec(rustText);
  return list ? [...list[1].matchAll(/"([A-Z][A-Z0-9_]*)"/g)].map((match) => match[1]) : [];
}

function listRepoFiles(root) {
  const listed = execFileSync(
    "git",
    ["-c", "core.quotepath=off", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
    { cwd: root, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 }
  );
  return listed.split("\0").filter(Boolean);
}

export function checkRetiredEnvNames(root = REPO_ROOT, files = undefined) {
  const source = path.join(root, RETIRED_ENV_SOURCE);
  const names = existsSync(source) ? parseRetiredEnvNames(readFileSync(source, "utf8")) : [];
  if (names.length === 0) {
    return [`cannot read the retired variable names from ${RETIRED_ENV_SOURCE}`];
  }
  const patterns = names.map((name) => [name, new RegExp(`\\b${name}\\b`)]);
  const errors = [];
  for (const rel of files ?? listRepoFiles(root)) {
    const normalized = rel.replaceAll("\\", "/");
    if (RETIRED_ENV_PROOFS.has(normalized)) continue;
    const full = path.join(root, rel);
    // A file git still lists but the working tree no longer has is not a mention.
    if (!existsSync(full) || statSync(full).size > RETIRED_ENV_SCAN_LIMIT_BYTES) continue;
    const buffer = readFileSync(full);
    if (buffer.includes(0)) continue;
    const text = buffer.toString("utf8");
    for (const [name, pattern] of patterns) {
      const found = pattern.exec(text);
      if (!found) continue;
      const line = text.slice(0, found.index).split("\n").length;
      errors.push(
        `${normalized}:${line} names the retired variable ${name}; only ${RETIRED_ENV_SOURCE} and the scripts that prove its refusal may (an instance is named on the command line, never in the environment)`
      );
    }
  }
  return errors;
}

// Both mobile catalogs are generated from the same TypeScript paths.
function checkMarkIcons(root, script) {
  try {
    execFileSync(process.execPath, [script, "--check"], { cwd: root, encoding: "utf8", stdio: "pipe" });
    return [];
  } catch (error) {
    const report = String(error.stderr || error.message).trim();
    return report.split(/\r?\n/).filter(Boolean);
  }
}

export function checkIosMarkIcons(root = REPO_ROOT) {
  const script = path.join(root, "ios/Tools/mark-icons/make-mark-icons.mjs");
  return existsSync(script) ? checkMarkIcons(root, script) : [];
}

export function checkRustfmt(root = REPO_ROOT) {
  try {
    execFileSync(
      "cargo",
      ["fmt", "--manifest-path", path.join(root, "src-tauri/Cargo.toml"), "--check"],
      { encoding: "utf8", stdio: "pipe" }
    );
    return [];
  } catch {
    return ["Rust formatting drifted; run `cargo fmt --manifest-path src-tauri/Cargo.toml`"];
  }
}

export function runAllChecks(root = REPO_ROOT, { includeCargoTree = true } = {}) {
  const cargoToml = readFileSync(path.join(root, "src-tauri/Cargo.toml"), "utf8");
  const checks = [
    ["quick-reply-constants", () => checkQuickReplyConstants(root)],
    ["objc2-default-features", () => checkObjc2DefaultFeatures(cargoToml)],
    ["tauri-command-parity", () => checkTauriCommandParity(root)],
    ["production-import-graph", () => checkProductionImportGraph(root)],
    ["manifest-versions", () => checkManifestVersions(root)],
    ["agent-doc-links", () => checkAgentDocLinks(root)],
    ["ios-webkit-overlay", () => checkIosWebKitOverlay(root)],
    ["retired-env-names", () => checkRetiredEnvNames(root)],
    ["session-mark-vocab-swift", () => checkVocabSwift(root)],
    ["ios-mark-icons", () => checkIosMarkIcons(root)],
    ["public-hygiene", () => checkPublicHygiene(root)],
  ];
  if (existsSync(path.join(root, "android"))) {
    checks.push(
      ["android-web-markdown-sync", () => syncMobileWeb(root).map(error => `${error}. Run node scripts/sync-mobile-web.mjs`)],
      ["android-session-mark-vocab", () => checkVocabKotlin(root)],
      ["android-mark-icons", () => checkMarkIcons(root, path.join(root, "scripts/gen-mark-icons-android.mjs"))],
      ["android-agent-logos", () => checkMarkIcons(root, path.join(root, "scripts/gen-agent-logos-android.mjs"))],
    );
  }
  if (includeCargoTree) {
    checks.push(["ah-preview-opt-level", () => checkAhPreviewOptLevel(root)]);
    checks.push(["rustfmt", () => checkRustfmt(root)]);
  }
  const failures = [];
  for (const [name, fn] of checks) {
    for (const err of fn()) {
      failures.push(`[${name}] ${err}`);
    }
  }
  return failures;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const failures = runAllChecks(REPO_ROOT);
  if (failures.length > 0) {
    console.error("Repository invariant checks failed:");
    for (const f of failures) {
      console.error(`  - ${f}`);
    }
    process.exit(1);
  }
  console.log("All repository invariant checks passed.");
}
