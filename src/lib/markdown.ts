import type MarkdownIt from "markdown-it";
import type Token from "markdown-it/lib/token.mjs";
import { decorateFileInlines, fileIcon, inlineSpacing } from "./markdownInline";
import { installNotes } from "./markdownNotes";
import { install as installMarkdownHtml } from "./markdownHtml";
import { ref, shallowRef } from "vue";
import { filenameLanguageHint } from "./sourceModel";
import { isFileLinkLabel, localFileTarget, resolveMarkdownLink } from "./markdownLinks";
import { normalizeInlineHref } from "./inlineRef";
import type { InlineAssetRef } from "./types";
import { shouldDefaultWrap } from "./wideBlocks";
import { parseHtmlFenceMode } from "./htmlSandbox";
import { todoIdOfHref } from "./todoRefs";
import { agentHref, parseAgentHref } from "./agentRefs";

// Mark the sole code_inline inside a file link when it names the target file itself,
// so CSS can render `[`plan.md`](...)` without a detached inline-code box.
function markFileLinkCodeLabel(
  tokens: Parameters<NonNullable<MarkdownIt["renderer"]["rules"]["link_open"]>>[0],
  openIdx: number,
  href: string,
  resolvedPath?: string,
): void {
  let code = null;
  for (let i = openIdx + 1; i < tokens.length && tokens[i].type !== "link_close"; i++) {
    const token = tokens[i];
    if (token.type === "code_inline") {
      if (code) return;
      code = token;
    } else if (token.type === "text") {
      if (token.content.trim()) return;
    } else if (!token.nesting) {
      return;
    }
  }
  if (code && isFileLinkLabel(code.content, href, resolvedPath)) {
    code.attrSet("data-md-file-label", "");
  }
}

// Keep markdown-it (~170 KB with entities/linkify-it) out of the startup chunk by starting a
// dynamic import on module load. Before it settles, renderMarkdown returns escaped plain text
// with line breaks preserved; mdRef updates reactively once ready. The @pierre/highlights WASM
// chunk is demand-loaded independently on the first eligible fenced code block so documents
// without highlighted code pay zero fetch or WASM compilation cost at startup.
type CodeHighlightModule = typeof import("./codeHighlight");
const mdRef = shallowRef<MarkdownIt | null>(null);
export const codeHighlightReady = ref(false);
let codeHighlightMod: CodeHighlightModule | null = null;
let codeHighlightSettled = false;
let codeHighlightPromise: Promise<CodeHighlightModule | null> | null = null;
const codeHighlightWaiters = new Set<(mod: CodeHighlightModule | null) => void>();
const DOCUMENT_HIGHLIGHT_SPAN_BUDGET = 30_000;
let activeHighlightBudget: { remaining: number } | null = null;

const PLAIN_FENCE_LANGUAGES = new Set([
  "",
  "plain",
  "plaintext",
  "text",
  "txt",
  "ansi",
  "mermaid",
  "mmd",
]);

export function isEligibleHighlightLanguage(language: string | null | undefined): boolean {
  if (!language) return false;
  const raw = language.trim().split(/\s+/, 1)[0].toLowerCase();
  return !PLAIN_FENCE_LANGUAGES.has(raw);
}

function requestCodeHighlight(): Promise<CodeHighlightModule | null> {
  if (codeHighlightSettled) return Promise.resolve(codeHighlightMod);
  if (codeHighlightPromise) return codeHighlightPromise;
  codeHighlightPromise = import("./codeHighlight")
    .then(async (mod) => ((await mod.ensureCodeHighlightLoaded()) ? mod : null))
    .catch(() => null)
    .then((mod) => {
      codeHighlightMod = mod;
      codeHighlightSettled = true;
      codeHighlightReady.value = mod !== null;
      const waiters = Array.from(codeHighlightWaiters);
      codeHighlightWaiters.clear();
      for (const waiter of waiters) {
        try {
          waiter(mod);
        } catch {
          /* Ignore listener errors so remaining listeners still run. */
        }
      }
      return mod;
    });
  return codeHighlightPromise;
}

/** Ensure the lazily loaded @pierre/highlights WASM chunk is compiled and ready. */
export async function ensureCodeHighlightReady(): Promise<boolean> {
  return (await requestCodeHighlight()) !== null;
}

export const languageForFilename: CodeHighlightModule["languageForFilename"] = filename => {
  if (!codeHighlightSettled && filenameLanguageHint(filename)) void requestCodeHighlight();
  return codeHighlightMod?.languageForFilename(filename) ?? null;
};

export const createSourceHighlighter: CodeHighlightModule["createSourceHighlighter"] = (code, language, options) => {
  if (!codeHighlightSettled && code) {
    const eligible = options?.isFilename ? filenameLanguageHint(language) : isEligibleHighlightLanguage(language);
    if (eligible) void requestCodeHighlight();
  }
  return codeHighlightMod?.createSourceHighlighter(code, language, options) ?? null;
};

/** Resolves when the Markdown renderer itself is ready (independent of syntax highlighting). */
export const markdownReady: Promise<void> = Promise.all([
  import("markdown-it"),
  import("markdown-it-footnote"),
]).then(
  ([{ default: MarkdownItCtor }, { default: footnote }]) => {
    const md = new MarkdownItCtor({
      html: false,
      linkify: true,
      breaks: true,
      highlight: (str, lang) => {
        if (!isEligibleHighlightLanguage(lang)) return "";
        if (!codeHighlightMod) {
          if (!codeHighlightSettled) void requestCodeHighlight();
          return "";
        }
        return codeHighlightMod.highlightCodeHtml(str, lang, activeHighlightBudget ?? undefined) ?? "";
      },
    });
    md.use(footnote);
    installNotes(md);
    // A link and its label are one item even when the label contains code. Look through
    // emphasis, but never through a break. Mark only one side of adjacent items.
    const renderInline = md.renderer.renderInline;
    md.renderer.renderInline = function (tokens, options, env) {
      const spacing = inlineSpacing<Token>((item, name) => item.attrSet(name, ""));
      for (let i = 0; i < tokens.length; i++) {
        const token = tokens[i];
        if (token.type === "link_open" || token.type === "code_inline") {
          if (token.type === "link_open") {
            let image = false;
            while (tokens[++i].type !== "link_close") {
              if (tokens[i].type === "image") image = true;
            }
            if (image) { spacing.reset(); continue; }
          }
          spacing.item(token);
        } else if (token.type === "text") {
          spacing.text(token.content);
        } else if (!token.nesting) {
          spacing.reset();
        }
      }
      return renderInline.call(this, tokens, options, env);
    };
    const validateLink = md.validateLink.bind(md);
    md.validateLink = value => /^file:/i.test(value)
      ? resolveMarkdownLink(value) !== null
      : validateLink(value);
    const defaultImage = md.renderer.rules.image!.bind(md.renderer);
    md.renderer.rules.image = (tokens, idx, options, env, self) => {
      const settings = (env ?? {}) as MarkdownOptions;
      const token = tokens[idx], source = token.attrGet("src") ?? "";
      if (settings.localImages) {
        token.attrSet("loading", "lazy");
        token.attrSet("decoding", "async");
      }
      const local = !/^(?:[a-z][a-z\d+.-]*:|\/\/)/i.test(source)
        || /^file:/i.test(source) || /^[a-z]:(?:[\\/]|%5c|%2f)/i.test(source);
      if (settings.localImages && local) {
        const resolved = resolveMarkdownLink(source, settings.baseDirectory);
        token.attrSet("data-local-image", resolved?.kind === "open" ? resolved.target : "");
        for (const mode of ["dark", "light"]) {
          const candidate = token.meta?.[mode];
          if (!candidate) continue;
          const link = resolveMarkdownLink(candidate, settings.baseDirectory);
          if (link?.kind === "open") token.attrSet("data-md-" + mode, link.target);
        }
        // Prevent the WebView from requesting a local path from its application resource origin.
        token.attrs = token.attrs?.filter(([name]) => name !== "src") ?? null;
      } else if (settings.remoteInlineAssets && local) {
        const norm = normalizeInlineHref(source);
        const match = norm ? settings.remoteInlineAssets.get(norm.refKey) : undefined;
        if (match?.status === "file" && match.asset && !match.asset.gone && !match.asset.tooLarge) {
          token.attrSet("data-local-image", source);
          token.attrSet("data-remote-inline-asset", match.asset.assetId);
        } else if (match) {
          const status = match.asset?.gone ? "missing" : match.asset?.tooLarge ? "too_large" : match.status;
          token.attrSet("data-remote-inline-status", status);
          token.attrSet("data-remote-inline-name", match.asset?.name ?? match.name ?? norm?.canonical ?? "");
        } else {
          token.attrSet("data-remote-inline-status", "missing");
          token.attrSet("data-remote-inline-unmatched", "1");
          const base = (norm?.canonical ?? source).split(/[\\/]/).pop();
          if (base) token.attrSet("data-remote-inline-name", base);
        }
        token.attrs = token.attrs?.filter(([name]) => name !== "src") ?? null;
      }
      return defaultImage(tokens, idx, options, env, self);
    };

    const defaultLinkOpen = md.renderer.rules.link_open?.bind(md.renderer);
    md.renderer.rules.link_open = (tokens, idx, options, env, self) => {
      const settings = (env ?? {}) as MarkdownOptions;
      if (settings.todoRefs) {
        // A reference to a todo is drawn as a chip and its state is filled in by the host (the state is not text).
        const token = tokens[idx];
        const todoId = todoIdOfHref(token.attrGet("href") ?? "");
        if (todoId) {
          token.attrJoin("class", "md-todo-ref");
          token.attrSet("data-todo-ref", todoId);
          if (settings.todoRefs === "readonly") {
            token.attrJoin("class", "is-unavailable");
            token.attrSet("data-todo-unavailable", "");
            token.attrs = token.attrs?.filter(([name]) => name !== "href") ?? null;
          }
        }
      }
      if (settings.agentRefs) {
        // A reference to an Agent session is drawn as a chip with brand logo + live status dot + live latest title.
        const token = tokens[idx];
        const agentTarget = parseAgentHref(token.attrGet("href") ?? "");
        if (agentTarget) {
          token.attrJoin("class", "md-agent-ref");
          token.attrSet("data-agent-ref", agentTarget.key);
          token.attrSet("data-agent-kind", agentTarget.kind);
          token.attrSet("href", agentHref(agentTarget.kind, agentTarget.id));
        }
      }
      if (settings.localImages) {
        // A link to a local file carries the path a click will name, resolved here once so the click
        // handler and the selected state agree on it. Without a title the full path shows on hover.
        const token = tokens[idx];
        const href = token.attrGet("href") ?? "";
        const path = localFileTarget(resolveMarkdownLink(href, settings.baseDirectory));
        if (path) {
          token.attrSet("data-local-file", path);
          token.attrSet("data-md-file", fileIcon(path));
          markFileLinkCodeLabel(tokens, idx, href, path);
          if (!token.attrGet("title")) token.attrSet("title", path);
        }
      } else if (settings.remoteInlineAssets) {
        const token = tokens[idx];
        const href = token.attrGet("href") ?? "";
        const norm = normalizeInlineHref(href);
        const match = norm && settings.remoteInlineAssets.get(norm.refKey);
        if (norm && match) {
          token.attrSet("data-md-file", match.status === "directory" ? "folder"
            : fileIcon(match.asset?.name ?? match.name ?? norm.canonical));
          markFileLinkCodeLabel(tokens, idx, href, norm.canonical);
          token.attrSet("draggable", "false");
          if (match.status === "file" && match.asset && !match.asset.gone && !match.asset.tooLarge) {
            token.attrSet("data-local-file", href);
            token.attrSet("data-remote-inline-asset", match.asset.assetId);
            if (!token.attrGet("title")) token.attrSet("title", match.asset.name);
          } else {
            const status = match.asset?.gone ? "missing" : match.asset?.tooLarge ? "too_large" : match.status;
            token.attrJoin("class", "md-inline-unavailable");
            token.attrSet("data-remote-inline-status", status);
            token.attrs = token.attrs?.filter(([name]) => name !== "href") ?? null;
          }
        }
      }
      return defaultLinkOpen
        ? defaultLinkOpen(tokens, idx, options, env, self)
        : self.renderToken(tokens, idx, options);
    };

    const defaultFence = md.renderer.rules.fence?.bind(md.renderer);
    md.renderer.rules.fence = (tokens, idx, options, env, self) => {
      const rendered = defaultFence
        ? defaultFence(tokens, idx, options, env, self)
        : self.renderToken(tokens, idx, options);
      const token = tokens[idx];
      const info = md.utils.unescapeAll(token.info).trim();
      const language = info.split(/\s+/, 1)[0].toLowerCase();
      return wrapCodeBlock(
        md,
        rendered,
        env,
        token.content,
        language,
        parseHtmlFenceMode(info),
      );
    };

    const defaultCodeBlock = md.renderer.rules.code_block?.bind(md.renderer);
    md.renderer.rules.code_block = (tokens, idx, options, env, self) => {
      const rendered = defaultCodeBlock
        ? defaultCodeBlock(tokens, idx, options, env, self)
        : self.renderToken(tokens, idx, options);
      return wrapCodeBlock(md, rendered, env, tokens[idx].content);
    };

    md.renderer.rules.table_open = (tokens, idx, options, _env, self) => {
      const headers: string[] = [];
      let rows = 0;
      let column = 0;
      for (let i = idx + 1; tokens[i].type !== "table_close"; i++) {
        const token = tokens[i];
        if (token.type === "th_open") {
          const inline = tokens[i + 1].children!;
          headers.push(inline.map(child => {
            if (child.type === "text" || child.type === "code_inline") return child.content;
            return child.type === "html_inline" && /^<br[\s/>]/i.test(child.content) ? " " : "";
          }).join("").trim().replace(/\s+/g, " "));
        } else if (token.type === "tr_open") {
          column = 0;
          if (headers.length) rows++;
        } else if (token.type === "td_open") {
          token.attrSet("data-col-label", headers[column++]);
        }
      }
      // Keep the renderer’s leading newline outside the wrapper in tight lists.
      const wrapper = `<div class="table-block" data-cols="${headers.length}" data-rows="${rows}"><div class="table-scroll">`;
      return self.renderToken(tokens, idx, options).replace("<table", wrapper + "<table");
    };
    md.renderer.rules.table_close = () => "</table></div></div>\n";

    installMarkdownHtml(md);
    mdRef.value = md;
  },
);

export function decorateAttachmentInlines(root: HTMLElement, localLinkPath?: (link: Element) => string | null) {
  decorateFileInlines(root, mdRef.value!, localLinkPath);
}

/** Synchronously highlight a code string via the lazily loaded @pierre/highlights chunk. */
export function highlightCodeHtml(code: string, language?: string | null): string | null {
  if (!isEligibleHighlightLanguage(language)) return null;
  if (!codeHighlightMod) {
    if (!codeHighlightSettled) void requestCodeHighlight();
    return null;
  }
  return codeHighlightMod.highlightCodeHtml(code, language);
}

/** Upgrade an already-rendered `<code>` element in-place once the lazy highlighter chunk is ready. */
export function highlightCodeElement(codeEl: HTMLElement, language?: string | null): boolean {
  if (!isEligibleHighlightLanguage(language)) return false;
  if (!codeHighlightMod) {
    if (!codeHighlightSettled) void requestCodeHighlight();
    return false;
  }
  return codeHighlightMod.highlightCodeElement(codeEl, language);
}

export interface HighlightCodeTarget {
  code: HTMLElement;
  language: string;
}

function defaultCodeTargets(root: HTMLElement): HighlightCodeTarget[] {
  const targets: HighlightCodeTarget[] = [];
  for (const block of root.querySelectorAll<HTMLElement>(".code-block[data-lang]:not(.mermaid-block)")) {
    const language = block.dataset.lang;
    if (!language || !isEligibleHighlightLanguage(language)) continue;
    const code = block.querySelector<HTMLElement>("pre > code");
    if (code && code.dataset.ahHighlighted !== "1" && !code.querySelector(".ah-hl")) {
      targets.push({ code, language });
    }
  }
  return targets;
}

/**
 * Upgrade unhighlighted eligible `<code>` elements inside `root` in-place once the lazy
 * `@pierre/highlights` chunk is ready, honoring a shared per-document span budget. Never mutates
 * blocks with active annotations, Find marks, or an intersecting non-collapsed selection; retries
 * only blocks actually deferred by selection or transient Find/draft marks. Returns a cleanup fn.
 */
export function attachCodeHighlightUpgrade(
  root: HTMLElement,
  collectTargets: (el: HTMLElement) => HighlightCodeTarget[] = defaultCodeTargets,
): () => void {
  const initialTargets = collectTargets(root);
  if (initialTargets.length === 0) return () => {};
  if (codeHighlightSettled && !codeHighlightMod) return () => {};

  let disposed = false;
  let listeningSelection = false;
  let markObserver: MutationObserver | null = null;
  let selectionDeferred: HighlightCodeTarget[] = [];
  let markDeferred: HighlightCodeTarget[] = [];
  const doc = root.ownerDocument;
  const budget = {
    remaining: Math.max(0, DOCUMENT_HIGHLIGHT_SPAN_BUDGET - root.querySelectorAll(".ah-hl").length),
  };

  const stopSelectionWatch = (): void => {
    if (!listeningSelection) return;
    listeningSelection = false;
    doc.removeEventListener("selectionchange", onSelectionChange);
  };

  const stopMarkWatch = (): void => {
    if (!markObserver) return;
    markObserver.disconnect();
    markObserver = null;
  };

  const processTargets = (mod: CodeHighlightModule | null, targets: HighlightCodeTarget[]): void => {
    if (disposed || !mod || budget.remaining <= 0) {
      selectionDeferred = [];
      markDeferred = [];
      stopSelectionWatch();
      stopMarkWatch();
      return;
    }
    const nextSelectionDeferred: HighlightCodeTarget[] = [];
    const nextMarkDeferred: HighlightCodeTarget[] = [];
    for (const target of targets) {
      const { code, language } = target;
      if (!root.contains(code)) continue;
      if (code.dataset.ahHighlighted === "1" || code.querySelector(".ah-hl")) {
        code.dataset.ahHighlighted = "1";
        continue;
      }
      if (code.querySelector("mark.an-mark")) continue;
      if (code.querySelector("mark.popup-find-hit, .an-draft")) {
        nextMarkDeferred.push(target);
        continue;
      }
      if (mod.selectionIntersectsNode(code)) {
        nextSelectionDeferred.push(target);
        continue;
      }
      mod.highlightCodeElement(code, language, budget);
    }

    selectionDeferred = nextSelectionDeferred;
    markDeferred = nextMarkDeferred;

    if (selectionDeferred.length > 0) {
      if (!listeningSelection) {
        listeningSelection = true;
        doc.addEventListener("selectionchange", onSelectionChange);
      }
    } else {
      stopSelectionWatch();
    }

    stopMarkWatch();
    if (markDeferred.length > 0 && typeof MutationObserver !== "undefined") {
      markObserver = new MutationObserver(() => {
        if (disposed || !codeHighlightMod) return;
        const pending = markDeferred;
        markDeferred = [];
        processTargets(codeHighlightMod, [...selectionDeferred, ...pending]);
      });
      for (const { code } of markDeferred) {
        markObserver.observe(code, { childList: true, subtree: true });
      }
    }
  };

  const onSelectionChange = (): void => {
    if (disposed || !codeHighlightMod) return;
    const pending = selectionDeferred;
    selectionDeferred = [];
    processTargets(codeHighlightMod, [...pending, ...markDeferred]);
  };

  if (codeHighlightSettled) {
    processTargets(codeHighlightMod, initialTargets);
    return () => {
      disposed = true;
      stopSelectionWatch();
      stopMarkWatch();
    };
  }

  const onReady = (mod: CodeHighlightModule | null): void => {
    processTargets(mod, collectTargets(root));
  };
  codeHighlightWaiters.add(onReady);
  void requestCodeHighlight();

  return () => {
    disposed = true;
    codeHighlightWaiters.delete(onReady);
    stopSelectionWatch();
    stopMarkWatch();
  };
}

/** Labels for the per-code-block copy button (localized by the caller). */
export interface MarkdownOptions {
  copyLabel?: string;
  copiedLabel?: string;
  /** The host opens local files itself: images are read through the local-image store, links name their path. */
  localImages?: boolean;
  baseDirectory?: string;
  /** Map from normalized `refKey` to origin-resolved inline asset metadata on remote popups. */
  remoteInlineAssets?: ReadonlyMap<string, InlineAssetRef>;
  /**
   * How a reference to a todo (`askhuman://todo/<id>`) renders:
   * - `true`: chip whose live state and clickability are managed by the host panel.
   * - `"readonly"`: non-clickable muted chip (no `href`) for views without a todo panel.
   * - omitted/false: stays a plain link.
   */
  todoRefs?: boolean | "readonly";
  /**
   * Render inline Agent session references (`askhuman://agent/<kind>:<id>`) as live chips
   * (`a.md-agent-ref`) whose logo, status dot, latest title, and click jump are managed by the host.
   */
  agentRefs?: boolean;
}

// Copy / done icons reused for the code-block copy button (stroke-based, theme-aware).
const COPY_ICON =
  '<svg class="cc-ico cc-copy" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>';
const CHECK_ICON =
  '<svg class="cc-ico cc-check" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></svg>';

export function codeCopyButtonHtml(labels: MarkdownOptions): string {
  const copy = escapeHtml(labels.copyLabel ?? "Copy");
  const copied = escapeHtml(labels.copiedLabel ?? "Copied");
  return `<button class="code-copy" data-find-skip type="button" title="${copy}" aria-label="${copy}"` +
    ` data-copy="${copy}" data-copied="${copied}">${COPY_ICON}${CHECK_ICON}</button>`;
}

// Wrap a rendered <pre>…</pre> code block so it can host a hover copy button.
// The raw text is read from the DOM at click time (see handleCodeCopyClick), so
// nothing extra needs to be embedded here beyond the localized labels.
function wrapCodeBlock(
  md: MarkdownIt,
  rendered: string,
  env: unknown,
  content: string,
  language = "",
  htmlMode: "auto" | "manual" | null = null,
): string {
  const attributes = language === "mermaid"
    ? 'class="code-block mermaid-block" data-mermaid-pending'
    : htmlMode === "auto"
      ? 'class="code-block html-preview-block" data-html-preview="auto" data-lang="html"'
      : `class="code-block${htmlMode === "manual" ? " html-code-block" : ""}" data-default-wrap="${shouldDefaultWrap(language, content)}"` +
        (htmlMode === "manual" ? ' data-html-preview="manual"' : "") +
        (language ? ` data-lang="${md.utils.escapeHtml(language)}"` : "");
  return `<div ${attributes}>${rendered}${codeCopyButtonHtml((env ?? {}) as MarkdownOptions)}</div>`;
}

// Minimal HTML escape for the pre-load fallback (mirrors markdown-it's escapeHtml set).
function escapeHtml(s: string): string {
  return s
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

export function renderMarkdown(source: string, opts?: MarkdownOptions): string {
  const md = mdRef.value;
  if (!md) {
    // Renderer chunk still loading: escaped plain text with line breaks preserved
    // (matches breaks:true), upgraded reactively the moment the chunk lands.
    return `<p>${escapeHtml(source).replace(/\n/g, "<br>\n")}</p>`;
  }
  const prevBudget = activeHighlightBudget;
  activeHighlightBudget = { remaining: DOCUMENT_HIGHLIGHT_SPAN_BUDGET };
  try {
    return md.render(source, { ...opts });
  } finally {
    activeHighlightBudget = prevBudget;
  }
}

// Delegated click handler for code-block copy buttons. Returns true when the
// click hit a copy button (so callers can stop further handling). Reads the
// code text from the sibling <code> and shows a brief "copied" state.
export function handleCodeCopyClick(e: MouseEvent): boolean {
  const target = e.target as HTMLElement | null;
  const btn = target?.closest?.(".code-copy") as HTMLElement | null;
  if (!btn) return false;
  const handledEvent = e as MouseEvent & { __askHumanCodeCopyHandled?: boolean };
  if (handledEvent.__askHumanCodeCopyHandled) return true;
  handledEvent.__askHumanCodeCopyHandled = true;
  e.preventDefault();
  e.stopPropagation();
  const code = btn.closest(".code-block")?.querySelector("code");
  const text = code?.textContent ?? "";

  const showCopied = () => {
    btn.classList.add("copied");
    const copied = btn.getAttribute("data-copied");
    if (copied) btn.setAttribute("title", copied);
    window.setTimeout(() => {
      btn.classList.remove("copied");
      const copy = btn.getAttribute("data-copy");
      if (copy) btn.setAttribute("title", copy);
    }, 1500);
  };

  navigator.clipboard.writeText(text).then(showCopied).catch(() => {
    /* Clipboard unavailable: ignore silently. */
  });
  return true;
}
