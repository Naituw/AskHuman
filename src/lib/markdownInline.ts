import type MarkdownIt from "markdown-it";
import { isFileLinkLabel } from "./markdownLinks";

// Only a resolved destination decides the icon. Never infer a file from the label of a web or app link.
export function fileIcon(path: string): string {
  if (/[\\/]$/.test(path)) return "folder";
  return /\.([a-z0-9]+)$/i.exec(path)?.[1].toLowerCase() ?? "file";
}

// Tokens and sanitized DOM nodes use the same boundaries. Adjacent items share one gap.
export function inlineSpacing<T extends object>(mark: (item: T, name: string) => void) {
  let previous: string | T | undefined;
  return {
    reset() { previous = undefined; },
    text(text: string) {
      if (!text) return;
      if (previous && typeof previous !== "string" && /^[\p{L}\p{N}]/u.test(text)) {
        mark(previous, "data-md-after");
      }
      previous = text;
    },
    item(item: T) {
      if (previous && (typeof previous !== "string" || /[\p{L}\p{M}\p{N}]$/u.test(previous))) {
        mark(item, "data-md-before");
      }
      previous = item;
    },
  };
}

// The file renderer already decided every authored link. Only turn plain text into web or mail
// links, without reparsing Markdown, granting file access or rewriting an existing destination.
export function decorateFileInlines(
  root: HTMLElement,
  md: MarkdownIt,
  localLinkPath?: (link: Element) => string | null,
) {
  const spacing = inlineSpacing<Element>((item, name) => item.setAttribute(name, ""));
  function text(node: Text) {
    const value = node.data;
    let start = 0;
    for (const match of md.linkify.match(value) ?? []) {
      const url = md.normalizeLink(match.url);
      if (!/^(https?:\/\/|mailto:)/i.test(url)) continue;
      const prefix = value.slice(start, match.index);
      const link = document.createElement("a");
      link.setAttribute("href", url);
      link.textContent = md.normalizeLinkText(match.text);
      node.before(prefix, link);
      spacing.text(prefix);
      spacing.item(link);
      start = match.lastIndex;
    }
    if (start) node.data = value.slice(start);
    spacing.text(node.data);
  }

  function visit(element: Element) {
    for (const node of Array.from(element.childNodes)) {
      if (node instanceof Text) {
        text(node);
      } else if (node instanceof Element) {
        if (node.matches("a, code")) {
          if (node.querySelector("img")) { spacing.reset(); continue; }
          spacing.item(node);
          if (!node.hasAttribute("data-local-link")) continue;
          const path = localLinkPath?.(node);
          if (!path) continue;
          node.setAttribute("data-md-file", fileIcon(path));
          const code = node.querySelector("code:only-child");
          if (code && node.textContent.trim() === code.textContent.trim()
            && isFileLinkLabel(code.textContent, node.getAttribute("data-local-link")!, path)) {
            code.setAttribute("data-md-file-label", "");
          }
        } else if (node.matches("pre, br, hr, img, input, kbd, .footnote-reference, .footnote-definition-label")) {
          spacing.reset();
        } else if (node.matches("strong, em, del, s, b, i, u, mark")) {
          visit(node);
        } else {
          spacing.reset();
          visit(node);
          spacing.reset();
        }
      }
    }
  }
  visit(root);
}
