import { computeFitTableColumnWidths, formatFitTableColumnWidth, isTextLanguage, serializeTableToMarkdown, type InlineBlockPayload } from "./wideBlocks";

export type Translate = (key: string, values?: Record<string, string | number>) => string;
export type ActivateBlock = (payload: InlineBlockPayload, opener: HTMLButtonElement) => void;

const SVG_NS = "http://www.w3.org/2000/svg";

export type BlockIconName =
  | "wrap"
  | "cards"
  | "expand"
  | "copy"
  | "check"
  | "alert"
  | "source"
  | "preview"
  | "annotate";

const ICON_PATHS: Record<BlockIconName, { strokeWidth?: string; markup: string }> = {
  // Lucide-style 24x24 stroke icons matching the desktop popup toolbar.
  wrap: {
    markup:
      '<path d="M3 6h18"/><path d="M3 12h15a3 3 0 1 1 0 6h-4"/><path d="m16 16-2 2 2 2"/><path d="M3 18h7"/>',
  },
  cards: {
    markup:
      '<rect x="3" y="4" width="18" height="6" rx="1.5"/><rect x="3" y="14" width="18" height="6" rx="1.5"/>',
  },
  expand: {
    markup:
      '<path d="M15 3h6v6"/><path d="M9 21H3v-6"/><path d="M21 3l-7 7"/><path d="M3 21l7-7"/>',
  },
  copy: {
    markup:
      '<rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>',
  },
  check: {
    strokeWidth: "2.1",
    markup: '<path d="M20 6 9 17l-5-5"/>',
  },
  alert: {
    strokeWidth: "1.9",
    markup: '<circle cx="12" cy="12" r="9"/><path d="M12 8v4"/><path d="M12 16h.01"/>',
  },
  source: {
    markup: '<polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/>',
  },
  preview: {
    markup: '<path d="M2 12s3-7 10-7 10 7 10 7-3 7-10 7-10-7-10-7Z"/><circle cx="12" cy="12" r="3"/>',
  },
  annotate: {
    markup:
      '<path d="M21 11.5a8.4 8.4 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.4 8.4 0 0 1-3.8-.9L3 21l1.9-5.7a8.4 8.4 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.4 8.4 0 0 1 3.8-.9h.5a8.5 8.5 0 0 1 8 8z"/><path d="M12 8.5v6M9 11.5h6"/>',
  },
};

export function blockIconSvg(name: BlockIconName): SVGSVGElement {
  const spec = ICON_PATHS[name];
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("class", "blk-ico");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", spec.strokeWidth ?? "1.8");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("aria-hidden", "true");
  svg.dataset.icon = name;
  svg.innerHTML = spec.markup;
  return svg;
}

export function setBlockButtonIcon(target: HTMLButtonElement, name: BlockIconName, accessibleLabel: string): void {
  target.replaceChildren(blockIconSvg(name));
  target.title = accessibleLabel;
  target.setAttribute("aria-label", accessibleLabel);
}

function iconButton(icon: BlockIconName, accessibleLabel: string, action: () => void): HTMLButtonElement {
  const result = document.createElement("button");
  result.type = "button";
  result.className = "blk-btn";
  setBlockButtonIcon(result, icon, accessibleLabel);
  result.addEventListener("click", event => {
    event.stopPropagation();
    action();
  });
  return result;
}

export function expandButton(block: HTMLElement, label: string, activate: (opener: HTMLButtonElement) => void): HTMLButtonElement {
  const expand = iconButton("expand", label, () => activate(expand));
  expand.classList.add("blk-expand");
  expand.setAttribute("aria-expanded", String(block.classList.contains("is-active")));
  expand.setAttribute("data-find-skip", "");
  return expand;
}

export function copyBlockButton(
  t: Translate,
  description: string,
  text: () => string,
  cleanups: Array<() => void>,
): HTMLButtonElement {
  let timer = 0;
  let disposed = false;
  const copy = iconButton("copy", description, () => {
    void navigator.clipboard.writeText(text()).then(
      () => feedback("check", "is-copied", t("common.copied")),
      () => feedback("alert", "is-copy-failed", t("common.wideBlock.copyFailed")),
    );
  });
  copy.classList.add("blk-copy");
  function feedback(icon: BlockIconName, stateClass: string, message: string) {
    if (disposed) return;
    window.clearTimeout(timer);
    copy.classList.remove("is-copied", "is-copy-failed");
    copy.classList.add(stateClass);
    setBlockButtonIcon(copy, icon, message);
    timer = window.setTimeout(() => {
      copy.classList.remove("is-copied", "is-copy-failed");
      setBlockButtonIcon(copy, "copy", description);
    }, 1500);
  }
  cleanups.push(() => { disposed = true; window.clearTimeout(timer); });
  return copy;
}

// Message and file toolbars scroll with their document and never enter the stuck state.
function createStickyObserver(root: HTMLElement) {
  if (typeof IntersectionObserver === "undefined" || root.closest(".scrolling-block-tools")) return;
  const scroller = findScrollContainer(root);
  if (!scroller) return;
  return new IntersectionObserver(entries => {
    for (const entry of entries) {
      const rootTop = entry.rootBounds?.top ?? scroller.getBoundingClientRect().top;
      const stuck = !entry.isIntersecting && entry.boundingClientRect.top < rootTop;
      entry.target.parentElement?.classList.toggle("is-stuck", stuck);
    }
  }, { root: scroller, threshold: 0 });
}

function observeBlockStart(block: HTMLElement, observer: IntersectionObserver) {
  const sentinel = document.createElement("span");
  sentinel.className = "blk-sentinel";
  sentinel.setAttribute("aria-hidden", "true");
  sentinel.setAttribute("data-find-skip", "");
  block.prepend(sentinel);
  observer.observe(sentinel);
  return sentinel;
}

/** Observe a standalone diagram or HTML preview. Tables and code share one observer per document. */
export function observeStickyBlock(block: HTMLElement): () => void {
  const observer = createStickyObserver(block);
  if (!observer) return () => {};
  const sentinel = observeBlockStart(block, observer);
  return () => {
    observer.disconnect();
    sentinel.remove();
    block.classList.remove("is-stuck");
  };
}

const TABLE_COLGROUP_ATTR = "data-ah-table-cols";
const DEFAULT_TABLE_CELL_CAP_PX = 240;

function removeFitColgroup(table: HTMLTableElement): void {
  table.querySelector(`:scope > colgroup[${TABLE_COLGROUP_ATTR}]`)?.remove();
}

function resolveTableCellCapPx(cell: Element | undefined): number {
  if (!cell) return DEFAULT_TABLE_CELL_CAP_PX;
  const raw = getComputedStyle(cell).maxWidth;
  if (raw.endsWith("px")) {
    const parsed = Number.parseFloat(raw);
    if (Number.isFinite(parsed) && parsed > 0) return parsed;
  }
  return DEFAULT_TABLE_CELL_CAP_PX;
}

export interface TableFitMeasurement {
  naturalWidth: number;
  overflow: boolean;
  fits: boolean;
  fitCols: Array<number | null> | null;
  sticky: boolean;
}

/** Reset a table to its capped max-content state so natural column widths can be read in one pass. */
export function prepareTableFitMeasurement(block: HTMLElement, table: HTMLTableElement): void {
  block.classList.remove("is-fit-table", "is-measuring-uncapped");
  block.classList.add("is-measuring");
  removeFitColgroup(table);
}

/** Read overflow and short/long column widths while the table is in its `.is-measuring` state. */
export function measureTableFit(table: HTMLTableElement, containerWidth: number): TableFitMeasurement {
  const naturalWidth = table.scrollWidth;
  const overflow = naturalWidth > containerWidth + 1;
  const fits = !overflow && containerWidth > 0;
  let fitCols: Array<number | null> | null = null;
  const cells = table.hasAttribute("data-grid-only") ? undefined : table.rows[0]?.cells;
  if (fits && cells && cells.length >= 2) {
    const colWidths = Array.from(cells, cell => cell.getBoundingClientRect().width);
    const cellCap = resolveTableCellCapPx(cells[0]);
    const cappedCount = colWidths.filter(width => width >= cellCap - 1).length;
    let uncappedWidths: number[] | undefined;
    if (cappedCount >= 2) {
      const block = table.closest(".table-block");
      if (block) {
        block.classList.add("is-measuring-uncapped");
        try {
          uncappedWidths = Array.from(cells, cell => cell.getBoundingClientRect().width);
        } finally {
          block.classList.remove("is-measuring-uncapped");
        }
      }
    }
    fitCols = computeFitTableColumnWidths(colWidths, containerWidth, cellCap, uncappedWidths);
  }
  const sticky = overflow && !!cells && hasStickyFirstColumn(table, containerWidth, naturalWidth);
  return { naturalWidth, overflow, fits, fitCols, sticky };
}

/** Commit fitting or overflowing layout state and optional `<colgroup>` widths for a table. */
export function applyTableFitLayout(
  block: HTMLElement,
  table: HTMLTableElement,
  fitCols: Array<number | null> | null,
  fits: boolean,
  containerWidth = 0,
): void {
  block.classList.remove("is-measuring", "is-measuring-uncapped");
  block.classList.toggle("is-fit-table", fits);
  removeFitColgroup(table);
  if (!fits || !fitCols) return;
  const colgroup = table.ownerDocument.createElement("colgroup");
  colgroup.setAttribute(TABLE_COLGROUP_ATTR, "");
  for (const colWidth of fitCols) {
    const col = table.ownerDocument.createElement("col");
    if (colWidth !== null) col.style.width = formatFitTableColumnWidth(colWidth, containerWidth);
    colgroup.append(col);
  }
  table.prepend(colgroup);
}

/** Clear all fitting table classes and injected `<colgroup>` (used in card mode and teardown). */
export function clearTableFitLayout(block: HTMLElement, table: HTMLTableElement): void {
  block.classList.remove("is-measuring", "is-measuring-uncapped", "is-fit-table");
  removeFitColgroup(table);
}

export function hasStickyFirstColumn(table: HTMLTableElement, width: number, tableWidth = table.scrollWidth): boolean {
  const header = table.rows[0]?.cells;
  if (!header || header.length < 3) return false;
  return tableWidth > width + 1 && header[0].getBoundingClientRect().width <= width * 0.35;
}

function expandedTableHtml(table: HTMLTableElement) {
  const clone = table.cloneNode(true) as HTMLTableElement;
  clone.querySelector(`:scope > colgroup[${TABLE_COLGROUP_ATTR}]`)?.remove();
  for (const mark of clone.querySelectorAll(".popup-find-hit, .an-mark, .an-draft")) {
    mark.replaceWith(...mark.childNodes);
  }
  return clone.outerHTML;
}

interface Measurement {
  prepare(): void;
  read(): () => void;
}

// Unwrap all affected blocks together, read their natural sizes, then commit the controls and modes.
function measureBlocks(measurements: Iterable<Measurement>) {
  const blocks = [...new Set(measurements)];
  for (const block of blocks) block.prepare();
  const updates = blocks.map(block => block.read());
  for (const update of updates) update();
}

function findScrollContainer(element: HTMLElement): HTMLElement | null {
  for (let current = element.parentElement; current; current = current.parentElement) {
    const overflowY = getComputedStyle(current).overflowY;
    if (overflowY === "auto" || overflowY === "scroll") return current;
  }
  return null;
}

/**
 * True for WebKit (WKWebView), false for Chromium-based WebViews such as Windows WebView2, whose user agent carries
 * "Chrome/" and "Edg/" next to "AppleWebKit". Kept here, not in platform.ts, because the table lab bundles this module
 * together with wideBlocks.ts only.
 */
export function isWebKitEngine(userAgent: string = navigator.userAgent): boolean {
  return /AppleWebKit/i.test(userAgent) && !/Chrome|Chromium|Edg\//i.test(userAgent);
}

/**
 * An intentionally empty, non-passive wheel listener for blocks that scroll sideways.
 *
 * After a phased horizontal gesture (a trackpad swipe, or a thumb wheel with smooth scrolling) WebKit keeps a stale
 * scroll latch on a nested horizontal scroller. Phaseless vertical wheel input over that scroller is then swallowed, so
 * the message around it stops scrolling until another phased gesture clears the latch. A scroller that does not
 * overflow sideways never latches. Registering a non-passive wheel listener on the overflowing scroller avoids the stuck
 * state (reproduced and verified against a minimal WKWebView page; CSS-only variants do not help). The listener never
 * calls preventDefault, so native scrolling is unchanged. Chromium has no such latch and would only lose its
 * compositor-only wheel path, so the guard is WebKit-only and exists only while the block really overflows sideways.
 */
function passThroughWheel() {
  // Intentionally empty: registering the listener is the whole fix.
}

/** Attach controls to renderer-owned blocks. The content nodes also belong to find and annotations. */
export function enhanceWideBlocks(root: HTMLElement, options: {
  t: Translate;
  announceUpdate?: (heightDelta: number) => void;
  onPreviewHtml?: (block: HTMLElement, button: HTMLButtonElement) => void;
} & ({ segment: string; activateBlock?: ActivateBlock } | { segment?: never; activateBlock?: never })): () => void {
  const { t, activateBlock, onPreviewHtml } = options;
  const guardWheelLatch = isWebKitEngine();
  const blocks = root.querySelectorAll<HTMLElement>(".code-block, .table-block");
  const measurements = new Map<Element, Measurement>();
  // Decide once for CSS and the observers of tables, code, diagrams and HTML previews.
  root.classList.toggle("scrolling-block-tools", !!root.closest(".inbox-workspace .content, .attachment-preview-markdown"));
  const stickyObserver = createStickyObserver(root);
  const cleanups: Array<() => void> = [];
  function measureChange(change: () => void, alwaysAnnounce = false) {
    const before = root.getBoundingClientRect().height;
    change();
    const delta = root.getBoundingClientRect().height - before;
    if (delta || alwaysAnnounce) {
      if (options.announceUpdate) options.announceUpdate(delta);
      else root.dispatchEvent(new CustomEvent("markdown-content-updated", { bubbles: true, detail: { heightDelta: delta } }));
    }
  }

  blocks.forEach((block, index) => {
    const id = `block:${root.dataset.findSeg ?? options.segment}:${index}`;
    if (options.segment !== undefined) block.dataset.blockId = id;
    if (block.classList.contains("mermaid-block") || block.classList.contains("html-preview-block")) return;

    const table = block.querySelector("table");
    const scroll = table ? table.parentElement! : block.querySelector("pre")!;
    const code = table ? null : scroll.querySelector("code")!;
    const language = block.dataset.lang;
    const isManualHtml = !table && block.dataset.htmlPreview === "manual";
    const cols = Number(block.dataset.cols);
    const rows = Number(block.dataset.rows);
    const label = table ? t("common.wideBlock.tableSize", { cols, rows }) : language ?? "";
    const mode = table ? "is-card" : "is-wrapped";
    let enabled = !table && block.dataset.defaultWrap === "true";
    const text = () => table ? serializeTableToMarkdown(table) : code!.textContent!;
    function payload(): InlineBlockPayload {
      if (table) {
        const title = t("common.wideBlock.tableTitle", { size: label });
        return { id, kind: "table", title, cols, rows, text: text(), html: expandedTableHtml(table), cardView: enabled, gridOnly: table.hasAttribute("data-grid-only") };
      }
      if (isManualHtml && block.classList.contains("is-html-previewing")) {
        const rawBlockIndex = block.dataset.htmlBlockIndex;
        const blockIndex = rawBlockIndex !== undefined ? Number(rawBlockIndex) : undefined;
        return {
          id,
          kind: "html",
          title: t("common.htmlPreview.title"),
          language: language || "html",
          text: text(),
          ...(Number.isInteger(blockIndex) ? { blockIndex } : {}),
          htmlPreview: "manual",
        };
      }
      const title = language && !isTextLanguage(language)
        ? t("common.wideBlock.codeBlock", { language })
        : t("common.wideBlock.textSnippet");
      return { id, kind: "code", title, language, text: text(), wrapped: enabled };
    }

    let bar: HTMLElement | undefined;
    let sentinel: HTMLElement | undefined;
    function makeBar() {
      const bar = document.createElement("div");
      bar.className = "blk-bar";
      bar.setAttribute("data-find-skip", "");
      const caption = document.createElement("span");
      caption.className = "blk-caption";
      caption.textContent = label;
      const actions = document.createElement("span");
      actions.className = "blk-actions";
      if (!table || (rows > 0 && !table.hasAttribute("data-grid-only"))) {
        const toggleLabel = () => {
          if (!table) return t("common.wideBlock.wrap");
          return t(enabled ? "common.wideBlock.tableView" : "common.wideBlock.cardView");
        };
        // Keep the button icon tied to the toggled mode (wrap for code, cards for table) so
        // aria-pressed="true" always highlights the icon of the mode that is currently active.
        const toggleIcon: BlockIconName = table ? "cards" : "wrap";
        const toggle = iconButton(toggleIcon, toggleLabel(), () => {
          measureChange(() => {
            enabled = !enabled;
            const nextLabel = toggleLabel();
            toggle.title = nextLabel;
            toggle.setAttribute("aria-label", nextLabel);
            toggle.setAttribute("aria-pressed", String(enabled));
            measureBlocks([measurement]);
          }, true);
        });
        toggle.setAttribute("aria-pressed", String(enabled));
        actions.append(toggle);
      }
      if (isManualHtml && onPreviewHtml) {
        const previewBtn = iconButton("preview", t("common.htmlPreview.preview"), () => {
          onPreviewHtml(block, previewBtn);
        });
        previewBtn.classList.add("blk-html-preview");
        previewBtn.setAttribute("aria-pressed", "false");
        previewBtn.setAttribute("data-find-skip", "");
        actions.append(previewBtn);
      }
      if (activateBlock) actions.append(expandButton(block, t("common.wideBlock.expand"), opener => activateBlock(payload(), opener)));

      const copyDescription = t(table ? "common.wideBlock.copyTable" : "common.copyCode");
      actions.append(copyBlockButton(t, copyDescription, text, cleanups));
      bar.append(caption, actions);
      block.prepend(bar);
      if (stickyObserver) sentinel = observeBlockStart(block, stickyObserver);
      return bar;
    }

    // Registered only while the block overflows sideways, so blocks that cannot latch keep native wheel dispatch.
    let wheelGuarded = false;
    function guardWheel(sideways: boolean) {
      if (!guardWheelLatch || sideways === wheelGuarded) return;
      wheelGuarded = sideways;
      if (sideways) scroll.addEventListener("wheel", passThroughWheel, { passive: false });
      else scroll.removeEventListener("wheel", passThroughWheel);
    }
    function setEdges(left: number, width: number, scrollWidth: number) {
      const scrolled = !enabled && left > 0;
      guardWheel(!enabled && scrollWidth > width + 1);
      block.classList.toggle("scrolled-x", !!table && scrolled);
      block.classList.toggle("fade-left", scrolled);
      block.classList.toggle("fade-right", !enabled && left + width + 1 < scrollWidth);
    }
    function updateEdges() { setEdges(scroll.scrollLeft, scroll.clientWidth, scroll.scrollWidth); }
    const measurement: Measurement = {
      prepare() {
        block.classList.toggle(mode, !!table && enabled);
        if (table) {
          if (enabled) clearTableFitLayout(block, table);
          else prepareTableFitMeasurement(block, table);
        }
      },
      read() {
        const width = scroll.clientWidth, scrollWidth = scroll.scrollWidth, left = scroll.scrollLeft;
        if (table) {
          // Keep the integer fit budget, but resolve percentages against the full fractional width.
          const percentBasis = scroll.getBoundingClientRect().width;
          const tableFit = enabled ? null : measureTableFit(table, width);
          const hasBar = enabled || !!tableFit?.overflow;
          const sticky = !!tableFit?.sticky;
          const edgeScrollWidth = tableFit?.overflow ? tableFit.naturalWidth : width;
          return () => {
            if (enabled) clearTableFitLayout(block, table);
            else applyTableFitLayout(block, table, tableFit!.fitCols, tableFit!.fits, percentBasis);
            block.classList.toggle("has-sticky-col", sticky);
            if (hasBar && !bar) bar = makeBar();
            block.classList.toggle("has-bar", hasBar);
            setEdges(left, width, edgeScrollWidth);
          };
        }
        const hasBar = !isTextLanguage(language) || scrollWidth > width + 1;
        return () => {
          block.classList.toggle(mode, enabled);
          if (hasBar && !bar) bar = makeBar();
          block.classList.toggle("has-bar", hasBar);
          setEdges(left, width, scrollWidth);
        };
      },
    };
    measurements.set(scroll, measurement);
    if (table) {
      measurements.set(table, measurement);
      if (cols >= 3 && table.rows[0]?.cells[0]) measurements.set(table.rows[0].cells[0], measurement);
    }
    scroll.addEventListener("scroll", updateEdges, { passive: true });
    cleanups.push(() => {
      scroll.removeEventListener("scroll", updateEdges);
      guardWheel(false);
      if (table) clearTableFitLayout(block, table);
      sentinel?.remove();
      bar?.remove();
      block.classList.remove("is-stuck");
    });
  });

  if (stickyObserver) cleanups.push(() => stickyObserver.disconnect());

  if (measurements.size) {
    if (typeof ResizeObserver !== "undefined") {
      const widths = new Map<Element, number>();
      const syncObservedWidths = (targets: Iterable<Element>) => {
        for (const target of targets) widths.set(target, target.getBoundingClientRect().width);
      };
      const observer = new ResizeObserver(entries => {
        const changed = new Set<Measurement>();
        for (const { target, borderBoxSize } of entries) {
          const width = borderBoxSize?.[0]?.inlineSize ?? target.getBoundingClientRect().width;
          if (widths.get(target) === width) continue;
          widths.set(target, width);
          changed.add(measurements.get(target)!);
        }
        if (changed.size) {
          measureChange(() => measureBlocks(changed));
          syncObservedWidths(Array.from(measurements.entries()).filter(([, m]) => changed.has(m)).map(([t]) => t));
        }
      });
      measureBlocks(measurements.values());
      syncObservedWidths(measurements.keys());
      measurements.forEach((_, target) => observer.observe(target, { box: "border-box" }));
      cleanups.push(() => observer.disconnect());
    } else {
      const resize = () => measureChange(() => measureBlocks(measurements.values()));
      window.addEventListener("resize", resize);
      cleanups.push(() => window.removeEventListener("resize", resize));
      measureBlocks(measurements.values());
    }
  }
  return () => cleanups.forEach(cleanup => cleanup());
}
