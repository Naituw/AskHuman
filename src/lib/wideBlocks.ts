import type { HtmlTextPick } from "./htmlAnnotations";

export interface InlineBlockPayload {
  /** Consumed by the viewer when opening a selection from an inline frame. */
  htmlSelection?: HtmlTextPick;
  id: string;
  kind: "code" | "table" | "mermaid" | "html";
  title: string;
  language?: string;
  text: string;
  html?: string;
  cols?: number;
  rows?: number;
  wrapped?: boolean;
  cardView?: boolean;
  gridOnly?: boolean;
  /** 0-based index among fenced HTML blocks in the message (for inline HTML annotations). */
  blockIndex?: number;
  /**
   * How the message shows an `html` block: an automatic preview takes the app's type and colours, a manual one is
   * a page drawn as written. The expanded view keeps the look the block had in the message.
   */
  htmlPreview?: "auto" | "manual";
}

/** What the wrapper of a fenced HTML block in the message says about how the block is shown. */
export function htmlPreviewOf(wrapper: HTMLElement | null | undefined): "auto" | "manual" {
  return wrapper?.dataset.htmlPreview === "manual" ? "manual" : "auto";
}

const textLanguages = new Set(["", "text", "txt", "plain", "plaintext", "markdown", "md", "log", "output", "prompt", "quote", "note", "doc"]);

export function isTextLanguage(language: string | null | undefined): boolean {
  const tag = (language ?? "").trim().split(/\s+/, 1)[0].toLowerCase();
  return textLanguages.has(tag);
}

// BMP East_Asian_Width W/F ranges, shared with the WebMarkdown heuristic.
// Supplementary characters already occupy two UTF-16 offsets when matching fields.
const wideCharacter = new RegExp('[\u1100-\u115F\u231A-\u231B\u2329-\u232A\u23E9-\u23EC\u23F0\u23F3\u25FD-\u25FE\u2614-\u2615' +
  '\u2630-\u2637\u2648-\u2653\u267F\u268A-\u268F\u2693\u26A1\u26AA-\u26AB\u26BD-\u26BE\u26C4-\u26C5' +
  '\u26CE\u26D4\u26EA\u26F2-\u26F3\u26F5\u26FA\u26FD\u2705\u270A-\u270B\u2728\u274C\u274E' +
  '\u2753-\u2755\u2757\u2795-\u2797\u27B0\u27BF\u2B1B-\u2B1C\u2B50\u2B55\u2E80-\u2E99\u2E9B-\u2EF3' +
  '\u2F00-\u2FD5\u2FF0-\u303E\u3041-\u3096\u3099-\u30FF\u3105-\u312F\u3131-\u318E\u3190-\u31E5' +
  '\u31EF-\u321E\u3220-\u3247\u3250-\uA48C\uA490-\uA4C6\uA960-\uA97C\uAC00-\uD7A3\uF880-\uF881' +
  '\uF8A1-\uF8D6\uF900-\uFAFF\uFE10-\uFE19\uFE30-\uFE52\uFE54-\uFE66\uFE68-\uFE6B\uFF01-\uFF60' +
  '\uFFE0-\uFFE6]', 'g');

export function shouldDefaultWrap(language: string | null | undefined, text: string): boolean {
  if (!isTextLanguage(language) || /[\u2500-\u257f]/.test(text)) return false;

  let borders = 0;
  let pipeRows = 0;
  const alignedLines = new Map<number, number>();
  for (const line of text.split("\n")) {
    if (/^\s*\+[-=+]+\+\s*$/.test(line) && ++borders >= 2) return false;
    if (/^\s*\|.*\|\s*$/.test(line) && ++pipeRows >= 2) return false;

    if (!line.includes("   ")) continue;
    // Doubling wide characters makes the offsets of the gap ends terminal display columns.
    const columns = line.replace(wideCharacter, "$&$&");
    const centers = new Set<number>();
    for (const gap of columns.matchAll(/\S {3,}(?=\S)/g)) {
      const column = gap.index + gap[0].length;
      for (let center = column - 2; center <= column + 2; center++) centers.add(center);
    }
    for (const center of centers) {
      const count = (alignedLines.get(center) ?? 0) + 1;
      if (count === 3) return false;
      alignedLines.set(center, count);
    }
  }
  return true;
}

function destination(path: string): string {
  const escaped = path.replace(/\\/g, "\\\\");
  return /[\s()<>]/.test(path) ? `<${escaped.replace(/[<>]/g, "\\$&")}>` : escaped;
}

/** Serialize the original cells in either layout. Highlight wrappers are transparent. */
function cellText(node: Node): string {
  if (node.nodeType === Node.TEXT_NODE) {
    const text = node.textContent!.replace(/\\/g, "\\\\").replace(/<(?=[a-z/])/gi, "\\<");
    return node.parentElement?.closest("a[href]") ? text.replace(/[\[\]]/g, "\\$&") : text;
  }
  if (node.nodeName === "BR") return "<br>";
  if (node instanceof HTMLImageElement) {
    const src = node.getAttribute("data-local-image") || node.getAttribute("src");
    const alt = node.alt.replace(/[\\[\]]/g, "\\$&");
    return src ? `![${alt}](${destination(src)})` : alt;
  }
  if (node.nodeName === "CODE") {
    const text = node.textContent!;
    const fence = "`".repeat(1 + (text.match(/`+/g) ?? []).reduce((n, run) => Math.max(n, run.length), 0));
    const pad = /^`|`$/.test(text) || (/^ .* $/s.test(text) && /\S/.test(text)) ? " " : "";
    return fence + pad + text + pad + fence;
  }
  const text = Array.from(node.childNodes, cellText).join("");
  if (node instanceof HTMLAnchorElement) {
    const href = node.getAttribute("data-local-link") || node.getAttribute("href");
    if (href) return `[${text}](${destination(href)})`;
  }
  return text;
}

export function serializeTableToMarkdown(table: HTMLTableElement): string {
  const original = table.closest<HTMLElement>(".table-block")?.dataset.htmlTable;
  if (original) return original;
  const rows = [...Array.from(table.tHead?.rows ?? []), ...Array.from(table.tBodies).flatMap(body => Array.from(body.rows))];
  if (!rows.length) return "";
  const rowText = (cells: string[]) => `| ${cells.join(" | ")} |`;
  const lines = rows.map(row => rowText(Array.from(row.cells, cell =>
    cellText(cell).trim().replace(/[^\S\n]*[\r\n]+\s*/g, " ").replace(/\|/g, "\\|"),
  )));
  lines.splice(1, 0, rowText(Array.from(rows[0].cells, () => "---")));
  return lines.join("\n");
}

const FIT_SHORT_COL_MAX_RATIO = 0.28;
const FIT_SHORT_COL_MIN_CAP_PX = 120;
const FIT_CAPPED_COL_MIN_PX = 120;

/**
 * Compute explicit `<col>` widths (in px, or `null` for `auto`) for a table that fits inside
 * `containerWidth` when measured under `cellCap`.
 *
 * - All columns uncapped: returns `null` so the browser stretches short columns proportionally.
 * - Single capped column: pins uncapped short columns to `min(width, max(120, 28% * containerWidth))`
 *   and leaves the lone long column `auto` to absorb all remaining width.
 * - Multiple capped columns: pins uncapped short columns first, then allocates remaining space
 *   across capped columns using cube-root (`u^(1/3)`) water-filling weights with a `<= u_i` upper
 *   cap (preventing empty bloat on wide viewports) and a `120px` readable floor, leaving only the
 *   single widest capped column `auto` so WebKit never crushes a medium column against a huge cell.
 */
export function computeFitTableColumnWidths(
  colWidths: readonly number[],
  containerWidth: number,
  cellCap: number,
  uncappedWidths?: readonly number[],
): Array<number | null> | null {
  if (colWidths.length < 2 || containerWidth <= 0 || cellCap <= 0) return null;
  const capThreshold = cellCap - 1;
  let cappedCount = 0;
  let uncappedCount = 0;
  const capped = colWidths.map(width => {
    if (width <= 0) return null;
    const hit = width >= capThreshold;
    if (hit) cappedCount += 1;
    else uncappedCount += 1;
    return hit;
  });
  if (capped.some(hit => hit === null) || cappedCount === 0) return null;
  const softCap = Math.max(FIT_SHORT_COL_MIN_CAP_PX, Math.floor(containerWidth * FIT_SHORT_COL_MAX_RATIO));

  if (cappedCount === 1) {
    if (uncappedCount === 0) return null;
    return colWidths.map((width, index) => (capped[index] ? null : Math.ceil(Math.min(width, softCap))));
  }

  const result: Array<number | null> = new Array(colWidths.length).fill(null);
  let usedUncapped = 0;
  const cappedIndices: number[] = [];
  for (let i = 0; i < colWidths.length; i++) {
    if (capped[i]) {
      cappedIndices.push(i);
    } else {
      const pinned = Math.ceil(Math.min(colWidths[i], softCap));
      result[i] = pinned;
      usedUncapped += pinned;
    }
  }

  let remaining = containerWidth - usedUncapped;
  if (remaining <= 0) return null;

  const natural = new Map<number, number>();
  let widestIdx = cappedIndices[0];
  for (const idx of cappedIndices) {
    const rawUncapped = uncappedWidths && uncappedWidths[idx] > colWidths[idx] ? uncappedWidths[idx] : colWidths[idx];
    const width = Math.max(colWidths[idx], rawUncapped);
    natural.set(idx, width);
    if (width >= (natural.get(widestIdx) ?? 0)) widestIdx = idx;
  }

  let active = [...cappedIndices];
  const allocated = new Map<number, number>();
  while (active.length > 0) {
    const sumNatural = active.reduce((acc, idx) => acc + (natural.get(idx) ?? 0), 0);
    const weights = active.map(idx => Math.cbrt(natural.get(idx) ?? 1));
    const sumWeights = weights.reduce((acc, weight) => acc + weight, 0) || 1;
    const minShare = Math.min(FIT_CAPPED_COL_MIN_PX, Math.floor(remaining / active.length));

    let lockedAny = false;
    if (active.length > 1 && sumNatural > remaining) {
      const nextActive: number[] = [];
      for (let k = 0; k < active.length; k++) {
        const idx = active[k];
        const share = (remaining * weights[k]) / sumWeights;
        const capU = natural.get(idx) ?? share;
        if (share >= capU) {
          const px = Math.ceil(capU);
          allocated.set(idx, px);
          remaining -= px;
          lockedAny = true;
        } else {
          nextActive.push(idx);
        }
      }
      if (lockedAny) {
        active = nextActive;
        continue;
      }
    }

    if (active.length > 1) {
      const nextActive: number[] = [];
      for (let k = 0; k < active.length; k++) {
        const idx = active[k];
        const share = (remaining * weights[k]) / sumWeights;
        const floorPx = Math.min(natural.get(idx) ?? minShare, minShare);
        if (share < floorPx) {
          const px = Math.ceil(floorPx);
          allocated.set(idx, px);
          remaining -= px;
          lockedAny = true;
        } else {
          nextActive.push(idx);
        }
      }
      if (lockedAny) {
        active = nextActive;
        continue;
      }
    }

    for (let k = 0; k < active.length; k++) {
      const idx = active[k];
      allocated.set(idx, Math.max(1, Math.round((remaining * weights[k]) / sumWeights)));
    }
    break;
  }

  for (const idx of cappedIndices) {
    result[idx] = idx === widestIdx ? null : (allocated.get(idx) ?? null);
  }
  return result;
}

/**
 * Express a fitted `<col>` width as a percentage of `containerWidth` (up to 4 decimals).
 * Percentage widths are scale-invariant under WebKit page zoom and fractional GTK DPI,
 * avoiding WebCore `AutoTableLayout`'s over-scaling of fixed `px` `<col>` widths.
 */
export function formatFitTableColumnWidth(colWidth: number, containerWidth: number): string {
  if (containerWidth > 0 && Number.isFinite(containerWidth)) {
    const pct = Math.min(100, (colWidth / containerWidth) * 100);
    return `${Number(pct.toFixed(4))}%`;
  }
  return `${colWidth}px`;
}
