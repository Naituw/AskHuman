#!/usr/bin/env node

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  renameSync,
  writeFileSync,
} from "node:fs";
import { dirname, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

import { pnpmScriptCommand } from "./package-command.mjs";

const CACHE_VERSION = 2;
const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const distDir = resolve(repoRoot, "dist");
const configuredTarget = process.env.CARGO_TARGET_DIR;
const targetDir = configuredTarget
  ? resolve(repoRoot, configuredTarget)
  : resolve(repoRoot, "src-tauri/target");
const stampPath = resolve(targetDir, "frontend-build-cache.json");
const force = process.argv.includes("--force");

const inputPaths = [
  "src",
  "public",
  "ios/AskHuman/Resources/WebMarkdown/link-icons.css",
  "ios/AskHuman/Resources/WebMarkdown/LICENSE-pierre.txt",
  "ios/AskHuman/Resources/WebMarkdown/LICENSE-t3.txt",
  "scripts/build-frontend-if-needed.mjs",
  "scripts/package-command.mjs",
  "scripts/vite-inline-wasm.mjs",
  "scripts/vite-mermaid.ts",
  "package.json",
  "pnpm-lock.yaml",
  "tsconfig.json",
  "vite.config.ts",
  "vite.attachment.config.ts",
  ".env",
  ".env.local",
  ".env.production",
  ".env.production.local",
];

function normalizedRelative(path) {
  return relative(repoRoot, path).split(sep).join("/");
}

function collectFiles(path, files = []) {
  if (!existsSync(path)) return files;
  const stat = lstatSync(path);
  if (stat.isFile()) {
    files.push(path);
    return files;
  }
  if (!stat.isDirectory()) return files;
  for (const entry of readdirSync(path).sort()) {
    collectFiles(resolve(path, entry), files);
  }
  return files;
}

function digestFiles(files, context = {}) {
  const hash = createHash("sha256");
  hash.update(JSON.stringify(context));
  for (const file of files) {
    hash.update("\0");
    hash.update(normalizedRelative(file));
    hash.update("\0");
    hash.update(readFileSync(file));
  }
  return hash.digest("hex");
}

function isTestSource(file) {
  const path = normalizedRelative(file);
  // Vite copies public assets verbatim, regardless of their names.
  return path.startsWith("src/") && !path.startsWith("src/public/")
    && /\.(?:test|spec|testkit)\.[cm]?[jt]sx?$/.test(path);
}

function readStamp() {
  try {
    return JSON.parse(readFileSync(stampPath, "utf8"));
  } catch {
    return null;
  }
}

function outputDigest() {
  if (!existsSync(resolve(distDir, "index.html")) || !existsSync(resolve(distDir, "secondary.html"))) return null;
  return digestFiles(collectFiles(distDir));
}

function runPnpmScript(script) {
  const pnpm = pnpmScriptCommand(script);
  const result = spawnSync(pnpm.command, pnpm.args, { cwd: repoRoot, stdio: "inherit" });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}

const buildEnvironment = Object.fromEntries(
  Object.entries(process.env)
    .filter(
      ([key]) =>
        key === "ANALYZE" ||
        key === "NODE_ENV" ||
        key === "TAURI_DEV_HOST" ||
        key.startsWith("VITE_"),
    )
    .sort(([a], [b]) => a.localeCompare(b)),
);
const files = inputPaths.flatMap((path) => collectFiles(resolve(repoRoot, path)));
const bundleInputDigest = digestFiles(files.filter((file) => !isTestSource(file)), {
  cacheVersion: CACHE_VERSION,
  node: process.version,
  platform: process.platform,
  arch: process.arch,
  environment: buildEnvironment,
});
const testInputDigest = digestFiles(files.filter(isTestSource));
const stamp = readStamp();

let output = null;
if (!force && stamp?.cacheVersion === CACHE_VERSION && stamp.bundleInputDigest === bundleInputDigest) {
  const existingOutput = outputDigest();
  if (existingOutput && existingOutput === stamp.outputDigest) {
    output = existingOutput;
  }
}

if (output) {
  if (stamp.testInputDigest === testInputDigest) {
    console.log(`==> 前端输入未变化，复用 dist/（${files.length} 个输入文件）`);
    process.exit(0);
  }
  console.log("==> 仅测试源码变化，检查前端类型并复用 dist/");
  runPnpmScript("typecheck");
} else {
  console.log("==> 构建前端 (dist/)");
  runPnpmScript("build");
  output = outputDigest();
}

if (!output) {
  console.error("错误: 前端构建成功但缺少 dist/index.html 或 dist/secondary.html");
  process.exit(1);
}

mkdirSync(dirname(stampPath), { recursive: true });
const temporaryStamp = `${stampPath}.${process.pid}.tmp`;
writeFileSync(
  temporaryStamp,
  `${JSON.stringify(
    {
      cacheVersion: CACHE_VERSION,
      bundleInputDigest,
      testInputDigest,
      outputDigest: output,
      inputFiles: files.length,
    },
    null,
    2,
  )}\n`,
);
renameSync(temporaryStamp, stampPath);
console.log("==> 前端构建缓存已更新");
