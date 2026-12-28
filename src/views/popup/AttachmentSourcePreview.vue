<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, onUpdated, ref, shallowRef, watch } from "vue";
import { MARK_ATTR, scrollFindMarkIntoView } from "../../lib/findInDom";
import { codeHighlightReady, createSourceHighlighter, ensureCodeHighlightReady } from "../../lib/markdown";
import {
  ChunkVirtualizer, SOURCE_CHUNK_LINES, filenameLanguageHint, findSourceMatches, findsOnSourceLine, lineIndexForOffset,
  relocateSourceNotes, renderDecoratedLineHtml, sliceNotesByLine, sourceQuote, splitSourceLines,
  type SourceFindMatch, type SourceNoteInput, type SourceNotePlacement, type SourceTokenRun,
} from "../../lib/sourceModel";

interface FindResult { total: number; current: number }
export interface SourceFindHandle {
  find(query: string, caseSensitive: boolean, navigate: boolean, startIndex?: number): FindResult;
  findGo(delta: number): FindResult;
  findClear(): void;
  findSelection(): string;
  currentSelectionAnchor(): {
    start: number; end: number; quote: string; lineStart: number; lineEnd: number; overlapId: number | null;
  } | null;
  scrollToNote(noteId: number, flash?: boolean): boolean;
  noteAnchorRect(noteId: number | null): { left: number; top: number; bottom: number } | null;
  relocatedNotes(): SourceNotePlacement[];
  syncScroll(top: number, left: number): Promise<void>;
}

const props = defineProps<{
  text: string;
  filename?: string | null;
  language?: string | null;
  viewport: HTMLElement | null;
  wrap: boolean;
  notes: SourceNoteInput[];
  draft?: { start: number; end: number } | null;
}>();

const root = ref<HTMLElement | null>(null);
const list = ref<HTMLElement | null>(null);
const index = computed(() => splitSourceLines(props.text));
const gutter = computed(() => Math.max(3, String(index.value.lines.length).length + 1));
const lengths = computed(() => index.value.lines.map(line => line.length));
const layout = new ChunkVirtualizer();
const lineHeight = 21;
// Border-box size stays invariant when an 11px horizontal scrollbar appears on wide chunks.
const height = () => props.viewport?.offsetHeight || props.viewport?.clientHeight || 620;
// The list starts below both the source padding and any degraded-preview notice.
const listTop = () => list.value?.offsetTop ?? 0;
const scrollTop = () => (props.viewport?.scrollTop ?? 0) - listTop();
const rowFor = (line: number) => list.value?.querySelector<HTMLElement>(`.ah-src-row[data-line="${line + 1}"]`);

let columns = 0;
function wrapColumns() {
  const width = props.viewport?.offsetWidth || props.viewport?.clientWidth || 720;
  return Math.max(1, Math.floor((width - 40) / (12 * 0.6)) - gutter.value);
}
function estimate() {
  columns = wrapColumns();
  layout.estimate(index.value.lines.length, props.wrap ? lengths.value : [], lineHeight, props.wrap, columns);
}

function selectionChunks() {
  const selection = window.getSelection();
  if (!selection || selection.isCollapsed || !selection.rangeCount || !list.value) return null;
  const selRange = selection.getRangeAt(0);
  const startEl = selRange.startContainer instanceof Element ? selRange.startContainer : selRange.startContainer.parentElement;
  const endEl = selRange.endContainer instanceof Element ? selRange.endContainer : selRange.endContainer.parentElement;
  const firstRow = startEl?.closest<HTMLElement>(".ah-src-row");
  const lastRow = endEl?.closest<HTMLElement>(".ah-src-row");
  if (!firstRow || !lastRow || !list.value.contains(firstRow) || !list.value.contains(lastRow)) return null;
  const a = Math.floor((Number(firstRow.dataset.line) - 1) / SOURCE_CHUNK_LINES);
  const b = Math.floor((Number(lastRow.dataset.line) - 1) / SOURCE_CHUNK_LINES);
  return { startChunk: Math.min(a, b), endChunk: Math.max(a, b) + 1 };
}

function visibleRange(top = scrollTop()) {
  const viewportHeight = height();
  return layout.visibleChunks(top, viewportHeight, viewportHeight, selectionChunks());
}
estimate();
const range = shallowRef(visibleRange());
function updateRange() {
  const next = visibleRange();
  const old = range.value;
  if (old.startChunk !== next.startChunk || old.endChunk !== next.endChunk ||
      old.topSpacer !== next.topSpacer || old.bottomSpacer !== next.bottomSpacer) range.value = next;
}

let rangeFrame = 0;
function scheduleRangeUpdate() {
  if (rangeFrame) return;
  rangeFrame = requestAnimationFrame(() => {
    rangeFrame = 0;
    updateRange();
  });
}
onBeforeUnmount(() => {
  if (rangeFrame) cancelAnimationFrame(rangeFrame);
  rangeFrame = 0;
});

function measureChunks(top: number) {
  if (!props.wrap || !list.value) return { adjustment: 0, changed: false };
  const before = top;
  let changed = false;
  for (const chunk of list.value.querySelectorAll<HTMLElement>(".ah-src-chunk")) {
    const measured = chunk.getBoundingClientRect().height;
    if (!measured) continue;
    const i = Number(chunk.dataset.chunk);
    const above = layout.scrollTopForLine((i + 1) * SOURCE_CHUNK_LINES) <= top;
    const delta = layout.updateChunkHeight(i, measured);
    if (delta) {
      changed = true;
      if (above) top += delta;
    }
  }
  return { adjustment: top - before, changed };
}

// During reflow use the actual first visible row, falling back to estimates for an unmounted location.
function readingLine(top: number) {
  if (list.value) {
    const edge = list.value.getBoundingClientRect().top + top;
    for (const row of list.value.querySelectorAll<HTMLElement>(".ah-src-row")) {
      const rect = row.getBoundingClientRect();
      if (rect.height && rect.top <= edge && edge < rect.bottom) {
        return { line: Number(row.dataset.line) - 1, offset: edge - rect.top };
      }
    }
  }
  let lo = 0, hi = index.value.lines.length;
  while (lo + 1 < hi) {
    const mid = (lo + hi) >>> 1;
    if (layout.scrollTopForLine(mid) <= top) lo = mid;
    else hi = mid;
  }
  return { line: lo, offset: top - layout.scrollTopForLine(lo) };
}

let readingAnchor: ReturnType<typeof readingLine> | null = null;
function reflow() {
  readingAnchor = readingLine(scrollTop());
  estimate();
  range.value = visibleRange(layout.scrollTopForLine(readingAnchor.line));
}

// Never mutate `range` synchronously inside `onUpdated`: doing so can recurse inside Vue's
// flushJobs() if scrollbar visibility or wrapped measurements shift around a chunk boundary.
function afterLayout() {
  const viewport = props.viewport;
  if (!viewport) return;
  if (readingAnchor) {
    // Measure the new window before positioning the row. The old scrollTop still belongs to the old layout.
    const { line, offset } = readingAnchor;
    readingAnchor = null;
    measureChunks(layout.scrollTopForLine(line));
    const rect = rowFor(line)?.getBoundingClientRect();
    const y = rect?.height
      ? viewport.scrollTop + rect.top - viewport.getBoundingClientRect().top + Math.min(offset, rect.height - 1)
      : listTop() + layout.scrollTopForLine(line) + Math.min(offset, lineHeight - 1);
    viewport.scrollTop = Math.max(0, y);
    scheduleRangeUpdate();
    return;
  }
  if (!props.wrap) return;
  const { adjustment, changed } = measureChunks(scrollTop());
  if (adjustment) viewport.scrollTop += adjustment;
  if (changed || adjustment) scheduleRangeUpdate();
}
onMounted(afterLayout);
onUpdated(afterLayout);

watch(index, () => {
  estimate();
  updateRange();
  findClear();
});
watch(() => props.wrap, reflow);
watch(() => props.viewport, (viewport, _, onCleanup) => {
  if (!viewport) return;
  const host = viewport;
  let lastWidth = host.offsetWidth || host.clientWidth;
  let lastHeight = host.offsetHeight || host.clientHeight;
  function onScroll() {
    scheduleRangeUpdate();
  }
  function resize() {
    const nextWidth = host.offsetWidth || host.clientWidth;
    const nextHeight = host.offsetHeight || host.clientHeight;
    if (nextWidth === lastWidth && nextHeight === lastHeight) return;
    lastWidth = nextWidth;
    lastHeight = nextHeight;
    if (props.wrap && wrapColumns() !== columns) reflow();
    else updateRange();
  }
  host.addEventListener("scroll", onScroll, { passive: true });
  const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(resize);
  if (observer) {
    try { observer.observe(host, { box: "border-box" }); }
    catch { observer.observe(host); }
  }
  if (props.wrap && wrapColumns() !== columns) reflow();
  else updateRange();
  onCleanup(() => {
    host.removeEventListener("scroll", onScroll);
    observer?.disconnect();
    if (rangeFrame) {
      cancelAnimationFrame(rangeFrame);
      rangeFrame = 0;
    }
  });
}, { immediate: true, flush: "post" });

const firstLine = computed(() => range.value.startChunk * SOURCE_CHUNK_LINES);
const endLine = computed(() => Math.min(index.value.lines.length, range.value.endChunk * SOURCE_CHUNK_LINES));
const language = computed(() => props.language ?? filenameLanguageHint(props.filename));
const highlighter = shallowRef<ReturnType<typeof createSourceHighlighter>>(null);
const tokens = shallowRef(new Map<number, SourceTokenRun[]>());

// Cache only mounted rows. A late WASM load or lexer batch may replace text nodes under a live selection.
function refreshTokens() {
  const lexer = highlighter.value;
  if (!lexer) return false;
  const next = new Map<number, SourceTokenRun[]>();
  const selection = window.getSelection();
  const selected = selection && !selection.isCollapsed ? selection.getRangeAt(0) : null;
  let pending = false, added = false;
  for (let line = firstLine.value; line < endLine.value; line++) {
    if (!index.value.lines[line]) continue;
    const cached = tokens.value.get(line);
    const runs = cached ?? lexer.getLineTokens(line);
    if (!runs) {
      pending = true;
      continue;
    }
    if (!cached && selected) {
      const row = rowFor(line);
      if (row && selected.intersectsNode(row)) {
        document.addEventListener("selectionchange", refreshTokens, { once: true });
        continue;
      }
    }
    if (!cached) added = true;
    next.set(line, runs);
  }
  // Background tokenization can finish batches entirely outside the mounted window.
  if (added || next.size !== tokens.value.size) tokens.value = next;
  return pending;
}

watch([index, language, codeHighlightReady], ([source, lang, ready], _, onCleanup) => {
  tokens.value = new Map();
  highlighter.value = null;
  if (!lang) return;
  if (!ready) {
    void ensureCodeHighlightReady();
    return;
  }
  const lexer = createSourceHighlighter(source.fullText, lang, { onDefer: refreshTokens });
  highlighter.value = lexer;
  onCleanup(() => {
    document.removeEventListener("selectionchange", refreshTokens);
    lexer?.dispose();
  });
}, { immediate: true });

watch([firstLine, endLine, highlighter], (_, __, onCleanup) => {
  if (!refreshTokens()) return;
  // A null result can also mean a permanently plain long line. Request at most one flush per window.
  const frame = requestAnimationFrame(() => {
    highlighter.value?.ensureLine(endLine.value - 1);
    refreshTokens();
  });
  onCleanup(() => cancelAnimationFrame(frame));
}, { immediate: true });

const placements = computed(() => relocateSourceNotes(index.value.fullText, props.notes));
const notesByLine = computed(() => sliceNotesByLine(index.value, placements.value.map((note, i) => ({ ...note, n: i + 1 }))));
const hits = shallowRef<SourceFindMatch[]>([]);
const current = ref(-1);

function lineHtml(line: number) {
  const { lineStarts, lineEnds, lines } = index.value;
  const start = lineStarts[line], end = lineEnds[line];
  const draft = props.draft;
  return renderDecoratedLineHtml(lines[line], tokens.value.get(line) ?? null, {
    finds: findsOnSourceLine(hits.value, current.value, start, end),
    notes: notesByLine.value.get(line),
    draft: draft && draft.start < end && start < draft.end
      ? { start: Math.max(0, draft.start - start), end: Math.min(end, draft.end) - start } : null,
  });
}

const chunks = computed(() => {
  const mounted = [];
  for (let first = firstLine.value; first < endLine.value; first += SOURCE_CHUNK_LINES) {
    const rows = [];
    for (let line = first; line < Math.min(endLine.value, first + SOURCE_CHUNK_LINES); line++) {
      rows.push({ line, html: lineHtml(line) });
    }
    mounted.push({ id: first / SOURCE_CHUNK_LINES, rows });
  }
  return mounted;
});

function reveal(line: number, selector: string) {
  const viewport = props.viewport;
  if (!viewport) return;
  const top = layout.scrollTopForLine(line) - (height() - lineHeight) / 2;
  viewport.scrollTop = Math.max(0, listTop() + top);
  updateRange();
  void nextTick(() => {
    const mark = rowFor(line)?.querySelector<HTMLElement>(selector);
    if (mark && mark.getBoundingClientRect().height) scrollFindMarkIntoView(mark, viewport, 16);
  });
}

function showHit(i: number, navigate: boolean) {
  const total = hits.value.length;
  current.value = total ? Math.max(0, Math.min(i, total - 1)) : -1;
  if (navigate && total) reveal(hits.value[current.value].line, ".popup-find-hit-current");
  return { total, current: current.value };
}

function find(query: string, caseSensitive: boolean, navigate: boolean, startIndex = 0) {
  hits.value = findSourceMatches(index.value, query, caseSensitive);
  return showHit(startIndex, navigate);
}

function findGo(delta: number) {
  const total = hits.value.length;
  return showHit(total ? (current.value + delta + total) % total : -1, true);
}

function findClear() {
  hits.value = [];
  current.value = -1;
}

const flashNoteId = ref<number | null>(null);
let flashTimer: ReturnType<typeof setTimeout>;
watch([flashNoteId, chunks], ([id], [previous]) => {
  // Desktop Find identifies hits by attribute. The cross-platform renderer supplies the classes.
  if (hits.value.length) root.value?.querySelectorAll("mark.popup-find-hit").forEach(mark => mark.setAttribute(MARK_ATTR, "1"));
  if (previous !== null && previous !== id) root.value?.querySelectorAll(".an-flash").forEach(mark => mark.classList.remove("an-flash"));
  if (id !== null) root.value?.querySelectorAll(`[data-annotation-id="${id}"]`).forEach(mark => mark.classList.add("an-flash"));
}, { flush: "post" });
onBeforeUnmount(() => clearTimeout(flashTimer));

function scrollToNote(noteId: number, flash = false) {
  const note = placements.value.find(p => p.id === noteId && p.located);
  if (!note) return false;
  reveal(lineIndexForOffset(index.value.lineStarts, note.start), `[data-annotation-id="${noteId}"]`);
  if (flash) {
    flashNoteId.value = noteId;
    clearTimeout(flashTimer);
    flashTimer = setTimeout(() => { flashNoteId.value = null; }, 1200);
  }
  return true;
}

function noteAnchorRect(noteId: number | null) {
  const viewport = props.viewport;
  if (!root.value || !viewport) return null;
  const selector = noteId === null ? ".an-draft" : `[data-annotation-id="${noteId}"]`;
  const rects = Array.from(root.value.querySelectorAll(selector))
    .flatMap(mark => Array.from(mark.getClientRects())).filter(rect => rect.width || rect.height);
  if (!rects.length) return null;
  const host = viewport.getBoundingClientRect();
  return {
    left: rects[0].left - host.left + viewport.scrollLeft,
    top: rects[0].top - host.top + viewport.scrollTop,
    bottom: rects[rects.length - 1].bottom - host.top + viewport.scrollTop,
  };
}

function pointOffset(node: Node, offset: number) {
  const el = node instanceof Element ? node : node.parentElement;
  const row = el?.closest<HTMLElement>(".ah-src-row");
  if (!row) {
    // Selecting an entire chunk or the root puts the endpoints between elements.
    if (el && el !== root.value) {
      // Range offsets count all child nodes, including empty text nodes between rows.
      let child: ChildNode | null = node.childNodes.item(offset);
      while (child && !(child instanceof Element)) child = child.nextSibling;
      const first = child?.matches(".ah-src-row") ? child : child?.querySelector(".ah-src-row");
      if (first) return index.value.lineStarts[Number(first.getAttribute("data-line")) - 1];
      if (el.matches(".ah-src-chunk")) return index.value.lineEnds[Number(el.lastElementChild!.getAttribute("data-line")) - 1];
    }
    return offset === 0 ? 0 : index.value.fullText.length;
  }
  const line = Number(row.dataset.line) - 1;
  const prefix = document.createRange();
  prefix.selectNodeContents(row);
  prefix.setEnd(node, offset);
  return index.value.lineStarts[line] + prefix.toString().length;
}

function selectionOffsets() {
  const selection = window.getSelection();
  if (!selection || selection.isCollapsed || !selection.rangeCount) return null;
  const range = selection.getRangeAt(0);
  if (!root.value?.contains(range.commonAncestorContainer)) return null;
  const start = pointOffset(range.startContainer, range.startOffset);
  const end = pointOffset(range.endContainer, range.endOffset);
  return end > start ? { start, end, text: index.value.fullText.slice(start, end) } : null;
}

function onCopy(event: ClipboardEvent) {
  const selected = selectionOffsets();
  if (!selected || !event.clipboardData) return;
  event.clipboardData.setData("text/plain", selected.text);
  event.preventDefault();
}

function currentSelectionAnchor() {
  const selected = selectionOffsets();
  if (!selected) return null;
  const { start, end, text } = selected;
  const quote = sourceQuote(text);
  if (!quote) return null;
  const overlap = placements.value.find(p => p.located && p.start < end && start < p.end);
  return {
    start, end, quote,
    lineStart: lineIndexForOffset(index.value.lineStarts, start) + 1,
    lineEnd: lineIndexForOffset(index.value.lineStarts, end - 1) + 1,
    overlapId: overlap?.id ?? null,
  };
}

async function syncScroll(top: number, left: number) {
  const viewport = props.viewport;
  if (!viewport) return;
  viewport.scrollTop = top;
  updateRange();
  await nextTick();
  viewport.scrollLeft = left;
}

defineExpose<SourceFindHandle>({
  find, findGo, findClear, findSelection: () => selectionOffsets()?.text.trim() ?? "",
  currentSelectionAnchor, scrollToNote, noteAnchorRect, relocatedNotes: () => placements.value, syncScroll,
});
</script>

<template>
  <div ref="root" class="attachment-preview-text ah-src-root" :class="{ 'is-wrapped': wrap }"
    :style="{ '--gutter-ch': gutter + 'ch' }" @copy="onCopy">
    <div ref="list" class="ah-src-list">
      <div class="ah-src-spacer" :style="{ height: range.topSpacer + 'px' }"></div>
      <div v-for="chunk in chunks" :key="chunk.id" class="ah-src-chunk" :data-chunk="chunk.id">
        <div v-for="{ line, html } in chunk.rows" :key="line" class="ah-src-row" :data-line="line + 1">
          <span class="ah-src-gutter" aria-hidden="true" :data-line="line + 1"></span>
          <span class="ah-src-code" v-html="html" />
        </div>
      </div>
      <div class="ah-src-spacer" :style="{ height: range.bottomSpacer + 'px' }"></div>
    </div>
  </div>
</template>
