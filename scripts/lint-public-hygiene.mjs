#!/usr/bin/env node
// Guard public repository hygiene against leaking personal paths, real emails,
// hardware UDIDs, private LAN IPs, real signing identities, secrets, profanity,
// or terms listed in an optional local private denylist.
//
// Usage:
//   node scripts/lint-public-hygiene.mjs          # full repo scan
//   node scripts/lint-public-hygiene.mjs --staged # added staged lines
//
// Optional local private denylist (never committed to git):
//   ~/.config/askhuman-dev/public-hygiene-denylist.txt
//   Override path with ASKHUMAN_HYGIENE_DENYLIST (set to "" or "none" to disable).

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, statSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..");
const DEFAULT_DENYLIST_PATH = path.join(
  os.homedir(),
  ".config",
  "askhuman-dev",
  "public-hygiene-denylist.txt"
);

const MAX_SCAN_BYTES = 4 * 1024 * 1024;
const EXEMPT_MARKER = "hygiene-ok:";
const SELF_PATTERN_FILES = new Set(["scripts/lint-public-hygiene.mjs"]);

const SKIP_EXACT_FILES = new Set(["pnpm-lock.yaml", "Cargo.lock", "src-tauri/Cargo.lock"]);
const SKIP_PREFIXES = ["src-tauri/vendor/"];
const SKIP_SUFFIXES = [".min.js", ".min.css", ".map", ".svg", ".lock"];

// Placeholder OS usernames allowed in docs, prototypes, and tests.
const ALLOWED_USERNAMES = new Set([
  "a",
  "b",
  "u",
  "w",
  "x",
  "o",
  "me",
  "dev",
  "user",
  "test",
  "tester",
  "demo",
  "example",
  "alice",
  "bob",
  "charlie",
  "emily",
  "lin",
  "other",
  "someone",
  "secret",
  "you",
  "yourname",
  "username",
  "your-user",
  "admin",
  "runner",
  "ci",
  "builder",
  "maintainer",
  "developer",
  "mellow", // Prefix-collision test fixture alongside `/Users/me`.
  "public",
  "default",
  "shared",
  "guest",
  "codex",
  "claude",
  "cursor",
]);

const SAFE_EMAIL_EXACT_DOMAINS = new Set([
  "example.com",
  "example.org",
  "example.net",
  "example.invalid",
  "host.com",
  "t.com",
  "noreply.github.com",
  "users.noreply.github.com",
]);

const SAFE_EMAIL_DOMAIN_SUFFIXES = [
  ".example",
  ".example.com",
  ".example.org",
  ".example.net",
  ".invalid",
  ".test",
  ".local",
  ".localhost",
  ".users.noreply.github.com",
];

const ASSET_EXTENSION_TLDS = new Set([
  "png",
  "jpg",
  "jpeg",
  "webp",
  "svg",
  "gif",
  "ico",
  "icns",
  "pdf",
  "avif",
]);

const PLACEHOLDER_CERT_NAME_RE =
  /^(?:Maintainer|Revoked(?:\s+User)?|Example(?:\s+Corp.*)?|Alex Chen|Test(?:\s+.*)?|Demo(?:\s+.*)?|Developer|Your Name)$/i;

const SYNTHETIC_TEAM_ID_RE = /^(?:(?:CORP|TEAM)\d{6}|(?:DEV|REV)\d{7}|0{10}|X{10})$/;

const HOME_ENTRY_FILE_EXT_RE =
  /\.(?:txt|md|json|yaml|yml|toml|js|mjs|cjs|ts|rs|py|sh|sock|log|html|css|png|jpg|pdf)$/i;

const MAC_USER_PATH_RE =
  /(?:^|[\s"'`(=:,{[\]])(?:file:\/\/[^/\s"'`)]*)?\/Users\/([A-Za-z0-9][A-Za-z0-9._-]{0,31})(?=\/|["'`\s),;:]|$)/g;

const LINUX_USER_PATH_RE =
  /(?:^|[\s"'`(=:,{[\]])(?:file:\/\/[^/\s"'`)]*)?\/home\/([A-Za-z0-9][A-Za-z0-9._-]{0,31})(?=\/|["'`\s),;:]|$)/g;

const WIN_USER_PATH_RE =
  /(?:^|[\s"'`(=:,{[\]])[A-Za-z]:[\\/]+Users[\\/]+([A-Za-z0-9][A-Za-z0-9._-]{0,31})(?=[\\/]|["'`\s),;:]|$)/gi;

// Bounded RFC-style labels prevent quadratic backtracking on long hyphenated strings.
const EMAIL_RE =
  /\b([A-Za-z0-9._%+-]{1,64})@([A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)*\.([A-Za-z]{2,24}))\b/g;

const APPLE_UDID_RE = /\b(0000[0-9A-Fa-f]{4}-[0-9A-Fa-f]{16})\b/g;
const SYNTHETIC_UDID_RE = /^00000000-0{12,}[0-9A-Fa-f]+$/;

const APPLE_CERT_CN_RE =
  /(?:Developer ID Application|Developer ID Installer|Apple Development|Apple Distribution|iPhone Distribution|Mac Developer):\s+((?:[^"'\r\n]|'(?=[A-Za-z]))+?)\s*\(([A-Z0-9]{10})\)/g;

const OCTET = "(?:25[0-5]|2[0-4]\\d|1\\d\\d|[1-9]?\\d)";
const RFC1918_IP_RE = new RegExp(
  `\\b(192\\.168\\.(${OCTET})\\.${OCTET}|10\\.${OCTET}\\.${OCTET}\\.${OCTET}|172\\.(?:1[6-9]|2\\d|3[01])\\.${OCTET}\\.${OCTET})\\b`,
  "g"
);

const SECRET_RULES = [
  ["private-key-pem", /-----BEGIN (?:RSA |EC |DSA |OPENSSH |PGP |ENCRYPTED )?PRIVATE KEY-----/],
  ["github-token", /\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})\b/],
  ["aws-access-key", /\bAKIA[0-9A-Z]{16}\b/],
  ["slack-token", /\bxox[baprs]-[0-9A-Za-z-]{10,}\b/],
  ["ai-api-key", /\bsk-(?:ant|proj)-[A-Za-z0-9_-]{20,}\b/],
  ["stripe-live-key", /\bsk_live_[A-Za-z0-9]{16,}\b/],
  ["telegram-bot-token", /\b\d{8,10}:AA[A-Za-z0-9_-]{30,}\b/],
];

// Unambiguous profanity terms (skipped when scanning this definition file itself).
// Negative lookbehind avoids matching ordinary possessive Chinese kinship phrases.
const PROFANITY_RE =
  /(?:\b(?:fuck(?:ing|ed|er|s)?|shit(?:ty|ting|s)?|bitch(?:es|y)?|asshole(?:s)?|bullshit|motherfucker|wtf|stfu|dumbass|cunt)\b|他妈的|(?<![妈我爸奶姑姨])妈的|草泥马|操你|傻逼|煞笔|牛逼|卧槽|我草|我操(?![作盘控纵心练])|滚蛋|去死|耍流氓)/i;

const URL_AUTHORITY_PREFIX_RE = /^[a-z][a-z0-9+.-]*:\/\/[^/?#\s"'`]*$/i;

function normalizeRel(filePath) {
  return String(filePath).replaceAll("\\", "/");
}

function shouldSkipFile(relPath) {
  const normalized = normalizeRel(relPath);
  if (SKIP_EXACT_FILES.has(normalized)) return true;
  if (SKIP_PREFIXES.some((prefix) => normalized.startsWith(prefix))) return true;
  if (SKIP_SUFFIXES.some((suffix) => normalized.endsWith(suffix))) return true;
  return false;
}

function isDocOrConfigFile(relPath) {
  const normalized = normalizeRel(relPath).toLowerCase();
  if (normalized.startsWith("docs/")) return true;
  return /\.(?:md|txt|toml|ya?ml|json)$/.test(normalized);
}

function isSafeEmail(line, match) {
  const local = match[1];
  const domain = match[2].toLowerCase();
  const tld = match[3].toLowerCase();
  if (ASSET_EXTENSION_TLDS.has(tld)) return true;
  if (SAFE_EMAIL_EXACT_DOMAINS.has(domain)) return true;
  if (SAFE_EMAIL_DOMAIN_SUFFIXES.some((suffix) => domain.endsWith(suffix))) return true;

  // Ignore URL authority userinfo (`scheme://user:pass@host`) in O(1) bounded window,
  // while still flagging emails embedded in URL paths or query strings.
  const end = match.index;
  const minStart = Math.max(0, end - 256);
  let start = end;
  while (start > minStart && !/[\s"'`()<>[\]{}]/.test(line[start - 1])) {
    start -= 1;
  }
  const tokenPrefix = line.slice(start, end);
  if (URL_AUTHORITY_PREFIX_RE.test(tokenPrefix)) return true;

  // Ignore git SSH remotes (`git@github.com:org/repo`).
  const after = line.slice(match.index + match[0].length);
  if (local.toLowerCase() === "git" && after.startsWith(":")) return true;
  return false;
}

function escapeRegExp(text) {
  return text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function resolveDenylistPath(options = {}) {
  if (options.denylistPath !== undefined) {
    return options.denylistPath ? String(options.denylistPath) : null;
  }
  if (Object.prototype.hasOwnProperty.call(process.env, "ASKHUMAN_HYGIENE_DENYLIST")) {
    const raw = (process.env.ASKHUMAN_HYGIENE_DENYLIST || "").trim();
    if (!raw || raw.toLowerCase() === "none" || raw === "0") return null;
    return raw;
  }
  return DEFAULT_DENYLIST_PATH;
}

export function parseDenylist(text) {
  const entries = [];
  const lines = String(text).replace(/\r\n/g, "\n").split("\n");
  for (let i = 0; i < lines.length; i += 1) {
    const trimmed = lines[i].trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    const lineNo = i + 1;
    if (trimmed.startsWith("regex:")) {
      const pattern = trimmed.slice("regex:".length).trim();
      if (!pattern) continue;
      let re;
      try {
        re = new RegExp(pattern, "i");
      } catch {
        throw new Error(`Invalid regex in private denylist entry #${lineNo}`);
      }
      entries.push({ lineNo, test: (line) => re.test(line) });
    } else if (trimmed.startsWith("exact:")) {
      const needle = trimmed.slice("exact:".length).trim();
      if (!needle) continue;
      entries.push({ lineNo, test: (line) => line.includes(needle) });
    } else if (trimmed.startsWith("word:")) {
      const word = trimmed.slice("word:".length).trim();
      if (!word) continue;
      const re = new RegExp(`\\b${escapeRegExp(word)}\\b`, "i");
      entries.push({ lineNo, test: (line) => re.test(line) });
    } else {
      const lowered = trimmed.toLowerCase();
      entries.push({ lineNo, test: (line) => line.toLowerCase().includes(lowered) });
    }
  }
  return entries;
}

export function loadDenylist(denylistPath) {
  if (!denylistPath || !existsSync(denylistPath)) return [];
  return parseDenylist(readFileSync(denylistPath, "utf8"));
}

export function scanLine(relPath, lineNo, line, denylist = []) {
  if (line.includes(EXEMPT_MARKER)) return [];
  const normalized = normalizeRel(relPath);
  const findings = [];
  const push = (rule, message) => findings.push({ file: normalized, line: lineNo, rule, message });

  // Evaluate private denylist once; if matched, redact captured snippets from all other rules on this line.
  const deniedEntries = [];
  for (const entry of denylist) {
    if (entry.test(line)) deniedEntries.push(entry);
  }
  const showValue = (value) => (deniedEntries.length > 0 ? "<redacted>" : value);

  // 1. Non-placeholder local OS home paths.
  for (const [label, re] of [
    ["macOS", MAC_USER_PATH_RE],
    ["Linux", LINUX_USER_PATH_RE],
    ["Windows", WIN_USER_PATH_RE],
  ]) {
    re.lastIndex = 0;
    for (const match of line.matchAll(re)) {
      const rawUser = match[1].replace(/\.+$/, "");
      if (
        !rawUser ||
        ALLOWED_USERNAMES.has(rawUser.toLowerCase()) ||
        HOME_ENTRY_FILE_EXT_RE.test(rawUser)
      ) {
        continue;
      }
      push(
        "local-user-path",
        `hardcoded ${label} user path with non-placeholder username "${showValue(rawUser)}"; use "/Users/me" or os.homedir()`
      );
    }
  }

  // 2. Real email addresses outside RFC-reserved/placeholder domains.
  if (line.includes("@")) {
    EMAIL_RE.lastIndex = 0;
    for (const match of line.matchAll(EMAIL_RE)) {
      if (isSafeEmail(line, match)) continue;
      push(
        "real-email",
        `non-placeholder email address "${showValue(match[0])}"; use an @example.invalid or @example.com placeholder`
      );
    }
  }

  // 3. Hardware Apple Provisioning UDIDs.
  if (line.includes("0000")) {
    APPLE_UDID_RE.lastIndex = 0;
    for (const match of line.matchAll(APPLE_UDID_RE)) {
      const udid = match[1];
      if (SYNTHETIC_UDID_RE.test(udid)) continue;
      push("apple-udid", `hardware Apple UDID "${showValue(udid)}"; use a synthetic placeholder`);
    }
  }

  // 4. Hardcoded non-placeholder Apple signing identity names.
  if (line.includes(":")) {
    APPLE_CERT_CN_RE.lastIndex = 0;
    for (const match of line.matchAll(APPLE_CERT_CN_RE)) {
      const holder = match[1].trim();
      const team = match[2];
      if (PLACEHOLDER_CERT_NAME_RE.test(holder) || SYNTHETIC_TEAM_ID_RE.test(team)) continue;
      push(
        "apple-signing-identity",
        `hardcoded Apple signing certificate identity for "${showValue(holder)}"; resolve dynamically or use a placeholder`
      );
    }
  }

  // 5. Private LAN IPv4 addresses (all RFC1918 in docs/config; non-trivial 192.168.x.x anywhere).
  const docOrConfig = isDocOrConfigFile(normalized);
  RFC1918_IP_RE.lastIndex = 0;
  for (const match of line.matchAll(RFC1918_IP_RE)) {
    const ip = match[1];
    const isNonTrivial192 =
      ip.startsWith("192.168.") && match[2] !== "0" && match[2] !== "1";
    if (docOrConfig || isNonTrivial192) {
      push(
        "private-lan-ip",
        `private LAN IP "${showValue(ip)}"; use an RFC 5737 documentation IP such as 192.0.2.10`
      );
    }
  }

  // 6. Secret material & 7. Profanity (skip self-definition file for pattern literals).
  if (!SELF_PATTERN_FILES.has(normalized)) {
    for (const [kind, re] of SECRET_RULES) {
      if (re.test(line)) {
        push("secret-material", `detected high-confidence secret pattern (${kind})`);
      }
    }
    if (PROFANITY_RE.test(line)) {
      push("profanity", "unsuitable profanity or abusive phrasing for a public repository");
    }
  }

  // 8. Optional local private denylist (never echoes the matched private term).
  for (const entry of deniedEntries) {
    push(
      "private-denylist",
      `matched local private denylist entry #${entry.lineNo} (see your local denylist file)`
    );
  }

  return findings;
}

export function scanText(relPath, text, denylist = []) {
  if (shouldSkipFile(relPath)) return [];
  const findings = [];
  const lines = String(text).replace(/\r\n/g, "\n").split("\n");
  for (let i = 0; i < lines.length; i += 1) {
    findings.push(...scanLine(relPath, i + 1, lines[i], denylist));
  }
  return findings;
}

export function scanUnifiedDiff(unifiedDiff, denylist = []) {
  const findings = [];
  let currentFile = null;
  let newLineNo = 0;

  for (const line of String(unifiedDiff).replace(/\r\n/g, "\n").split("\n")) {
    if (line.startsWith("+++ b/")) {
      // Git appends a trailing tab to paths containing spaces in unified diff headers.
      currentFile = line.slice("+++ b/".length).replace(/\t$/, "");
      continue;
    }
    if (line.startsWith("+++ /dev/null")) {
      currentFile = null;
      continue;
    }
    const hunk = /^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line);
    if (hunk) {
      newLineNo = Number(hunk[1]);
      continue;
    }
    if (!currentFile) continue;

    if (line.startsWith("+") && !line.startsWith("+++")) {
      if (!shouldSkipFile(currentFile)) {
        findings.push(...scanLine(currentFile, newLineNo, line.slice(1), denylist));
      }
      newLineNo += 1;
    } else if (!line.startsWith("-") && !line.startsWith("\\")) {
      newLineNo += 1;
    }
  }
  return findings;
}

function listRepoFiles(root) {
  const listed = execFileSync(
    "git",
    ["-c", "core.quotepath=off", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
    { cwd: root, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 }
  );
  return listed.split("\0").filter(Boolean);
}

export function checkPublicHygiene(root = REPO_ROOT, options = {}) {
  const denylistPath = resolveDenylistPath(options);
  const denylist = options.denylist ?? loadDenylist(denylistPath);
  const files = options.files ?? listRepoFiles(root);
  const errors = [];

  for (const rel of files) {
    const normalized = normalizeRel(rel);
    if (shouldSkipFile(normalized)) continue;
    const full = path.join(root, rel);
    if (!existsSync(full)) continue;
    const stat = statSync(full);
    if (!stat.isFile() || stat.size > MAX_SCAN_BYTES) continue;
    const buffer = readFileSync(full);
    if (buffer.includes(0)) continue;
    const findings = scanText(normalized, buffer.toString("utf8"), denylist);
    for (const f of findings) {
      errors.push(`${f.file}:${f.line} [${f.rule}] ${f.message}`);
    }
  }
  return errors;
}

function getStagedDiff(root = REPO_ROOT) {
  return execFileSync(
    "git",
    [
      "-c",
      "core.quotepath=off",
      "-c",
      "diff.noprefix=false",
      "-c",
      "diff.mnemonicPrefix=false",
      "diff",
      "--cached",
      "--default-prefix",
      "-U0",
      "--no-color",
      "--no-renames",
      "--diff-filter=ACMR",
    ],
    {
      cwd: root,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    }
  );
}

function main() {
  const args = process.argv.slice(2);
  let staged = false;

  for (const arg of args) {
    if (arg === "--staged") {
      staged = true;
    } else {
      console.error(`Unknown argument: ${arg}`);
      process.exit(2);
    }
  }

  const denylistPath = resolveDenylistPath();
  const denylist = loadDenylist(denylistPath);

  const formatted = staged
    ? scanUnifiedDiff(getStagedDiff(), denylist).map(
        (f) => `${f.file}:${f.line} [${f.rule}] ${f.message}`
      )
    : checkPublicHygiene(REPO_ROOT, { denylist });

  if (formatted.length > 0) {
    console.error("Public repository hygiene check failed:");
    for (const err of formatted) {
      console.error(`  - ${err}`);
    }
    console.error(
      'Replace real personal/internal values with placeholders, or append "hygiene-ok: <reason>" on intentional test fixtures.'
    );
    process.exit(1);
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
