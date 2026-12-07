import { isTextLanguage, serializeTableToMarkdown, type InlineBlockPayload } from "./wideBlocks";

type Translate = (key: string, values?: Record<string, string | number>) => string;
type ActivateBlock = (payload: InlineBlockPayload, opener: HTMLButtonElement) => void;

const SVG_NS = "http://www.w3.org/2000/svg";

export type BlockIconName =
  | "wrap"
  | "cards"
  | "expand"
  | "copy"
  | "check"
  | "alert"
  | "source";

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

/** Attach a sticky-state sentinel to a block with a `.blk-bar` so stuck headers square their top corners. */
export function observeStickyBlock(block: HTMLElement): () => void {
  const sentinel = document.createElement("span");
  sentinel.className = "blk-sentinel";
  sentinel.setAttribute("aria-hidden", "true");
  sentinel.setAttribute("data-find-skip", "");
  block.prepend(sentinel);
  const scroller = findScrollContainer(block);
  let observer: IntersectionObserver | undefined;
  if (scroller && typeof IntersectionObserver !== "undefined") {
    observer = new IntersectionObserver(entries => {
      for (const entry of entries) {
        const rootTop = entry.rootBounds?.top ?? scroller.getBoundingClientRect().top;
        const stuck = !entry.isIntersecting && entry.boundingClientRect.top < rootTop;
        block.classList.toggle("is-stuck", stuck);
      }
    }, { root: scroller, threshold: 0 });
    observer.observe(sentinel);
  }
  return () => {
    observer?.disconnect();
    sentinel.remove();
    block.classList.remove("is-stuck");
  };
}

export function hasStickyFirstColumn(table: HTMLTableElement, width: number, tableWidth = table.scrollWidth): boolean {
  const header = table.rows[0].cells;
  return tableWidth > width + 1 && header.length >= 3 && header[0].getBoundingClientRect().width <= width * 0.35;
}

function expandedTableHtml(table: HTMLTableElement) {
  const clone = table.cloneNode(true) as HTMLTableElement;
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

/** Attach controls to renderer-owned blocks. The content nodes also belong to find and annotations. */
export function enhanceWideBlocks(root: HTMLElement, options: {
  t: Translate;
  announceUpdate?: (heightDelta: number) => void;
} & ({ segment: string; activateBlock?: ActivateBlock } | { segment?: never; activateBlock?: never })): () => void {
  const { t, activateBlock } = options;
  const blocks = root.querySelectorAll<HTMLElement>(".code-block, .table-block");
  const measurements = new Map<Element, Measurement>();
  const sentinels = new Map<Element, HTMLElement>();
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
    if (block.classList.contains("mermaid-block")) return;

    const table = block.querySelector("table");
    const scroll = table ? table.parentElement! : block.querySelector("pre")!;
    const code = table ? null : scroll.querySelector("code")!;
    const language = block.dataset.lang;
    const cols = Number(block.dataset.cols);
    const rows = Number(block.dataset.rows);
    const label = table ? t("common.wideBlock.tableSize", { cols, rows }) : language ?? "";
    const mode = table ? "is-card" : "is-wrapped";
    let enabled = !table && block.dataset.defaultWrap === "true";
    const text = () => table ? serializeTableToMarkdown(table) : code!.textContent!;
    function payload(): InlineBlockPayload {
      if (table) {
        const title = t("common.wideBlock.tableTitle", { size: label });
        return { id, kind: "table", title, cols, rows, text: text(), html: expandedTableHtml(table), cardView: enabled };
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
      if (!table || rows > 0) {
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
      if (activateBlock) actions.append(expandButton(block, t("common.wideBlock.expand"), opener => activateBlock(payload(), opener)));

      const copyDescription = t(table ? "common.wideBlock.copyTable" : "common.copyCode");
      actions.append(copyBlockButton(t, copyDescription, text, cleanups));
      bar.append(caption, actions);
      sentinel = document.createElement("span");
      sentinel.className = "blk-sentinel";
      sentinel.setAttribute("aria-hidden", "true");
      sentinel.setAttribute("data-find-skip", "");
      sentinels.set(sentinel, block);
      stickyObserver?.observe(sentinel);
      block.prepend(sentinel, bar);
      return bar;
    }

    function setEdges(left: number, width: number, scrollWidth: number) {
      const scrolled = !enabled && left > 0;
      block.classList.toggle("scrolled-x", !!table && scrolled);
      block.classList.toggle("fade-left", scrolled);
      block.classList.toggle("fade-right", !enabled && left + width + 1 < scrollWidth);
    }
    function updateEdges() { setEdges(scroll.scrollLeft, scroll.clientWidth, scroll.scrollWidth); }
    const measurement: Measurement = {
      prepare() { block.classList.toggle(mode, !!table && enabled); },
      read() {
        const width = scroll.clientWidth, scrollWidth = scroll.scrollWidth, left = scroll.scrollLeft;
        const naturalWidth = table?.scrollWidth ?? scrollWidth;
        const hasBar = naturalWidth > width + 1 || (!!table && enabled);
        const sticky = table && !enabled && hasStickyFirstColumn(table, width, naturalWidth);
        return () => {
          if (table) block.classList.toggle("has-sticky-col", !!sticky);
          else block.classList.toggle(mode, enabled);
          if (hasBar && !bar) bar = makeBar();
          block.classList.toggle("has-bar", hasBar);
          setEdges(left, width, scrollWidth);
        };
      },
    };
    measurements.set(scroll, measurement);
    if (table) {
      measurements.set(table, measurement);
      if (cols >= 3) measurements.set(table.rows[0].cells[0], measurement);
    }
    scroll.addEventListener("scroll", updateEdges, { passive: true });
    cleanups.push(() => {
      scroll.removeEventListener("scroll", updateEdges);
      sentinel?.remove();
      bar?.remove();
      block.classList.remove("is-stuck");
    });
  });

  const scroller = findScrollContainer(root);
  let stickyObserver: IntersectionObserver | undefined;
  if (scroller && typeof IntersectionObserver !== "undefined") {
    stickyObserver = new IntersectionObserver(entries => {
      for (const entry of entries) {
        const block = sentinels.get(entry.target);
        if (!block) continue;
        const rootTop = entry.rootBounds?.top ?? scroller.getBoundingClientRect().top;
        const stuck = !entry.isIntersecting && entry.boundingClientRect.top < rootTop;
        block.classList.toggle("is-stuck", stuck);
      }
    }, { root: scroller, threshold: 0 });
    cleanups.push(() => stickyObserver?.disconnect());
  }

  if (measurements.size) {
    if (typeof ResizeObserver !== "undefined") {
      const widths = new Map<Element, number>();
      for (const target of measurements.keys()) widths.set(target, target.getBoundingClientRect().width);
      const observer = new ResizeObserver(entries => {
        const changed = new Set<Measurement>();
        for (const { target, borderBoxSize } of entries) {
          const width = borderBoxSize?.[0]?.inlineSize ?? target.getBoundingClientRect().width;
          if (widths.get(target) === width) continue;
          widths.set(target, width);
          changed.add(measurements.get(target)!);
        }
        if (changed.size) measureChange(() => measureBlocks(changed));
      });
      measurements.forEach((_, target) => observer.observe(target, { box: "border-box" }));
      cleanups.push(() => observer.disconnect());
    } else {
      const resize = () => measureChange(() => measureBlocks(measurements.values()));
      window.addEventListener("resize", resize);
      cleanups.push(() => window.removeEventListener("resize", resize));
    }
    measureBlocks(measurements.values());
  }
  return () => cleanups.forEach(cleanup => cleanup());
}
