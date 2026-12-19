/**
 * Offline sandboxed HTML builder and host message parser shared by:
 * - `.html`/`.htm` attachment previews in Popup & History windows
 * - inline ```html preview fenced blocks and on-demand ```html previews
 *
 * Security model:
 * - Rendered inside `<iframe sandbox="allow-scripts" referrerpolicy="no-referrer">`
 *   (no `allow-same-origin`, `allow-top-navigation`, `allow-popups`, `allow-forms`, `allow-modals`).
 * - Prepends a strict offline CSP `<meta>` tag so scripts can run inline for interactive
 *   prototypes/charts while network access and external resources remain blocked.
 * - Bridges only height measurements (inline mode), the canvas colour of a page drawn on paper (see below) and
 *   trusted `http(s):`/`mailto:` anchor clicks using a per-render random nonce captured in a private closure
 *   before author scripts run.
 * - Publishes the app's theme to the page as plain CSS variables (`htmlSandboxTokens.ts`); the sandbox only
 *   receives values and never reads anything back. An inline ```html preview is `seamless`: no frame of its own,
 *   the message's type and colours, and a height that follows its content up to `HTML_SEAMLESS_MAX_HEIGHT`.
 * - Any other page (the attachment panel, the card of a manual preview) is drawn the way it was written: the
 *   document sets no colour scheme and no text or background colour of its own, so what the page leaves unset is
 *   the browser's (black text), whatever the window's theme. The host backs the frame with paper, as a tab has:
 *   white, or the dark canvas for a page that declares a dark scheme and leaves its canvas to the browser. A frame
 *   in a transparent window gets no canvas painted by the browser, so the page reports the colour its own scheme
 *   gives it (`ah-html-canvas`) and the host paints the frame with it. A page that brings its own scheme
 *   (`color-scheme`, `prefers-color-scheme`) is drawn in it.
 * - Panel documents, and inline cards where the page's find reaches them, also carry the find runtime
 *   (`htmlFindScript.js`): it searches inside the frame and the host only exchanges nonce-tagged queries, counts and
 *   shortcut keys with it (see `htmlFind.ts`).
 */

import { sandboxTokenDeclarations, type SandboxHostTokens } from "./htmlSandboxTokens";

export const HTML_PREVIEW_MAX_BYTES = 256 * 1024;
export const HTML_PREVIEW_MAX_AUTO_BLOCKS = 4;
export const HTML_INLINE_MIN_HEIGHT = 80;
export const HTML_INLINE_MAX_HEIGHT = 520;
export const HTML_INLINE_DEFAULT_HEIGHT = 220;
/** A seamless preview may be as small as its content; a page taller than the cap scrolls inside its block. */
export const HTML_SEAMLESS_MIN_HEIGHT = 24;
export const HTML_SEAMLESS_MAX_HEIGHT = 1600;
/**
 * Paint margin around a seamless page: the frame reaches this far past the text column on every side and the
 * page insets its body by the same amount, so focus rings and shadows at the edge are not cut off while the
 * visible content still lines up with the text.
 */
export const HTML_SEAMLESS_GUTTER = 5;
export const HTML_LINK_COOLDOWN_MS = 400;

export const HTML_SANDBOX_SCHEME = "askhuman-html";
export const HTML_SANDBOX_DATA_PREFIX = "data:text/html;charset=UTF-8;base64,";
export const HTML_SANDBOX_CSP =
  "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; " +
  "img-src data:; font-src data:; connect-src 'none'; media-src 'none'; " +
  "object-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'";

export type HtmlTheme = "light" | "dark";

/**
 * How a document is drawn:
 * - `seamless`: no frame of its own. It takes the app's type and colours; inline it grows with its content, and in
 *   the panel (the expanded view of an automatic preview) it fills the panel and scrolls.
 * - `card`: a page drawn the way it was written, on paper like a browser tab: a page inside a code block's frame (the
 *   manual preview of a plain ```html block) and every attachment.
 */
export type HtmlPresentation = "seamless" | "card";

export interface HeightLimits {
  min: number;
  max: number;
}

export const CARD_HEIGHT_LIMITS: HeightLimits = { min: HTML_INLINE_MIN_HEIGHT, max: HTML_INLINE_MAX_HEIGHT };
export const SEAMLESS_HEIGHT_LIMITS: HeightLimits = { min: HTML_SEAMLESS_MIN_HEIGHT, max: HTML_SEAMLESS_MAX_HEIGHT };

export interface SandboxBuildOptions {
  source: string;
  theme: HtmlTheme;
  nonce: string;
  measureHeight: boolean;
  /** A page is a `card` unless it is asked to be seamless. */
  presentation?: HtmlPresentation;
  /** The app's tokens as read from the host document; the static defaults of the theme without it. */
  hostTokens?: SandboxHostTokens;
  enableAnnotator?: boolean | "selection";
  /** Inject the in-page find runtime: panel previews, and the inline cards of a message whose find can reach them. */
  enableFind?: boolean;
}

export type ParsedSandboxMessage =
  | { type: "height"; height: number }
  | { type: "openLink"; href: string }
  | { type: "canvas"; color: string };

export function createSandboxNonce(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  return `ah-${Date.now()}-${Math.random().toString(36).slice(2, 12)}`;
}

export function utf8ByteLength(value: string): number {
  if (typeof TextEncoder !== "undefined") {
    return new TextEncoder().encode(value).byteLength;
  }
  return value.length * 2;
}

export function isAllowedExternalHref(raw: string): boolean {
  const trimmed = raw.trim();
  if (!trimmed || /[\u0000-\u001f\u007f]/.test(trimmed)) return false;
  try {
    const parsed = new URL(trimmed);
    return (
      parsed.protocol === "http:" ||
      parsed.protocol === "https:" ||
      parsed.protocol === "mailto:"
    );
  } catch {
    return false;
  }
}

export function clampInlineHeight(value: number, limits: HeightLimits = CARD_HEIGHT_LIMITS): number {
  if (!Number.isFinite(value) || value <= 0) return HTML_INLINE_DEFAULT_HEIGHT;
  return Math.max(limits.min, Math.min(limits.max, Math.ceil(value)));
}

// A page's measured height by a cheap digest of its source: a card that is built again (theme change, the
// message re-renders) starts at the height it had instead of jumping from the default.
const MAX_REMEMBERED_HEIGHTS = 64;
const rememberedHeights = new Map<string, number>();

export function sourceHeightKey(source: string): string {
  let hash = 5381;
  for (let i = 0; i < source.length; i += 1) hash = ((hash << 5) + hash + source.charCodeAt(i)) | 0;
  return `${source.length}:${(hash >>> 0).toString(36)}`;
}

export function rememberInlineHeight(key: string, height: number): void {
  rememberedHeights.delete(key);
  rememberedHeights.set(key, height);
  if (rememberedHeights.size > MAX_REMEMBERED_HEIGHTS) {
    const oldest = rememberedHeights.keys().next().value;
    if (oldest !== undefined) rememberedHeights.delete(oldest);
  }
}

export function recallInlineHeight(key: string): number | undefined {
  return rememberedHeights.get(key);
}

const ADDITIVE_INLINE_RESET = ":where(html, body) { height: auto; min-height: 0; }";

function baseThemeCss(
  theme: HtmlTheme,
  inline: boolean,
  presentation: HtmlPresentation,
  hostTokens: SandboxHostTokens | undefined,
): string {
  const vars =
    theme === "dark"
      ? "--ah-bg: #1e1e20; --ah-surface: #28282c; --ah-text: rgba(255,255,255,0.92); --ah-muted: rgba(255,255,255,0.58); --ah-border: rgba(255,255,255,0.12); --ah-accent: #0a84ff;"
      : "--ah-bg: #ffffff; --ah-surface: #f5f5f7; --ah-text: rgba(29,29,31,0.92); --ah-muted: rgba(29,29,31,0.58); --ah-border: rgba(0,0,0,0.10); --ah-accent: #007aff;";
  const tokens = sandboxTokenDeclarations(theme, hostTokens);
  if (presentation === "seamless") {
    // The page takes the app's own type, colours and link colour; its background stays transparent so the
    // surface it sits on shows through.
    const themed = [
      `:root { color-scheme: ${theme}; ${vars} ${tokens} }`,
      `:where(html, body) { background: transparent; color: var(--foreground); font-family: var(--font-sans); font-size: var(--font-size-base); line-height: 1.5; }`,
    ];
    return (
      inline
        ? [
            // `overflow-y` stays hidden until the page outgrows the cap (see bridgeScript).
            ...themed,
            ADDITIVE_INLINE_RESET,
            `:where(html) { overflow-y: hidden; }`,
            `:where(body) { display: flow-root; margin: 0; padding: ${HTML_SEAMLESS_GUTTER}px; }`,
            `:where(a) { color: var(--link); }`,
          ]
        : [
            // The expanded view fills the panel and scrolls inside it, like a document.
            ...themed,
            `:where(body) { margin: 0; padding: 16px; }`,
            `:where(a) { color: var(--link); }`,
          ]
    ).join("\n");
  }
  const inlineReset = inline
    ? `${ADDITIVE_INLINE_RESET}\n:where(body) { display: flow-root; margin: 0; padding: 12px; }`
    : ":where(body) { margin: 0; padding: 16px; }";
  // No `color-scheme`, no text, link or background colour: those are the page's to set, and a page written for a
  // browser sets its backgrounds and leaves the text black. The theme is still published as variables for a page
  // that asks for it, and a page that brings its own scheme gets the browser's matching defaults.
  return [
    `:root { ${vars} ${tokens} }`,
    `:where(html, body) { font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", "PingFang SC", "Helvetica Neue", sans-serif; line-height: 1.5; }`,
    inlineReset,
  ].join("\n");
}

function bridgeScript(
  nonce: string,
  theme: HtmlTheme,
  measureHeight: boolean,
  scrollCap: number | null,
  reportCanvas: boolean,
): string {
  const safeNonce = JSON.stringify(nonce);
  const safeTheme = JSON.stringify(theme);
  // The canvas a page gets from the browser: white, or the dark one when the page declares a dark scheme and the window
  // is dark. A frame in a transparent window gets no canvas painted by the browser, so the page says which colour it is
  // and the host backs the frame with it (see `parseCanvasColor`). The probe is read from the page's own root, so it
  // answers for the scheme the page ends up with; `important` keeps the page's own rules from recolouring it.
  const canvasCode = reportCanvas
    ? `
  var lastCanvas = "";
  function reportCanvas() {
    if (!document.documentElement) return;
    var probe = document.createElement("ah-canvas-probe");
    probe.style.setProperty("display", "none", "important");
    probe.style.setProperty("color", "Canvas", "important");
    document.documentElement.appendChild(probe);
    var color = window.getComputedStyle(probe).color;
    document.documentElement.removeChild(probe);
    if (color && color !== lastCanvas) {
      lastCanvas = color;
      post({ type: "ah-html-canvas", nonce: NONCE, color: color }, "*");
    }
  }
  function startCanvas() {
    reportCanvas();
    if (typeof window.matchMedia === "function") {
      var query = window.matchMedia("(prefers-color-scheme: dark)");
      if (typeof query.addEventListener === "function") query.addEventListener("change", reportCanvas);
    }
  }
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", startCanvas, { once: true });
  } else {
    startCanvas();
  }`
    : "";
  // A seamless page has no scrollbar of its own until it is taller than the block can grow.
  const scrollCode = scrollCap === null
    ? ""
    : `
    if (document.documentElement) document.documentElement.style.overflowY = h > ${Math.floor(scrollCap)} ? "auto" : "hidden";`;
  const heightCode = measureHeight
    ? `
  var lastHeight = 0;
  function reportHeight() {
    if (!document.body) return;
    var bodyRect = document.body.getBoundingClientRect().height;
    var style = window.getComputedStyle(document.body);
    var margins = (parseFloat(style.marginTop) || 0) + (parseFloat(style.marginBottom) || 0);
    var scrollH = document.compatMode === "CSS1Compat" ? (document.body.scrollHeight || 0) : 0;
    var h = Math.ceil(Math.max(bodyRect + margins, scrollH));${scrollCode}
    if (h > 0 && h !== lastHeight) {
      lastHeight = h;
      post({ type: "ah-html-height", nonce: NONCE, height: h }, "*");
    }
  }
  function startMeasure() {
    reportHeight();
    if (typeof ResizeObserver !== "undefined" && document.body) {
      var ro = new ResizeObserver(function () { reportHeight(); });
      ro.observe(document.body);
    }
    window.addEventListener("load", reportHeight);
    window.setTimeout(reportHeight, 50);
  }
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", startMeasure, { once: true });
  } else {
    startMeasure();
  }`
    : "";

  return `(function () {
  "use strict";
  var NONCE = ${safeNonce};
  var post = window.parent && window.parent !== window
    ? window.parent.postMessage.bind(window.parent)
    : function () {};
  if (document.documentElement) {
    document.documentElement.setAttribute("data-theme", ${safeTheme});
  }
  document.addEventListener("click", function (event) {
    var target = event.target;
    if (!target || typeof target.closest !== "function") return;
    var anchor = target.closest("a[href]");
    if (!anchor) return;
    var raw = (anchor.getAttribute("href") || "").trim();
    if (!raw) {
      event.preventDefault();
      return;
    }
    if (raw.charAt(0) === "#") {
      event.preventDefault();
      var id = raw.slice(1);
      if (!id) return;
      try { id = decodeURIComponent(id); } catch (_) {}
      var dest = document.getElementById(id);
      if (dest && typeof dest.scrollIntoView === "function") {
        dest.scrollIntoView({ behavior: "smooth", block: "nearest" });
      }
      return;
    }
    event.preventDefault();
    if (!event.isTrusted) return;
    if (/^(https?:|mailto:)/i.test(raw)) {
      post({ type: "ah-html-open-link", nonce: NONCE, href: raw }, "*");
    }
  }, true);${heightCode}${canvasCode}
})();`;
}

function headInjection(options: SandboxBuildOptions): string {
  const cspMeta = `<meta http-equiv="Content-Security-Policy" content="${HTML_SANDBOX_CSP}">`;
  const charsetMeta = `<meta charset="utf-8">`;
  const viewportMeta = `<meta name="viewport" content="width=device-width, initial-scale=1">`;
  const referrerMeta = `<meta name="referrer" content="no-referrer">`;
  const presentation = options.presentation ?? "card";
  const seamless = presentation === "seamless";
  // Only a seamless page takes the window's scheme (it sits in the message, or the panel, like text); any other page
  // declares none.
  const schemeMeta = seamless ? `<meta name="color-scheme" content="${options.theme}">\n` : "";
  const themeStyle = `<style data-ah-sandbox-theme>${baseThemeCss(options.theme, options.measureHeight, presentation, options.hostTokens)}</style>`;
  // Only an inline page grows with its content up to the cap; the panel is the size of the window.
  const scrollCap = seamless && options.measureHeight ? SEAMLESS_HEIGHT_LIMITS.max : null;
  // A seamless page has no paper, so it has no canvas to report.
  const bridge = `<script data-ah-sandbox-bridge>${bridgeScript(options.nonce, options.theme, options.measureHeight, scrollCap, !seamless)}</script>`;
  return `${charsetMeta}\n${cspMeta}\n${referrerMeta}\n${viewportMeta}\n${schemeMeta}${themeStyle}\n${bridge}`;
}

/**
 * Wrap raw HTML (either a full document or a fragment) with our offline CSP, theme tokens, and
 * bridge script placed ahead of any author markup or scripts.
 */
export function buildSandboxedHtmlDocument(options: SandboxBuildOptions & { enableAnnotator?: false; enableFind?: false }): string;
export function buildSandboxedHtmlDocument(options: SandboxBuildOptions): string | Promise<string>;
export function buildSandboxedHtmlDocument(options: SandboxBuildOptions): string | Promise<string> {
  const injected = headInjection(options);
  if (!options.enableAnnotator && !options.enableFind) return wrapDocument(options, injected);
  return Promise.all([
    options.enableAnnotator && import("./htmlAnnotations").then(m => m.buildAnnotatorBootstrap),
    options.enableFind && import("./htmlFind").then(m => m.buildFindBootstrap),
  ]).then(([annotate, find]) => {
    const annotations = annotate
      ? `\n<script data-ah-sandbox-annotator>${annotate(options.nonce, options.enableAnnotator === "selection")}</script>`
      : "";
    const search = find ? `\n<script data-ah-sandbox-find>${find(options.nonce, options.theme)}</script>` : "";
    return wrapDocument(options, injected + annotations + search);
  });
}

function wrapDocument(options: SandboxBuildOptions, injected: string): string {
  const source = options.source;
  const headOpen = /<head\b[^>]*>/i.exec(source);
  if (headOpen) {
    const insertAt = headOpen.index + headOpen[0].length;
    return `${source.slice(0, insertAt)}\n${injected}\n${source.slice(insertAt)}`;
  }

  const htmlOpen = /<html\b[^>]*>/i.exec(source);
  if (htmlOpen) {
    const insertAt = htmlOpen.index + htmlOpen[0].length;
    return `${source.slice(0, insertAt)}\n<head>\n${injected}\n</head>\n${source.slice(insertAt)}`;
  }

  const bodyOpen = /<body\b[^>]*>/i.exec(source);
  if (bodyOpen) {
    return `<!doctype html>\n<html data-theme="${options.theme}">\n<head>\n${injected}\n</head>\n${source}\n</html>`;
  }

  return `<!doctype html>\n<html data-theme="${options.theme}">\n<head>\n${injected}\n</head>\n<body>\n${source}\n</body>\n</html>`;
}

function utf8ToBase64(value: string): string {
  const bytes = new TextEncoder().encode(value);
  let binary = "";
  const chunkSize = 0x2000;
  for (let i = 0; i < bytes.length; i += chunkSize) {
    const slice = bytes.subarray(i, i + chunkSize);
    binary += String.fromCharCode(...slice);
  }
  return btoa(binary);
}

/**
 * Encode the wrapped sandbox document as a base64 `data:text/html` URL matching the exact prefix
 * permitted by `popup_navigation::allows` (and identical to Mermaid's sandbox iframe transport).
 */
export function createSandboxDocumentUrl(documentHtml: string): string {
  return HTML_SANDBOX_DATA_PREFIX + utf8ToBase64(documentHtml);
}

/**
 * Register a sandboxed HTML document with the desktop `askhuman-html:` protocol so it loads with
 * its own offline HTTP `Content-Security-Policy` header (independent of the parent window's
 * `script-src 'self'`). Falls back to a base64 `data:` URL outside Tauri (e.g. unit tests).
 */
export async function registerSandboxUrl(
  document: string | Promise<string> | (() => string | Promise<string>),
  register: (html: string) => Promise<string>,
  toUrl: (token: string, scheme: string) => string,
): Promise<{ url: string; token: string | null }> {
  let documentHtml: string;
  try {
    documentHtml = await (typeof document === "function" ? document() : document);
  } catch {
    // No wrapped document exists. The caller shows source and detaches its find client.
    return { url: "", token: null };
  }
  try {
    const token = await register(documentHtml);
    if (typeof token === "string" && token.trim()) {
      return { url: toUrl(token, HTML_SANDBOX_SCHEME), token };
    }
  } catch {
    // Non-Tauri environments (e.g. unit tests) fall back to a base64 data URL.
  }
  return { url: createSandboxDocumentUrl(documentHtml), token: null };
}

export function parseSandboxMessage(
  data: unknown,
  expectedNonce: string,
  limits: HeightLimits = CARD_HEIGHT_LIMITS,
): ParsedSandboxMessage | null {
  if (!data || typeof data !== "object") return null;
  const record = data as Record<string, unknown>;
  if (record.nonce !== expectedNonce) return null;
  if (record.type === "ah-html-height" && typeof record.height === "number") {
    if (!Number.isFinite(record.height) || record.height <= 0) return null;
    return { type: "height", height: clampInlineHeight(record.height, limits) };
  }
  if (record.type === "ah-html-open-link" && typeof record.href === "string") {
    const href = record.href.trim();
    if (!isAllowedExternalHref(href)) return null;
    return { type: "openLink", href };
  }
  if (record.type === "ah-html-canvas" && typeof record.color === "string") {
    const color = parseCanvasColor(record.color);
    return color ? { type: "canvas", color } : null;
  }
  return null;
}

/**
 * The canvas colour a page reports, as the browser serialises a resolved colour: `rgb(r, g, b)` with channels of 0-255.
 * The value ends up in the host's own style, so anything else is refused and a number is written out again.
 */
export function parseCanvasColor(value: string): string | null {
  const match = /^rgb\((\d{1,3}), (\d{1,3}), (\d{1,3})\)$/.exec(value.trim());
  if (!match) return null;
  const channels = [match[1], match[2], match[3]].map(Number);
  if (channels.some(channel => channel > 255)) return null;
  return `rgb(${channels.join(", ")})`;
}

/**
 * Parse a fenced code block's info string (`lang` + extra whitespace-separated flags) to determine
 * whether it is an explicit `html preview` block or a plain `html` block.
 */
export function parseHtmlFenceMode(info: string): "auto" | "manual" | null {
  const tokens = info
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean);
  if (!tokens.length) return null;
  const lang = tokens[0];
  if (lang !== "html" && lang !== "htm") return null;
  return tokens.slice(1).includes("preview") ? "auto" : "manual";
}
