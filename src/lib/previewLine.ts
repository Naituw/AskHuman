/**
 * The one-line preview of a Markdown text that a list row leads with: the text flattened to one plain line, cut
 * after `PREVIEW_LINE_MAX` characters. It is not the first line on purpose. An Agent often opens a report with a
 * heading of two or four characters ("Summary"), which says nothing on a row by itself; flattened, the heading is
 * followed by the words under it.
 *
 * The same rule runs in Rust (`src-tauri/src/preview_line.rs`), here, and in Swift (`AHMarkdown/PreviewLine.swift`),
 * and all three pass `ios/Fixtures/preview-line/cases.json` (`docs/architecture-invariants.md`). Change the fixture
 * first, then the three implementations.
 */

/** The longest preview a row carries, in Unicode characters (code points, not UTF-16 units). */
export const PREVIEW_LINE_MAX = 100;

/** Lines that carry no words: a code fence delimiter, a thematic break and the divider row of a table. */
const NOISE_LINES: readonly RegExp[] = [
  /^```/,
  /^(?:[-*_]\s*){3,}$/,
  /^\|?(?:\s*:?-{3,}:?\s*\|)+\s*(?::?-{3,}:?\s*\|?)?$/,
];

/**
 * What Markdown puts around the words of a line, taken off in this order. An underscore only marks emphasis at
 * the edge of a word, so `feature_flag` keeps its underscore. `\w` is spelled out because it is ASCII only in
 * JavaScript and Unicode in the other two languages.
 */
const MARKUP: ReadonlyArray<readonly [RegExp, string]> = [
  [/^(?:>\s*)+/, ""],
  [/^#{1,6}\s+/, ""],
  [/^[-*+]\s+(?:\[[ xX]\]\s+)?/, ""],
  [/!\[([^\]]*)\]\([^)]*\)/g, "$1"],
  [/\[([^\]]+)\]\([^)]*\)/g, "$1"],
  [/`([^`]+)`/g, "$1"],
  [/~~([^~]+)~~/g, "$1"],
  [/\*\*([^*]+)\*\*/g, "$1"],
  [/(^|[^A-Za-z0-9_])__([^_]+)__(?=[^A-Za-z0-9_]|$)/g, "$1$2"],
  [/\*([^*]+)\*/g, "$1"],
  [/(^|[^A-Za-z0-9_])_([^_]+)_(?=[^A-Za-z0-9_]|$)/g, "$1$2"],
  [/[`*]/g, ""],
];

/**
 * Flatten Markdown to one plain line: the words of every line, without the marks around them, joined by a space.
 * `stopAfter` bounds the work, not the result: once more than `stopAfter` characters are collected the rest of the
 * text is not read, so the result is cut at a line, and its first `stopAfter` characters are those of the whole.
 */
export function flattenMarkdown(raw: string, stopAfter = Number.POSITIVE_INFINITY): string {
  const parts: string[] = [];
  let length = 0;
  for (const source of raw.split(/\r\n?|\n/)) {
    const line = source.trim();
    if (!line || NOISE_LINES.some(pattern => pattern.test(line))) continue;
    let text = line;
    for (const [pattern, replacement] of MARKUP) text = text.replace(pattern, replacement);
    text = text.trim().replace(/\s+/g, " ");
    if (!text) continue;
    length += text.length + (parts.length ? 1 : 0);
    parts.push(text);
    // A character takes at most two UTF-16 units, so more than twice `stopAfter` units is more than `stopAfter` characters.
    if (length > stopAfter * 2) break;
  }
  return parts.join(" ");
}

/**
 * Cut `text` after `max` characters and mark the cut with an ellipsis. A space the cut lands on goes with it, so
 * there is never one in front of the ellipsis. It counts characters, not UTF-16 units, so an emoji is never split.
 */
export function clipPreview(text: string, max = PREVIEW_LINE_MAX): string {
  if (text.length <= max) return text;
  let end = 0;
  let count = 0;
  for (const char of text) {
    if (count === max) return `${text.slice(0, end).trimEnd()}…`;
    end += char.length;
    count += 1;
  }
  return text;
}

/** The one-line preview of `raw`: flattened, then cut after `max` characters. Empty when the text has no words. */
export function previewLine(raw: string, max = PREVIEW_LINE_MAX): string {
  return clipPreview(flattenMarkdown(raw, max), max);
}
