#!/usr/bin/env node
// Diff-scoped lint enforcing English-only code comments on newly added lines.
// Usage:
//   node scripts/lint-comments.mjs --staged
//   node scripts/lint-comments.mjs --range <base>..<head>

import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const CJK_RE = /[\u3400-\u9FFF\uF900-\uFAFF]/;
const SLASH_EXTS = new Set([".rs", ".ts", ".tsx", ".js", ".mjs", ".cjs", ".vue", ".swift", ".kt", ".kts", ".m", ".mm", ".c", ".h"]);
const HASH_EXTS = new Set([".py", ".sh", ".bash", ".zsh"]);

function extOf(filePath) {
  const idx = filePath.lastIndexOf(".");
  return idx >= 0 ? filePath.slice(idx).toLowerCase() : "";
}

// Extract the comment portion of a single source line while ignoring string literals.
export function extractLineComment(line, filePath) {
  const ext = extOf(filePath);
  if (SLASH_EXTS.has(ext)) {
    let quote = null;
    let escaped = false;
    for (let i = 0; i < line.length; i++) {
      const ch = line[i];
      if (quote) {
        if (escaped) {
          escaped = false;
        } else if (ch === "\\") {
          escaped = true;
        } else if (ch === quote) {
          quote = null;
        }
        continue;
      }
      // Rust lifetimes / char literals start with `'`; only track `'...'` in non-Rust files.
      if (ch === '"' || ch === "`" || (ch === "'" && ext !== ".rs")) {
        quote = ch;
        continue;
      }
      if (ch === "/" && line[i + 1] === "/") {
        return line.slice(i);
      }
    }
    return null;
  }

  if (HASH_EXTS.has(ext)) {
    const trimmed = line.trimStart();
    if (trimmed.startsWith("#!")) return null;
    let quote = null;
    let escaped = false;
    for (let i = 0; i < line.length; i++) {
      const ch = line[i];
      if (quote) {
        if (escaped) {
          escaped = false;
        } else if (ch === "\\") {
          escaped = true;
        } else if (ch === quote) {
          quote = null;
        }
        continue;
      }
      if (ch === '"' || ch === "'") {
        quote = ch;
        continue;
      }
      if (ch === "#") {
        return line.slice(i);
      }
    }
    return null;
  }

  return null;
}

export function findNonEnglishAddedComments(unifiedDiff) {
  const findings = [];
  let currentFile = null;
  let newLineNo = 0;

  for (const line of String(unifiedDiff).replace(/\r\n/g, "\n").split("\n")) {
    if (line.startsWith("+++ b/")) {
      currentFile = line.slice("+++ b/".length);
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
      const content = line.slice(1);
      // Skip i18n locale files and test fixtures that legitimately reference localized copy.
      if (
        !currentFile.startsWith("src/i18n/") &&
        !currentFile.includes("/Fixtures/")
      ) {
        const comment = extractLineComment(content, currentFile);
        if (comment && CJK_RE.test(comment)) {
          findings.push({
            file: currentFile,
            line: newLineNo,
            comment: comment.trim(),
          });
        }
      }
      newLineNo += 1;
    } else if (!line.startsWith("-") && !line.startsWith("\\")) {
      newLineNo += 1;
    }
  }

  return findings;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const args = process.argv.slice(2);
  let diffArgs;
  if (args[0] === "--staged") {
    diffArgs = ["diff", "--cached", "--unified=0", "--no-color"];
  } else if (args[0] === "--range" && args[1]) {
    diffArgs = ["diff", "--unified=0", "--no-color", args[1]];
  } else {
    console.error("Usage: lint-comments.mjs --staged | --range <base>..<head>");
    process.exit(2);
  }

  const diff = execFileSync("git", diffArgs, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  const findings = findNonEnglishAddedComments(diff);
  if (findings.length > 0) {
    console.error("Non-English code comments found in added lines (write code comments in English):");
    for (const f of findings) {
      console.error(`  ${f.file}:${f.line}: ${f.comment}`);
    }
    process.exit(1);
  }
}
