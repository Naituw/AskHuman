import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { nextTick, ref } from "vue";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import MarkdownIt from "markdown-it";
import { i18n } from "../i18n";
import { anchorFromRange, highlight, textOf } from "../lib/annotations";
import { collectFindableText, findHighlightableRanges } from "../lib/findInDom";
import { isWebKitEngine } from "../lib/inlineWideBlocks";
import { ensureCodeHighlightReady, markdownReady, renderMarkdown } from "../lib/markdown";
import type { InlineBlockPayload } from "../lib/wideBlocks";
import { AttachmentPanelKey, type AttachmentPanelContext } from "../views/popup/attachmentPanelContext";
import MarkdownContent from "./MarkdownContent.vue";
import RenderedMarkdown from "./RenderedMarkdown.vue";
import AttachmentMarkdownContent from "./AttachmentMarkdownContent.vue";

vi.mock("../lib/mermaidLoader", () => ({
  loadMermaidAdapter: async () => ({
    renderMermaid: async () => ({
      accTitle: "Flow", accDescription: "", width: 300, height: 150,
      documentUrl: "about:blank", findText: "A to B",
    }),
  }),
}));

const tableSource = '| **Name** | `Path & "id"` | [State](/state) |\n| :--- | ---: | --- |\n| Alpha | /path | OK |\n| Beta | | Done |';
const prose = "A long sentence with the selected passage.".repeat(3);
const source = [tableSource, "```TEXT extra\n" + prose + "\n```", "    short"].join("\n\n");
let viewport = 300;
let firstCol = 70;

class TestResizeObserver {
  static instances: TestResizeObserver[] = [];
  targets = new Set<Element>();
  disconnect = vi.fn(() => this.targets.clear());
  constructor(readonly callback: ResizeObserverCallback) { TestResizeObserver.instances.push(this); }
  observe(target: Element) { this.targets.add(target); }
  resize() {
    this.callback(Array.from(this.targets, target => ({
      target, contentRect: { width: target.clientWidth },
    } as ResizeObserverEntry)), this as unknown as ResizeObserver);
  }
}

enableAutoUnmount(afterEach);
beforeAll(() => markdownReady);
beforeEach(() => {
  i18n.global.locale.value = "en";
  firstCol = 70;
  viewport = 300;
  TestResizeObserver.instances = [];
  vi.stubGlobal("ResizeObserver", TestResizeObserver);
  vi.spyOn(Element.prototype, "clientWidth", "get").mockImplementation(() => viewport);
  vi.spyOn(Element.prototype, "scrollWidth", "get").mockImplementation(function (this: Element) {
    if (this.closest(".is-card, .is-wrapped")) return viewport;
    if (this.matches("table, .table-scroll")) return 500;
    if (this.matches("pre")) return Math.max(viewport, this.textContent!.length * 8);
    return viewport;
  });
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    return { width: this.matches("th") ? firstCol : viewport, height: 100 } as DOMRect;
  });
});
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

async function loadStyles(path: string) {
  // Vitest stubs stylesheet imports; use the actual cascade for layout assertions.
  const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
  const style = document.createElement("style");
  style.textContent = readFileSync(path, "utf8");
  document.head.append(style);
  return style;
}

function panel() {
  const activateBlock = vi.fn<(payload: InlineBlockPayload) => void>();
  const activeBlockId = ref<string | null>(null);
  const context = { activateBlock, activeBlockId, activeLinkPaths: ref(new Set()) } as unknown as AttachmentPanelContext;
  return { activateBlock, activeBlockId, context };
}
async function render(message = source, context?: AttachmentPanelContext, attachTo = document.body) {
  const wrapper = mount(MarkdownContent, {
    props: { source: message }, attrs: { "data-find-seg": "message" }, attachTo,
    global: { plugins: [i18n], provide: context ? { [AttachmentPanelKey as symbol]: context } : {} },
  });
  await flushPromises();
  return wrapper;
}
function anchor(root: HTMLElement, selector: string) {
  const range = document.createRange();
  range.selectNodeContents(root.querySelector(selector)!);
  return anchorFromRange(root, range)!;
}

describe("desktop inline wide blocks", () => {
  it("skips sticky observers and todo queries on block-free prose, including after a replacement", async () => {
    const observe = vi.fn();
    const disconnect = vi.fn();
    vi.stubGlobal("IntersectionObserver", class {
      constructor() { observe(); }
      observe() {}
      disconnect = disconnect;
    });
    const queries = vi.spyOn(Element.prototype, "querySelectorAll");
    const scroller = document.createElement("div");
    scroller.style.overflowY = "auto";
    const w = await render(prose, undefined, scroller);
    expect(observe).not.toHaveBeenCalled();
    expect(queries).not.toHaveBeenCalledWith("a[data-todo-ref]");
    await w.setProps({ source: tableSource });
    await flushPromises();
    expect(observe).toHaveBeenCalledOnce();
    await w.setProps({ source: prose });
    await flushPromises();
    expect(disconnect).toHaveBeenCalledOnce();
    expect(observe).toHaveBeenCalledOnce();
  });

  it("renders escaped plain-text column labels, dimensions and code metadata before hydration", () => {
    const root = document.createElement("div");
    root.innerHTML = renderMarkdown(source + '\n\n| Last |\n| --- |\n\n```a"&b\nx\n```');
    const table = root.querySelector("table")!;
    expect(Array.from(table.querySelectorAll("td"), td => td.dataset.colLabel)).toEqual(
      ['Name', 'Path & "id"', 'State', 'Name', 'Path & "id"', 'State'],
    );
    expect(table.querySelectorAll("td")[1].style.textAlign).toBe("right");
    expect(root.querySelector(".table-scroll > table")).toBe(table);
    expect(Array.from(root.querySelectorAll<HTMLElement>(".table-block"), b => [b.dataset.cols, b.dataset.rows])).toEqual([["3", "2"], ["1", "0"]]);
    const blocks = root.querySelectorAll<HTMLElement>(".code-block");
    expect(Array.from(blocks, b => [b.dataset.lang, b.dataset.defaultWrap])).toEqual([["text", "true"], [undefined, "true"], ['a"&b', "false"]]);
    // Adding wrappers and labels must also preserve offsets in annotations saved by the old renderer.
    const stock = document.createElement("div");
    stock.innerHTML = new MarkdownIt().render(tableSource);
    const rendered = document.createElement("div");
    rendered.innerHTML = renderMarkdown(tableSource);
    expect(textOf(rendered)).toBe(textOf(stock));
    expect(table.textContent!.split("Name")).toHaveLength(2);
  });

  it("preserves existing table offsets inside a tight list", () => {
    const message = "- Intro\n  " + tableSource.replace(/\n/g, "\n  ") + "\n- Next";
    const root = document.createElement("div");
    root.innerHTML = new MarkdownIt().render(message);
    const original = textOf(root);
    root.innerHTML = renderMarkdown(message);
    expect(root.querySelector("li .table-block")).not.toBeNull();
    expect(textOf(root)).toBe(original);
  });

  it("keeps annotation offsets, selected nodes and find hits through hydration, card view and wrap changes", async () => {
    const original = document.createElement("div");
    original.innerHTML = renderMarkdown(source);
    const texts = [textOf(original), collectFindableText(original)];
    const anchors = ["tbody td", "pre code"].map(selector => anchor(original, selector));
    const needle = "selected passage";
    const content = ["Alpha", needle, "Name"];
    const hits = content.map(query => findHighlightableRanges(original, query, true));
    const wrapper = await render();
    const root = wrapper.element as HTMLElement;
    const cell = root.querySelector("td")!;
    const updated = vi.fn();
    root.addEventListener("markdown-content-updated", updated);
    const check = () => {
      expect([textOf(root), collectFindableText(root)]).toEqual(texts);
      expect(["tbody td", "pre code"].map(selector => anchor(root, selector))).toEqual(anchors);
      expect(content.map(query => findHighlightableRanges(root, query, true))).toEqual(hits);
      for (const label of ["Copy", "Wrap", "Cards", "Table", "3 × 2"]) {
        expect(findHighlightableRanges(root, label, true)).toEqual([]);
      }
    };
    expect(hits.map(ranges => ranges.length)).toEqual([1, 3, 1]);
    check();
    highlight(root, [{ ...anchors[0], id: 1, n: 1 }]);
    const mark = cell.firstChild;
    for (const selector of [".table-block", ".code-block", ".table-block", ".code-block"]) {
      await wrapper.get(selector + " [aria-pressed]").trigger("click");
      check();
      expect(root.querySelector("td")).toBe(cell);
      expect(cell.firstChild).toBe(mark);
    }
    expect(updated).toHaveBeenCalledTimes(4);
  });

  it("shows controls only at overflow, preserves the chosen mode on resize, and fades the remaining scroll edges", async () => {
    const style = await loadStyles("src/styles/controls.css");
    try {
      const wrapper = await render(source + '\n\n```ts\n' + prose + '\n```');
      const [long, short, explicit] = wrapper.findAll(".code-block");
      const table = wrapper.get(".table-block");
      expect(short.classes()).toContain("is-wrapped");
      expect(short.find(".blk-bar").exists()).toBe(false);
      expect(getComputedStyle(short.get(".code-copy").element).display).toBe("inline-flex");
      expect(long.classes()).toEqual(expect.arrayContaining(["is-wrapped", "has-bar"]));
      expect(long.classes()).not.toContain("fade-right");
      expect(getComputedStyle(long.get(".code-copy").element).display).toBe("none");
      expect(long.get(".blk-bar").attributes("data-find-skip")).toBe("");
      expect(long.find('[aria-label="Expand"]').exists()).toBe(false);
      expect(explicit.classes()).toContain("fade-right");
      await long.get('[aria-pressed="true"]').trigger("click");
      expect(long.classes()).toContain("fade-right");
      const pre = long.get("pre");
      pre.element.scrollLeft = pre.element.scrollWidth - viewport;
      await pre.trigger("scroll");
      expect(long.classes()).toContain("fade-left");
      expect(long.classes()).not.toContain("fade-right");
      expect(table.classes()).toEqual(expect.arrayContaining(["has-bar", "has-sticky-col", "fade-right"]));
      expect(getComputedStyle(table.get("th").element).position).toBe("sticky");
      const scroll = table.get(".table-scroll");
      scroll.element.scrollLeft = 200;
      await scroll.trigger("scroll");
      expect(table.classes()).toEqual(expect.arrayContaining(["scrolled-x", "fade-left"]));
      expect(table.classes()).not.toContain("fade-right");
      const observer = TestResizeObserver.instances[0];
      firstCol = 140;
      observer.resize();
      expect(table.classes()).not.toContain("has-sticky-col");
      await table.get('[aria-label="Cards"]').trigger("click");
      expect(table.classes()).toContain("is-card");
      expect(table.classes()).not.toContain("scrolled-x");
      expect(getComputedStyle(table.get("thead").element).position).toBe("absolute");
      expect(getComputedStyle(table.get("td").element).position).toBe("static");
      viewport = 2000;
      observer.resize();
      expect(long.classes()).not.toContain("is-wrapped");
      expect(long.classes()).not.toContain("has-bar");
      expect(getComputedStyle(long.get(".blk-bar").element).display).toBe("none");
      expect(table.classes()).toContain("has-bar");
      await table.get('[aria-label="Table"]').trigger("click");
      expect(table.classes()).not.toContain("has-bar");
      viewport = 499; // exactly one pixel of table overflow
      observer.resize();
      expect(table.classes()).not.toContain("has-bar");
      expect(long.get("[aria-pressed]").attributes("aria-pressed")).toBe("false");
      await wrapper.setProps({ source: "new message" });
      await flushPromises();
      expect(observer.disconnect).toHaveBeenCalledOnce();
      await wrapper.setProps({ source });
      await flushPromises();
      wrapper.unmount();
      expect(TestResizeObserver.instances[1].disconnect).toHaveBeenCalledOnce();
    } finally { style.remove(); }
  });

  it("keeps a narrow table bare and leaves both columns scrollable when a two-column table overflows", async () => {
    viewport = 600;
    const wrapper = await render("| Key | Value |\n| --- | --- |\n| x | y |");
    const table = wrapper.get(".table-block");
    expect(table.find(".blk-bar").exists()).toBe(false);
    viewport = 350;
    TestResizeObserver.instances[0].resize();
    expect(table.classes()).toContain("has-bar");
    expect(table.classes()).not.toContain("has-sticky-col");
  });

  it("fills the container width for narrow tables, pins short columns on fit, keeps caps on overflow, and resets card mode", async () => {
    const style = await loadStyles("src/styles/controls.css");
    try {
      const wrapper = await render("| Key | Description |\n| --- | --- |\n| `very/long/path` | [link](https://example.com) |");
      const block = wrapper.get(".table-block");
      const table = wrapper.get("table").element;
      expect(block.classes()).not.toContain("is-fit-table");
      expect(getComputedStyle(table).width).toBe("max-content");
      expect(getComputedStyle(table).minWidth).toBe("100%");
      for (const cell of wrapper.findAll("th, td")) {
        const computed = getComputedStyle(cell.element);
        expect(computed.boxSizing).toBe("border-box");
        expect(computed.minWidth).toBe("56px");
        expect(computed.maxWidth).toBe("240px");
      }
      for (const inline of wrapper.findAll("td code, td a")) {
        const computed = getComputedStyle(inline.element);
        expect(computed.overflowWrap).toBe("anywhere");
        expect(computed.wordBreak).toBe("break-word");
      }

      // Widen the container so the table fits: short col (180px) is pinned while capped col (240px) stays auto.
      const headers = Array.from(table.querySelectorAll("thead th"));
      vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
        if (this.matches(".table-scroll")) return new DOMRect(0, 0, 929.75, 100);
        if (this === headers[0]) return { width: 180, height: 32 } as DOMRect;
        if (this === headers[1]) return { width: 240, height: 32 } as DOMRect;
        return { width: viewport, height: 100 } as DOMRect;
      });
      viewport = 930;
      TestResizeObserver.instances[0].resize();
      expect(block.classes()).toContain("is-fit-table");
      expect(block.classes()).not.toContain("is-measuring");
      expect(getComputedStyle(table).width).toBe("100%");
      expect(getComputedStyle(table).minWidth).toBe("0px");
      for (const cell of wrapper.findAll("th, td")) {
        expect(getComputedStyle(cell.element).maxWidth).toBe("none");
      }
      const cols = Array.from(table.querySelectorAll("colgroup[data-ah-table-cols] col"));
      expect(cols.map(col => (col as HTMLElement).style.width)).toEqual(["19.36%", ""]);

      // When both columns hit the 240px cap, measure uncapped widths via .is-measuring-uncapped
      // and inject cube-root water-filling widths so the medium column is never crushed to 56px.
      vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
        const uncapped = block.element.classList.contains("is-measuring-uncapped");
        if (this === headers[0]) return { width: uncapped ? 398 : 240, height: 32 } as DOMRect;
        if (this === headers[1]) return { width: uncapped ? 4821 : 240, height: 32 } as DOMRect;
        return { width: viewport, height: 100 } as DOMRect;
      });
      viewport = 613;
      TestResizeObserver.instances[0].resize();
      expect(block.classes()).toContain("is-fit-table");
      expect(block.classes()).not.toContain("is-measuring");
      expect(block.classes()).not.toContain("is-measuring-uncapped");
      const multiCappedCols = Array.from(table.querySelectorAll("colgroup[data-ah-table-cols] col"));
      expect(multiCappedCols.map(col => (col as HTMLElement).style.width)).toEqual(["30.3426%", ""]);

      // Narrow back to overflow: colgroup and is-fit-table are cleared, card mode resets table sizing.
      viewport = 300;
      TestResizeObserver.instances[0].resize();
      expect(block.classes()).not.toContain("is-fit-table");
      expect(table.querySelector("colgroup[data-ah-table-cols]")).toBeNull();

      await wrapper.get(".table-block [aria-pressed]").trigger("click");
      expect(getComputedStyle(table).width).toBe("auto");
      expect(getComputedStyle(table).minWidth).toBe("0px");
      expect(table.querySelector("colgroup[data-ah-table-cols]")).toBeNull();
    } finally { style.remove(); }
  });

  it("copies code and Markdown tables and opens the selected mode with stable per-segment IDs", async () => {
    const clipboard = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText: clipboard }, configurable: true });
    const { context, activateBlock, activeBlockId } = panel();
    const wrapper = await render(source + '\n\n```mermaid\ngraph TD; A-->B\n```', context);
    const table = wrapper.get(".table-block");
    const code = wrapper.get(".code-block");
    await table.get("[aria-pressed]").trigger("click");
    // In card view, the highlighted toggle keeps the "cards" icon so the active state matches the displayed view.
    expect(table.get("[aria-pressed='true'] svg.blk-ico").attributes("data-icon")).toBe("cards");
    await table.get('[aria-label="Copy table as Markdown"]').trigger("click");
    expect(clipboard).toHaveBeenLastCalledWith(expect.stringContaining('| Name | `Path & "id"` | [State](/state) |\n| --- | --- | --- |'));
    const copied = table.get('[aria-label="Copied"]');
    expect(copied.classes()).toContain("is-copied");
    expect(copied.text()).toBe("");
    expect(copied.get("svg.blk-ico").attributes("data-icon")).toBe("check");
    for (const btn of [...table.findAll(".blk-btn"), ...code.findAll(".blk-btn")]) {
      expect(btn.text()).toBe("");
      expect(btn.find("svg.blk-ico").exists()).toBe(true);
    }
    await table.get('[aria-label="Expand"]').trigger("click");
    const payload = activateBlock.mock.calls[0][0];
    expect(payload).toMatchObject({ id: "block:message:0", kind: "table", title: "Table · 3 × 2", cols: 3, rows: 2, cardView: true, text: clipboard.mock.calls[0][0] });
    expect(payload.html).toMatch(/^<table>/);
    expect(payload.html).not.toContain("blk-bar");
    activeBlockId.value = payload.id;
    await nextTick();
    expect(table.classes()).toContain("is-active");
    await code.get('[aria-label="Copy code"].blk-btn').trigger("click");
    expect(clipboard).toHaveBeenLastCalledWith(prose + "\n");
    await code.get('[aria-label="Expand"]').trigger("click");
    expect(activateBlock).toHaveBeenLastCalledWith(expect.objectContaining({ id: "block:message:1", kind: "code", title: "Text snippet", language: "text", wrapped: true, text: prose + "\n" }), code.get(".blk-expand").element);
    const mermaid = wrapper.get(".mermaid-block");
    await mermaid.get('[aria-label="Expand"][data-find-skip]').trigger("click");
    expect(activateBlock).toHaveBeenLastCalledWith(expect.objectContaining({ id: "block:message:3", kind: "mermaid", text: "graph TD; A-->B\n" }), mermaid.get(".blk-expand").element);
    activeBlockId.value = "block:message:3";
    await nextTick();
    expect(mermaid.classes()).toContain("is-active");
    expect(table.classes()).not.toContain("is-active");
    expect(mermaid.classes()).toContain("has-bar");
    expect(mermaid.find(".blk-bar").exists()).toBe(true);
    for (const btn of mermaid.findAll(".blk-bar .blk-btn")) {
      expect(btn.text()).toBe("");
      expect(btn.find("svg.blk-ico").exists()).toBe(true);
    }
  });

  it("shares flat, non-sticky toolbars and frozen first columns between inbox messages and Markdown files", async () => {
    const style = await loadStyles("src/styles/controls.css");
    const popupStyle = await loadStyles("src/views/popup/popup.css");
    const workspaceStyle = await loadStyles("src/views/popup/workspace.css");
    vi.stubGlobal("IntersectionObserver", class { observe() {} disconnect() {} });
    const workspace = document.createElement("div");
    workspace.className = "inbox-workspace";
    workspace.style.overflowY = "auto";
    const content = workspace.appendChild(document.createElement("div"));
    content.className = "content";
    content.style.overflowY = "auto";
    document.body.append(workspace);
    try {
      const message = [source, "~~~mermaid\ngraph TD; A-->B\n~~~", "~~~html preview\n<p>chart</p>\n~~~"].join("\n\n");
      const wrapper = await render(message, panel().context, content);
      expect(getComputedStyle(wrapper.get(".mermaid-block > .blk-bar").element).position).toBe("static");
      // The bar of an HTML preview is a quiet line over the page: always shown, no fill and no rule, and it moves with
      // the block (never sticky or floating). Its block keeps more room over it than the blocks around do.
      const quiet = getComputedStyle(wrapper.get(".html-preview-block > .blk-bar").element);
      expect(quiet.position).toBe("relative");
      expect(quiet.display).toBe("flex");
      expect(quiet.paddingLeft).toBe("0px");
      expect(quiet.paddingRight).toBe("0px");
      expect(quiet.borderTopWidth).toBe("0px");
      expect(quiet.borderBottomWidth).toBe("0px");
      expect(quiet.borderRadius).toBe("0px");
      expect(quiet.backgroundImage).toBe("none");
      expect(quiet.backgroundColor).toBe("rgba(0, 0, 0, 0)");
      expect(getComputedStyle(wrapper.get(".html-preview-block > .blk-bar .blk-actions").element).marginRight).toBe("-6px");
      expect(getComputedStyle(wrapper.get(".html-preview-block").element).marginTop).toBe("1.4em");
      expect(wrapper.find(".table-block .blk-bar .blk-expand").exists()).toBe(true);
      const pane = workspace.appendChild(document.createElement("aside"));
      pane.className = "attachment-preview";
      pane.style.overflowY = "auto";
      const attachment = mount(AttachmentMarkdownContent, {
        attachTo: pane, global: { plugins: [i18n] }, props: { html: new MarkdownIt().render(source) },
      });
      await flushPromises();
      for (const doc of [wrapper, attachment]) {
        const block = doc.get(".table-block");
        const expectFlatBar = () => {
          const bar = getComputedStyle(block.get(".blk-bar").element);
          expect(bar.position).toBe("static");
          expect(bar.paddingLeft).toBe("0px");
          expect(bar.paddingRight).toBe("0px");
          expect(bar.borderTopWidth).toBe("0px");
          expect(bar.borderRadius).toBe("0px");
          expect(bar.marginBottom).toBe("0px");
          expect(bar.backgroundImage).toBe("none");
          expect(bar.backgroundColor).toBe("rgba(0, 0, 0, 0)");
        };
        expectFlatBar();
        expect(getComputedStyle(block.get(".blk-btn").element).paddingLeft).toBe("0px");
        expect(getComputedStyle(block.get("th").element).position).toBe("sticky");
        expect(getComputedStyle(doc.get(".code-block .blk-bar").element).position).toBe("static");
        expect(doc.find(".blk-sentinel").exists()).toBe(false);
        await block.get("[aria-pressed]").trigger("click");
        expect(block.classes()).toContain("is-card");
        expectFlatBar();
        await block.get("[aria-pressed]").trigger("click");
        expect(block.classes()).toContain("has-sticky-col");
      }
      expect(attachment.find(".blk-expand").exists()).toBe(false);
    } finally {
      workspace.remove();
      workspaceStyle.remove();
      popupStyle.remove();
      style.remove();
    }
  });

  it("keeps popup .content free of padding-top so WebKit sticky .blk-bar sits flush with the navbar", async () => {
    const popupStyle = await loadStyles("src/views/popup/popup.css");
    const controlsStyle = await loadStyles("src/styles/controls.css");
    const content = document.createElement("div");
    content.className = "content";
    const block = document.createElement("div");
    block.className = "table-block has-bar is-card";
    const bar = document.createElement("div");
    bar.className = "blk-bar";
    block.append(bar);
    content.append(block);
    document.body.append(content);
    try {
      expect(parseFloat(getComputedStyle(content).paddingTop)).toBe(0);
      const style = getComputedStyle(bar);
      expect(style.position).toBe("sticky");
      expect(parseFloat(style.top)).toBe(0);
      expect(Number(style.zIndex)).toBeGreaterThanOrEqual(3);
      expect(style.paddingLeft).toBe("10px");
      expect(style.marginBottom).toBe("6px");
      expect(style.borderRadius).not.toBe("0px");
      expect(style.background).toContain("linear-gradient");
    } finally {
      content.remove();
      controlsStyle.remove();
      popupStyle.remove();
    }
  });

  it("uses the same localized controls for rendered notes and sanitized attachment HTML", async () => {
    i18n.global.locale.value = "zh";
    const global = { plugins: [i18n] };
    const notes = mount(RenderedMarkdown, { props: { html: renderMarkdown(tableSource) }, global });
    const attachment = mount(AttachmentMarkdownContent, { props: { html: new MarkdownIt().render(source) }, global });
    await flushPromises();
    for (const wrapper of [notes, attachment]) {
      expect(wrapper.get(".blk-caption").text()).toBe("3 列 × 2 行");
      expect(wrapper.find('[aria-label="展开"]').exists()).toBe(false);
      await wrapper.get('[aria-label="卡片"]').trigger("click");
      expect(wrapper.get(".table-block").classes()).toContain("is-card");
      expect(wrapper.get("td").attributes("data-col-label")).toBe("Name");
    }
    expect(attachment.get(".code-block").classes()).toContain("is-wrapped");
  });

  it("reveals the original card header while a Find or annotation target is inside it", async () => {
    const style = await loadStyles("src/styles/controls.css");
    try {
      const wrapper = await render(tableSource);
      await wrapper.get(".table-block [aria-pressed]").trigger("click");
      const header = wrapper.get("thead").element;
      const label = wrapper.get("th strong").element;
      const original = anchor(wrapper.element, "th");
      for (const target of ["popup-find-hit-current", "an-flash", "an-draft"]) {
        expect(getComputedStyle(header).clipPath).toBe("inset(50%)");
        label.classList.add(target);
        expect(getComputedStyle(header).clipPath).toBe("none");
        expect(getComputedStyle(header).position).toBe("static");
        expect(anchor(wrapper.element, "th")).toEqual(original);
        label.classList.remove(target);
      }
    } finally { style.remove(); }
  });

  it("copies a short attachment code block through its floating Copy button", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    const wrapper = mount(AttachmentMarkdownContent, {
      props: { html: "<pre><code>short &amp; sweet\n</code></pre>" }, global: { plugins: [i18n] },
    });
    await flushPromises();
    expect(wrapper.get(".code-block").classes()).toEqual(["code-block", "is-wrapped"]);
    const copy = wrapper.get(".code-copy");
    await copy.trigger("click");
    expect(writeText).toHaveBeenCalledWith("short & sweet\n");
    expect(copy.classes()).toContain("copied");
  });

  it("measures wrapped blocks in one batch and skips the observer's initial unchanged sizes", async () => {
    const wrappedSiblings: number[] = [];
    vi.spyOn(Element.prototype, "scrollWidth", "get").mockImplementation(function (this: Element) {
      if (this.matches("pre")) wrappedSiblings.push(this.closest(".markdown-body")!.querySelectorAll(".is-wrapped").length);
      return 500;
    });
    const wrapper = await render(Array(3).fill("    " + prose).join("\n\n---\n\n"));
    expect(wrapper.findAll(".is-wrapped")).toHaveLength(3);
    expect(wrappedSiblings).toEqual([0, 0, 0]);
    const observer = TestResizeObserver.instances[0];
    observer.resize();
    expect(wrappedSiblings).toHaveLength(3);
    viewport -= 20;
    observer.resize();
    expect(wrappedSiblings).toEqual([0, 0, 0, 0, 0, 0]);
  });
});

const WKWEBVIEW_MAC = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)";
const WEBVIEW2 = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36 Edg/130.0.0.0";

describe("isWebKitEngine", () => {
  it.each([
    ["a macOS WKWebView", WKWEBVIEW_MAC, true],
    ["Safari", `${WKWEBVIEW_MAC} Version/17.4 Safari/605.1.15`, true],
    ["an iOS WKWebView", "Mozilla/5.0 (iPhone; CPU iPhone OS 17_4 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148", true],
    ["Windows WebView2", WEBVIEW2, false],
    ["Chrome", "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36", false],
    ["Firefox", "Mozilla/5.0 (X11; Linux x86_64; rv:130.0) Gecko/20100101 Firefox/130.0", false],
  ])("recognises %s", (_name, userAgent, expected) => expect(isWebKitEngine(userAgent)).toBe(expected));
});

describe("wheel latch guard", () => {
  // jsdom cannot list listeners, so mirror every wheel add and remove per element.
  function trackWheelListeners() {
    const live = new Map<EventTarget, Array<{ listener: unknown; options: unknown }>>();
    const add = EventTarget.prototype.addEventListener;
    const remove = EventTarget.prototype.removeEventListener;
    vi.spyOn(EventTarget.prototype, "addEventListener").mockImplementation(function (
      this: EventTarget, type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | AddEventListenerOptions,
    ) {
      if (type === "wheel") live.set(this, [...(live.get(this) ?? []), { listener, options }]);
      return add.call(this, type, listener, options);
    });
    vi.spyOn(EventTarget.prototype, "removeEventListener").mockImplementation(function (
      this: EventTarget, type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | EventListenerOptions,
    ) {
      if (type === "wheel") live.set(this, (live.get(this) ?? []).filter(entry => entry.listener !== listener));
      return remove.call(this, type, listener, options);
    });
    return (element: Element) => (live.get(element) ?? []).map(entry => entry.options);
  }
  const withCode = source + "\n\n```ts\n" + prose + "\n```";
  const nonPassive = [{ passive: false }];

  it("registers a non-passive wheel listener only while a WebKit block overflows sideways", async () => {
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue(WKWEBVIEW_MAC);
    const wheelOptions = trackWheelListeners();
    const wrapper = await render(withCode);
    const [wrapped, , explicit] = wrapper.findAll(".code-block");
    const table = wrapper.get(".table-block");
    const tableScroll = table.get(".table-scroll").element;
    const explicitPre = explicit.get("pre").element;
    // Prose is wrapped, so it never scrolls sideways; the wide table and the explicit-language code block do.
    expect(wrapped.classes()).toContain("is-wrapped");
    expect([tableScroll, explicitPre, wrapped.get("pre").element].map(wheelOptions)).toEqual([nonPassive, nonPassive, []]);

    const observer = TestResizeObserver.instances[0];
    viewport = 2000;
    observer.resize();
    expect([tableScroll, explicitPre].map(wheelOptions)).toEqual([[], []]);
    viewport = 300;
    observer.resize();
    expect([tableScroll, explicitPre].map(wheelOptions)).toEqual([nonPassive, nonPassive]);

    await table.get('[aria-label="Cards"]').trigger("click");
    expect(wheelOptions(tableScroll)).toEqual([]);
    await table.get('[aria-label="Table"]').trigger("click");
    expect(wheelOptions(tableScroll)).toEqual(nonPassive);

    wrapper.unmount();
    expect([tableScroll, explicitPre].map(wheelOptions)).toEqual([[], []]);
  });

  it("never registers a wheel listener on a Chromium WebView", async () => {
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue(WEBVIEW2);
    const wheelOptions = trackWheelListeners();
    const wrapper = await render(withCode);
    expect(wrapper.get(".table-block").classes()).toContain("has-bar");
    const scrollers = [wrapper.get(".table-scroll").element, ...wrapper.findAll(".code-block pre").map(pre => pre.element)];
    expect(scrollers.map(wheelOptions)).toEqual(scrollers.map(() => []));
    viewport = 2000;
    TestResizeObserver.instances[0].resize();
    viewport = 300;
    TestResizeObserver.instances[0].resize();
    expect(scrollers.map(wheelOptions)).toEqual(scrollers.map(() => []));
  });

  it("keeps Markdown table, code, and Mermaid scrollbars transparent and no thicker than body scrollbars", async () => {
    const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
    const controls = readFileSync("src/styles/controls.css", "utf8");
    const workspace = readFileSync("src/views/popup/workspace.css", "utf8");
    const consoleShell = readFileSync("src/views/console/shell.css", "utf8");

    const blockBar = controls.match(/\.markdown-body \.table-scroll::-webkit-scrollbar,\s*\.markdown-body pre::-webkit-scrollbar,\s*\.mermaid-canvas::-webkit-scrollbar\s*\{[^}]*\}/)?.[0] ?? "";
    const blockTrack = controls.match(/\.markdown-body \.table-scroll::-webkit-scrollbar-track,\s*\.markdown-body pre::-webkit-scrollbar-track,\s*\.mermaid-canvas::-webkit-scrollbar-track\s*\{[^}]*\}/)?.[0] ?? "";
    const blockThumb = controls.match(/\.markdown-body \.table-scroll::-webkit-scrollbar-thumb,\s*\.markdown-body pre::-webkit-scrollbar-thumb,\s*\.mermaid-canvas::-webkit-scrollbar-thumb\s*\{[^}]*\}/)?.[0] ?? "";
    const blockHover = controls.match(/\.markdown-body \.table-scroll::-webkit-scrollbar-thumb:hover,\s*\.markdown-body pre::-webkit-scrollbar-thumb:hover,\s*\.mermaid-canvas::-webkit-scrollbar-thumb:hover\s*\{[^}]*\}/)?.[0] ?? "";

    const px = (rule: string, prop: string) => Number(rule.match(new RegExp(`${prop}\\s*:\\s*(\\d+)px`))?.[1]);
    const blockHeight = px(blockBar, "height");
    const blockBorder = px(blockThumb, "border");
    const blockPainted = blockHeight - 2 * blockBorder;

    const popupBodyWidth = Number(workspace.match(/\.inbox-workspace \.popup-main\s*\{\s*--ws-scrollbar\s*:\s*(\d+)px/)?.[1]);
    const popupBodyBorder = Number(workspace.match(/\.inbox-workspace :is\(\.inbox-navigation,\.popup-main > \.content\)::-webkit-scrollbar-thumb\s*\{[^}]*border\s*:\s*(\d+)px/)?.[1]);
    const consoleBodyWidth = Number(consoleShell.match(/--ws-scrollbar\s*:\s*(\d+)px/)?.[1]);
    const consoleBodyBorder = Number(consoleShell.match(/\.ws-body::-webkit-scrollbar-thumb\s*\{[^}]*border\s*:\s*(\d+)px/)?.[1]);

    expect(blockTrack).toContain("background: transparent;");
    expect(blockBar).toContain("background: transparent;");
    expect(blockThumb).toContain("padding-box");
    // Use background-color on hover so background-clip: padding-box is not reset to border-box.
    expect(blockHover).toContain("background-color:");
    expect(blockHover).not.toMatch(/(^|[\s;{])background\s*:/);
    expect(blockPainted).toBe(5);
    expect(blockPainted).toBeLessThan(popupBodyWidth - 2 * popupBodyBorder);
    expect(blockPainted).toBeLessThanOrEqual(consoleBodyWidth - 2 * consoleBodyBorder);
  });

  it("upgrades unhighlighted cold-start fenced code inside RenderedMarkdown", async () => {
    const html = '<div class="code-block" data-default-wrap="false" data-lang="bash"><pre><code>echo "hello" | grep hello\n</code></pre></div>';
    const wrapper = mount(RenderedMarkdown, { props: { html }, global: { plugins: [i18n] } });
    await flushPromises();
    await ensureCodeHighlightReady();
    await flushPromises();
    expect(wrapper.findAll(".ah-hl").length).toBeGreaterThan(0);
    expect(wrapper.get("code").element.textContent).toBe('echo "hello" | grep hello\n');
  });
});
