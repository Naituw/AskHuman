import findScriptRaw from "./htmlFindScript.js?raw";
import { isMac } from "./platform";

/**
 * Host side of in-page find for the sandboxed HTML preview. The preview is an opaque-origin iframe the host
 * cannot read, so `htmlFindScript.js` searches inside it and these types and parsers carry its nonce-tagged
 * messages (the `ah-html-find-*` family); nothing here ever sees the document's text.
 */

/** A box in the document's own viewport, in CSS pixels. */
export interface HtmlFindRect {
  top: number;
  left: number;
  width: number;
  height: number;
}

export interface HtmlFindResult {
  total: number;
  /** The current hit; -1 when there is none, even though there are hits (they were asked to be shown without one). */
  current: number;
  /** Where the current hit sits after the document brought it into view; absent when nothing was revealed. */
  rect?: HtmlFindRect;
}

/** A find shortcut typed while the iframe has the keyboard; the host document never sees these itself. */
export interface HtmlFindKey {
  key: "f" | "g" | "Escape";
  metaKey: boolean;
  ctrlKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
}

/** What a mounted preview frame offers to the attachment find. Each request supersedes the previous one. */
export interface HtmlFindHandle {
  /** Resolves with the counts once the document answers, or null when a newer request or a reload overtook it. */
  find(query: string, caseSensitive: boolean, navigate: boolean, current: number): Promise<HtmlFindResult | null>;
  findGo(delta: number): Promise<HtmlFindResult | null>;
  findClear(): void;
  /** The text last selected inside the frame (trimmed, one line), for starting a find from it. */
  findSelection(): string;
  focusFrame(): void;
}

export type ParsedFindMessage =
  | { type: "findReady" }
  | { type: "findResult"; seq: number; total: number; current: number; rect?: HtmlFindRect }
  | { type: "findSelection"; text: string }
  | { type: "findKey"; key: HtmlFindKey };

const MAX_FIND_TOTAL = 1_000_000;
const MAX_SELECTION_CHARS = 200;
// Far beyond any real viewport: a document that claims more is making it up.
const MAX_RECT_COORDINATE = 1_000_000;

/**
 * The find runtime wrapped in an IIFE that binds the per-render nonce and the postMessage transport inside a
 * private closure before author scripts run. `mac` picks the shortcut modifier the window itself uses (⌘ or Ctrl).
 */
export function buildFindBootstrap(nonce: string, theme: "light" | "dark", mac: boolean = isMac): string {
  return `(function () {
  "use strict";
  ${findScriptRaw}
  var post = window.parent && window.parent !== window
    ? function (msg) { window.parent.postMessage(msg, "*"); }
    : function () {};
  initAskHumanHtmlFind({ nonce: ${JSON.stringify(nonce)}, theme: ${JSON.stringify(theme)}, mac: ${JSON.stringify(mac)}, post: post });
})();`;
}

function wholeNumber(value: unknown, min: number, max: number): number | null {
  if (typeof value !== "number" || !Number.isInteger(value) || value < min || value > max) return null;
  return value;
}

function coordinate(value: unknown, min: number): number | null {
  if (typeof value !== "number" || !Number.isFinite(value) || value < min || value > MAX_RECT_COORDINATE) return null;
  return value;
}

// A box that cannot be trusted is left out; the counts that came with it are still good.
function parseRect(value: unknown): HtmlFindRect | undefined {
  if (!value || typeof value !== "object") return undefined;
  const record = value as Record<string, unknown>;
  const top = coordinate(record.top, -MAX_RECT_COORDINATE);
  const left = coordinate(record.left, -MAX_RECT_COORDINATE);
  const width = coordinate(record.width, 0);
  const height = coordinate(record.height, 0);
  if (top === null || left === null || width === null || height === null) return undefined;
  return { top, left, width, height };
}

export function parseFindSandboxMessage(data: unknown, expectedNonce: string): ParsedFindMessage | null {
  if (!expectedNonce || !data || typeof data !== "object") return null;
  const record = data as Record<string, unknown>;
  if (record.nonce !== expectedNonce) return null;

  if (record.type === "ah-html-find-ready") return { type: "findReady" };

  if (record.type === "ah-html-find-result") {
    const seq = wholeNumber(record.seq, 0, Number.MAX_SAFE_INTEGER);
    const total = wholeNumber(record.total, 0, MAX_FIND_TOTAL);
    if (seq === null || total === null) return null;
    const current = wholeNumber(record.current, -1, total - 1);
    // No hits means no current one; hits may be shown with none current.
    if (current === null || (total === 0 && current !== -1)) return null;
    const rect = current >= 0 ? parseRect(record.rect) : undefined;
    return rect ? { type: "findResult", seq, total, current, rect } : { type: "findResult", seq, total, current };
  }

  if (record.type === "ah-html-find-selection") {
    if (typeof record.text !== "string") return null;
    return { type: "findSelection", text: record.text.slice(0, MAX_SELECTION_CHARS) };
  }

  if (record.type === "ah-html-find-key") {
    const key = record.key;
    if (key !== "f" && key !== "g" && key !== "Escape") return null;
    return {
      type: "findKey",
      key: {
        key,
        metaKey: record.metaKey === true,
        ctrlKey: record.ctrlKey === true,
        shiftKey: record.shiftKey === true,
        altKey: record.altKey === true,
      },
    };
  }

  return null;
}
