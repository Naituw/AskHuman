import findScriptRaw from "./htmlFindScript.js?raw";
import { isMac } from "./platform";

/**
 * Host side of in-page find for the sandboxed HTML preview. The preview is an opaque-origin iframe the host
 * cannot read, so `htmlFindScript.js` searches inside it and these types and parsers carry its nonce-tagged
 * messages (the `ah-html-find-*` family); nothing here ever sees the document's text.
 */

export interface HtmlFindResult {
  total: number;
  current: number;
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
  | { type: "findResult"; seq: number; total: number; current: number }
  | { type: "findSelection"; text: string }
  | { type: "findKey"; key: HtmlFindKey };

const MAX_FIND_TOTAL = 1_000_000;
const MAX_SELECTION_CHARS = 200;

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
    if (current === null || (total === 0) !== (current === -1)) return null;
    return { type: "findResult", seq, total, current };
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
