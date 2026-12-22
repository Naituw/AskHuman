import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { buildCodeHighlightBundle } from "../ios/Tools/web-markdown/build-code-highlight.mjs";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

test("iOS WebMarkdown codeHighlight.js, VERSIONS.txt, and LICENSE-pierre.txt stay in sync", async () => {
  const { code, version } = await buildCodeHighlightBundle();
  const committedPath = path.join(repoRoot, "ios/AskHuman/Resources/WebMarkdown/codeHighlight.js");
  const committed = readFileSync(committedPath, "utf8");
  assert.equal(
    committed,
    code,
    "ios/AskHuman/Resources/WebMarkdown/codeHighlight.js is out of sync; run ios/Tools/web-markdown/sync.sh",
  );

  const pkg = JSON.parse(readFileSync(path.join(repoRoot, "node_modules/@pierre/highlights/package.json"), "utf8"));
  const versions = readFileSync(path.join(repoRoot, "ios/AskHuman/Resources/WebMarkdown/VERSIONS.txt"), "utf8");
  const expectedLine = `@pierre/highlights ${version} (${pkg.license})  ios/Tools/web-markdown/build-code-highlight.mjs`;
  assert.ok(
    versions.split("\n").includes(expectedLine),
    `ios/AskHuman/Resources/WebMarkdown/VERSIONS.txt is missing expected line: ${expectedLine}`,
  );

  const pkgLicense = readFileSync(path.join(repoRoot, "node_modules/@pierre/highlights/LICENSE.md"), "utf8");
  const bundledLicense = readFileSync(path.join(repoRoot, "ios/AskHuman/Resources/WebMarkdown/LICENSE-pierre.txt"), "utf8");
  assert.equal(bundledLicense, pkgLicense, "LICENSE-pierre.txt differs from installed @pierre/highlights LICENSE");
});
