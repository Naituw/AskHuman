// Pure UTF-16 source coordinates. Importing this module must never load the WASM lexer.
export interface SourceLineIndex {
  fullText: string;
  lines: string[];
  lineStarts: number[];
  lineEnds: number[];
}

/** Like LiveTokenizer, even an empty document or a trailing terminator owns a final line. */
export function splitSourceLines(fullText: string): SourceLineIndex {
  const lines: string[] = [];
  const lineStarts = [0];
  const lineEnds: number[] = [];
  let start = 0;
  const breaks = /\r\n?|\n/g;
  for (let match; (match = breaks.exec(fullText)); ) {
    lines.push(fullText.slice(start, match.index));
    lineEnds.push(match.index);
    start = breaks.lastIndex;
    lineStarts.push(start);
  }
  lines.push(fullText.slice(start));
  lineEnds.push(fullText.length);
  return { fullText, lines, lineStarts, lineEnds };
}

/** Terminator offsets belong to the preceding line. */
export function lineIndexForOffset(lineStarts: readonly number[], offset: number): number {
  let lo = 0;
  let hi = lineStarts.length;
  while (lo + 1 < hi) {
    const mid = (lo + hi) >>> 1;
    if (lineStarts[mid] <= offset) lo = mid;
    else hi = mid;
  }
  return lo;
}

const basenames = new Map<string, string>();
const extensions = new Map<string, string>();
for (const [language, names] of Object.entries({
  makefile: "makefile gnumakefile bsdmakefile",
  cmake: "cmakelists.txt",
  toml: "cargo.lock pipfile poetry.lock uv.lock",
  ruby: "gemfile rakefile podfile fastfile brewfile vagrantfile",
  bash: ".bashrc .bash_profile .zshrc .zprofile .zshenv .profile",
  ini: ".gitignore .dockerignore .editorconfig .npmrc .gitconfig",
})) {
  for (const name of names.split(" ")) basenames.set(name, language);
}
for (const [language, names] of Object.entries({
  xml: "plist svg xaml csproj props targets",
  ini: "xcconfig properties cfg conf",
  typescript: "mts cts ets arkts",
  json: "jsonl ndjson",
  markdown: "mdown mkd",
  diff: "patch",
  html: "htm",
  kotlin: "kt kts",
  objc: "m mm",
})) {
  for (const name of names.split(" ")) extensions.set(name, language);
}
const ignored = new Set("txt log csv tsv plain plaintext text ansi mermaid mmd pbxproj lock".split(" "));

/** Cheap eligibility check. The lexer validates unknown extensions once loaded. */
export function filenameLanguageHint(filename: string | null | undefined): string | null {
  if (!filename) return null;
  const separator = Math.max(filename.lastIndexOf("/"), filename.lastIndexOf("\\"));
  const name = filename.slice(separator + 1).trim().toLowerCase();
  if (name === "dockerfile" || name.startsWith("dockerfile.") || name.endsWith(".dockerfile")) return "dockerfile";
  if (name === ".env" || name.startsWith(".env.")) return "dotenv";
  const exact = basenames.get(name);
  if (exact) return exact;
  const dot = name.lastIndexOf(".");
  if (dot <= 0) return null;
  const ext = name.slice(dot + 1);
  return !ext || ignored.has(ext) ? null : extensions.get(ext) ?? ext;
}

export interface SourceFindMatch {
  /** Zero-based first line, columns on that line and occurrence within it. */
  line: number;
  start: number;
  end: number;
  occurrence: number;
  /** Entire half-open match, including any original line terminators. */
  docStart: number;
  docEnd: number;
}

// Match findInDom.foldCase, including dotted I and context-sensitive Greek sigma.
function foldCase(text: string): string {
  if (!/[\u0130\u03a3]/.test(text)) {
    const lower = text.toLowerCase();
    if (lower.length === text.length) return lower;
  }
  let result = "";
  for (let i = 0; i < text.length; i++) {
    const lower = text[i].toLowerCase();
    result += lower.length === 1 ? lower : text[i];
  }
  return result;
}

export const SOURCE_FIND_MAX_MATCHES = 50_000;
export const SOURCE_LINE_MAX_FIND_SPANS = 500;

export function findSourceMatches(
  index: SourceLineIndex,
  query: string,
  caseSensitive: boolean,
  limit = SOURCE_FIND_MAX_MATCHES,
): SourceFindMatch[] {
  if (!query || limit <= 0) return [];
  const needle = caseSensitive ? query : foldCase(query);
  const multiline = /[\r\n]/.test(query);
  const texts = multiline ? [index.fullText] : index.lines;
  const matches: SourceFindMatch[] = [];
  for (let i = 0; i < texts.length && matches.length < limit; i++) {
    const text = caseSensitive ? texts[i] : foldCase(texts[i]);
    for (let at = text.indexOf(needle); at !== -1; at = text.indexOf(needle, at + needle.length)) {
      const docStart = index.lineStarts[i] + at;
      const docEnd = docStart + needle.length;
      const line = multiline ? lineIndexForOffset(index.lineStarts, docStart) : i;
      const previous = matches[matches.length - 1];
      const base = index.lineStarts[line];
      matches.push({
        line, docStart, docEnd,
        start: Math.min(docStart, index.lineEnds[line]) - base,
        end: Math.min(docEnd, index.lineEnds[line]) - base,
        occurrence: previous?.line === line ? previous.occurrence + 1 : 0,
      });
      if (matches.length >= limit) break;
    }
  }
  return matches;
}

/** Intersect sorted document Find hits with one line, bounding dense lines while keeping the current hit visible. */
export function findsOnSourceLine(
  matches: readonly SourceFindMatch[],
  currentIndex: number,
  lineStart: number,
  lineEnd: number,
  maxSpans = SOURCE_LINE_MAX_FIND_SPANS,
): LineFindSpan[] {
  if (!matches.length || lineStart >= lineEnd || maxSpans <= 0) return [];
  let lo = 0, hi = matches.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (matches[mid].docEnd <= lineStart) lo = mid + 1;
    else hi = mid;
  }
  const spans: LineFindSpan[] = [];
  let includedCurrent = false;
  for (let i = lo; i < matches.length && matches[i].docStart < lineEnd; i++) {
    if (spans.length >= maxSpans) break;
    const isCurrent = i === currentIndex;
    if (isCurrent) includedCurrent = true;
    spans.push({
      start: Math.max(0, matches[i].docStart - lineStart),
      end: Math.min(lineEnd, matches[i].docEnd) - lineStart,
      current: isCurrent,
    });
  }
  if (!includedCurrent && currentIndex >= lo && currentIndex < matches.length) {
    const hit = matches[currentIndex];
    if (hit.docStart < lineEnd && hit.docEnd > lineStart) {
      spans.push({
        start: Math.max(0, hit.docStart - lineStart),
        end: Math.min(lineEnd, hit.docEnd) - lineStart,
        current: true,
      });
    }
  }
  return spans;
}

export interface SourceNoteInput {
  id: number;
  start: number;
  end: number;
  quote: string;
}

export interface SourceNotePlacement {
  id: number;
  start: number;
  end: number;
  located: boolean;
}

// Keep the quote format in sync with annotations.ts. Limits count code points, offsets count UTF-16 units.
const QUOTE_LIMIT = 2000;
const HEAD = Math.floor((QUOTE_LIMIT - 1) / 2);
export function sourceQuote(text: string): string {
  const folded = text.replace(/\s+/g, " ").trim();
  if (folded.length <= QUOTE_LIMIT) return folded;
  const chars = Array.from(folded);
  if (chars.length <= QUOTE_LIMIT) return folded;
  return chars.slice(0, HEAD).join("") + "…" + chars.slice(HEAD + 1 - QUOTE_LIMIT).join("");
}

function foldWithMap(text: string) {
  const offsets = new Uint32Array(text.length);
  let count = 0;
  let inSpace = false;
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    const space = c <= 32 || (c > 126 && /\s/.test(text[i]));
    if (!space || !inSpace) offsets[count++] = i;
    inSpace = space;
  }
  return { text: text.replace(/[\s\x00-\x1f]+/g, " "), offsets };
}

/** Reserve all still-valid passages before looking for the closest unused occurrence of each lost quote. */
export function relocateSourceNotes(fullText: string, notes: readonly SourceNoteInput[]): SourceNotePlacement[] {
  const result = notes.map(({ id, start, end }) => ({ id, start, end, located: false }));
  const ordered = notes.map((_, i) => i).sort((a, b) => notes[a].start - notes[b].start);
  const taken: SourceNotePlacement[] = [];
  const overlaps = (a: number, b: number) => taken.some(p => p.start < b && a < p.end);
  for (const i of ordered) {
    const { start, end, quote } = notes[i];
    if (start >= 0 && start < end && end <= fullText.length &&
        sourceQuote(fullText.slice(start, end)) === quote && !overlaps(start, end)) {
      result[i].located = true;
      taken.push(result[i]);
    }
  }
  let folded: ReturnType<typeof foldWithMap> | undefined;
  for (const i of ordered) {
    const { quote, start } = notes[i];
    if (result[i].located || !quote) continue;
    const chars = Array.from(quote);
    if (chars.length === QUOTE_LIMIT && chars[HEAD] === "…") continue;
    folded ??= foldWithMap(fullText);
    const { text, offsets } = folded;
    let distance = Infinity;
    for (let at = text.indexOf(quote); at !== -1; at = text.indexOf(quote, at + 1)) {
      const a = offsets[at];
      const b = offsets[at + quote.length - 1] + 1;
      if (Math.abs(a - start) < distance && !overlaps(a, b)) {
        distance = Math.abs(a - start);
        result[i] = { id: notes[i].id, start: a, end: b, located: true };
      }
      if (a >= start && a - start >= distance) break;
    }
    if (result[i].located) taken.push(result[i]);
  }
  return result;
}

interface LineSpan { start: number; end: number }
export interface SourceTokenRun extends LineSpan { style: string }
export interface LineFindSpan extends LineSpan { current: boolean }
export interface LineAnnotationSpan extends LineSpan { id: number; n: number; isLast: boolean }
export interface LineDraftSpan extends LineSpan {}

export function sliceNotesByLine(
  index: SourceLineIndex,
  placements: readonly (SourceNotePlacement & { n: number })[],
): Map<number, LineAnnotationSpan[]> {
  const byLine = new Map<number, LineAnnotationSpan[]>();
  for (const note of placements) {
    if (!note.located) continue;
    let last: LineAnnotationSpan | undefined;
    for (let i = lineIndexForOffset(index.lineStarts, note.start); index.lineStarts[i] < note.end; i++) {
      const base = index.lineStarts[i];
      const start = Math.max(0, note.start - base);
      const end = Math.min(note.end, index.lineEnds[i]) - base;
      if (start >= end) continue;
      const spans = byLine.get(i) ?? [];
      last = { start, end, id: note.id, n: note.n, isLast: false };
      spans.push(last);
      byLine.set(i, spans);
    }
    if (last) last.isLast = true;
  }
  return byLine;
}

export function escapeSourceHtml(text: string): string {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;").replace(/'/g, "&#39;").replace(/\r/g, "&#13;");
}

/** Each layer has disjoint intervals. Sweep their common boundaries once, even for dense Find hits. */
export function renderDecoratedLineHtml(
  lineText: string,
  tokens: readonly SourceTokenRun[] | null,
  { finds = [], notes = [], draft }: {
    finds?: readonly LineFindSpan[];
    notes?: readonly LineAnnotationSpan[];
    draft?: LineDraftSpan | null;
  } = {},
): string {
  const length = lineText.length;
  if (!length || (!tokens?.length && !finds.length && !notes.length && !draft)) return escapeSourceHtml(lineText);
  const boundaries = new Set([0, length]);
  function layer<T extends LineSpan>(spans: readonly T[]) {
    let sorted = true;
    for (let i = 0; i < spans.length; i++) {
      const { start, end } = spans[i];
      if (start > 0 && start < length) boundaries.add(start);
      if (end > 0 && end < length) boundaries.add(end);
      if (i && start < spans[i - 1].start) sorted = false;
    }
    if (!sorted) spans = [...spans].sort((a, b) => a.start - b.start);
    let i = 0;
    return (at: number) => {
      while (i < spans.length && spans[i].end <= at) i++;
      return spans[i]?.start <= at ? spans[i] : undefined;
    };
  }
  const tokenAt = layer(tokens ?? []);
  const findAt = layer(finds);
  const noteAt = layer(notes);
  const draftAt = layer(draft ? [draft] : []);
  const points = [...boundaries].sort((a, b) => a - b);
  let html = "";
  for (let i = 1; i < points.length; i++) {
    const a = points[i - 1], b = points[i];
    const token = tokenAt(a), find = findAt(a), note = noteAt(a);
    let part = escapeSourceHtml(lineText.slice(a, b));
    if (token?.style) part = `<span class="ah-hl" style="${escapeSourceHtml(token.style)}">${part}</span>`;
    if (find) part = `<mark class="popup-find-hit${find.current ? " popup-find-hit-current" : ""}">${part}</mark>`;
    if (note) {
      const last = note.isLast && b === Math.min(note.end, length);
      part = `<mark class="an-mark${last ? " an-last" : ""}" data-annotation-id="${note.id}" data-annotation-n="${note.n}">${part}</mark>`;
    }
    if (draftAt(a)) part = `<mark class="an-draft" data-annotation-draft="1">${part}</mark>`;
    html += part;
  }
  return html;
}

export const SOURCE_CHUNK_LINES = 80;
export const SOURCE_INLINE_MOUNT_MAX_LINES = 400;

/** Chunk ranges are half-open. Each entry in tops is a chunk boundary, including the document end. */
export class ChunkVirtualizer {
  private tops = [0];
  private lineCount = 0;
  private lineHeight = 0;
  private wrappedTops: Float64Array | null = null;

  estimate(lineCount: number, lineLengths: readonly number[], lineHeight: number, wrap: boolean, colsPerLine: number) {
    this.lineCount = lineCount;
    this.lineHeight = lineHeight;
    const wrapped = wrap ? new Float64Array(lineCount + 1) : null;
    this.wrappedTops = wrapped;
    if (wrapped) {
      const cols = Math.max(1, colsPerLine);
      let rows = 0;
      for (let i = 0; i < lineCount; i++) {
        rows += Math.max(1, Math.ceil(lineLengths[i] / cols));
        wrapped[i + 1] = rows * lineHeight;
      }
    }
    this.tops = [0];
    for (let i = 0; i < lineCount; i += SOURCE_CHUNK_LINES) {
      const end = Math.min(lineCount, i + SOURCE_CHUNK_LINES);
      this.tops.push(wrapped ? wrapped[end] : end * lineHeight);
    }
    return this;
  }

  totalHeight(): number {
    return this.tops[this.tops.length - 1];
  }

  visibleChunks(
    scrollTop: number,
    viewportHeight: number,
    overscanPx: number,
    pinChunks?: { startChunk: number; endChunk: number } | null,
  ) {
    const count = this.tops.length - 1;
    if (this.lineCount <= SOURCE_INLINE_MOUNT_MAX_LINES) {
      return { startChunk: 0, endChunk: count, topSpacer: 0, bottomSpacer: 0 };
    }
    const top = Math.max(0, scrollTop - overscanPx);
    const bottom = Math.min(this.totalHeight(), scrollTop + viewportHeight + overscanPx);
    let startChunk = Math.min(count - 1, lineIndexForOffset(this.tops, top));
    const end = lineIndexForOffset(this.tops, bottom);
    let endChunk = Math.max(startChunk + 1, this.tops[end] < bottom ? end + 1 : end);
    if (pinChunks) {
      const pinStart = Math.max(0, Math.min(count - 1, pinChunks.startChunk));
      const pinEnd = Math.max(pinStart + 1, Math.min(count, pinChunks.endChunk));
      const nextStart = Math.min(startChunk, pinStart);
      const nextEnd = Math.max(endChunk, pinEnd);
      if (nextEnd - nextStart <= (endChunk - startChunk) + 8) {
        startChunk = nextStart;
        endChunk = nextEnd;
      }
    }
    return {
      startChunk, endChunk, topSpacer: this.tops[startChunk],
      bottomSpacer: this.totalHeight() - this.tops[endChunk],
    };
  }

  updateChunkHeight(chunkIndex: number, measuredHeight: number): number {
    const delta = measuredHeight - (this.tops[chunkIndex + 1] - this.tops[chunkIndex]);
    if (Math.abs(delta) < 0.5) return 0;
    for (let i = chunkIndex + 1; i < this.tops.length; i++) this.tops[i] += delta;
    return delta;
  }

  scrollTopForLine(lineIndex: number): number {
    if (lineIndex >= this.lineCount) return this.totalHeight();
    const chunk = Math.floor(lineIndex / SOURCE_CHUNK_LINES);
    const start = chunk * SOURCE_CHUNK_LINES;
    const top = this.tops[chunk];
    const wrapped = this.wrappedTops;
    if (!wrapped) return top + (lineIndex - start) * this.lineHeight;
    // Preserve relative estimates inside a measured chunk until the caller can use the mounted row.
    const end = Math.min(start + SOURCE_CHUNK_LINES, this.lineCount);
    const ratio = (wrapped[lineIndex] - wrapped[start]) / (wrapped[end] - wrapped[start]);
    return top + ratio * (this.tops[chunk + 1] - top);
  }
}
