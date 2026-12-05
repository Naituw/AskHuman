import { isTextLanguage, serializeTableToMarkdown, type InlineBlockPayload } from "./wideBlocks";

type Translate = (key: string, values?: Record<string, string | number>) => string;
type ActivateBlock = (payload: InlineBlockPayload, opener: HTMLButtonElement) => void;

function button(label: string, action: () => void, accessibleLabel = label): HTMLButtonElement {
  const result = document.createElement("button");
  result.type = "button";
  result.className = "blk-btn";
  result.textContent = label;
  result.title = accessibleLabel;
  result.setAttribute("aria-label", accessibleLabel);
  result.addEventListener("click", event => {
    event.stopPropagation();
    action();
  });
  return result;
}

export function expandButton(block: HTMLElement, label: string, activate: (opener: HTMLButtonElement) => void): HTMLButtonElement {
  const expand = button("⤢", () => activate(expand), label);
  expand.classList.add("blk-expand");
  expand.setAttribute("aria-expanded", String(block.classList.contains("is-active")));
  expand.setAttribute("data-find-skip", "");
  return expand;
}

function copyButton(t: Translate, description: string, text: () => string, cleanups: Array<() => void>) {
  const label = t("common.wideBlock.copy");
  let timer = 0;
  let disposed = false;
  const copy = button(label, () => {
    void navigator.clipboard.writeText(text()).then(
      () => feedback(t("common.copied")),
      () => feedback(t("common.wideBlock.copyFailed")),
    );
  }, description);
  function feedback(message: string) {
    if (disposed) return;
    window.clearTimeout(timer);
    copy.textContent = message;
    copy.setAttribute("aria-label", message);
    timer = window.setTimeout(() => {
      copy.textContent = label;
      copy.setAttribute("aria-label", description);
    }, 1500);
  }
  cleanups.push(() => { disposed = true; window.clearTimeout(timer); });
  return copy;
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

/** Attach controls to renderer-owned blocks. The content nodes also belong to find and annotations. */
export function enhanceWideBlocks(root: HTMLElement, options: {
  t: Translate;
  announceUpdate?: (heightDelta: number) => void;
} & ({ segment: string; activateBlock?: ActivateBlock } | { segment?: never; activateBlock?: never })): () => void {
  const { t, activateBlock } = options;
  const blocks = root.querySelectorAll<HTMLElement>(".code-block, .table-block");
  const measurements = new Map<Element, Measurement>();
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
        const toggle = button(toggleLabel(), () => {
          measureChange(() => {
            enabled = !enabled;
            toggle.textContent = toggle.title = toggleLabel();
            toggle.setAttribute("aria-label", toggle.title);
            toggle.setAttribute("aria-pressed", String(enabled));
            measureBlocks([measurement]);
          }, true);
        });
        toggle.setAttribute("aria-pressed", String(enabled));
        actions.append(toggle);
      }
      if (activateBlock) actions.append(expandButton(block, t("common.wideBlock.expand"), opener => activateBlock(payload(), opener)));

      const copyDescription = t(table ? "common.wideBlock.copyTable" : "common.copyCode");
      actions.append(copyButton(t, copyDescription, text, cleanups));
      bar.append(caption, actions);
      block.prepend(bar);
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
      bar?.remove();
    });
  });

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
