// The bundled file:// page uses classic scripts, so it cannot import the desktop module.
// Bundles src/lib/codeHighlight.ts (including @pierre/highlights WASM and dual themes) into
// an offline classic IIFE script for ios/AskHuman/Resources/WebMarkdown/codeHighlight.js.
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "vite";
import { inlineWasmDataUrl } from "../../../scripts/vite-inline-wasm.mjs";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");

export async function buildCodeHighlightBundle() {
  const entryRel = "src/lib/codeHighlight.ts";
  const entryAbs = path.join(repoRoot, entryRel);
  const input = createHash("sha256").update(readFileSync(entryAbs));
  // Keep the entry digest for the existing WebMarkdown drift check.
  const entryHash = input.copy().digest("hex");
  const hash = input
    .update(readFileSync(path.join(repoRoot, "src/lib/sourceModel.ts")))
    .digest("hex");
  const pkg = JSON.parse(readFileSync(path.join(repoRoot, "node_modules/@pierre/highlights/package.json"), "utf8"));
  const [bundle] = await build({
    root: repoRoot,
    configFile: false,
    logLevel: "warn",
    plugins: [inlineWasmDataUrl],
    build: {
      write: false,
      target: "safari16",
      minify: true,
      lib: { entry: entryAbs, name: "AHCodeHighlight", formats: ["iife"] },
    },
  });
  const code = `// Generated from ${entryRel} and src/lib/sourceModel.ts (sha256 ${hash}, entry ${entryHash}, @pierre/highlights ${pkg.version}) by ios/Tools/web-markdown/build-code-highlight.mjs.\n${bundle.output[0].code}`;
  return { code, hash, version: pkg.version };
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const { code } = await buildCodeHighlightBundle();
  writeFileSync(path.join(repoRoot, "ios/AskHuman/Resources/WebMarkdown/codeHighlight.js"), code);
}
