import { enableAutoUnmount, mount } from "@vue/test-utils";
import { nextTick } from "vue";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import * as markdown from "../../lib/markdown";
import AttachmentSourcePreview from "./AttachmentSourcePreview.vue";

enableAutoUnmount(afterEach);
beforeAll(async () => {
  expect(await markdown.ensureCodeHighlightReady()).toBe(true);
});
afterEach(() => {
  window.getSelection()?.removeAllRanges();
  document.querySelectorAll(".attachment-preview-body").forEach(viewport => viewport.remove());
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

function setup(text: string, props: Partial<InstanceType<typeof AttachmentSourcePreview>["$props"]> = {}) {
  const viewport = document.createElement("div");
  viewport.className = "attachment-preview-body";
  Object.defineProperties(viewport, {
    clientHeight: { value: 630 },
    clientWidth: { value: 720, configurable: true },
  });
  document.body.append(viewport);
  const wrapper = mount(AttachmentSourcePreview, {
    attachTo: viewport,
    props: { text, viewport, wrap: false, notes: [], ...props },
  });
  const row = (n: number) => wrapper.get(`.ah-src-row[data-line="${n}"]`);
  return { wrapper, viewport, row, api: wrapper.vm };
}

function select(from: Node, start: number, to: Node, end: number) {
  const range = document.createRange();
  range.setStart(from, start);
  range.setEnd(to, end);
  const selection = window.getSelection()!;
  selection.removeAllRanges();
  selection.addRange(range);
  return selection;
}

describe("source attachment rows", () => {
  it.each([
    ["sample.rs", null, "fn main() { let value = 42; }"],
    ["sample.ts", null, "const data: string = '<script>';"],
    ["Dockerfile", null, "FROM example:latest"],
    ["sample.html", "html", "<strong>Hello</strong>"],
    ["sample.md", "markdown", "# Heading"],
    ["sample.diff", "diff", "+added line"],
  ])("highlights %s without introducing selectable line numbers", (filename, language, text) => {
    const { wrapper, row } = setup(text, { filename, language });
    const gutter = row(1).get(".ah-src-gutter");
    expect(gutter.element.textContent).toBe("");
    expect(gutter.attributes("aria-hidden")).toBe("true");
    expect(gutter.attributes("data-line")).toBe("1");
    expect((wrapper.element as HTMLElement).style.getPropertyValue("--gutter-ch")).toBe("3ch");
    expect(wrapper.element.textContent).toBe(text);
    expect(wrapper.find("strong,script").exists()).toBe(false);
    const style = row(1).get(".ah-src-code .ah-hl").attributes("style");
    expect(style).toContain("--hl-l:");
    expect(style).toContain("--hl-d:");
  });

  it("copies original mixed line endings and anchors a selection across nested UTF-16 spans", async () => {
    const text = "const a = '📝';\r\n\rlet b = 9;\nend";
    const start = text.indexOf("📝"), end = text.indexOf("9") + 1;
    const notes = [{ id: 7, start: end - 1, end, quote: "9" }];
    const { row, api, wrapper } = setup(text, { filename: "a.ts", notes });
    api.find("📝", true, false);
    await nextTick();
    const from = row(1).get(".popup-find-hit .ah-hl").element.firstChild!;
    const to = row(3).get(".an-mark .ah-hl").element.firstChild!;
    select(from, 0, to, 1);
    const event = new Event("copy", { bubbles: true, cancelable: true });
    const setData = vi.fn();
    Object.defineProperty(event, "clipboardData", { value: { setData } });
    wrapper.element.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(true);
    expect(setData).toHaveBeenCalledExactlyOnceWith("text/plain", "📝';\r\n\rlet b = 9");
    expect(api.findSelection()).toBe(text.slice(start, end));
    expect(api.currentSelectionAnchor()).toEqual({
      start, end, lineStart: 1, lineEnd: 3, quote: "📝'; let b = 9", overlapId: 7,
    });
    select(row(1).element, 2, row(3).element, 0);
    expect(api.currentSelectionAnchor()).toBeNull();
    window.getSelection()?.removeAllRanges();
    expect(api.findSelection()).toBe("");
  });

  it("keeps all 400 lines inline and mounts only nearby chunks when scrolling a large file", async () => {
    vi.useFakeTimers();
    const { wrapper, viewport, api } = setup("ok\n".repeat(399));
    expect(wrapper.findAll(".ah-src-row")).toHaveLength(400);
    await wrapper.setProps({ text: "ok\n".repeat(5_000) });
    expect(wrapper.findAll(".ah-src-row").length).toBeLessThan(400);
    expect((wrapper.element as HTMLElement).style.getPropertyValue("--gutter-ch")).toBe("5ch");
    const scroll = vi.spyOn(viewport, "scrollTop", "set");
    viewport.scrollTop = 21 * 3_000;
    scroll.mockClear();
    viewport.dispatchEvent(new Event("scroll"));
    viewport.dispatchEvent(new Event("scroll"));
    expect(vi.getTimerCount()).toBe(1);
    vi.advanceTimersToNextFrame();
    await nextTick();
    expect(wrapper.find('.ah-src-row[data-line="3001"]').exists()).toBe(true);
    expect(wrapper.find('.ah-src-row[data-line="1"]').exists()).toBe(false);
    expect(wrapper.findAll(".ah-src-row").length).toBeLessThan(400);
    expect(scroll).not.toHaveBeenCalled();
    const chunk = wrapper.get(".ah-src-chunk").element;
    select(chunk, 0, chunk, chunk.childNodes.length);
    expect(api.findSelection()).toBe(Array(80).fill("ok").join("\n"));
  });

  it("re-estimates wrapped rows on resize and disconnects when the viewport is replaced", async () => {
    let resize!: () => void;
    const disconnect = vi.fn();
    vi.stubGlobal("ResizeObserver", class {
      constructor(callback: () => void) { resize = callback; }
      observe() {}
      disconnect = disconnect;
    });
    const { wrapper, viewport } = setup(("x".repeat(70) + "\n").repeat(5_000), { wrap: true });
    viewport.scrollTop = 21 * 200;
    Object.defineProperty(viewport, "clientWidth", { value: 400 });
    resize();
    await nextTick();
    expect(viewport.scrollTop).toBe(42 * 200);
    expect(wrapper.find('.ah-src-row[data-line="201"]').exists()).toBe(true);
    await wrapper.setProps({ viewport: null });
    expect(disconnect).toHaveBeenCalledOnce();
  });

  it("preserves the reading line on wrap, measures mounted chunks and offsets shifts above it", async () => {
    vi.useFakeTimers();
    const { wrapper, viewport } = setup(("x".repeat(120) + "\n").repeat(5_000));
    viewport.scrollTop = 21 * 800;
    const measure = vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      return new DOMRect(0, 0, 720, this.matches(".ah-src-chunk") ? 80 * 42 : 0);
    });
    await wrapper.setProps({ wrap: true });
    await nextTick();
    expect(wrapper.classes()).toContain("is-wrapped");
    expect(viewport.scrollTop).toBe(42 * 800);
    expect(wrapper.find('.ah-src-row[data-line="801"]').exists()).toBe(true);
    measure.mockImplementation(function (this: Element) {
      return new DOMRect(0, 0, 720, this.matches(".ah-src-chunk") ? 80 * 42 + 21 : 0);
    });
    viewport.scrollTop = 42 * 1600;
    viewport.dispatchEvent(new Event("scroll"));
    vi.advanceTimersToNextFrame();
    await nextTick();
    expect(viewport.scrollTop).toBe(42 * 1600 + 21);
    await wrapper.setProps({ wrap: false });
    await nextTick();
    expect(viewport.scrollTop).toBe(21 * 1600);
  });

  it("finds off-screen hits and counts multiline matches once across chunk boundaries", async () => {
    const text = "Needle\n" + "line\n".repeat(5_038) + "needle\r\nnext";
    const { wrapper, api, viewport, row } = setup(text);
    expect(api.find("needle", false, false, 1)).toEqual({ total: 2, current: 1 });
    expect(viewport.scrollTop).toBe(0);
    expect(api.findGo(1)).toEqual({ total: 2, current: 0 });
    expect(api.findGo(-1)).toEqual({ total: 2, current: 1 });
    await nextTick();
    expect(viewport.scrollTop).toBeGreaterThan(100_000);
    expect(row(5_040).get(".popup-find-hit-current").text()).toBe("needle");
    expect(api.find("needle\r\nnext", true, true)).toEqual({ total: 1, current: 0 });
    await nextTick();
    expect(row(5_041).get(".popup-find-hit-current").text()).toBe("next");
    api.findClear();
    await nextTick();
    expect(wrapper.find(".popup-find-hit").exists()).toBe(false);
    expect(api.findGo(1)).toEqual({ total: 0, current: -1 });
  });

  it("relocates and flashes a saved note together with draft, Find and syntax highlights", async () => {
    vi.useFakeTimers();
    const text = "\n".repeat(5_000) + "const n = 42;";
    const notes = [
      { id: 2, start: 0, end: 5, quote: "const" },
      { id: 3, start: 0, end: 4, quote: "lost" },
    ];
    const { wrapper, row, api, viewport } = setup(text, {
      filename: "example.ts", notes, draft: { start: 5_000, end: 5_003 },
    });
    expect(api.relocatedNotes()).toEqual([
      { id: 2, start: 5_000, end: 5_005, located: true },
      { id: 3, start: 0, end: 4, located: false },
    ]);
    expect(api.scrollToNote(3)).toBe(false);
    expect(api.noteAnchorRect(2)).toBeNull();
    api.find("con", true, false);
    expect(api.scrollToNote(2, true)).toBe(true);
    await nextTick();
    const line = row(5_001);
    expect(line.get(".an-draft .an-mark.an-flash .popup-find-hit-current .ah-hl").text()).toBe("con");
    expect(line.findAll(".an-last")).toHaveLength(1);
    const mark = line.get(".an-mark").element;
    vi.spyOn(mark, "getClientRects").mockReturnValue([new DOMRect(42, 30, 20, 21)] as unknown as DOMRectList);
    expect(api.noteAnchorRect(2)).toEqual({ left: 42, top: viewport.scrollTop + 30, bottom: viewport.scrollTop + 51 });
    vi.advanceTimersByTime(1200);
    await nextTick();
    expect(wrapper.find(".an-flash").exists()).toBe(false);
    expect(wrapper.find(".an-mark").exists()).toBe(true);
  });

  it("flushes the live lexer for a distant jump on the next frame and disposes it on replacement and unmount", async () => {
    vi.useFakeTimers();
    const factory = vi.spyOn(markdown, "createSourceHighlighter");
    const text = "const x = 1;\n".repeat(5_000) + "const last = 2;";
    const { wrapper, row, api } = setup(text, { filename: "example.ts" });
    const lexer = factory.mock.results[0].value!;
    const ensure = vi.spyOn(lexer, "ensureLine");
    const dispose = vi.spyOn(lexer, "dispose");
    api.find("last", true, true);
    await nextTick();
    expect(ensure).not.toHaveBeenCalled();
    expect(row(5_001).get(".popup-find-hit-current").text()).toBe("last");
    vi.advanceTimersToNextFrame();
    await nextTick();
    expect(ensure).toHaveBeenCalledExactlyOnceWith(5_000);
    expect(row(5_001).get(".ah-hl").text()).toBe("const");
    await wrapper.setProps({ text: "let a = 1;" });
    expect(dispose).toHaveBeenCalledOnce();
    const second = vi.spyOn(factory.mock.results[1].value!, "dispose");
    await wrapper.setProps({ language: "rust" });
    expect(second).toHaveBeenCalledOnce();
    const last = vi.spyOn(factory.mock.results[2].value!, "dispose");
    wrapper.unmount();
    expect(last).toHaveBeenCalledOnce();
  });

  it("leaves selected text nodes intact while deferred tokens arrive, then updates on selectionchange", async () => {
    vi.useFakeTimers();
    let ready = false;
    const factory = vi.spyOn(markdown, "createSourceHighlighter").mockReturnValue({
      lineCount: 2, dispose: vi.fn(), ensureLine: vi.fn(),
      getLineTokens: () => ready ? [{ start: 0, end: 3, style: "--hl-l:red;" }] : null,
    });
    const { row } = setup("let x\nlet y", { filename: "example.ts" });
    const node = row(1).get(".ah-src-code").element.firstChild!;
    const selection = select(node, 0, node, 3);
    ready = true;
    factory.mock.calls[0][2]?.onDefer?.();
    await nextTick();
    expect(selection.toString()).toBe("let");
    expect(row(1).get(".ah-src-code").element.firstChild).toBe(node);
    expect(row(2).get(".ah-hl").text()).toBe("let");
    selection.removeAllRanges();
    document.dispatchEvent(new Event("selectionchange"));
    await nextTick();
    expect(row(1).get(".ah-hl").text()).toBe("let");
  });

  it("does not enter a recursive render loop when a wide chunk toggles an 11px horizontal scrollbar", async () => {
    vi.useFakeTimers();
    let resize!: () => void;
    vi.stubGlobal("ResizeObserver", class {
      constructor(callback: () => void) { resize = callback; }
      observe() {}
      disconnect() {}
    });
    const viewport = document.createElement("div");
    viewport.className = "attachment-preview-body";
    const lines = Array.from({ length: 1_200 }, (_, i) => (i === 480 ? "w".repeat(160) : `line ${i + 1}`));
    // Border-box stays constant at 700px while classic 11px horizontal scrollbar shrinks clientHeight to 689px
    // whenever chunk 6 (line 481) is mounted.
    Object.defineProperties(viewport, {
      offsetHeight: { value: 700 },
      offsetWidth: { value: 720 },
      clientWidth: { value: 720 },
      clientHeight: {
        get() {
          return viewport.querySelector('.ah-src-chunk[data-chunk="6"]') ? 689 : 700;
        },
      },
    });
    document.body.append(viewport);
    const wrapper = mount(AttachmentSourcePreview, {
      attachTo: viewport,
      props: { text: lines.join("\n"), viewport, wrap: false, notes: [] },
    });
    // Scroll right onto the critical 22px boundary where chunk 6 enters with 700px height (bottom=10085 > 10080)
    // but would fall out with 689px height (bottom=10063 < 10080).
    viewport.scrollTop = 6 * 80 * 21 - 2 * 700 + 5;
    viewport.dispatchEvent(new Event("scroll"));
    vi.advanceTimersToNextFrame();
    await nextTick();
    expect(wrapper.find('.ah-src-chunk[data-chunk="6"]').exists()).toBe(true);
    // A spurious ResizeObserver delivery from content-box scrollbar toggle must not oscillate chunk 6 out.
    resize();
    await nextTick();
    expect(wrapper.find('.ah-src-chunk[data-chunk="6"]').exists()).toBe(true);
    expect(wrapper.findAll(".ah-src-row").length).toBeLessThan(400);
  });
});
