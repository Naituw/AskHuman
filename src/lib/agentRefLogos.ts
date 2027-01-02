// Composes crisp 24x24 rounded-tile SVG data URIs for the 7 official Agent brand logos from
// `src/views/setup/brandBadges.ts` (SSOT: `ios/Tools/agent-logos/*.svg`). Rendered as CSS
// `background-image` on `a.md-agent-ref::before` so logos are non-text decoration (invisible to
// copy, find, and annotations) and never suffer from WebKit dark-mode mask inversion.
import type { AgentKind } from "./types";
import { AGENT_KINDS } from "./agentRefs";
import { BADGES, type BadgeSpec } from "../views/setup/brandBadges";

interface GradientStop {
  color: string;
  offset?: string;
}

function parseLinearGradient(css: string): GradientStop[] | null {
  const match = /^linear-gradient\(\s*180deg\s*,\s*(.+)\)$/i.exec(css.trim());
  if (!match) return null;
  const stops: GradientStop[] = [];
  for (const part of match[1].split(",")) {
    const tokens = part.trim().split(/\s+/);
    if (!tokens[0]) continue;
    stops.push({ color: tokens[0], offset: tokens[1] });
  }
  return stops.length >= 2 ? stops : null;
}

function buildLinearGradientDef(id: string, stops: GradientStop[]): string {
  const stopXml = stops
    .map((stop, idx) => {
      const offset = stop.offset ?? `${Math.round((idx / (stops.length - 1)) * 100)}%`;
      return `<stop offset="${offset}" stop-color="${stop.color}"/>`;
    })
    .join("");
  return `<linearGradient id="${id}" x1="0" y1="0" x2="0" y2="1">${stopXml}</linearGradient>`;
}

function extractSvgParts(rawSvg: string): { viewBox: string; fillRule: string | null; inner: string } {
  const openMatch = /<svg\b([^>]*)>([\s\S]*?)<\/svg>/i.exec(rawSvg.trim());
  if (!openMatch) {
    return { viewBox: "0 0 24 24", fillRule: null, inner: "" };
  }
  const attrs = openMatch[1];
  const inner = openMatch[2].trim();
  const vb = /viewBox="([^"]+)"/i.exec(attrs)?.[1] ?? "0 0 24 24";
  const fillRule = /fill-rule="([^"]+)"/i.exec(attrs)?.[1] ?? null;
  return { viewBox: vb, fillRule, inner };
}

function composeAgentBadgeSvg(spec: BadgeSpec): string {
  const defs: string[] = [];
  const tileGrad = parseLinearGradient(spec.tile);
  let tileFill = spec.tile;
  if (tileGrad) {
    defs.push(buildLinearGradientDef("ahTile", tileGrad));
    tileFill = "url(#ahTile)";
  }

  let markAttrs = "";
  if (spec.mark.paint !== undefined) {
    const paintGrad = parseLinearGradient(spec.mark.paint);
    if (paintGrad) {
      defs.push(buildLinearGradientDef("ahMark", paintGrad));
      markAttrs += ' fill="url(#ahMark)"';
    } else {
      markAttrs += ` fill="${spec.mark.paint}"`;
    }
  }

  const { viewBox, fillRule, inner } = extractSvgParts(spec.mark.svg);
  if (fillRule && spec.mark.paint !== undefined) {
    markAttrs += ` fill-rule="${fillRule}"`;
  }

  const size = Number((24 * spec.mark.scale).toFixed(2));
  const offset = Number(((24 - size) / 2).toFixed(2));
  const defsXml = defs.length > 0 ? `<defs>${defs.join("")}</defs>` : "";

  return (
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">` +
    defsXml +
    `<rect x="0.5" y="0.5" width="23" height="23" rx="6.5" fill="${tileFill}" stroke="${spec.hairline}" stroke-width="1"/>` +
    `<svg x="${offset}" y="${offset}" width="${size}" height="${size}" viewBox="${viewBox}"${markAttrs}>${inner}</svg>` +
    `</svg>`
  );
}

const cache = new Map<AgentKind, string>();

/** Self-contained CSS `url("data:image/svg+xml,...")` for an Agent brand badge tile. */
export function agentLogoCssUrl(kind: AgentKind): string {
  let url = cache.get(kind);
  if (url !== undefined) return url;
  const spec = BADGES[kind];
  const svg = composeAgentBadgeSvg(spec);
  url = `url("data:image/svg+xml,${encodeURIComponent(svg)}")`;
  cache.set(kind, url);
  return url;
}

let installedRoot: HTMLElement | null = null;

/** Publish `--agent-logo-<kind>` CSS custom properties on `:root` once per document. */
export function ensureAgentRefLogoVars(): void {
  if (typeof document === "undefined" || !document.documentElement) return;
  const root = document.documentElement;
  if (installedRoot === root && root.style.getPropertyValue("--agent-logo-codex")) return;
  for (const kind of AGENT_KINDS) {
    root.style.setProperty(`--agent-logo-${kind}`, agentLogoCssUrl(kind));
  }
  installedRoot = root;
}
