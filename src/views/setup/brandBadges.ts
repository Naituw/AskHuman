// Badge art for the wizard's tiles, drawn the way the iOS app draws an Agent
// (`ios/AskHuman/Design/AgentBadge.swift`) and the way the README shows the products: a rounded tile
// with the brand's mark on it, either a white mark on a tile in the brand's color or the mark in its
// own colors on a white tile. The Agents' marks are the iOS app's own SVG sources, imported from
// there so a logo exists once; the rest live in `./logos`. Sources and licenses: `./logos/NOTICE.md`.
//
// An id without an entry falls back to the first letter of its name on a grey tile, so a further
// Agent or channel never renders blank.

import antigravitySvg from "../../../ios/Tools/agent-logos/antigravity.svg?raw";
import claudeSvg from "../../../ios/Tools/agent-logos/claude.svg?raw";
import codexSvg from "../../../ios/Tools/agent-logos/codex.svg?raw";
import cursorSvg from "../../../ios/Tools/agent-logos/cursor.svg?raw";
import dshSvg from "../../../ios/Tools/agent-logos/dsh.svg?raw";
import grokSvg from "../../../ios/Tools/agent-logos/grok.svg?raw";
import piSvg from "../../../ios/Tools/agent-logos/pi.svg?raw";
import askhumanSvg from "./logos/askhuman.svg?raw";
import behaviorSvg from "./logos/behavior.svg?raw";
import dingtalkSvg from "./logos/dingtalk.svg?raw";
import feishuSvg from "./logos/feishu.svg?raw";
import phoneSvg from "./logos/phone.svg?raw";
import slackSvg from "./logos/slack.svg?raw";
import tasksSvg from "./logos/tasks.svg?raw";
import telegramSvg from "./logos/telegram.svg?raw";
import windowSvg from "./logos/window.svg?raw";

export interface BadgeSpec {
  /** CSS `background` of the tile. */
  tile: string;
  /** Colour of the hairline round the tile: light on dark tiles, dark on a white one. */
  hairline: string;
  /**
   * Set on a near-black or near-white tile. Such a tile melts into a page of its own shade and then
   * reads smaller than its coloured neighbours, so a list of badges can give it a keyline. Absent:
   * a coloured tile, which stands apart from either shade of page.
   */
  shade?: "dark" | "light";
  mark: {
    /** SVG source: one black shape on its own grid, or a drawing in its own colours. */
    svg: string;
    /** Width of the mark relative to the tile. */
    scale: number;
    /**
     * CSS `background` painted through the shape of a one-colour mark. Absent: the SVG keeps its
     * own colours.
     */
    paint?: string;
  };
}

const WHITE = "#fff";
const LIGHT_HAIRLINE = "rgba(255, 255, 255, 0.14)";
const DARK_HAIRLINE = "rgba(0, 0, 0, 0.12)";

// The Agents' tiles mirror `AgentStyle` in AgentBadge.swift; keep the two in step.
const NIGHT = "linear-gradient(180deg, #3b3b40, #17171a)";

export const BADGES: Readonly<Record<string, BadgeSpec>> = {
  // Agents
  cursor: {
    tile: NIGHT,
    hairline: LIGHT_HAIRLINE,
    shade: "dark",
    mark: { svg: cursorSvg, scale: 0.52, paint: WHITE },
  },
  claude: {
    tile: "linear-gradient(180deg, #dc8465, #d97857)",
    hairline: LIGHT_HAIRLINE,
    mark: { svg: claudeSvg, scale: 0.56, paint: WHITE },
  },
  // The Codex app icon: a white tile with the cloud in its violet-to-blue gradient.
  codex: {
    tile: WHITE,
    hairline: DARK_HAIRLINE,
    shade: "light",
    mark: {
      svg: codexSvg,
      scale: 0.68,
      paint: "linear-gradient(180deg, #b1a7ff, #7a9dff 50%, #3941ff)",
    },
  },
  grok: {
    tile: "linear-gradient(180deg, #1c1c1c, #080808)",
    hairline: LIGHT_HAIRLINE,
    shade: "dark",
    mark: { svg: grokSvg, scale: 0.52, paint: WHITE },
  },
  pi: {
    tile: NIGHT,
    hairline: LIGHT_HAIRLINE,
    shade: "dark",
    mark: { svg: piSvg, scale: 0.48 },
  },
  antigravity: {
    tile: WHITE,
    hairline: DARK_HAIRLINE,
    shade: "light",
    mark: { svg: antigravitySvg, scale: 0.62 },
  },
  // DeepSeek's blue with the whale in white.
  dsh: {
    tile: "linear-gradient(180deg, #6f88ff, #4d6bfe)",
    hairline: LIGHT_HAIRLINE,
    mark: { svg: dshSvg, scale: 0.6, paint: WHITE },
  },
  // Non-Agent / CLI / direct calls: the porcelain tile and blue question-mark bubble shared with the arrival notice.
  askhuman: {
    tile: "linear-gradient(145deg, #fff 10%, #f8fbff 47%, #eaf1fb)",
    hairline: "rgba(84, 114, 150, 0.24)",
    shade: "light",
    mark: { svg: askhumanSvg, scale: 0.64 },
  },
  // Shared Agent behavior uses the purple of the Agents sidebar tile.
  behavior: {
    tile: "linear-gradient(180deg, #cf7bf5, #af52de)",
    hairline: LIGHT_HAIRLINE,
    mark: { svg: behaviorSvg, scale: 0.66, paint: WHITE },
  },
  // Remote channels
  telegram: {
    tile: WHITE,
    hairline: DARK_HAIRLINE,
    shade: "light",
    mark: { svg: telegramSvg, scale: 0.8 },
  },
  slack: {
    tile: WHITE,
    hairline: DARK_HAIRLINE,
    shade: "light",
    mark: { svg: slackSvg, scale: 0.64 },
  },
  dingding: {
    tile: "linear-gradient(180deg, #4ea6ff, #2f6cf6)",
    hairline: LIGHT_HAIRLINE,
    mark: { svg: dingtalkSvg, scale: 0.6, paint: WHITE },
  },
  // Feishu, called Lark outside China: the same bird.
  feishu: {
    tile: WHITE,
    hairline: DARK_HAIRLINE,
    shade: "light",
    mark: { svg: feishuSvg, scale: 0.7 },
  },
  // The iPhone app, which is itself a way to answer remotely.
  ios: {
    tile: "linear-gradient(180deg, #8f8f96, #5b5b61)",
    hairline: LIGHT_HAIRLINE,
    mark: { svg: phoneSvg, scale: 0.5, paint: WHITE },
  },
  // Starting Agent tasks from the phone or an IM (Settings → Remote control → Agent tasks).
  tasks: {
    tile: "linear-gradient(180deg, #ffb340, #ff9500)",
    hairline: LIGHT_HAIRLINE,
    mark: { svg: tasksSvg, scale: 0.54, paint: WHITE },
  },
  // The local popup window, the one "channel" that is not a remote service (Settings → Question window).
  popup: {
    tile: "linear-gradient(180deg, #4da3ff, #0a6cdb)",
    hairline: LIGHT_HAIRLINE,
    mark: { svg: windowSvg, scale: 0.52, paint: WHITE },
  },
};

/** Known Agent kinds that own a dedicated brand mark. */
export const KNOWN_AGENT_IDS: ReadonlySet<string> = new Set([
  "cursor",
  "claude",
  "codex",
  "grok",
  "pi",
  "antigravity",
  "dsh",
]);

/** Whether an Agent kind maps to a known brand badge (as opposed to a direct/non-Agent caller). */
export function hasAgentBadge(kind?: string | null): boolean {
  const normalized = (kind ?? "").trim().toLowerCase();
  return KNOWN_AGENT_IDS.has(normalized);
}

/** Resolve an Agent kind to its brand badge id, falling back to the AskHuman question-bubble badge for non-Agent callers. */
export function resolveAgentBadgeId(kind?: string | null): string {
  const normalized = (kind ?? "").trim().toLowerCase();
  return KNOWN_AGENT_IDS.has(normalized) ? normalized : "askhuman";
}

/** The tile of an id without an entry. */
export const FALLBACK_TILE = "linear-gradient(145deg, #6e6e73, #48484a)";

const urls = new Map<string, string>();

/** A CSS `url()` that carries the SVG itself, so a badge needs no request and no file lookup. */
export function svgUrl(svg: string): string {
  let url = urls.get(svg);
  if (url === undefined) {
    url = `url("data:image/svg+xml,${encodeURIComponent(svg.trim())}")`;
    urls.set(svg, url);
  }
  return url;
}
