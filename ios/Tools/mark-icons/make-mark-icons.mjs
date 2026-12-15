#!/usr/bin/env node
// Rebuilds the vector assets of the session mark icons (Assets.xcassets/MarkIcons) from the shapes the desktop windows
// draw (`src/lib/sessionMarkIcons.ts`, the one place they are defined), so an icon exists once. Each icon is a black
// one-path SVG, drawn as a template image so the chip can paint it. Sources and licenses:
// `src/lib/sessionMarkIcons.NOTICE.md`. `--check` fails when the catalog is not what the shapes say now.
//
//   node ios/Tools/mark-icons/make-mark-icons.mjs [--check]

import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "../../..");
const CATALOG = path.join(REPO_ROOT, "ios/AskHuman/Resources/Assets.xcassets/MarkIcons");

const INFO = '{\n  "info" : { "author" : "xcode", "version" : 1 }\n}\n';

function svgOf(shape) {
  const [, , width, height] = shape.viewBox.split(" ");
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="${shape.viewBox}"><path d="${shape.d}" fill="#000"/></svg>\n`;
}

function contentsOf(name) {
  return `{
  "images" : [
    { "filename" : "mark-${name}.svg", "idiom" : "universal" }
  ],
  "info" : { "author" : "xcode", "version" : 1 },
  "properties" : {
    "preserves-vector-representation" : true,
    "template-rendering-intent" : "template"
  }
}
`;
}

/** What the catalog should hold: relative path → text. */
export async function wanted(root = REPO_ROOT) {
  const { MARK_ICON_SHAPES } = await import(pathToFileURL(path.join(root, "src/lib/sessionMarkIcons.ts")).href);
  const vocab = JSON.parse(readFileSync(path.join(root, "src/lib/sessionMarkVocab.json"), "utf8"));
  const names = Object.keys(MARK_ICON_SHAPES);
  if (names.slice().sort().join() !== vocab.icons.slice().sort().join()) {
    throw new Error("sessionMarkIcons.ts and sessionMarkVocab.json name different icons");
  }
  const files = new Map([["Contents.json", INFO]]);
  for (const name of vocab.icons) {
    files.set(`mark-${name}.imageset/mark-${name}.svg`, svgOf(MARK_ICON_SHAPES[name]));
    files.set(`mark-${name}.imageset/Contents.json`, contentsOf(name));
  }
  return files;
}

function listFiles(dir, base = dir, out = []) {
  if (!existsSync(dir)) return out;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) listFiles(full, base, out);
    // Forward slashes on every platform: the keys of `wanted` are written that way.
    else out.push(path.relative(base, full).split(path.sep).join("/"));
  }
  return out;
}

export async function checkMarkIcons(root = REPO_ROOT) {
  const catalog = path.join(root, "ios/AskHuman/Resources/Assets.xcassets/MarkIcons");
  const want = await wanted(root);
  const errors = [];
  for (const [file, text] of want) {
    const full = path.join(catalog, file);
    if (!existsSync(full) || readFileSync(full, "utf8") !== text) errors.push(`${path.relative(root, full)} is stale`);
  }
  for (const file of listFiles(catalog)) {
    if (!want.has(file)) errors.push(`${path.posix.join("ios/AskHuman/Resources/Assets.xcassets/MarkIcons", file)} is not an icon of the vocabulary`);
  }
  return errors.length
    ? [...errors, "run `node ios/Tools/mark-icons/make-mark-icons.mjs` after changing src/lib/sessionMarkIcons.ts"]
    : [];
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  if (process.argv.includes("--check")) {
    const errors = await checkMarkIcons();
    for (const error of errors) console.error(error);
    process.exit(errors.length ? 1 : 0);
  }
  const want = await wanted();
  rmSync(CATALOG, { recursive: true, force: true });
  for (const [file, text] of want) {
    const full = path.join(CATALOG, file);
    mkdirSync(path.dirname(full), { recursive: true });
    writeFileSync(full, text);
  }
  console.log(`wrote ${want.size} files to ${path.relative(REPO_ROOT, CATALOG)}`);
}
