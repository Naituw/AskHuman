import type MarkdownIt from "markdown-it";
import type Token from "markdown-it/lib/token.mjs";
import { decorateFileInlines, fileIcon, inlineSpacing } from "./markdownInline";
import { installNotes } from "./markdownNotes";
import { install as installMarkdownHtml } from "./markdownHtml";
import { shallowRef } from "vue";
import { isFileLinkLabel, localFileTarget, resolveMarkdownLink } from "./markdownLinks";
import { normalizeInlineHref } from "./inlineRef";
import type { InlineAssetRef } from "./types";
import { shouldDefaultWrap } from "./wideBlocks";
import { parseHtmlFenceMode } from "./htmlSandbox";
import { todoIdOfHref } from "./todoRefs";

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

// R4 bundle 瘦身：markdown-it（连带 entities/linkify-it 等依赖约 170KB）不进主 chunk，
// 模块加载时立刻发起动态 import（与主 chunk 剩余执行并行）。渲染器就绪前 renderMarkdown
// 退回「转义 + 保留换行」的纯文本；就绪时 mdRef 变化会让所有依赖它的 computed 自动重算，
// 调用方无需感知（预热路径下窗口显示前早已就绪，冷路径闪替也在毫秒级）。
const mdRef = shallowRef<MarkdownIt | null>(null);

/** Resolves when the real renderer is ready (tests await this; app code relies on reactivity). */
export const markdownReady: Promise<void> = Promise.all([
  import("markdown-it"), import("markdown-it-footnote"),
]).then(
  ([{ default: MarkdownItCtor }, { default: footnote }]) => {
    const md = new MarkdownItCtor({
      html: false,
      linkify: true,
      breaks: true,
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
        if (match?.status === "file" && match.asset) {
          token.attrSet("data-local-image", source);
          token.attrSet("data-remote-inline-asset", match.asset.assetId);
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
          if (match.status === "file" && match.asset) {
            token.attrSet("data-local-file", href);
            if (!token.attrGet("title")) token.attrSet("title", match.asset.name);
          } else {
            token.attrJoin("class", "md-inline-unavailable");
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
      const language = token.info.trim().split(/\s+/, 1)[0].toLowerCase();
      return wrapCodeBlock(
        md,
        rendered,
        env,
        token.content,
        language,
        parseHtmlFenceMode(token.info),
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
  return md.render(source, { ...opts });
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
