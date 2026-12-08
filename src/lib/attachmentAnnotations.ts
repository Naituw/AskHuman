// Pure helpers for attachment & image annotations (docs/specs/attachment-annotations.md).
// Kept separate from `src/lib/annotations.ts` so the iOS WebMarkdown bundle checksum stays stable.
import type {
  AttachmentAnnotationGroup,
  AttachmentAnnotationTarget,
  DiffSide,
  ImageMark,
  ImageMarkGeometry,
  TextAttachmentEntry,
} from "./types";

/** Maximum notes/marks allowed on a single attachment or image (spec A15). */
export const MAX_ATTACHMENT_ANNOTATIONS_PER_TARGET = 50;
/** Maximum total annotations per request across message + all attachments/images (spec A15). */
export const MAX_TOTAL_ANNOTATIONS = 300;
/** Maximum characters per note body. */
export const MAX_ATTACHMENT_NOTE_CHARS = 2000;

export type ImageAnnotationTool = "browse" | "box" | "arrow" | "pin";

export function clampUnit(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.max(0, Math.min(1, value));
}

/** Stable grouping key for one attachment, linked file, or reply image target. */
export function targetKey(target: AttachmentAnnotationTarget): string {
  switch (target.kind) {
    case "attachment":
      if (target.path) return `att:path:${target.path}`;
      if (target.assetId) return `att:asset:${target.assetId}`;
      return `att:idx:${target.index ?? 0}`;
    case "linkedFile":
      return `link:${target.path}`;
    case "replyImage":
      return `reply:${target.questionIndex}:${target.imageIndex ?? 0}`;
    case "inlineHtml":
      return `inline-html:${target.blockIndex}`;
  }
}

export function basenameOf(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

/** Display label shown as a group heading in the unified drawer and history detail. */
export function targetLabel(target: AttachmentAnnotationTarget, fallbackReply = "Reply image"): string {
  switch (target.kind) {
    case "attachment":
      return target.name || (target.path ? basenameOf(target.path) : `Attachment ${(target.index ?? 0) + 1}`);
    case "linkedFile":
      return target.name || basenameOf(target.path);
    case "replyImage":
      return target.filename || `${fallbackReply} ${(target.imageIndex ?? 0) + 1}`;
    case "inlineHtml":
      return target.label || `HTML preview #${target.blockIndex + 1}`;
  }
}

/** Continuously renumbers image marks `1..N` in place (spec A13). */
export function renumberMarks<T extends { number: number }>(marks: T[]): T[] {
  return marks.map((mark, index) => ({ ...mark, number: index + 1 }));
}

export function isValidGeometry(geom: ImageMarkGeometry): boolean {
  switch (geom.kind) {
    case "box":
      return (
        Number.isFinite(geom.x) &&
        Number.isFinite(geom.y) &&
        Number.isFinite(geom.w) &&
        Number.isFinite(geom.h) &&
        geom.w > 0.002 &&
        geom.h > 0.002
      );
    case "arrow":
      return (
        Number.isFinite(geom.x1) &&
        Number.isFinite(geom.y1) &&
        Number.isFinite(geom.x2) &&
        Number.isFinite(geom.y2) &&
        Math.hypot(geom.x2 - geom.x1, geom.y2 - geom.y1) > 0.005
      );
    case "pin":
      return Number.isFinite(geom.x) && Number.isFinite(geom.y);
  }
}

/** Formats a single text entry's source location (`L42-L45`, `## Heading`, `new L18`). */
export function formatTextLocation(
  entry: Pick<TextAttachmentEntry, "lineStart" | "lineEnd" | "heading" | "diffSide">,
): string | null {
  let linePart: string | null = null;
  if (entry.lineStart && entry.lineStart > 0) {
    linePart =
      entry.lineEnd && entry.lineEnd > entry.lineStart
        ? `L${entry.lineStart}-L${entry.lineEnd}`
        : `L${entry.lineStart}`;
  }
  if (entry.diffSide && linePart) {
    linePart = `${entry.diffSide} ${linePart}`;
  }
  if (entry.heading && linePart) return `${entry.heading}, ${linePart}`;
  return entry.heading ?? linePart;
}

/** Computes 1-based line numbers for a character offset range inside plain/raw source text. */
export function computeRawLineRange(
  sourceText: string,
  startOffset: number,
  endOffset: number,
): { lineStart: number; lineEnd: number } {
  const safeStart = Math.max(0, Math.min(sourceText.length, startOffset));
  const safeEnd = Math.max(safeStart, Math.min(sourceText.length, endOffset));
  let lineStart = 1;
  for (let i = 0; i < safeStart; i++) {
    if (sourceText.charCodeAt(i) === 10) lineStart++;
  }
  let lineEnd = lineStart;
  // Do not count a trailing newline right at endOffset as an extra line.
  const scanEnd = safeEnd > safeStart && sourceText.charCodeAt(safeEnd - 1) === 10 ? safeEnd - 1 : safeEnd;
  for (let i = safeStart; i < scanEnd; i++) {
    if (sourceText.charCodeAt(i) === 10) lineEnd++;
  }
  return { lineStart, lineEnd };
}

/**
 * Finds the nearest preceding Markdown heading (`h1..h6`) in document order before `range` inside
 * `root`, formatted as `## Heading Text` (spec A14).
 */
export function findNearestHeading(root: HTMLElement, range: Range): string | undefined {
  const headings = Array.from(root.querySelectorAll<HTMLElement>("h1, h2, h3, h4, h5, h6"));
  if (headings.length === 0) return undefined;
  let nearest: HTMLElement | null = null;
  for (const h of headings) {
    const pos = h.compareDocumentPosition(range.startContainer);
    if (h === range.startContainer || h.contains(range.startContainer)) {
      nearest = h;
      break;
    }
    if (pos & Node.DOCUMENT_POSITION_FOLLOWING) {
      nearest = h;
    } else if (pos & Node.DOCUMENT_POSITION_PRECEDING) {
      break;
    }
  }
  if (!nearest) return undefined;
  const level = Number(nearest.tagName.slice(1));
  const text = (nearest.textContent ?? "").replace(/\s+/g, " ").trim();
  if (!text || !Number.isInteger(level) || level < 1 || level > 6) return undefined;
  return `${"#".repeat(level)} ${text.slice(0, 120)}`;
}

/** Extracts 1-based line numbers and old/new side from a selection inside `AttachmentDiffPreview`. */
export function extractDiffSelectionLocation(
  root: HTMLElement,
  range: Range,
): { lineStart?: number; lineEnd?: number; diffSide?: DiffSide } {
  const rowOf = (node: Node): HTMLElement | null => {
    const el = node instanceof Element ? node : node.parentElement;
    const row = el?.closest<HTMLElement>(".attachment-diff-line");
    return row && root.contains(row) ? row : null;
  };
  const startRow = rowOf(range.startContainer);
  const endRow = rowOf(range.endContainer) ?? startRow;
  if (!startRow) return {};
  const sideAttr = startRow.dataset.diffSide;
  const diffSide: DiffSide | undefined = sideAttr === "old" || sideAttr === "new" ? sideAttr : undefined;
  const pickLine = (row: HTMLElement | null): number | undefined => {
    if (!row) return undefined;
    const primary = diffSide === "old" ? row.dataset.oldLine : row.dataset.newLine || row.dataset.oldLine;
    const n = Number(primary);
    return Number.isInteger(n) && n > 0 ? n : undefined;
  };
  const s = pickLine(startRow);
  const e = pickLine(endRow) ?? s;
  if (!s) return { diffSide };
  return {
    lineStart: Math.min(s, e ?? s),
    lineEnd: Math.max(s, e ?? s),
    diffSide,
  };
}

/** Counts total individual annotations/marks across attachment groups. */
export function countAttachmentGroups(groups?: ReadonlyArray<AttachmentAnnotationGroup> | null): number {
  if (!groups?.length) return 0;
  let total = 0;
  for (const g of groups) {
    total += g.kind === "image" ? g.marks.length : g.entries.length;
  }
  return total;
}

/** Human-readable short summary of one image mark's geometry kind. */
export function markKindKey(mark: Pick<ImageMark, "geometry">): "box" | "arrow" | "pin" {
  return mark.geometry.kind;
}

/** Formats attachment annotation groups as readable plain text (used for history copy). */
export function formatAttachmentGroupsPlainText(
  groups: ReadonlyArray<AttachmentAnnotationGroup>,
): string {
  const blocks: string[] = [];
  for (const group of groups) {
    if (group.kind === "text" && group.entries.length > 0) {
      const label = group.target.kind === "attachment"
        ? group.target.path || group.target.name || "attachment"
        : group.target.kind === "linkedFile"
          ? group.target.path
          : targetLabel(group.target);
      if (group.entries.length === 1) {
        const loc = formatTextLocation(group.entries[0]);
        const head = loc ? `# ${label} (${loc})` : `# ${label}`;
        blocks.push(`${head}\n> ${group.entries[0].quote}\n${group.entries[0].note}`);
      } else {
        const items = group.entries.map((entry) => {
          const loc = formatTextLocation(entry);
          const body = `> ${entry.quote}\n${entry.note}`;
          return loc ? `(${loc})\n${body}` : body;
        });
        blocks.push(`# ${label}\n${items.join("\n\n")}`);
      }
    } else if (group.kind === "image" && group.marks.length > 0) {
      const primary = group.annotatedPath || group.originalPath || targetLabel(group.target);
      const items = group.marks.map((mark) => {
        const head = `[${mark.number}] ${mark.geometry.kind}`;
        return mark.note ? `${head}\n${mark.note}` : head;
      });
      blocks.push(`# ${primary}\n${items.join("\n\n")}`);
    } else if (group.kind === "html" && group.entries.length > 0) {
      const label = targetLabel(group.target);
      const items = group.entries.map((entry) => {
        const title =
          entry.kind === "element"
            ? `${entry.label} (${entry.selector})`
            : entry.kind === "area"
              ? `area (${entry.bbox.w}×${entry.bbox.h})`
              : `"${entry.quote}" (${entry.selector})`;
        const head = `[${entry.number}] ${title}`;
        return entry.note ? `${head}\n${entry.note}` : head;
      });
      blocks.push(`# ${label}\n${items.join("\n\n")}`);
    }
  }
  return blocks.join("\n\n");
}
