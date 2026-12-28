#!/usr/bin/env node
// Interactive Markdown table layout showcase, Before-vs-After diff generator,
// and real macOS WKWebView CLI verifier using production Desktop & iOS code.
//
// Usage:
//   node scripts/table-layout-lab.mjs [options]
//   pnpm table-lab -- [options]
//
// Options:
//   --out <path>              Output HTML path (default: <tmpdir>/askhuman-table-layout-lab.html)
//   --base <git-ref>          Baseline git ref for Before-vs-After diff (default: HEAD)
//   --no-base                 Render only the current working tree (single-variant showcase)
//   --label <text>            Custom display label for the current working tree variant
//   --variant <label>=<dir>   Add an extra variant loaded from another directory/worktree (repeatable)
//   --cases <path>            Append extra cases from a .json or .md file (repeatable)
//   --platform <both|desktop|attachment|ios>  Select a view (checks all three by default)
//   --viewport <px>           Default active viewport width (default: 613)
//   --check                   Run real macOS WKWebView verification across all preset viewports
//   --strict                  With --check, exit 1 if the latest variant has any red alerts
//   --json-out <path>         With --check, write full real-WebKit metrics JSON to path
//   --screenshot <path>       Capture a real macOS WKWebView PNG screenshot of the lab report
//   --open                    Open the generated HTML report in the default browser
//   --help, -h                Show this help text

import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import MarkdownIt from "markdown-it";
import ts from "typescript";
import { minifySync } from "vite";
import { BUILTIN_CASES, PRESET_VIEWPORTS, loadExtraCases } from "./table-layout-lab-cases.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
export const REPO_ROOT = path.resolve(HERE, "..");
export const HTML_SANDBOX_MAX_BYTES = 256 * 1024;

const PLATFORMS = ["desktop", "attachment", "ios"];

function sha12(text) {
  return createHash("sha256").update(text).digest("hex").slice(0, 12);
}

function safeInlineScript(code) {
  return String(code)
    .replace(/<\/script/gi, "<\\/script")
    .replace(/\u2028/g, "\\u2028")
    .replace(/\u2029/g, "\\u2029");
}

function safeJsonForScript(value) {
  return JSON.stringify(value)
    .replace(/</g, "\\u003c")
    .replace(/>/g, "\\u003e")
    .replace(/&/g, "\\u0026")
    .replace(/\u2028/g, "\\u2028")
    .replace(/\u2029/g, "\\u2029");
}

function readGitFile(ref, relPath, repoRoot) {
  try {
    return execFileSync("git", ["show", `${ref}:${relPath}`], {
      cwd: repoRoot,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
      maxBuffer: 16 * 1024 * 1024,
    });
  } catch (err) {
    throw new Error(`Failed to read ${relPath} from git ref "${ref}": ${err.message}`);
  }
}

function readDiskFile(dir, relPath) {
  const full = path.join(dir, relPath);
  if (!existsSync(full)) {
    throw new Error(`Missing required file: ${full}`);
  }
  return readFileSync(full, "utf8");
}

function minifyCss(css) {
  // Strip block comments and collapse redundant whitespace while preserving quoted strings and calc() operators.
  let out = "";
  let quote = null;
  let escaped = false;
  let inComment = false;
  for (let i = 0; i < css.length; i++) {
    const ch = css[i];
    if (inComment) {
      if (ch === "*" && css[i + 1] === "/") {
        inComment = false;
        i += 1;
      }
      continue;
    }
    if (quote) {
      out += ch;
      if (escaped) escaped = false;
      else if (ch === "\\") escaped = true;
      else if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      out += ch;
      continue;
    }
    if (ch === "/" && css[i + 1] === "*") {
      inComment = true;
      i += 1;
      continue;
    }
    out += ch;
  }
  return out
    .replace(/\s+/g, " ")
    .replace(/\s*([{};,])\s*/g, "$1")
    .replace(/;}/g, "}")
    .trim();
}

function minifyJs(filename, code) {
  const res = minifySync(filename, code, { compress: true, mangle: true });
  if (res.errors && res.errors.length > 0) {
    throw new Error(`Failed to minify ${filename}: ${res.errors.map((e) => e.message || String(e)).join("; ")}`);
  }
  return res.code.trim();
}

/**
 * Filter unrelated app-chrome rules (buttons, settings, todos, sidebar) out of the desktop styles
 * while keeping every rule touching Markdown, tables, wide-blocks, code, links, or themes
 * so 3-way reports stay well within AskHuman's 256 KB HTML preview sandbox budget.
 */
function filterMarkdownControlsCss(controlsCss) {
  const keepRe = /(?:markdown|table|thead|tbody|\btr\b|\bth\b|\btd\b|colgroup|\bcol\b|blk-|code|\bpre\b|blockquote|\bhr\b|theme-|:root|:host|scroll|is-card|is-fit|is-measur|has-sticky|fade-|\.attachment-preview(?:-body)?(?![\w-]))/i;
  const kept = [];
  let i = 0;
  const len = controlsCss.length;
  while (i < len) {
    // Skip leading whitespace and block comments.
    while (i < len) {
      if (/\s/.test(controlsCss[i])) {
        i += 1;
      } else if (controlsCss[i] === "/" && controlsCss[i + 1] === "*") {
        const end = controlsCss.indexOf("*/", i + 2);
        i = end < 0 ? len : end + 2;
      } else {
        break;
      }
    }
    if (i >= len) break;
    const start = i;
    let depth = 0;
    let quote = null;
    let escaped = false;
    while (i < len) {
      const ch = controlsCss[i];
      if (quote) {
        if (escaped) escaped = false;
        else if (ch === "\\") escaped = true;
        else if (ch === quote) quote = null;
      } else if (ch === '"' || ch === "'") {
        quote = ch;
      } else if (ch === "/" && controlsCss[i + 1] === "*") {
        const end = controlsCss.indexOf("*/", i + 2);
        i = end < 0 ? len - 1 : end + 1;
      } else if (ch === "{") {
        depth += 1;
      } else if (ch === "}") {
        depth -= 1;
        if (depth <= 0) {
          i += 1;
          break;
        }
      } else if (ch === ";" && depth === 0) {
        i += 1;
        break;
      }
      i += 1;
    }
    const block = controlsCss.slice(start, i);
    const headerEnd = block.indexOf("{");
    const selector = headerEnd >= 0 ? block.slice(0, headerEnd) : block;
    if (selector.startsWith("@import")) continue;
    if (selector.startsWith("@media") || selector.startsWith("@container") || keepRe.test(selector)) {
      kept.push(block);
    }
  }
  return kept.join("\n");
}

/**
 * Transform Desktop production CSS so it runs inside an isolated Shadow DOM host
 * while honoring explicit `.theme-dark` / `.theme-light` switching.
 */
export function transformDesktopCssForShadowDom(tokensCss, baseCss, controlsCss) {
  const tokens = tokensCss
    .replace(/:root\b/g, ":host")
    .replace(/\.theme-light\b/g, ":host(.theme-light), .theme-light")
    .replace(/\.theme-dark\b/g, ":host(.theme-dark), .theme-dark");

  const base = baseCss
    .replace(/\bhtml\s*,\s*\n?\s*body\s*,\s*\n?\s*#app\b/g, ".desktop-stage")
    .replace(/\bbody\b/g, ".desktop-stage");

  const filteredControls = filterMarkdownControlsCss(controlsCss);

  // Extra host safety rules so shadow container dimensions match the real popup body.
  const hostGlue = [
    ":host { display: block; width: 100%; color: var(--text-primary); font-family: var(--font-sans); font-size: 14px; line-height: 1.5; }",
    ".desktop-stage { width: 100%; height: auto; padding: 0; background: transparent; color: var(--text-primary); }",
    ".markdown-body { width: 100%; min-width: 0; }",
    ".table-block { margin: 0; }",
  ].join("\n");

  return minifyCss([tokens, base, filteredControls, hostGlue].join("\n"));
}

/**
 * Transform iOS WebMarkdown production CSS for an isolated Shadow DOM host.
 * Uses 17px (iOS Dynamic Type default body size) so `16em` (272pt) and `3.5em` (59.5pt)
 * match real iOS WebKit even when previewed on macOS desktop.
 */
export function transformIosCssForShadowDom(styleCss) {
  const patched = styleCss
    .replace(/:root\b/g, ":host")
    .replace(/\bbody\s*\{/g, ".ios-body {");

  // Explicit dark/light overrides matching WebMarkdown/style.css variables so the
  // report's theme toggle works identically across Desktop and iOS previews.
  const themeOverrides = [
    ":host(.theme-light) { color-scheme: light; --fg: #000; --fg2: rgba(60,60,67,0.6); --link: #007aff; --ok: #34c759; --code-bg: rgba(120,120,128,0.14); --border: rgba(60,60,67,0.29); --surface: #fff; --thead-bg: rgba(120,120,128,0.12); --quote-border: rgba(60,60,67,0.3); --btn-bg: rgba(255,255,255,0.85); --note: #af52de; }",
    ":host(.theme-dark) { color-scheme: dark; --fg: #fff; --fg2: rgba(235,235,245,0.6); --link: #0a84ff; --ok: #30d158; --code-bg: rgba(120,120,128,0.28); --border: rgba(84,84,88,0.65); --surface: #1c1c1e; --thead-bg: rgba(120,120,128,0.24); --quote-border: rgba(235,235,245,0.3); --btn-bg: rgba(60,60,67,0.85); --note: #bf5af2; }",
    ":host { display: block; width: 100%; }",
    ".ios-body { width: 100%; font-family: -apple-system, BlinkMacSystemFont, 'SF Pro Text', 'PingFang SC', sans-serif; font-size: 17px; line-height: 1.32; color: var(--fg); word-wrap: break-word; overflow-wrap: break-word; }",
    "#content { width: 100%; min-width: 0; }",
    ".table-block { margin: 0; }",
  ].join("\n");

  return minifyCss([patched, themeOverrides].join("\n"));
}

/**
 * Transpile Desktop `wideBlocks.ts` + `inlineWideBlocks.ts` in-memory via TypeScript
 * and pack them into a self-contained factory body returning `{ enhanceWideBlocks, wideBlocks, inlineWideBlocks }`.
 */
export function bundleDesktopWideBlocksJs(wideBlocksTs, inlineWideBlocksTs) {
  const compilerOptions = {
    module: ts.ModuleKind.CommonJS,
    target: ts.ScriptTarget.ES2020,
    esModuleInterop: true,
  };
  const wideJs = ts.transpileModule(wideBlocksTs, { compilerOptions }).outputText;
  const inlineJs = ts.transpileModule(inlineWideBlocksTs, { compilerOptions }).outputText;
  const wrapped = [
    "function __runDesktopBundle() {",
    "  var __mods = {};",
    "  var __defs = {",
    `    "./wideBlocks": function (exports, require, module) {\n${wideJs}\n    },`,
    `    "./inlineWideBlocks": function (exports, require, module) {\n${inlineJs}\n    }`,
    "  };",
    "  function __req(id) {",
    "    if (__mods[id]) return __mods[id].exports;",
    "    var fn = __defs[id];",
    '    if (!fn) throw new Error("Unsupported module in table lab bundle: " + id);',
    "    var mod = { exports: {} };",
    "    __mods[id] = mod;",
    "    fn(mod.exports, __req, mod);",
    "    return mod.exports;",
    "  }",
    '  var wideBlocks = __req("./wideBlocks");',
    '  var inlineWideBlocks = __req("./inlineWideBlocks");',
    "  return { wideBlocks: wideBlocks, inlineWideBlocks: inlineWideBlocks, enhanceWideBlocks: inlineWideBlocks.enhanceWideBlocks };",
    "}",
  ].join("\n");
  const minified = minifyJs("desktop-wide-blocks.js", wrapped);
  return `${minified}return __runDesktopBundle();`;
}

/**
 * Minify iOS production `WebMarkdown/render.js` for execution inside an isolated factory
 * with per-card `window` and `document` facades (zero eval / CSP-safe).
 */
export function bundleIosRenderJs(renderJs) {
  return minifyJs("ios-webmarkdown-render.js", renderJs);
}

function buildVariantAssets(id, label, refOrPath, reader) {
  const tokensCss = reader("src/styles/tokens.css");
  const baseCss = reader("src/styles/base.css");
  const controlsCss = reader("src/styles/controls.css");
  const attachmentCss = minifyCss(filterMarkdownControlsCss(reader("src/views/popup/popup.css")));
  const wideBlocksTs = reader("src/lib/wideBlocks.ts");
  const inlineWideBlocksTs = reader("src/lib/inlineWideBlocks.ts");
  const iosStyleCss = reader("ios/AskHuman/Resources/WebMarkdown/style.css");
  const iosRenderJs = reader("ios/AskHuman/Resources/WebMarkdown/render.js");

  const desktopCss = transformDesktopCssForShadowDom(tokensCss, baseCss, controlsCss);
  const desktopJs = bundleDesktopWideBlocksJs(wideBlocksTs, inlineWideBlocksTs);
  const iosCss = transformIosCssForShadowDom(iosStyleCss);
  const iosJs = bundleIosRenderJs(iosRenderJs);

  return {
    id,
    label,
    source: refOrPath,
    desktopCss,
    attachmentCss,
    // Before and after can straddle the introduction of the shared icon sheet.
    iconsCss: controlsCss.includes("link-icons.css") ? reader("ios/AskHuman/Resources/WebMarkdown/link-icons.css") : "",
    desktopJs,
    iosCss,
    iosJs,
  };
}

export function loadVariantFromDirectory(dir, label = "Current (worktree)", id = "current") {
  const resolved = path.resolve(dir);
  return buildVariantAssets(id, label, resolved, (rel) => readDiskFile(resolved, rel));
}

export function loadVariantFromGitRef(ref, label, repoRoot = REPO_ROOT, id = "base") {
  let shortSha = ref;
  try {
    shortSha = execFileSync("git", ["rev-parse", "--short", ref], {
      cwd: repoRoot,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    }).trim();
  } catch {
    // Keep original ref text if rev-parse fails.
  }
  const effectiveLabel = label || (ref === "HEAD" ? `Base (HEAD · ${shortSha})` : `Base (${ref} · ${shortSha})`);
  return buildVariantAssets(id, effectiveLabel, `${ref}@${shortSha}`, (rel) => readGitFile(ref, rel, repoRoot));
}

/**
 * Pre-render all cases in Node with the real `markdown-it` setup matching both
 * Desktop (`src/lib/markdown.ts`) and iOS (`WebMarkdown/render.js`) so the output
 * HTML stays lightweight (< 256 KB) without bundling markdown-it.
 */
export function preRenderCases(cases) {
  const desktopMd = new MarkdownIt({ html: false, linkify: true, breaks: true });
  desktopMd.renderer.rules.table_open = (tokens, idx, options, _env, self) => {
    const headers = [];
    let rows = 0;
    let column = 0;
    for (let i = idx + 1; tokens[i].type !== "table_close"; i++) {
      const token = tokens[i];
      if (token.type === "th_open") {
        const inline = tokens[i + 1].children || [];
        headers.push(
          inline
            .map((child) => (child.type === "text" || child.type === "code_inline" ? child.content : ""))
            .join(""),
        );
      } else if (token.type === "tr_open") {
        column = 0;
        if (headers.length) rows += 1;
      } else if (token.type === "td_open") {
        token.attrSet("data-col-label", headers[column++] ?? "");
      }
    }
    const wrapper = `<div class="table-block" data-cols="${headers.length}" data-rows="${rows}"><div class="table-scroll">`;
    return self.renderToken(tokens, idx, options).replace("<table", wrapper + "<table");
  };
  desktopMd.renderer.rules.table_close = () => "</table></div></div>\n";

  const iosMd = new MarkdownIt({ html: false, linkify: true, breaks: true });
  iosMd.renderer.rules.table_open = (tokens, idx, options, _env, self) =>
    `<div class="table-block"><div class="table-scroll">${self.renderToken(tokens, idx, options)}`;
  iosMd.renderer.rules.table_close = (tokens, idx, options, _env, self) =>
    `${self.renderToken(tokens, idx, options)}</div></div>`;

  return cases.map((item) => {
    const lineCount = item.markdown.split("\n").length;
    return {
      ...item,
      desktopHtml: desktopMd.render(item.markdown).trim(),
      iosHtml: iosMd.render(item.markdown).trim(),
      lineCount,
    };
  });
}

function buildReportUiStyles() {
  return minifyCss(`
    :root {
      color-scheme: dark;
      --lab-bg: #141416;
      --lab-surface: #1d1d20;
      --lab-surface-2: #25252a;
      --lab-border: rgba(255, 255, 255, 0.11);
      --lab-border-strong: rgba(255, 255, 255, 0.2);
      --lab-fg: #ececef;
      --lab-muted: rgba(236, 236, 239, 0.62);
      --lab-accent: #0a84ff;
      --lab-ok: #30d158;
      --lab-warn: #ff9f0a;
      --lab-err: #ff453a;
      --lab-font: -apple-system, BlinkMacSystemFont, "SF Pro Text", "PingFang SC", sans-serif;
      --lab-mono: ui-monospace, "SF Mono", Menlo, monospace;
    }
    :root.lab-light {
      color-scheme: light;
      --lab-bg: #f3f3f6;
      --lab-surface: #ffffff;
      --lab-surface-2: #f6f6f9;
      --lab-border: rgba(0, 0, 0, 0.1);
      --lab-border-strong: rgba(0, 0, 0, 0.18);
      --lab-fg: #1d1d1f;
      --lab-muted: rgba(29, 29, 31, 0.58);
      --lab-accent: #007aff;
      --lab-ok: #1c9b41;
      --lab-warn: #c76b00;
      --lab-err: #d70015;
    }
    * { box-sizing: border-box; }
    body {
      margin: 0;
      background: var(--lab-bg);
      color: var(--lab-fg);
      font: 13px/1.45 var(--lab-font);
      -webkit-font-smoothing: antialiased;
    }
    .lab-header {
      position: sticky;
      top: 0;
      z-index: 20;
      background: color-mix(in srgb, var(--lab-surface) 94%, transparent);
      backdrop-filter: blur(12px);
      -webkit-backdrop-filter: blur(12px);
      border-bottom: 1px solid var(--lab-border);
      padding: 10px 14px;
      display: flex;
      flex-direction: column;
      gap: 8px;
    }
    .lab-row {
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      gap: 8px;
    }
    .lab-title {
      font-weight: 650;
      font-size: 14px;
      margin-right: auto;
      display: flex;
      align-items: center;
      gap: 8px;
    }
    .lab-sub { font-size: 11.5px; color: var(--lab-muted); font-weight: 400; }
    .seg {
      display: inline-flex;
      background: var(--lab-surface-2);
      border: 1px solid var(--lab-border);
      border-radius: 7px;
      padding: 2px;
      gap: 2px;
    }
    .seg button, .pill-btn {
      border: 0;
      background: transparent;
      color: var(--lab-muted);
      font: 500 11.5px/1 var(--lab-font);
      padding: 5px 8px;
      border-radius: 5px;
      cursor: pointer;
      white-space: nowrap;
    }
    .seg button:hover, .pill-btn:hover { color: var(--lab-fg); }
    .seg button.active {
      background: var(--lab-accent);
      color: #fff;
    }
    .pill-btn {
      background: var(--lab-surface-2);
      border: 1px solid var(--lab-border);
      border-radius: 7px;
      padding: 6px 9px;
      color: var(--lab-fg);
    }
    .pill-btn.active {
      border-color: var(--lab-accent);
      color: var(--lab-accent);
      background: color-mix(in srgb, var(--lab-accent) 14%, transparent);
    }
    .slider-wrap {
      display: inline-flex;
      align-items: center;
      gap: 6px;
      font-family: var(--lab-mono);
      font-size: 11.5px;
      color: var(--lab-muted);
    }
    .slider-wrap input[type="range"] { width: 120px; accent-color: var(--lab-accent); }
    .slider-val { color: var(--lab-fg); font-weight: 600; min-width: 44px; }
    .summary-strip {
      display: flex;
      flex-wrap: wrap;
      gap: 8px;
      padding: 10px 14px 2px;
    }
    .summary-card {
      flex: 1 1 200px;
      background: var(--lab-surface);
      border: 1px solid var(--lab-border);
      border-radius: 9px;
      padding: 8px 11px;
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 8px;
    }
    .summary-name { font-weight: 600; font-size: 12.5px; }
    .summary-stats { display: flex; gap: 6px; font-family: var(--lab-mono); font-size: 11px; }
    .badge {
      display: inline-flex;
      align-items: center;
      gap: 3px;
      padding: 2px 6px;
      border-radius: 5px;
      font: 500 10.5px/1.3 var(--lab-mono);
      border: 1px solid transparent;
      white-space: nowrap;
    }
    .badge-ok { color: var(--lab-ok); background: color-mix(in srgb, var(--lab-ok) 14%, transparent); border-color: color-mix(in srgb, var(--lab-ok) 28%, transparent); }
    .badge-warn { color: var(--lab-warn); background: color-mix(in srgb, var(--lab-warn) 14%, transparent); border-color: color-mix(in srgb, var(--lab-warn) 32%, transparent); }
    .badge-err { color: var(--lab-err); background: color-mix(in srgb, var(--lab-err) 14%, transparent); border-color: color-mix(in srgb, var(--lab-err) 34%, transparent); }
    .badge-muted { color: var(--lab-muted); background: var(--lab-surface-2); border-color: var(--lab-border); }
    .badge-info { color: var(--lab-accent); background: color-mix(in srgb, var(--lab-accent) 13%, transparent); border-color: color-mix(in srgb, var(--lab-accent) 30%, transparent); }
    .cases-list {
      padding: 10px 14px 28px;
      display: flex;
      flex-direction: column;
      gap: 14px;
    }
    .case-card {
      background: var(--lab-surface);
      border: 1px solid var(--lab-border);
      border-radius: 10px;
      overflow: hidden;
    }
    .case-card.has-err { border-color: color-mix(in srgb, var(--lab-err) 45%, var(--lab-border)); }
    .case-head {
      padding: 9px 12px;
      border-bottom: 1px solid var(--lab-border);
      background: var(--lab-surface-2);
      display: flex;
      flex-direction: column;
      gap: 4px;
    }
    .case-head-top {
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      gap: 6px;
    }
    .case-title { font-weight: 600; font-size: 13px; margin-right: auto; }
    .case-desc { font-size: 11.5px; color: var(--lab-muted); }
    .case-body {
      padding: 12px;
      display: grid;
      gap: 14px;
      grid-template-columns: repeat(var(--cols, 1), minmax(0, 1fr));
    }
    .case-body.stacked { grid-template-columns: 1fr; }
    .variant-pane {
      min-width: 0;
      display: flex;
      flex-direction: column;
      gap: 6px;
    }
    .variant-meta {
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      gap: 5px;
      font-size: 11px;
    }
    .variant-meta .badge-err { white-space: normal; }
    .variant-label { font-weight: 650; font-size: 12px; }
    .col-chips {
      display: flex;
      flex-wrap: wrap;
      gap: 4px;
    }
    .stage-scroll {
      overflow-x: auto;
      padding: 10px;
      border-radius: 8px;
      border: 1px dashed var(--lab-border-strong);
      background: var(--lab-bg);
    }
    .stage-frame {
      flex: 0 0 auto;
      position: relative;
    }
    .empty-msg {
      padding: 32px;
      text-align: center;
      color: var(--lab-muted);
    }
    #natural-probe {
      position: fixed;
      top: -99999px;
      left: -99999px;
      width: 20000px;
      visibility: hidden;
      pointer-events: none;
    }
  `);
}

function buildRuntimeClientScript() {
  // Client script runs inside the self-contained HTML report with zero external deps and no eval.
  const raw = `
(function () {
  "use strict";
  const DATA = window.__LAB_DATA__;
  const ASSETS = window.__LAB_ASSETS__;
  for (const key of Object.keys(ASSETS)) {
    ASSETS[key] = ASSETS[key].map(i => window.__LAB_CSS__[i]).join("}");
  }
  const DESKTOP_FACTORIES = window.__DESKTOP_FACTORIES__;
  const IOS_FACTORIES = window.__IOS_FACTORIES__;

  const state = {
    platform: DATA.defaultPlatform,
    viewport: DATA.defaultViewport,
    theme: "dark",
    layout: "auto",
    cardMode: false,
    filter: "all",
  };

  function toIosHtml(desktopHtml) {
    return desktopHtml
      .replace(/<div class="table-block"[^>]*>/g, '<div class="table-block">')
      .replace(/ data-col-label="[^"]*"/g, "");
  }

  const desktopModules = {};
  function getDesktopModule(hash) {
    if (!desktopModules[hash]) desktopModules[hash] = DESKTOP_FACTORIES[hash]();
    return desktopModules[hash];
  }

  function createIosHarness(contentEl, caseMap) {
    const fakeWindow = {
      // These static cases are already rendered and contain single-line column titles.
      AHMarkdownHtml: { install() {}, columnLabel: th => th.textContent },
      markdownit: function () {
        const noop = function () { return ""; };
        return {
          renderer: { rules: { fence: noop, code_block: noop, image: noop } },
          // The production renderer wraps this method at startup. Cases arrive pre-rendered.
          validateLink: function () { return true; },
          utils: { escapeHtml: function (s) { return String(s); } },
          render: function (key, env) {
            const entry = caseMap[key];
            if (env && env.tables && entry) {
              env.tables.push({ markdown: entry.title || key, lines: [0, entry.lineCount] });
            }
            return entry ? toIosHtml(entry.desktopHtml) : "";
          },
        };
      },
      webkit: { messageHandlers: {} },
      getComputedStyle: function (el, pseudo) { return window.getComputedStyle(el, pseudo); },
      ResizeObserver: window.ResizeObserver,
      requestAnimationFrame: window.requestAnimationFrame.bind(window),
      cancelAnimationFrame: window.cancelAnimationFrame.bind(window),
      addEventListener: function () {},
      matchMedia: function () { return { matches: state.theme === "dark", addEventListener: function () {} }; },
      scrollX: 0,
      scrollY: 0,
      scrollTo: function () {},
      AH: null,
    };
    const fakeDocument = {
      getElementById: function (id) { return id === "content" ? contentEl : null; },
      createElement: function (tag) { return document.createElement(tag); },
      createElementNS: function (ns, tag) { return document.createElementNS(ns, tag); },
      addEventListener: function () {},
      head: { appendChild: function () {} },
    };
    return { fakeWindow, fakeDocument };
  }

  const caseById = {};
  for (const c of DATA.cases) caseById[c.id] = c;

  function stageCss(variant, platform) {
    const base = platform === "ios" ? variant.iosCssHash : variant.desktopCssHash;
    return ASSETS[base] + ASSETS[variant.iconsCssHash] + (platform === "attachment" ? ASSETS[variant.attachmentCssHash] : "");
  }

  // The attachment and message renderers share the same enhanced table markup.
  function mountDesktopStage(shadow, platform, theme, html) {
    const stage = document.createElement("div");
    stage.className = "desktop-stage inbox-workspace theme-" + theme;
    stage.innerHTML = platform === "attachment"
      ? '<aside class="attachment-preview"><div class="attachment-preview-body"><article class="markdown-body attachment-preview-markdown">' + html + '</article></div></aside>'
      : '<div class="content"><div class="markdown-body">' + html + '</div></div>';
    shadow.appendChild(stage);
    return stage.querySelector(".markdown-body");
  }

  // Measure true uncapped single-line column widths once per (platform, case) in a hidden shadow host.
  const naturalWidthCache = Object.fromEntries(DATA.platforms.map(p => [p, {}]));
  const probeHost = document.getElementById("natural-probe");

  function measureNaturalColWidths(platform, caseItem) {
    if (naturalWidthCache[platform][caseItem.id]) return naturalWidthCache[platform][caseItem.id];
    const refVariant = DATA.variants[DATA.variants.length - 1];
    const css = stageCss(refVariant, platform);
    const box = document.createElement("div");
    box.className = "theme-dark";
    probeHost.appendChild(box);
    const shadow = box.attachShadow({ mode: "open" });
    const style = document.createElement("style");
    style.textContent = css + "\\n.table-block table{width:max-content!important;min-width:0!important;} .table-block th,.table-block td{max-width:none!important;min-width:0!important;white-space:nowrap!important;}";
    shadow.appendChild(style);
    if (platform === "ios") {
      const wrap = document.createElement("div");
      wrap.className = "ios-body";
      wrap.innerHTML = '<div id="content" class="markdown-body">' + toIosHtml(caseItem.desktopHtml) + "</div>";
      shadow.appendChild(wrap);
    } else {
      mountDesktopStage(shadow, platform, "dark", caseItem.desktopHtml);
    }
    const table = shadow.querySelector("table");
    const widths = table && table.rows[0]
      ? Array.from(table.rows[0].cells, function (c) { return Math.round(c.getBoundingClientRect().width * 10) / 10; })
      : [];
    box.remove();
    naturalWidthCache[platform][caseItem.id] = widths;
    return widths;
  }

  function translateDesktop(key, values) {
    if (key === "common.wideBlock.tableSize") return values.cols + " × " + values.rows;
    return key.split(".").pop() || key;
  }

  function measureAttachmentEdges(table) {
    const edges = [];
    for (const row of table.querySelectorAll("thead tr:first-child, tbody tr:first-child")) {
      const left = getComputedStyle(row.firstElementChild);
      const right = getComputedStyle(row.lastElementChild);
      const cell = row.firstElementChild.localName;
      edges.push(
        { cell, side: "left", border: parseFloat(left.borderLeftWidth), padding: parseFloat(left.paddingLeft) },
        { cell, side: "right", border: parseFloat(right.borderRightWidth), padding: parseFloat(right.paddingRight) },
      );
    }
    return edges;
  }

  function detectAnomalies(metrics, naturalWidths, platform) {
    const alerts = [];
    if (metrics.card) return alerts;
    const flush = metrics.edges.filter(edge => edge.border > 0 && edge.padding === 0);
    if (flush.length) {
      alerts.push({
        level: "err",
        code: "EDGE_NO_PADDING",
        text: "Border without padding · " + flush.map(edge => edge.cell + " " + edge.side).join(", "),
      });
    }
    const cellCap = platform === "ios" ? 272 : 240;
    const cols = metrics.colWidths;
    const maxCol = cols.length ? Math.max.apply(null, cols) : 0;
    const anyWrapping = cols.some(function (w, i) { return (naturalWidths[i] || 0) > w + 12; });

    if (metrics.overflow && !metrics.hasBar) {
      alerts.push({ level: "err", code: "OVERFLOW_NO_BAR", text: "Overflow without .blk-bar" });
    }
    if (!metrics.overflow && metrics.tableWidth < metrics.containerWidth - 2 && anyWrapping) {
      alerts.push({
        level: "warn",
        code: "UNDERFILLED",
        text: "Underfilled " + Math.round(metrics.tableWidth) + "px/" + metrics.containerWidth + "px",
      });
    }
    if (!metrics.overflow && cols.length >= 2) {
      for (let i = 0; i < cols.length; i++) {
        const w = cols[i];
        const nat = naturalWidths[i] || 0;
        if (w < 92 && nat >= 160 && nat / Math.max(w, 1) >= 2.2 && maxCol >= w * 2.4) {
          alerts.push({
            level: "err",
            code: "CRUSHED_COL",
            col: i,
            text: "Crushed C" + (i + 1) + ": " + Math.round(w) + "px (nat " + Math.round(nat) + "px)",
          });
        } else if (
          nat > 0 &&
          nat < cellCap - 1 &&
          anyWrapping &&
          w > Math.max(nat * 1.35, nat + 45)
        ) {
          alerts.push({
            level: "warn",
            code: "BLOATED_SHORT_COL",
            col: i,
            text: "Bloated C" + (i + 1) + ": " + Math.round(w) + "px (nat " + Math.round(nat) + "px)",
          });
        }
      }
    }
    return alerts;
  }

  function mountVariantInstance(stageEl, variant, caseItem, platform, viewport, theme, cardMode) {
    stageEl.innerHTML = "";
    const host = document.createElement("div");
    host.className = theme === "dark" ? "theme-dark" : "theme-light";
    host.style.width = viewport + "px";
    stageEl.appendChild(host);

    const shadow = host.attachShadow({ mode: "open" });
    const style = document.createElement("style");
    style.textContent = stageCss(variant, platform);
    shadow.appendChild(style);

    let cleanup = function () {};
    let block = null;
    let table = null;
    let scroll = null;

    if (platform !== "ios") {
      const body = mountDesktopStage(shadow, platform, theme, caseItem.desktopHtml);
      const mod = getDesktopModule(variant.desktopJsHash);
      cleanup = mod.enhanceWideBlocks(body, { t: translateDesktop });
      block = body.querySelector(".table-block");
      table = body.querySelector("table");
      scroll = body.querySelector(".table-scroll");
      if (cardMode && block && !block.classList.contains("is-card")) {
        const cardBtn = block.querySelector(".blk-bar [aria-pressed]");
        if (cardBtn) cardBtn.click();
        else {
          block.classList.add("is-card");
          if (mod.inlineWideBlocks && mod.inlineWideBlocks.clearTableFitLayout && table) {
            mod.inlineWideBlocks.clearTableFitLayout(block, table);
          }
        }
      }
    } else {
      const iosBody = document.createElement("div");
      iosBody.className = "ios-body";
      const contentEl = document.createElement("div");
      contentEl.id = "content";
      contentEl.className = "markdown-body";
      iosBody.appendChild(contentEl);
      shadow.appendChild(iosBody);
      const { fakeWindow, fakeDocument } = createIosHarness(contentEl, caseById);
      IOS_FACTORIES[variant.iosJsHash](fakeWindow, fakeDocument);
      if (fakeWindow.AH && typeof fakeWindow.AH.render === "function") {
        fakeWindow.AH.render(caseItem.id, { strings: { tableSize: "%lld × %lld" } });
      }
      block = contentEl.querySelector(".table-block");
      table = contentEl.querySelector("table");
      scroll = contentEl.querySelector(".table-scroll");
      if (cardMode && block && !block.classList.contains("is-card")) {
        const cardBtn = block.querySelector(".blk-bar [aria-pressed]");
        if (cardBtn) cardBtn.click();
        else block.classList.add("is-card");
      }
      cleanup = function () {
        if (fakeWindow.AH && typeof fakeWindow.AH.reset === "function") fakeWindow.AH.reset();
      };
    }

    const colgroup = table ? table.querySelector("colgroup[data-ah-table-cols]") : null;
    const fitCols = colgroup
      ? Array.from(colgroup.querySelectorAll("col"), function (c) { return c.style.width || "auto"; })
      : null;
    const colWidths = table && table.rows[0]
      ? Array.from(table.rows[0].cells, function (c) { return Math.round(c.getBoundingClientRect().width * 10) / 10; })
      : [];
    const tableRect = table ? table.getBoundingClientRect() : { width: 0, height: 0 };
    const blockRect = block ? block.getBoundingClientRect() : { width: 0, height: 0 };
    const scrollW = scroll ? scroll.scrollWidth : 0;
    const clientW = scroll ? scroll.clientWidth : viewport;
    const overflow = !!(block && !block.classList.contains("is-card") && scrollW > clientW + 1);
    const fits = !!(block && block.classList.contains("is-fit-table"));
    const sticky = !!(block && block.classList.contains("has-sticky-col"));
    const hasBar = !!(block && block.classList.contains("has-bar"));
    const card = !!(block && block.classList.contains("is-card"));
    const naturalWidths = measureNaturalColWidths(platform, caseItem);

    const metrics = {
      variantId: variant.id,
      variantLabel: variant.label,
      caseId: caseItem.id,
      platform: platform,
      viewport: viewport,
      containerWidth: clientW || viewport,
      tableWidth: Math.round(tableRect.width * 10) / 10,
      tableHeight: Math.round(tableRect.height * 10) / 10,
      blockHeight: Math.round(blockRect.height * 10) / 10,
      scrollWidth: scrollW,
      overflow: overflow,
      fits: fits,
      sticky: sticky,
      hasBar: hasBar,
      card: card,
      fitCols: fitCols,
      colWidths: colWidths,
      edges: platform === "attachment" && table && !card ? measureAttachmentEdges(table) : [],
      naturalColWidths: naturalWidths,
    };
    metrics.anomalies = detectAnomalies(metrics, naturalWidths, platform);
    return { metrics, cleanup };
  }

  function applyCrossCaseCliffChecks(recordsByVariantAndCase) {
    const pairs = {};
    for (const c of DATA.cases) {
      if (!c.pairId) continue;
      if (!pairs[c.pairId]) pairs[c.pairId] = {};
      pairs[c.pairId][c.pairRole] = c.id;
    }
    for (const pairId of Object.keys(pairs)) {
      const belowId = pairs[pairId].below;
      const aboveId = pairs[pairId].above;
      if (!belowId || !aboveId) continue;
      for (const variant of DATA.variants) {
        const below = recordsByVariantAndCase[variant.id + "::" + belowId];
        const above = recordsByVariantAndCase[variant.id + "::" + aboveId];
        if (!below || !above || below.card || above.card) continue;
        if (below.overflow || above.overflow) continue;
        const wBelow = below.colWidths[0] || 0;
        const wAbove = above.colWidths[0] || 0;
        if (wBelow > 0 && wAbove < wBelow * 0.7) {
          const dropPct = Math.round(((wBelow - wAbove) / wBelow) * 100);
          above.anomalies.push({
            level: "err",
            code: "BOUNDARY_CLIFF",
            text: "Cliff -" + dropPct + "% vs below-cap (" + Math.round(wBelow) + "px -> " + Math.round(wAbove) + "px)",
          });
        }
      }
    }
  }

  let activeCleanups = [];
  function clearCleanups() {
    for (const fn of activeCleanups) {
      try { fn(); } catch (_) {}
    }
    activeCleanups = [];
  }

  function colWidthsChanged(a, b) {
    if (!a || !b || a.length !== b.length) return true;
    for (let i = 0; i < a.length; i++) {
      if (Math.abs(a[i] - b[i]) > 1.5) return true;
    }
    return false;
  }

  function modeBadge(m) {
    if (m.card) return '<span class="badge badge-info">card</span>';
    if (m.overflow) return '<span class="badge badge-muted">overflow' + (m.sticky ? " + sticky" : "") + "</span>";
    if (m.fits && m.fitCols) return '<span class="badge badge-info">fit + colgroup</span>';
    if (m.fits) return '<span class="badge badge-muted">fit auto</span>';
    return '<span class="badge badge-muted">default</span>';
  }

  function esc(s) {
    return String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
  }

  function renderAll() {
    clearCleanups();
    document.documentElement.classList.toggle("lab-light", state.theme === "light");

    const casesRoot = document.getElementById("cases-root");
    const summaryRoot = document.getElementById("summary-root");
    casesRoot.innerHTML = "";
    summaryRoot.innerHTML = "";

    const recordsByVariantAndCase = {};
    const cardEls = [];

    for (const caseItem of DATA.cases) {
      const card = document.createElement("section");
      card.className = "case-card";
      card.dataset.caseId = caseItem.id;

      const head = document.createElement("div");
      head.className = "case-head";
      head.innerHTML =
        '<div class="case-head-top">' +
          '<span class="case-title">' + esc(caseItem.title) + "</span>" +
          '<span class="badge badge-muted">' + esc(caseItem.historyRef) + "</span>" +
          '<span class="badge badge-muted">' + esc(caseItem.category) + "</span>" +
        "</div>" +
        (caseItem.description ? '<div class="case-desc">' + esc(caseItem.description) + "</div>" : "") +
        (caseItem.expectedBehavior ? '<div class="case-desc"><strong>Expected:</strong> ' + esc(caseItem.expectedBehavior) + "</div>" : "");
      card.appendChild(head);

      const body = document.createElement("div");
      const effectiveStacked =
        DATA.variants.length === 1 ||
        state.layout === "stacked" ||
        (state.layout === "auto" && window.innerWidth < (state.viewport + 48) * DATA.variants.length + 40);
      body.className = "case-body" + (effectiveStacked ? " stacked" : "");
      body.style.setProperty("--cols", String(DATA.variants.length));
      card.appendChild(body);

      const variantPanes = [];
      for (const variant of DATA.variants) {
        const pane = document.createElement("div");
        pane.className = "variant-pane";
        const meta = document.createElement("div");
        meta.className = "variant-meta";
        const chips = document.createElement("div");
        chips.className = "col-chips";
        const scroller = document.createElement("div");
        scroller.className = "stage-scroll";
        const frame = document.createElement("div");
        frame.className = "stage-frame";
        frame.style.width = state.viewport + "px";
        scroller.appendChild(frame);
        pane.appendChild(meta);
        pane.appendChild(chips);
        pane.appendChild(scroller);
        body.appendChild(pane);
        variantPanes.push({ variant, meta, chips, frame });
      }
      casesRoot.appendChild(card);

      for (const vp of variantPanes) {
        const { metrics, cleanup } = mountVariantInstance(
          vp.frame,
          vp.variant,
          caseItem,
          state.platform,
          state.viewport,
          state.theme,
          state.cardMode,
        );
        activeCleanups.push(cleanup);
        recordsByVariantAndCase[vp.variant.id + "::" + caseItem.id] = metrics;
        vp.metrics = metrics;
      }
      cardEls.push({ card, caseItem, variantPanes });
    }

    applyCrossCaseCliffChecks(recordsByVariantAndCase);

    // Populate metrics & badges and apply active filter.
    const variantTotals = {};
    for (const v of DATA.variants) variantTotals[v.id] = { err: 0, warn: 0, ok: 0, totalHeight: 0 };

    let visibleCount = 0;
    for (const entry of cardEls) {
      const baseMetrics = entry.variantPanes[0].metrics;
      let anyChanged = false;
      let anyAlert = false;
      let anyErr = false;

      for (let vi = 0; vi < entry.variantPanes.length; vi++) {
        const vp = entry.variantPanes[vi];
        const m = vp.metrics;
        const errs = m.anomalies.filter(function (a) { return a.level === "err"; });
        const warns = m.anomalies.filter(function (a) { return a.level === "warn"; });
        variantTotals[vp.variant.id].err += errs.length;
        variantTotals[vp.variant.id].warn += warns.length;
        variantTotals[vp.variant.id].totalHeight += m.tableHeight;
        if (!errs.length && !warns.length) variantTotals[vp.variant.id].ok += 1;

        if (errs.length) anyErr = true;
        if (errs.length || warns.length) anyAlert = true;
        if (vi > 0 && (
          colWidthsChanged(baseMetrics.colWidths, m.colWidths) ||
          baseMetrics.fits !== m.fits ||
          baseMetrics.overflow !== m.overflow ||
          JSON.stringify(baseMetrics.edges) !== JSON.stringify(m.edges)
        )) {
          anyChanged = true;
        }

        let deltaHtml = "";
        if (vi > 0 && baseMetrics.tableHeight > 0) {
          const pct = Math.round(((m.tableHeight - baseMetrics.tableHeight) / baseMetrics.tableHeight) * 100);
          if (Math.abs(pct) >= 2) {
            const cls = pct < 0 ? "badge-ok" : "badge-muted";
            deltaHtml = '<span class="badge ' + cls + '">H ' + (pct > 0 ? "+" : "") + pct + "%</span>";
          }
        }
        const statusHtml = errs.length
          ? errs.map(function (a) { return '<span class="badge badge-err">' + esc(a.text) + "</span>"; }).join("")
          : warns.length
            ? warns.map(function (a) { return '<span class="badge badge-warn">' + esc(a.text) + "</span>"; }).join("")
            : '<span class="badge badge-ok">OK</span>';

        vp.meta.innerHTML =
          '<span class="variant-label">' + esc(vp.variant.label) + "</span>" +
          modeBadge(m) +
          '<span class="badge badge-muted">W ' + Math.round(m.tableWidth) + "/" + m.containerWidth + "px · H " + Math.round(m.tableHeight) + "px</span>" +
          deltaHtml +
          statusHtml;

        const totalColW = m.colWidths.reduce(function (acc, w) { return acc + w; }, 0) || 1;
        vp.chips.innerHTML = m.colWidths.map(function (w, idx) {
          const pct = Math.round((w / totalColW) * 100);
          const nat = Math.round(m.naturalColWidths[idx] || 0);
          const cg = m.fitCols ? " · col:" + m.fitCols[idx] : "";
          const alertForCol = m.anomalies.find(function (a) { return a.col === idx; });
          const cls = alertForCol ? (alertForCol.level === "err" ? "badge-err" : "badge-warn") : "badge-muted";
          let colDelta = "";
          if (vi > 0 && baseMetrics.colWidths[idx] !== undefined) {
            const d = Math.round(w - baseMetrics.colWidths[idx]);
            if (Math.abs(d) >= 2) colDelta = " (" + (d > 0 ? "+" : "") + d + ")";
          }
          return '<span class="badge ' + cls + '">C' + (idx + 1) + ": " + Math.round(w) + "px" + colDelta + " (" + pct + "%, nat " + nat + cg + ")</span>";
        }).join("");
      }

      if (anyErr) entry.card.classList.add("has-err");

      let visible = true;
      if (state.filter === "changed") visible = anyChanged;
      else if (state.filter === "alerts") visible = anyAlert;
      else if (state.filter === "bad-case") visible = entry.caseItem.category === "bad-case";
      entry.card.style.display = visible ? "" : "none";
      if (visible) visibleCount += 1;
    }

    if (visibleCount === 0) {
      casesRoot.innerHTML = '<div class="empty-msg">No cases match the active filter at ' + state.viewport + "px (" + state.platform + ").</div>";
    }

    const baseTotalH = variantTotals[DATA.variants[0].id].totalHeight || 1;
    summaryRoot.innerHTML = DATA.variants.map(function (v, idx) {
      const t = variantTotals[v.id];
      const hPct = idx > 0 ? Math.round(((t.totalHeight - baseTotalH) / baseTotalH) * 100) : 0;
      const hDiff = idx > 0 && Math.abs(hPct) >= 1 ? '<span class="badge ' + (hPct < 0 ? "badge-ok" : "badge-muted") + '">ΣH ' + (hPct > 0 ? "+" : "") + hPct + "%</span>" : "";
      return (
        '<div class="summary-card">' +
          '<span class="summary-name">' + esc(v.label) + "</span>" +
          '<span class="summary-stats">' +
            '<span class="badge ' + (t.err ? "badge-err" : "badge-ok") + '">ERR ' + t.err + "</span>" +
            '<span class="badge ' + (t.warn ? "badge-warn" : "badge-muted") + '">WARN ' + t.warn + "</span>" +
            '<span class="badge badge-ok">OK ' + t.ok + "/" + DATA.cases.length + "</span>" +
            hDiff +
          "</span>" +
        "</div>"
      );
    }).join("");

    syncControls();
    return recordsByVariantAndCase;
  }

  function syncControls() {
    document.querySelectorAll("[data-platform]").forEach(function (btn) {
      btn.classList.toggle("active", btn.dataset.platform === state.platform);
    });
    document.querySelectorAll("[data-viewport]").forEach(function (btn) {
      btn.classList.toggle("active", Number(btn.dataset.viewport) === state.viewport);
    });
    document.querySelectorAll("[data-filter]").forEach(function (btn) {
      btn.classList.toggle("active", btn.dataset.filter === state.filter);
    });
    const slider = document.getElementById("vp-slider");
    const sliderVal = document.getElementById("vp-slider-val");
    if (slider) slider.value = String(state.viewport);
    if (sliderVal) sliderVal.textContent = state.viewport + "px";
    const cardBtn = document.getElementById("btn-card");
    if (cardBtn) cardBtn.classList.toggle("active", state.cardMode);
    const layoutBtn = document.getElementById("btn-layout");
    if (layoutBtn) {
      layoutBtn.classList.toggle("active", state.layout !== "auto");
      layoutBtn.textContent = state.layout === "auto" ? "Layout: Auto" : state.layout === "stacked" ? "Layout: Stacked" : "Layout: Side-by-Side";
    }
    const themeBtn = document.getElementById("btn-theme");
    if (themeBtn) themeBtn.textContent = state.theme === "dark" ? "Dark" : "Light";
  }

  function bindControls() {
    document.querySelectorAll("[data-platform]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        state.platform = btn.dataset.platform;
        renderAll();
      });
    });
    document.querySelectorAll("[data-viewport]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        state.viewport = Number(btn.dataset.viewport);
        renderAll();
      });
    });
    document.querySelectorAll("[data-filter]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        state.filter = btn.dataset.filter;
        renderAll();
      });
    });
    const slider = document.getElementById("vp-slider");
    if (slider) {
      slider.addEventListener("input", function () {
        state.viewport = Number(slider.value);
        renderAll();
      });
    }
    const cardBtn = document.getElementById("btn-card");
    if (cardBtn) {
      cardBtn.addEventListener("click", function () {
        state.cardMode = !state.cardMode;
        renderAll();
      });
    }
    const layoutBtn = document.getElementById("btn-layout");
    if (layoutBtn) {
      layoutBtn.addEventListener("click", function () {
        state.layout = state.layout === "auto" ? "side-by-side" : state.layout === "side-by-side" ? "stacked" : "auto";
        renderAll();
      });
    }
    let resizeTimer = 0;
    window.addEventListener("resize", function () {
      if (state.layout !== "auto") return;
      clearTimeout(resizeTimer);
      resizeTimer = setTimeout(renderAll, 120);
    });
    const themeBtn = document.getElementById("btn-theme");
    if (themeBtn) {
      themeBtn.addEventListener("click", function () {
        state.theme = state.theme === "dark" ? "light" : "dark";
        renderAll();
      });
    }
  }

  window.__TABLE_LAB__ = {
    configure: function (opts) {
      if (opts && opts.platform) state.platform = opts.platform;
      if (opts && opts.viewport) state.viewport = Number(opts.viewport);
      if (opts && opts.theme) state.theme = opts.theme;
      if (opts && opts.filter) state.filter = opts.filter;
      if (opts && opts.layout) state.layout = opts.layout;
      if (opts && typeof opts.cardMode === "boolean") state.cardMode = opts.cardMode;
      renderAll();
      return { ok: true, height: Math.ceil(document.documentElement.scrollHeight) };
    },
    evaluateAll: function (platforms, viewports) {
      const saved = { ...state };
      const targetPlatforms = platforms && platforms.length ? platforms : DATA.platforms;
      const targetViewports = viewports && viewports.length ? viewports : DATA.viewports.map(function (v) { return v.width; });
      const results = [];
      state.filter = "all";
      state.cardMode = false;
      for (const p of targetPlatforms) {
        for (const vp of targetViewports) {
          state.platform = p;
          state.viewport = vp;
          const map = renderAll();
          for (const key of Object.keys(map)) results.push(map[key]);
        }
      }
      Object.assign(state, saved);
      renderAll();
      return {
        variants: DATA.variants.map(function (v) { return { id: v.id, label: v.label, source: v.source }; }),
        cases: DATA.cases.map(function (c) { return { id: c.id, title: c.title, historyRef: c.historyRef, category: c.category }; }),
        platforms: targetPlatforms,
        viewports: targetViewports,
        results: results,
      };
    },
  };

  bindControls();
  renderAll();
})();
`;
  return minifyJs("table-lab-runtime.js", raw);
}

/**
 * Assemble the complete self-contained HTML lab report with content-addressed asset deduplication.
 */
export function buildLabHtml({
  cases,
  variants,
  viewports = PRESET_VIEWPORTS,
  defaultPlatform = "desktop",
  defaultViewport = 613,
  generatedAt = new Date().toISOString(),
}) {
  const preRendered = preRenderCases(cases);
  const cssAssets = {};
  const desktopFactories = {};
  const iosFactories = {};

  const variantDescriptors = variants.map((v) => {
    const desktopCssHash = `dc_${sha12(v.desktopCss)}`;
    const attachmentCssHash = `ac_${sha12(v.attachmentCss)}`;
    const iconsCssHash = "icons_" + sha12(v.iconsCss);
    const iosCssHash = `ic_${sha12(v.iosCss)}`;
    const desktopJsHash = `dj_${sha12(v.desktopJs)}`;
    const iosJsHash = `ij_${sha12(v.iosJs)}`;
    cssAssets[desktopCssHash] = v.desktopCss;
    cssAssets[attachmentCssHash] = v.attachmentCss;
    cssAssets[iosCssHash] = v.iosCss;
    cssAssets[iconsCssHash] = v.iconsCss;
    desktopFactories[desktopJsHash] = v.desktopJs;
    iosFactories[iosJsHash] = v.iosJs;
    return {
      id: v.id,
      label: v.label,
      source: v.source,
      desktopCssHash,
      attachmentCssHash,
      iconsCssHash,
      iosCssHash,
      desktopJsHash,
      iosJsHash,
    };
  });

  // A small edit can change every stylesheet hash. Share unchanged fragments across variants
  // to keep the full before/after report below the offline preview limit.
  const cssParts = new Map();
  for (const [key, css] of Object.entries(cssAssets)) {
    cssAssets[key] = css.split("}").map(part => {
      if (!cssParts.has(part)) cssParts.set(part, cssParts.size);
      return cssParts.get(part);
    });
  }

  const labData = {
    generatedAt,
    platforms: PLATFORMS,
    defaultPlatform,
    defaultViewport,
    viewports,
    variants: variantDescriptors,
    cases: preRendered.map((c) => ({
      id: c.id,
      title: c.title,
      historyRef: c.historyRef || "",
      category: c.category || "edge",
      pairId: c.pairId || null,
      pairRole: c.pairRole || null,
      description: c.description || "",
      expectedBehavior: c.expectedBehavior || "",
      desktopHtml: c.desktopHtml,
      lineCount: c.lineCount,
    })),
  };

  const desktopFactoryDecls = Object.entries(desktopFactories)
    .map(([hash, body]) => `window.__DESKTOP_FACTORIES__[${JSON.stringify(hash)}]=function(){${safeInlineScript(body)}};`)
    .join("\n");

  const iosFactoryDecls = Object.entries(iosFactories)
    .map(([hash, body]) => `window.__IOS_FACTORIES__[${JSON.stringify(hash)}]=function(window,document){${safeInlineScript(body)}};`)
    .join("\n");

  const viewportButtons = viewports
    .map((vp) => `<button type="button" data-viewport="${vp.width}" title="${vp.hint}">${vp.label}</button>`)
    .join("");

  const hasDiff = variants.length > 1;
  const subtitle = hasDiff
    ? variants.map((v) => v.label).join(" vs ")
    : variants[0]?.label || "";

  const html = `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>AskHuman Table Layout Lab</title>
<style>${buildReportUiStyles()}</style>
</head>
<body>
<header class="lab-header">
  <div class="lab-row">
    <div class="lab-title">Table Layout Lab <span class="lab-sub">${subtitle.replace(/</g, "&lt;")}</span></div>
    <div class="seg" role="group" aria-label="Platform">
      <button type="button" data-platform="desktop">Desktop</button>
      <button type="button" data-platform="attachment">附件预览</button>
      <button type="button" data-platform="ios">iOS WebMarkdown</button>
    </div>
    <div class="seg" role="group" aria-label="Filter">
      <button type="button" data-filter="all">All (${preRendered.length})</button>
      ${hasDiff ? '<button type="button" data-filter="changed">Changed</button>' : ""}
      <button type="button" data-filter="alerts">Alerts</button>
      <button type="button" data-filter="bad-case">Bad Cases</button>
    </div>
    ${hasDiff ? '<button type="button" id="btn-layout" class="pill-btn">Side-by-Side</button>' : ""}
    <button type="button" id="btn-card" class="pill-btn">Card Mode</button>
    <button type="button" id="btn-theme" class="pill-btn">Dark</button>
  </div>
  <div class="lab-row">
    <div class="seg" role="group" aria-label="Viewport presets">${viewportButtons}</div>
    <label class="slider-wrap">
      Width
      <input id="vp-slider" type="range" min="320" max="1040" step="1" value="${defaultViewport}">
      <span id="vp-slider-val" class="slider-val">${defaultViewport}px</span>
    </label>
  </div>
</header>
<div id="summary-root" class="summary-strip"></div>
<main id="cases-root" class="cases-list"></main>
<div id="natural-probe" aria-hidden="true"></div>
<script>
window.__LAB_DATA__=${safeJsonForScript(labData)};
window.__LAB_CSS__=${safeJsonForScript([...cssParts.keys()])};
window.__LAB_ASSETS__=${safeJsonForScript(cssAssets)};
window.__DESKTOP_FACTORIES__={};
window.__IOS_FACTORIES__={};
${desktopFactoryDecls}
${iosFactoryDecls}
${safeInlineScript(buildRuntimeClientScript())}
</script>
</body>
</html>
`;

  const byteLength = Buffer.byteLength(html, "utf8");
  return {
    html,
    byteLength,
    withinSandboxLimit: byteLength <= HTML_SANDBOX_MAX_BYTES,
  };
}

/**
 * Compile (cached by SHA-256) and invoke the macOS native WKWebView runner
 * to measure real WebKit metrics and/or capture a PNG screenshot.
 */
export function runMacWkWebViewRunner({ htmlPath, platforms, viewports, pageZoom, screenshotPath, screenshotPlatform, screenshotViewport }) {
  if (process.platform !== "darwin") {
    throw new Error("Real WKWebView CLI verification is only supported on macOS (darwin).");
  }
  const swiftSrcPath = path.join(HERE, "table-layout-lab-wkwebview.swift");
  const swiftSrc = readFileSync(swiftSrcPath, "utf8");
  const binHash = sha12(swiftSrc);
  const binDir = path.join(os.tmpdir(), "askhuman-table-lab-bin");
  mkdirSync(binDir, { recursive: true });
  const binPath = path.join(binDir, `wkwebview-runner-${binHash}`);
  if (!existsSync(binPath)) {
    execFileSync("xcrun", ["swiftc", "-O", "-parse-as-library", swiftSrcPath, "-o", binPath], {
      stdio: ["ignore", "pipe", "inherit"],
    });
  }

  const args = ["--html", path.resolve(htmlPath)];
  if (pageZoom !== undefined) args.push("--page-zoom", String(pageZoom));
  if (platforms?.length) args.push("--platforms", platforms.join(","));
  if (viewports?.length) args.push("--viewports", viewports.join(","));
  if (screenshotPath) {
    args.push("--screenshot", path.resolve(screenshotPath));
    if (screenshotPlatform) args.push("--screenshot-platform", screenshotPlatform);
    if (screenshotViewport) args.push("--screenshot-viewport", String(screenshotViewport));
  }

  const stdout = execFileSync(binPath, args, {
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
    stdio: ["ignore", "pipe", "inherit"],
  });
  return JSON.parse(stdout);
}

/**
 * Format a concise human-readable terminal report from real WKWebView evaluation metrics.
 */
export function formatCheckReport(evalResult) {
  const { variants, cases, platforms, viewports, results } = evalResult;
  const byKey = new Map();
  for (const r of results) {
    byKey.set(`${r.platform}::${r.viewport}::${r.variantId}::${r.caseId}`, r);
  }

  const lines = [];
  lines.push("=== Table Layout Lab · Real macOS WKWebView Report ===");
  lines.push(`Variants: ${variants.map((v) => v.label).join("  |  ")}`);
  lines.push(`Matrix:   ${platforms.join(", ")} × [${viewports.join(", ")}]px × ${cases.length} cases`);
  lines.push("");

  // Per-variant summary across all platforms & viewports.
  for (const v of variants) {
    let errCount = 0;
    let warnCount = 0;
    let total = 0;
    for (const r of results) {
      if (r.variantId !== v.id) continue;
      total += 1;
      for (const a of r.anomalies || []) {
        if (a.level === "err") errCount += 1;
        else warnCount += 1;
      }
    }
    lines.push(`  [${v.label}]  ERR: ${errCount}  |  WARN: ${warnCount}  (${total} renders)`);
  }

  // Highlight key diffs and every anomaly per platform.
  for (const platform of platforms) {
    lines.push("");
    lines.push(`--- Platform: ${platform.toUpperCase()} ---`);
    for (const vp of viewports) {
      const vpRows = [];
      for (const c of cases) {
        const variantRows = variants.map((v) => byKey.get(`${platform}::${vp}::${v.id}::${c.id}`)).filter(Boolean);
        if (!variantRows.length) continue;
        const base = variantRows[0];
        const anyAnomaly = variantRows.some((r) => (r.anomalies || []).length > 0);
        const anyDiff = variantRows.slice(1).some((r) => {
          if (JSON.stringify(r.edges) !== JSON.stringify(base.edges)) return true;
          if (r.colWidths.length !== base.colWidths.length) return true;
          return r.colWidths.some((w, i) => Math.abs(w - base.colWidths[i]) > 1.5);
        });
        if (!anyAnomaly && !anyDiff) continue;
        const colsStr = variantRows
          .map((r) => {
            const ws = `[${r.colWidths.map((w) => Math.round(w)).join(", ")}]`;
            const flags = (r.anomalies || []).map((a) => `${a.level.toUpperCase()}:${a.code}`).join(",");
            return `${r.variantId}:${ws} H=${Math.round(r.tableHeight)}${flags ? ` !${flags}` : ""}`;
          })
          .join("  ->  ");
        vpRows.push(`    ${c.id.padEnd(32)} ${colsStr}`);
      }
      if (vpRows.length) {
        lines.push(`  @${vp}px:`);
        lines.push(...vpRows);
      } else {
        lines.push(`  @${vp}px: (all cases clean & identical across variants)`);
      }
    }
  }

  return lines.join("\n");
}

export function parseCliArgs(argv) {
  const opts = {
    out: path.join(os.tmpdir(), "askhuman-table-layout-lab.html"),
    base: "HEAD",
    noBase: false,
    label: null,
    variants: [],
    extraCaseFiles: [],
    platform: "both",
    viewport: 613,
    check: false,
    strict: false,
    jsonOut: null,
    screenshot: null,
    open: false,
    help: false,
  };

  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--help" || arg === "-h") {
      opts.help = true;
    } else if (arg === "--no-base") {
      opts.noBase = true;
    } else if (arg === "--check") {
      opts.check = true;
    } else if (arg === "--strict") {
      opts.strict = true;
    } else if (arg === "--open") {
      opts.open = true;
    } else if (arg === "--out") {
      opts.out = argv[++i];
    } else if (arg === "--base") {
      opts.base = argv[++i];
    } else if (arg === "--label") {
      opts.label = argv[++i];
    } else if (arg === "--variant") {
      const raw = argv[++i] || "";
      const eq = raw.indexOf("=");
      if (eq <= 0 || eq === raw.length - 1) {
        throw new Error(`Invalid --variant "${raw}": expected <label>=<dir>`);
      }
      opts.variants.push({ label: raw.slice(0, eq), dir: raw.slice(eq + 1) });
    } else if (arg === "--cases") {
      opts.extraCaseFiles.push(argv[++i]);
    } else if (arg === "--platform") {
      const val = argv[++i];
      if (val !== "both" && !PLATFORMS.includes(val)) {
        throw new Error(`Invalid --platform "${val}": expected both | ${PLATFORMS.join(" | ")}`);
      }
      opts.platform = val;
    } else if (arg === "--viewport") {
      const val = Number(argv[++i]);
      if (!Number.isFinite(val) || val < 240) {
        throw new Error(`Invalid --viewport "${val}"`);
      }
      opts.viewport = Math.round(val);
    } else if (arg === "--json-out") {
      opts.jsonOut = argv[++i];
    } else if (arg === "--screenshot") {
      opts.screenshot = argv[++i];
    } else if (arg === "--") {
      continue;
    } else {
      throw new Error(`Unknown option: ${arg}`);
    }
  }
  return opts;
}

function printHelp() {
  console.log([
    "AskHuman Table Layout Lab — visual showcase, Before-vs-After diff, and real WKWebView verifier.",
    "",
    "Usage:",
    "  node scripts/table-layout-lab.mjs [options]",
    "  pnpm table-lab -- [options]",
    "",
    "Options:",
    "  --out <path>                  Output self-contained HTML path",
    "  --base <git-ref>              Baseline git ref for Before-vs-After diff (default: HEAD)",
    "  --no-base                     Single-variant showcase of current working tree only",
    "  --variant <label>=<dir>       Compare an additional directory/worktree variant (repeatable)",
    "  --cases <path>                Append extra table cases from a .json or .md file (repeatable)",
    "  --platform <both|desktop|attachment|ios>  Select a view (default: both platforms, all three views)",
    "  --viewport <px>               Initial viewport width in px (default: 613)",
    "  --check                       Run real macOS WKWebView metrics & anomaly verification",
    "  --strict                      Exit non-zero if the latest variant has red alerts under --check",
    "  --json-out <path>             Write raw real-WebKit metrics JSON (requires --check)",
    "  --screenshot <path>           Capture real macOS WKWebView PNG screenshot",
    "  --open                        Open generated HTML report in browser",
  ].join("\n"));
}

function main() {
  const opts = parseCliArgs(process.argv.slice(2));
  if (opts.help) {
    printHelp();
    return;
  }

  const cases = [...BUILTIN_CASES];
  for (const extraPath of opts.extraCaseFiles) {
    cases.push(...loadExtraCases(extraPath));
  }

  const variants = [];
  if (!opts.noBase) {
    variants.push(loadVariantFromGitRef(opts.base, undefined, REPO_ROOT, "base"));
  }
  const currentLabel = opts.label || (opts.noBase ? "Current" : "Current (worktree)");
  variants.push(loadVariantFromDirectory(REPO_ROOT, currentLabel, "current"));
  opts.variants.forEach((v, idx) => {
    variants.push(loadVariantFromDirectory(v.dir, v.label, `var${idx + 1}`));
  });

  const defaultPlatform = opts.platform === "both" ? "desktop" : opts.platform;
  const built = buildLabHtml({
    cases,
    variants,
    viewports: PRESET_VIEWPORTS,
    defaultPlatform,
    defaultViewport: opts.viewport,
  });

  const outPath = path.resolve(opts.out);
  mkdirSync(path.dirname(outPath), { recursive: true });
  writeFileSync(outPath, built.html, "utf8");

  const kb = (built.byteLength / 1024).toFixed(1);
  const limitKb = (HTML_SANDBOX_MAX_BYTES / 1024).toFixed(0);
  const sandboxStatus = built.withinSandboxLimit ? "OK for AskHuman -f preview" : "EXCEEDS 256 KB sandbox limit";
  console.log(`Generated ${outPath} (${kb} KB / ${limitKb} KB — ${sandboxStatus})`);

  if (opts.check || opts.screenshot) {
    const platforms = opts.platform === "both" ? PLATFORMS : [opts.platform];
    const viewports = PRESET_VIEWPORTS.map((v) => v.width);
    const evalResult = runMacWkWebViewRunner({
      htmlPath: outPath,
      platforms,
      viewports,
      screenshotPath: opts.screenshot,
      screenshotPlatform: defaultPlatform,
      screenshotViewport: opts.viewport,
    });
    if (opts.jsonOut) {
      const jsonPath = path.resolve(opts.jsonOut);
      mkdirSync(path.dirname(jsonPath), { recursive: true });
      writeFileSync(jsonPath, JSON.stringify(evalResult, null, 2), "utf8");
      console.log(`Wrote WKWebView metrics JSON to ${jsonPath}`);
    }
    if (opts.screenshot) {
      console.log(`Captured WKWebView PNG screenshot to ${path.resolve(opts.screenshot)}`);
    }
    if (opts.check) {
      console.log("");
      console.log(formatCheckReport(evalResult));
      if (opts.strict) {
        const latestId = variants[variants.length - 1].id;
        const latestErrors = evalResult.results
          .filter((r) => r.variantId === latestId)
          .flatMap((r) => (r.anomalies || []).filter((a) => a.level === "err"));
        if (latestErrors.length > 0) {
          console.error(`\n--strict failed: ${latestErrors.length} red alert(s) in latest variant "${latestId}".`);
          process.exit(1);
        }
      }
    }
  }

  if (opts.open && process.platform === "darwin") {
    execFileSync("open", [outPath], { stdio: "ignore" });
  }
}

if (process.argv[1] && path.resolve(fileURLToPath(import.meta.url)) === path.resolve(process.argv[1])) {
  main();
}
