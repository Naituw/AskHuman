#!/usr/bin/env node
// Validate Conventional Commits messages aligned with cliff.toml release-note rules.
// Usage:
//   node scripts/lint-commit-msg.mjs <commit-msg-file>
//   node scripts/lint-commit-msg.mjs --range <base>..<head>

import { readFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

export const VALID_TYPES = [
  "feat",
  "fix",
  "perf",
  "security",
  "revert",
  "docs",
  "style",
  "refactor",
  "test",
  "ci",
  "build",
  "chore",
];

const HEADER_RE = new RegExp(
  `^(${VALID_TYPES.join("|")})(?:\\(([a-z0-9][a-z0-9,_.-]*)\\))?(!)?: (.+)$`
);
const CJK_RE = /[\u3400-\u9FFF\uF900-\uFAFF]/;
const MAX_SUBJECT_LEN = 72;

// Uppercase identifiers/acronyms/flags allowed at the start of a commit subject.
const ALLOWED_UPPER_PREFIX =
  /^(?:[A-Z]{2,}\b|iOS\b|macOS\b|GitHub\b|TestFlight\b|CloudKit\b|SwiftUI\b|WebKit\b|WKWebView\b|SQLite\b|Claude\b|Codex\b|Cursor\b|Antigravity\b|Grok\b|Pi\b|Telegram\b|Slack\b|Feishu\b|DingTalk\b|Windows\b|Linux\b|Daemon\b|Popup\b|AskHuman\b|Xcode\b|Vite\b|Tauri\b|Rust\b|TypeScript\b)/;

export function stripGitCommitNoise(raw) {
  const lines = String(raw).replace(/\r\n/g, "\n").split("\n");
  const kept = [];
  for (const line of lines) {
    if (line.startsWith("# ------------------------ >8 ------------------------")) {
      break;
    }
    if (line.startsWith("#")) {
      continue;
    }
    kept.push(line);
  }
  return kept.join("\n").trim();
}

export function validateCommitMessage(raw) {
  const cleaned = stripGitCommitNoise(raw);
  if (!cleaned) {
    return { ok: false, errors: ["commit message is empty"] };
  }

  const lines = cleaned.split("\n");
  const header = lines[0].trim();

  // Allow standard git-generated merge, revert, fixup, and squash headers.
  if (
    /^Merge (?:branch|pull request|remote-tracking branch|tag) /.test(header) ||
    /^Revert "/.test(header) ||
    /^(?:fixup|squash|amend)! /.test(header)
  ) {
    return { ok: true, errors: [] };
  }

  const errors = [];
  const match = HEADER_RE.exec(header);
  if (!match) {
    errors.push(
      `invalid Conventional Commits header: "${header}"\n` +
        `  expected: <type>(<scope>): <subject> (scope optional)\n` +
        `  valid types: ${VALID_TYPES.join(", ")}`
    );
    return { ok: false, errors };
  }

  const [, , , , rawSubject] = match;
  const subject = rawSubject.replace(/\s*\[skip ci\]\s*$/i, "").trim();

  if (!subject) {
    errors.push("commit subject must not be empty");
  }
  if (CJK_RE.test(subject)) {
    errors.push("commit subject must be in English (no CJK characters)");
  }
  if (subject.endsWith(".")) {
    errors.push("commit subject must not end with a trailing period");
  }
  if (subject.length > MAX_SUBJECT_LEN) {
    errors.push(
      `commit subject exceeds ${MAX_SUBJECT_LEN} chars (${subject.length}): "${subject}"`
    );
  }
  if (/^[A-Z]/.test(subject) && !ALLOWED_UPPER_PREFIX.test(subject)) {
    errors.push(
      `commit subject should start with lowercase imperative English (got "${subject}")`
    );
  }

  // Validate optional Release-Note trailer if present.
  for (const line of lines.slice(1)) {
    const rn = /^Release-Note:(.*)$/.exec(line);
    if (rn && !rn[1].trim()) {
      errors.push("Release-Note trailer must have a value (text or `skip`)");
    }
  }

  return { ok: errors.length === 0, errors };
}

export function validateCommitRange(range, cwd = process.cwd()) {
  const out = execFileSync(
    "git",
    ["log", "--format=%H%x1f%B%x1e", "--no-merges", range],
    { cwd, encoding: "utf8" }
  );
  const failures = [];
  for (const record of out.split("\x1e")) {
    const trimmed = record.trim();
    if (!trimmed) continue;
    const sep = trimmed.indexOf("\x1f");
    if (sep < 0) continue;
    const sha = trimmed.slice(0, sep);
    const body = trimmed.slice(sep + 1);
    const res = validateCommitMessage(body);
    if (!res.ok) {
      failures.push({ sha, errors: res.errors });
    }
  }
  return failures;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const args = process.argv.slice(2);
  if (args[0] === "--range" && args[1]) {
    const failures = validateCommitRange(args[1]);
    if (failures.length > 0) {
      for (const f of failures) {
        console.error(`commit ${f.sha.slice(0, 8)}:`);
        for (const err of f.errors) {
          console.error(`  - ${err}`);
        }
      }
      process.exit(1);
    }
    process.exit(0);
  }

  const file = args[0];
  if (!file) {
    console.error("Usage: lint-commit-msg.mjs <commit-msg-file> | --range <base>..<head>");
    process.exit(2);
  }
  const msg = readFileSync(file, "utf8");
  const result = validateCommitMessage(msg);
  if (!result.ok) {
    console.error("commit-msg lint failed:");
    for (const err of result.errors) {
      console.error(`  - ${err}`);
    }
    process.exit(1);
  }
}
