#!/usr/bin/env node
// Builds both the single-release GitHub changelog (`changelog.md`) and the multi-version
// `release-notes.json` index bundled into the `askhuman` npm main package.

import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const STABLE_TAG_REGEX = /^v([0-9]+)\.([0-9]+)\.([0-9]+)$/;
export const STABLE_TAG_PATTERN = "^v[0-9]+\\.[0-9]+\\.[0-9]+$";
export const DEFAULT_MAX_ENTRIES = 100;
export const SCHEMA_VERSION = 1;

export function parseStableVersion(raw) {
  const trimmed = String(raw ?? "").trim();
  const prefixed = trimmed.startsWith("v") ? trimmed : `v${trimmed}`;
  const match = STABLE_TAG_REGEX.exec(prefixed);
  if (!match) return null;
  const parts = [match[1], match[2], match[3]];
  if (parts.some((seg) => seg.length > 1 && seg.startsWith("0"))) return null;
  return `${parts[0]}.${parts[1]}.${parts[2]}`;
}

export function compareStableVersions(a, b) {
  const pa = a.split(".").map(Number);
  const pb = b.split(".").map(Number);
  for (let i = 0; i < 3; i += 1) {
    if (pa[i] !== pb[i]) return pa[i] - pb[i];
  }
  return 0;
}

export function coreVersion(version) {
  const cleaned = String(version ?? "").trim().replace(/^v/, "");
  return cleaned.split("-")[0].split("+")[0];
}

export function stripLeadingBlankLines(text) {
  const lines = String(text ?? "").replace(/\r\n/g, "\n").split("\n");
  let first = 0;
  while (first < lines.length && lines[first].trim() === "") first += 1;
  return lines.slice(first).join("\n").trimEnd();
}

function defaultRunGit(args, cwd) {
  return execFileSync("git", args, { cwd, encoding: "utf8" });
}

function defaultRunGitCliff(args, cwd) {
  return execFileSync("git-cliff", args, { cwd, encoding: "utf8" });
}

function defaultReadOverride(version, repoRoot) {
  const overridePath = path.join(repoRoot, "docs", "release-notes", `v${version}.md`);
  if (!existsSync(overridePath)) return null;
  return readFileSync(overridePath, "utf8");
}

function generateWithGitCliff({ runGit, runGitCliff, repoRoot, prevTag, targetRef, tagLabel }) {
  const args = ["--config", "cliff.toml", "--tag-pattern", STABLE_TAG_PATTERN];
  if (tagLabel) {
    args.push("--tag", tagLabel);
  }
  if (prevTag) {
    args.push(`${prevTag}..${targetRef}`);
  } else {
    // git-cliff parses a single positional revision without `..` as a full commit SHA and
    // walks that commit plus all ancestors including the root commit.
    const sha = runGit(["rev-parse", "--verify", `${targetRef}^{commit}`], repoRoot).trim();
    if (!/^[0-9a-f]{40}$/i.test(sha)) {
      throw new Error(`failed to resolve full commit SHA for ${targetRef}: ${sha}`);
    }
    args.push(sha);
  }
  return stripLeadingBlankLines(runGitCliff(args, repoRoot));
}

export function buildReleaseNotes({
  version,
  targetRef,
  repoRoot,
  maxEntries = DEFAULT_MAX_ENTRIES,
  runGit = defaultRunGit,
  runGitCliff = defaultRunGitCliff,
  readOverride = defaultReadOverride,
}) {
  const cleanVersion = String(version ?? "").trim().replace(/^v/, "");
  if (!cleanVersion) {
    throw new Error("missing --version");
  }
  const currentStable = parseStableVersion(cleanVersion);
  const currentTag = `v${cleanVersion}`;

  const rawTags = runGit(["tag", "-l", "v*"], repoRoot)
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);

  const existingStableSet = new Set();
  for (const tag of rawTags) {
    const ver = parseStableVersion(tag);
    if (ver) existingStableSet.add(ver);
  }

  // Build the full stable sequence up to the release version BEFORE truncating to maxEntries,
  // so every retained entry keeps its true preceding stable tag even at the truncation boundary
  // and retries after newer tags do not include future versions.
  const upperBound = currentStable ?? parseStableVersion(coreVersion(cleanVersion));
  const fullStableAsc = Array.from(existingStableSet)
    .filter((ver) => !upperBound || compareStableVersions(ver, upperBound) <= 0)
    .sort(compareStableVersions);

  if (currentStable && !existingStableSet.has(currentStable)) {
    fullStableAsc.push(currentStable);
    fullStableAsc.sort(compareStableVersions);
  }

  const prevTagByVersion = new Map();
  for (let i = 0; i < fullStableAsc.length; i += 1) {
    prevTagByVersion.set(fullStableAsc[i], i > 0 ? `v${fullStableAsc[i - 1]}` : null);
  }

  const currentTagExists = rawTags.includes(currentTag);
  const effectiveTargetRef = targetRef || (currentTagExists ? currentTag : "HEAD");
  const needsExplicitTagLabel = effectiveTargetRef !== currentTag || !currentTagExists;

  // 1. Resolve current release changelog body (identical for GitHub Release and npm index).
  let currentBody;
  const currentOverride = readOverride(cleanVersion, repoRoot);
  if (currentOverride !== null) {
    currentBody = stripLeadingBlankLines(currentOverride);
  } else {
    let prevStableForCurrent = null;
    if (currentStable) {
      prevStableForCurrent = prevTagByVersion.get(currentStable) ?? null;
    } else {
      const prior = Array.from(existingStableSet)
        .filter((ver) => !upperBound || compareStableVersions(ver, upperBound) < 0)
        .sort(compareStableVersions);
      prevStableForCurrent = prior.length > 0 ? `v${prior[prior.length - 1]}` : null;
    }
    currentBody = generateWithGitCliff({
      runGit,
      runGitCliff,
      repoRoot,
      prevTag: prevStableForCurrent,
      targetRef: effectiveTargetRef,
      tagLabel: needsExplicitTagLabel ? currentTag : null,
    });
  }

  if (currentStable && !currentBody) {
    throw new Error(
      `release notes for v${cleanVersion} are empty; add docs/release-notes/v${cleanVersion}.md or include release-worthy commits`
    );
  }

  // 2. Assemble newest-first stable index capped at maxEntries.
  const retainedDesc = fullStableAsc.slice().reverse().slice(0, maxEntries);
  const entries = [];
  for (const ver of retainedDesc) {
    let body;
    if (currentStable && ver === currentStable) {
      body = currentBody;
    } else {
      const override = readOverride(ver, repoRoot);
      if (override !== null) {
        body = stripLeadingBlankLines(override);
      } else {
        body = generateWithGitCliff({
          runGit,
          runGitCliff,
          repoRoot,
          prevTag: prevTagByVersion.get(ver) ?? null,
          targetRef: `v${ver}`,
          tagLabel: null,
        });
      }
    }
    if (body) {
      entries.push({ version: ver, body });
    }
  }

  return {
    changelog: currentBody ? `${currentBody}\n` : "",
    index: {
      schemaVersion: SCHEMA_VERSION,
      entries,
    },
  };
}

function parseCliArgs(argv) {
  const opts = {
    version: "",
    targetRef: "",
    changelogOut: "",
    indexOut: "",
    maxEntries: DEFAULT_MAX_ENTRIES,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const next = () => {
      if (i + 1 >= argv.length) throw new Error(`missing value for ${arg}`);
      i += 1;
      return argv[i];
    };
    if (arg === "--version") opts.version = next();
    else if (arg === "--target-ref") opts.targetRef = next();
    else if (arg === "--changelog-out") opts.changelogOut = next();
    else if (arg === "--index-out") opts.indexOut = next();
    else if (arg === "--max-entries") {
      const parsed = Number.parseInt(next(), 10);
      if (!Number.isFinite(parsed) || parsed <= 0) {
        throw new Error("--max-entries must be a positive integer");
      }
      opts.maxEntries = parsed;
    } else if (arg === "-h" || arg === "--help") {
      console.log(
        "Usage: node scripts/build-release-notes.mjs --version <ver> [--target-ref <ref>] --changelog-out <file> --index-out <file> [--max-entries <n>]"
      );
      process.exit(0);
    } else {
      throw new Error(`unknown argument: ${arg}`);
    }
  }
  return opts;
}

const isMain =
  process.argv[1] &&
  path.resolve(process.argv[1]) === path.resolve(fileURLToPath(import.meta.url));

if (isMain) {
  const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
  const opts = parseCliArgs(process.argv.slice(2));
  if (!opts.changelogOut || !opts.indexOut) {
    throw new Error("--changelog-out and --index-out are required");
  }
  const result = buildReleaseNotes({
    version: opts.version,
    targetRef: opts.targetRef || undefined,
    repoRoot,
    maxEntries: opts.maxEntries,
  });
  mkdirSync(path.dirname(path.resolve(opts.changelogOut)), { recursive: true });
  mkdirSync(path.dirname(path.resolve(opts.indexOut)), { recursive: true });
  writeFileSync(opts.changelogOut, result.changelog, "utf8");
  writeFileSync(opts.indexOut, `${JSON.stringify(result.index, null, 2)}\n`, "utf8");
  console.log(
    `generated release notes for v${opts.version.replace(/^v/, "")}: ${result.index.entries.length} indexed stable releases`
  );
}
