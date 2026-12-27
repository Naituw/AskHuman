#!/usr/bin/env node
// The two mobile web bundles are maintained in the iOS resources. Mirror all files, including license texts.
import { existsSync, mkdirSync, readdirSync, readFileSync, unlinkSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = fileURLToPath(new URL("../", import.meta.url));

function files(dir) {
  return readdirSync(dir, { recursive: true, withFileTypes: true })
    .filter(entry => entry.isFile())
    .map(entry => path.relative(dir, path.join(entry.parentPath, entry.name)))
    .sort();
}

export function syncMobileWeb(root = ROOT, { check = true, requireAndroid = false } = {}) {
  if (!existsSync(path.join(root, "android"))) {
    if (requireAndroid) return ["android/ is missing"];
    if (check) return [];
  }
  const errors = [];
  for (const bundle of ["WebMarkdown", "HtmlAnnotator"]) {
    const source = path.join(root, "ios/AskHuman/Resources", bundle);
    const target = path.join(root, "android/app/src/main/assets", bundle);
    const extra = new Set(existsSync(target) ? files(target) : []);
    for (const file of files(source)) {
      const dest = path.join(target, file);
      const bytes = readFileSync(path.join(source, file));
      if (extra.delete(file) && readFileSync(dest).equals(bytes)) continue;
      if (check) errors.push(`${path.relative(root, dest)} is missing or stale`);
      else {
        mkdirSync(path.dirname(dest), { recursive: true });
        writeFileSync(dest, bytes);
      }
    }
    for (const file of extra) {
      const dest = path.join(target, file);
      if (check) errors.push(`${path.relative(root, dest)} is no longer in the source bundle`);
      else unlinkSync(dest);
    }
  }
  return errors;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const errors = syncMobileWeb(ROOT, {
    check: process.argv.includes("--check"),
    requireAndroid: process.argv.includes("--require-android"),
  });
  for (const error of errors) console.error(error);
  if (errors.length) process.exitCode = 1;
}
