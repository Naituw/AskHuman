// The bundled file:// page uses classic scripts, so it cannot import the desktop module.
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { build } from "vite";

const entry = "src/lib/markdownHtml.ts";
const hash = createHash("sha256").update(readFileSync(entry)).digest("hex");
const [bundle] = await build({
  configFile: false, logLevel: "warn",
  build: { write: false, target: "safari16", minify: false, lib: { entry, name: "AHMarkdownHtml", formats: ["iife"] } },
});
writeFileSync("ios/AskHuman/Resources/WebMarkdown/markdownHtml.js",
  `// Generated from ${entry} (sha256 ${hash}) by ios/Tools/web-markdown/build-markdown-html.mjs.\n${bundle.output[0].code}`);
