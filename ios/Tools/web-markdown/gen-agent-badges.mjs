#!/usr/bin/env node
// Generate data-URI SVG badge CSS rules for the 7 supported Agent kinds in
// ios/AskHuman/Resources/WebMarkdown/link-icons.css from ios/Tools/agent-logos/*.svg,
// matching the brand tile palette and mark scales in ios/AskHuman/Design/AgentBadge.swift
// and src/views/setup/brandBadges.ts.
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = fileURLToPath(new URL("../../..", import.meta.url));
const LOGOS_DIR = path.join(ROOT, "ios/Tools/agent-logos");
const CSS_PATH = path.join(ROOT, "ios/AskHuman/Resources/WebMarkdown/link-icons.css");

const BEGIN_MARKER = "/* agent-ref-badges:begin */";
const END_MARKER = "/* agent-ref-badges:end */";

function encodeSvgDataUri(svg) {
  const compact = svg
    .replace(/\r?\n/g, " ")
    .replace(/>\s+</g, "><")
    .replace(/\s{2,}/g, " ")
    .trim()
    .replace(/"/g, "'")
    .replace(/%/g, "%25")
    .replace(/#/g, "%23")
    .replace(/</g, "%3C")
    .replace(/>/g, "%3E");
  return `url("data:image/svg+xml,${compact}")`;
}

function extractSinglePath(svgText, name) {
  const match = svgText.match(/<path\b[^>]*\bd="([^"]+)"[^>]*\/?>/);
  if (!match) throw new Error(`Missing <path d="..."> in ${name}`);
  return match[1];
}

function roundedTile(fillExpr, stroke, defs = "") {
  const defsTag = defs ? `<defs>${defs}</defs>` : "";
  return `${defsTag}<rect x='.35' y='.35' width='17.3' height='17.3' rx='5.2' fill='${fillExpr}' stroke='${stroke}' stroke-width='.7'/>`;
}

function centeredTransform(scale, viewBoxSize = 24, originX = 0, originY = 0) {
  const target = 18 * scale;
  const s = +(target / viewBoxSize).toFixed(6);
  const tx = +((18 - target) / 2).toFixed(4);
  if (originX !== 0 || originY !== 0) {
    return `translate(${tx} ${tx}) scale(${s}) translate(${-originX} ${-originY})`;
  }
  return `translate(${tx} ${tx}) scale(${s})`;
}

function monoBadgeSvg({ pathData, tileStops, hairline = "rgba(255,255,255,0.16)", markScale, markFill = "#fff", extraDefs = "" }) {
  const tileGrad = `<linearGradient id='t' x1='0' y1='0' x2='0' y2='1'>${tileStops}</linearGradient>`;
  const transform = centeredTransform(markScale);
  return `<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 18 18'>${roundedTile("url(#t)", hairline, tileGrad + extraDefs)}<g transform='${transform}'><path fill='${markFill}' fill-rule='evenodd' d='${pathData}'/></g></svg>`;
}

function codexBadgeSvg(pathData) {
  const markGrad = "<linearGradient id='m' x1='0' y1='0' x2='0' y2='1'><stop stop-color='#b1a7ff'/><stop offset='.5' stop-color='#7a9dff'/><stop offset='1' stop-color='#3941ff'/></linearGradient>";
  const transform = centeredTransform(0.68);
  return `<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 18 18'>${roundedTile("#fff", "rgba(0,0,0,0.14)", markGrad)}<g transform='${transform}'><path fill='url(#m)' fill-rule='evenodd' d='${pathData}'/></g></svg>`;
}

function piBadgeSvg(svgText) {
  const vb = svgText.match(/viewBox="([^"]+)"/);
  if (!vb) throw new Error("pi.svg missing viewBox");
  const [vx, vy, vw] = vb[1].split(/\s+/).map(Number);
  const paths = [...svgText.matchAll(/<path\b[^>]*\bfill="([^"]+)"[^>]*\bd="([^"]+)"[^>]*\/?>/g)]
    .map(([, fill, d]) => `<path fill='${fill}' d='${d}'/>`)
    .join("");
  if (!paths) throw new Error("pi.svg missing paths");
  const tileGrad = "<linearGradient id='t' x1='0' y1='0' x2='0' y2='1'><stop stop-color='#3b3b40'/><stop offset='1' stop-color='#17171a'/></linearGradient>";
  const transform = centeredTransform(0.48, vw, vx, vy);
  return `<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 18 18'>${roundedTile("url(#t)", "rgba(255,255,255,0.16)", tileGrad)}<g transform='${transform}'>${paths}</g></svg>`;
}

function antigravityBadgeSvg(svgText) {
  const defsMatch = svgText.match(/<defs>([\s\S]*?)<\/defs>/);
  const groupMatch = svgText.match(/<g clip-path="url\(#arch\)">([\s\S]*?)<\/g>/);
  if (!defsMatch || !groupMatch) throw new Error("antigravity.svg missing defs or arch group");
  const transform = centeredTransform(0.62);
  return `<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 18 18'>${roundedTile("#fff", "rgba(0,0,0,0.14)", defsMatch[1])}<g transform='${transform}'><g clip-path='url(#arch)'>${groupMatch[1]}</g></g></svg>`;
}

export function buildAgentBadgeBlock(logosDir = LOGOS_DIR) {
  const read = (file) => readFileSync(path.join(logosDir, file), "utf8");
  const badges = [
    [
      "claude",
      monoBadgeSvg({
        pathData: extractSinglePath(read("claude.svg"), "claude.svg"),
        tileStops: "<stop stop-color='#dc8465'/><stop offset='1' stop-color='#d97857'/>",
        markScale: 0.56,
      }),
    ],
    [
      "cursor",
      monoBadgeSvg({
        pathData: extractSinglePath(read("cursor.svg"), "cursor.svg"),
        tileStops: "<stop stop-color='#3b3b40'/><stop offset='1' stop-color='#17171a'/>",
        markScale: 0.52,
      }),
    ],
    ["codex", codexBadgeSvg(extractSinglePath(read("codex.svg"), "codex.svg"))],
    [
      "grok",
      monoBadgeSvg({
        pathData: extractSinglePath(read("grok.svg"), "grok.svg"),
        tileStops: "<stop stop-color='#1c1c1c'/><stop offset='1' stop-color='#080808'/>",
        markScale: 0.52,
      }),
    ],
    ["pi", piBadgeSvg(read("pi.svg"))],
    ["antigravity", antigravityBadgeSvg(read("antigravity.svg"))],
    [
      "dsh",
      monoBadgeSvg({
        pathData: extractSinglePath(read("dsh.svg"), "dsh.svg"),
        tileStops: "<stop stop-color='#6f88ff'/><stop offset='1' stop-color='#4d6bfe'/>",
        markScale: 0.6,
      }),
    ],
  ];

  const rules = badges.map(
    ([kind, svg]) =>
      `.markdown-body a.md-agent-ref[data-agent-kind="${kind}"] {\n  --agent-logo: ${encodeSvgDataUri(svg)};\n}`
  );
  return `${BEGIN_MARKER}\n${rules.join("\n")}\n${END_MARKER}`;
}

export function updateLinkIconsCss({ check = false, cssPath = CSS_PATH, logosDir = LOGOS_DIR } = {}) {
  const css = readFileSync(cssPath, "utf8");
  const start = css.indexOf(BEGIN_MARKER);
  const end = css.indexOf(END_MARKER);
  if (start < 0 || end < 0 || end < start) {
    throw new Error(`Missing ${BEGIN_MARKER} ... ${END_MARKER} markers in ${cssPath}`);
  }
  const block = buildAgentBadgeBlock(logosDir);
  const next = css.slice(0, start) + block + css.slice(end + END_MARKER.length);
  if (next === css) return [];
  if (check) {
    return ["ios/AskHuman/Resources/WebMarkdown/link-icons.css agent badges are stale; run node ios/Tools/web-markdown/gen-agent-badges.mjs"];
  }
  writeFileSync(cssPath, next, "utf8");
  return [];
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const errors = updateLinkIconsCss({ check: process.argv.includes("--check") });
  for (const error of errors) console.error(error);
  if (errors.length) process.exitCode = 1;
}
