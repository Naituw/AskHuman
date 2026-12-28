// Shared Markdown and source syntax highlighter for Desktop (dynamic Vite chunk) and mobile
// WebMarkdown (classic IIFE built by ios/Tools/web-markdown/build-code-highlight.mjs).
//
// Engine: @pierre/highlights (Apache-2.0, zero dependencies, single self-contained WASM).
// Themes: GitHub Default (github-light-default + github-dark-default), whose syntax palette
// meets WCAG AA contrast directly on AskHuman's #f3f4f6 light and #29292d dark code surfaces.
// Output: lossless UTF-16 slices with dual-theme CSS custom properties (--hl-l / --hl-d)
// so theme switching never re-renders the DOM and annotation/find offsets never drift.
import {
  codeToTokens,
  init,
  isSupportedLanguage,
  LiveTokenizer,
  type Lang,
  type ThemedToken,
} from "@pierre/highlights/core";
import githubDarkDefault from "@pierre/highlights/themes/github-dark-default";
import githubLightDefault from "@pierre/highlights/themes/github-light-default";
import highlightsWasmDataUrl from "@pierre/highlights/highlights.wasm?inline";
import { escapeSourceHtml as escapeHtml, filenameLanguageHint, type SourceTokenRun } from "./sourceModel";
export * from "./sourceModel";

const PLAIN_LANGUAGES = new Set([
  "",
  "plain",
  "plaintext",
  "text",
  "txt",
  "ansi",
  "mermaid",
  "mmd",
]);

const LANGUAGE_ALIASES: Readonly<Record<string, string>> = {
  gitignore: "ini",
  ets: "typescript",
  arkts: "typescript",
  conf: "ini",
  cfg: "ini",
};

export const MAX_HIGHLIGHT_CHARS = 65_536;
export const MAX_TOKENIZED_LINE_LENGTH = 20_000;
export const MAX_HIGHLIGHT_SPANS = 10_000;
export const MAX_DOCUMENT_HIGHLIGHT_SPANS = 30_000;
export const SOURCE_HIGHLIGHT_MAX_BYTES = 2 * 1024 * 1024;
export const SOURCE_HIGHLIGHT_MAX_LINES = 100_000;
export const SOURCE_MAX_TOKENIZED_LINE_LENGTH = 1_000;
const SOURCE_SHARED_MAX_CHARS = 32_768;
const CACHE_MAX_ENTRIES = 256;
const CACHE_MAX_CODE_LENGTH = 32_768;
const CACHE_MAX_HTML_CHARS = 262_144;
const CACHE_MAX_TOTAL_CHARS = 2_097_152;

export interface HighlightBudget {
  remaining: number;
}

const DUAL_THEMES = {
  light: githubLightDefault,
  dark: githubDarkDefault,
} as const;

function decodeWasmDataUrl(dataUrl: string): Uint8Array<ArrayBuffer> | null {
  const comma = dataUrl.indexOf(",");
  if (comma < 0 || !dataUrl.slice(0, comma).includes(";base64")) return null;
  const b64 = dataUrl.slice(comma + 1);
  if (typeof atob === "function") {
    const bin = atob(b64);
    const out = new Uint8Array(new ArrayBuffer(bin.length));
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  }
  return null;
}

let ready = false;
let failed = false;
let loadPromise: Promise<boolean> | null = null;
const readyListeners = new Set<() => void>();
interface CacheEntry {
  html: string;
  spans: number;
}
const highlightCache = new Map<string, CacheEntry>();
let cacheTotalChars = 0;

export function isCodeHighlightReady(): boolean {
  return ready;
}

/**
 * Subscribe to the one-time transition to WASM readiness. Returns an unsubscribe handle.
 * If initialization has already failed permanently, the listener is dropped immediately.
 */
export function onCodeHighlightReady(listener: () => void): () => void {
  if (ready) {
    listener();
    return () => {};
  }
  if (failed) return () => {};
  readyListeners.add(listener);
  return () => {
    readyListeners.delete(listener);
  };
}

export function ensureCodeHighlightLoaded(): Promise<boolean> {
  if (ready) return Promise.resolve(true);
  if (failed) return Promise.resolve(false);
  if (loadPromise) return loadPromise;
  loadPromise = (async () => {
    try {
      if (typeof WebAssembly === "undefined" || typeof WebAssembly.compile !== "function") {
        failed = true;
        readyListeners.clear();
        return false;
      }
      const bytes = decodeWasmDataUrl(highlightsWasmDataUrl);
      if (!bytes || !bytes.byteLength) {
        failed = true;
        readyListeners.clear();
        return false;
      }
      const wasmModule = await WebAssembly.compile(bytes);
      init(wasmModule);
      ready = true;
      const listeners = Array.from(readyListeners);
      readyListeners.clear();
      for (const listener of listeners) {
        try {
          listener();
        } catch {
          /* Ignore listener errors so other listeners still run. */
        }
      }
      return true;
    } catch {
      // Unsupported WebAssembly SIMD (e.g. macOS Catalina Safari 13) or restricted CSP:
      // degrade silently to plain monospace code blocks and release queued listeners.
      failed = true;
      readyListeners.clear();
      return false;
    }
  })();
  return loadPromise;
}

export function normalizeHighlightLanguage(language: string | null | undefined): Lang | null {
  if (!language) return null;
  const raw = language.trim().split(/\s+/, 1)[0].toLowerCase();
  const normalized = LANGUAGE_ALIASES[raw] ?? raw;
  if (PLAIN_LANGUAGES.has(normalized)) return null;
  return isSupportedLanguage(normalized) ? normalized : null;
}

export function languageForFilename(filename: string | null | undefined): Lang | null {
  return normalizeHighlightLanguage(filenameLanguageHint(filename));
}

function tokenStyleAttr(
  htmlStyle: Record<string, string> | undefined,
  memo: Map<Record<string, string>, string>,
): string {
  if (!htmlStyle) return "";
  const existing = memo.get(htmlStyle);
  if (existing !== undefined) return existing;
  const light = htmlStyle.color;
  const dark = htmlStyle["--hls-dark"];
  if (!light && !dark) {
    memo.set(htmlStyle, "");
    return "";
  }
  let css = "";
  if (light) css += `--hl-l:${light};`;
  if (dark) css += `--hl-d:${dark};`;
  if (htmlStyle["font-style"]) css += `font-style:${htmlStyle["font-style"]};`;
  if (htmlStyle["font-weight"]) css += `font-weight:${htmlStyle["font-weight"]};`;
  memo.set(htmlStyle, css);
  return css;
}

export interface SourceLineHighlighter {
  readonly lineCount: number;
  ensureLine(lineIndex: number): void;
  getLineTokens(lineIndex: number): SourceTokenRun[] | null;
  dispose(): void;
}

function withinSourceLimits(code: string): boolean {
  if (code.length > SOURCE_HIGHLIGHT_MAX_BYTES) return false;
  if (code.length * 3 > SOURCE_HIGHLIGHT_MAX_BYTES &&
      new TextEncoder().encode(code).length > SOURCE_HIGHLIGHT_MAX_BYTES) return false;
  if (code.length >= SOURCE_HIGHLIGHT_MAX_LINES) {
    const breaks = /\r\n?|\n/g;
    let lines = 1;
    while (breaks.test(code)) {
      if (++lines > SOURCE_HIGHLIGHT_MAX_LINES) return false;
    }
  }
  return true;
}

/** A read-only file. Only the live path allocates a separate lexer instance. */
export function createSourceHighlighter(
  code: string,
  languageOrFilename: string | null | undefined,
  options: { isFilename?: boolean; initialLines?: number; onDefer?: () => void } = {},
): SourceLineHighlighter | null {
  if (!ready || !code) return null;
  const lang = options.isFilename
    ? languageForFilename(languageOrFilename)
    : normalizeHighlightLanguage(languageOrFilename);
  if (!lang || !withinSourceLimits(code)) return null;

  const config = { lang, themes: DUAL_THEMES, tokenizeMaxLineLength: SOURCE_MAX_TOKENIZED_LINE_LENGTH };
  const styles = new Map<Record<string, string>, string>();
  let small: ThemedToken[][] | undefined;
  let live: LiveTokenizer | undefined;
  let notify = options.onDefer;
  let queued = false;
  function deliver() {
    queued = false;
    notify?.();
  }
  function onDeferTokenize() {
    // flush() can deliver many batches in one call, even during construction.
    if (!notify || queued) return;
    queued = true;
    if (typeof requestAnimationFrame === "function") requestAnimationFrame(deliver);
    else queueMicrotask(deliver);
  }
  try {
    if (code.length <= SOURCE_SHARED_MAX_CHARS) {
      // codeToTokens only splits on LF/CRLF. Columns below are local to each line.
      small = codeToTokens(code.replace(/\r\n?/g, "\n"), config).tokens;
    } else {
      live = new LiveTokenizer({
        ...config, code, renderRange: [0, options.initialLines ?? 160],
        onDeferTokenize: notify ? onDeferTokenize : undefined,
      });
    }
  } catch {
    return null;
  }
  const lineCount = live ? live.lineCount : small!.length;
  return {
    lineCount,
    ensureLine(i) {
      if (!live?.pendingTokenization || i < 0 || i >= lineCount || live.getLineRecords(i).data.length) return;
      // Distant jumps rely on LiveTokenizer's built-in 1ms time-sliced scheduler so jumping
      // near line 100,000 never freezes the UI thread; nearby lines flush synchronously in a few ms.
      if (!notify || i < 8_000) {
        live.flush(Math.min(lineCount, i + 120));
      }
    },
    getLineTokens(i) {
      if (i < 0 || i >= lineCount) return null;
      if (live) {
        if (live.getLineLength(i) >= SOURCE_MAX_TOKENIZED_LINE_LENGTH) return null;
        if (live.pendingTokenization && !live.getLineRecords(i).data.length) return null;
      }
      const tokens = small?.[i] ?? live?.getLineTokens(i).tokens;
      if (!tokens?.length || tokens[0].content.length >= SOURCE_MAX_TOKENIZED_LINE_LENGTH) return null;
      let end = 0;
      return tokens.map(token => {
        const start = end;
        end += token.content.length;
        return { start, end, style: tokenStyleAttr(token.htmlStyle, styles) };
      });
    },
    dispose() {
      notify = undefined;
      live?.dispose();
      live = undefined;
      small = undefined;
      styles.clear();
    },
  };
}

/**
 * Synchronously highlight `code` into inline `<span class="ah-hl">` tokens with dual-theme CSS
 * custom properties. Slices verbatim from the original `code` so UTF-16 offsets stay invariant.
 * Returns `null` when the language is plain/unsupported, the block exceeds size caps, or the
 * WASM runtime is not ready yet.
 */
export function highlightCodeHtml(
  code: string,
  language: string | null | undefined,
  budget?: HighlightBudget,
): string | null {
  if (!ready || !code || code.length > MAX_HIGHLIGHT_CHARS) return null;
  if (budget && budget.remaining <= 0) return null;
  const lang = normalizeHighlightLanguage(language);
  if (!lang) return null;

  const cacheKey = code.length <= CACHE_MAX_CODE_LENGTH ? `${lang}\0${code}` : null;
  if (cacheKey) {
    const cached = highlightCache.get(cacheKey);
    if (cached !== undefined) {
      if (budget && cached.spans > budget.remaining) return null;
      // Refresh insertion order for simple LRU eviction.
      highlightCache.delete(cacheKey);
      highlightCache.set(cacheKey, cached);
      if (budget) budget.remaining -= cached.spans;
      return cached.html;
    }
  }

  let html: string;
  let spanCount = 0;
  try {
    const sanitized = code.replace(/\r(?!\n)/g, " ");
    const { tokens } = codeToTokens(sanitized, {
      lang,
      themes: DUAL_THEMES,
      tokenizeMaxLineLength: MAX_TOKENIZED_LINE_LENGTH,
    });
    const styleMemo = new Map<Record<string, string>, string>();
    const parts: string[] = [];
    let cursor = 0;
    const spanLimit = budget ? Math.min(MAX_HIGHLIGHT_SPANS, budget.remaining) : MAX_HIGHLIGHT_SPANS;

    for (let lineIndex = 0; lineIndex < tokens.length; lineIndex++) {
      if (lineIndex > 0) {
        const nl = code.startsWith("\r\n", cursor)
          ? "\r\n"
          : code.charAt(cursor) === "\r"
            ? "\r"
            : "\n";
        // Encode CR as &#13; so innerHTML never collapses CRLF or lone CR into LF.
        parts.push(nl === "\r\n" ? "&#13;\n" : nl === "\r" ? "&#13;" : "\n");
        cursor += nl.length;
      }
      const lineTokens = tokens[lineIndex];
      for (let i = 0; i < lineTokens.length; i++) {
        const token = lineTokens[i];
        const slice = code.slice(cursor, cursor + token.content.length);
        cursor += slice.length;
        if (!slice) continue;
        const style = tokenStyleAttr(token.htmlStyle, styleMemo);
        if (style) {
          spanCount += 1;
          if (spanCount > spanLimit) return null;
          parts.push(`<span class="ah-hl" style="${style}">${escapeHtml(slice)}</span>`);
        } else {
          parts.push(escapeHtml(slice));
        }
      }
    }
    if (cursor < code.length) {
      parts.push(escapeHtml(code.slice(cursor)));
    }
    html = parts.join("");
  } catch {
    return null;
  }

  if (budget) budget.remaining -= spanCount;

  if (cacheKey && html.length <= CACHE_MAX_HTML_CHARS) {
    while (
      highlightCache.size >= CACHE_MAX_ENTRIES ||
      cacheTotalChars + html.length > CACHE_MAX_TOTAL_CHARS
    ) {
      const oldestKey = highlightCache.keys().next().value;
      if (oldestKey === undefined) break;
      const oldestVal = highlightCache.get(oldestKey);
      highlightCache.delete(oldestKey);
      if (oldestVal) cacheTotalChars -= oldestVal.html.length;
    }
    highlightCache.set(cacheKey, { html, spans: spanCount });
    cacheTotalChars += html.length;
  }
  return html;
}

/** Returns true when a live non-collapsed DOM selection touches `node`. */
export function selectionIntersectsNode(node: Node): boolean {
  const sel = node.ownerDocument?.defaultView?.getSelection?.();
  if (!sel || sel.isCollapsed || sel.rangeCount === 0) return false;
  for (let i = 0; i < sel.rangeCount; i++) {
    const range = sel.getRangeAt(i);
    if (typeof range.intersectsNode === "function") {
      if (range.intersectsNode(node)) return true;
    } else if (node.contains(range.startContainer) || node.contains(range.endContainer)) {
      return true;
    }
  }
  return false;
}

/**
 * Upgrade an already-rendered `<code>` element in-place (used for pre-rendered Markdown attachments
 * and late WASM readiness). Skips elements that already contain highlight tokens, active
 * annotation/find marks, or an active non-collapsed selection so offsets and selections stay intact.
 */
export function highlightCodeElement(
  codeEl: HTMLElement,
  language: string | null | undefined,
  budget?: HighlightBudget,
): boolean {
  if (!ready || codeEl.dataset.ahHighlighted === "1") return false;
  if (codeEl.querySelector(".ah-hl")) {
    codeEl.dataset.ahHighlighted = "1";
    return false;
  }
  if (codeEl.querySelector("mark.an-mark, mark.popup-find-hit, .an-draft")) return false;
  if (selectionIntersectsNode(codeEl)) return false;
  const raw = codeEl.textContent ?? "";
  const html = highlightCodeHtml(raw, language, budget);
  if (html === null) return false;
  codeEl.innerHTML = html;
  codeEl.dataset.ahHighlighted = "1";
  return true;
}
