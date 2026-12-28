import { defineComponent, h, nextTick, ref, shallowRef } from "vue";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import { ensureCodeHighlightReady, markdownReady } from "../../lib/markdown";
import { isMac } from "../../lib/platform";
import type { HistoryEntry, PopupInit } from "../../lib/types";
import HistoryDetail from "../../components/HistoryDetail.vue";
import { provideHistoryPreview, useHistoryPreview } from "../history/useHistoryPreview";
import { provideAttachmentPanel } from "./attachmentPanelContext";
import { createPopupContext, type PopupContext } from "./context";
import AttachmentPreviewPanel from "./AttachmentPreviewPanel.vue";
import MessageSection from "./MessageSection.vue";
import PopupMemberPreview from "./PopupMemberPreview.vue";

const mocks = vi.hoisted(() => ({ invoke: vi.fn(), writeText: vi.fn(async (_text: string) => {}) }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, convertFileSrc: (s: string) => s }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setAlwaysOnTop: vi.fn() }) }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }) }));
vi.mock("../../lib/mermaidLoader", () => ({
  loadMermaidAdapter: async () => ({ renderMermaid: async () => ({
    documentUrl: "about:blank", width: 600, height: 380, accTitle: "A diagram", findText: "needle",
  }) }),
}));

const file = { path: "/project/readme.txt", name: "readme.txt", size: 10, isImage: false };
const table = "| Name | Path | State |\n| --- | --- | --- |\n| needle | [related](related.md) | OK |";
const code = "needle <tag> needle";
const mermaid = "graph TD\nneedle-->B";
const source = ["[linked](linked.md)", "```ts\n" + code + "\n```", table, "```mermaid\n" + mermaid + "\n```"].join("\n\n");
const message = { text: source, files: [file] };
function popupInit(id: string): PopupInit {
  return { theme: "light", project: "/project", projectName: "project", sourceName: "Codex", language: "en", alwaysOnTop: false, warm: true,
    interaction: { type: "ask", request: { id, isMarkdown: true, selectOnly: false, single: false,
      outputFormat: "text", message, questions: [{ message: "Question", predefinedOptions: [] }] } } };
}
const layout = { side: "right", revision: 1, mainWidth: 560, mainHeight: 620 } as const;
const global = { plugins: [i18n] };
async function popup(id = "one") {
  let ctx!: PopupContext;
  const delegate = vi.fn(async (open: boolean) => ({ ...layout, side: open ? "right" as const : "closed" as const }));
  const wrapper = mount(defineComponent({ setup() {
    ctx = createPopupContext({ requestId: id, active: ref(true), blocked: ref(false), ready: vi.fn(), close: vi.fn(), draft: vi.fn(), preview: delegate });
    return () => h("div", [h(MessageSection), h(PopupMemberPreview, { layout: ctx.previewLayout.value })]);
  } }), { global, attachTo: document.body });
  await flushPromises();
  return { wrapper, ctx, delegate };
}
async function history() {
  const entry = shallowRef<HistoryEntry>({ id: "entry", timestampMs: 1, source: "", project: "/project", channel: "popup", action: "send",
    isMarkdown: true, message, questions: [{ message: source, predefinedOptions: [] }], answers: [] });
  let preview!: ReturnType<typeof useHistoryPreview>;
  const wrapper = mount(defineComponent({ setup() {
    preview = provideHistoryPreview(useHistoryPreview({ entry, blocked: ref(false), contentRef: ref(null) }));
    provideAttachmentPanel(preview.panel);
    return () => h("div", [h(HistoryDetail, { entry: entry.value }), preview.attach.previewOpen.value ? h(AttachmentPreviewPanel) : null]);
  } }), { global, attachTo: document.body });
  await flushPromises();
  return { wrapper, ctx: preview.attach, entry };
}
function press(key: string, shortcut = false) {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, [isMac ? "metaKey" : "ctrlKey"]: shortcut });
  (document.activeElement ?? document.body).dispatchEvent(event);
  return event;
}
const readCalls = () => mocks.invoke.mock.calls.filter(([name]) => name === "popup_preview_read");

beforeAll(() => markdownReady);
beforeEach(() => {
  vi.clearAllMocks();
  i18n.global.locale.value = "en";
  vi.stubGlobal("requestAnimationFrame", (frame: FrameRequestCallback) => { queueMicrotask(() => frame(0)); return 1; });
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
  vi.spyOn(Element.prototype, "clientWidth", "get").mockReturnValue(332);
  vi.spyOn(Element.prototype, "scrollWidth", "get").mockImplementation(function (this: Element) {
    return this.matches("table, pre, .attachment-image-viewport") ? 700 : 332;
  });
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: mocks.writeText } });
  mocks.invoke.mockImplementation(async (command, args) => {
    if (command === "popup_init") return popupInit(args.requestId);
    if (command === "todos_list") return [];
    if (command === "popup_agent_resolved") return {};
    if (command === "popup_update_state") return { available: false, pending: false };
    if (command === "popup_preview_layout" || command === "popup_preview_prepare") return { ...layout, side: args.open ? "right" : "closed" };
    if (command === "popup_preview_read") return { ...args, content: { kind: "text", text: "File " + args.index } };
    if (command === "popup_preview_link") return { kind: "file", index: args.path.endsWith("related.md") ? 2 : 1,
      file: { ...file, path: args.path, name: args.path.split("/").pop() } };
    return false;
  });
});
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
enableAutoUnmount(afterEach);

describe.each(["Popup", "History"] as const)("%s inline preview", host => {
  it("expands each kind, highlights only its opener and closes on a second click or Escape", async () => {
    const { wrapper, ctx } = await (host === "Popup" ? popup() : history());
    for (const [selector, kind] of [[".code-block:not(.mermaid-block)", "code"], [".table-block", "table"], [".mermaid-block", "mermaid"]]) {
      // History renders the same text in its message and question: the last block is the one under test.
      const blocks = wrapper.findAll(".markdown-body " + selector);
      const block = blocks[blocks.length - 1];
      const expand = block.get<HTMLButtonElement>(".blk-expand");
      await expand.trigger("click"); await flushPromises();
      expect(ctx.activeBlock.value?.kind).toBe(kind);
      expect(expand.attributes("aria-expanded")).toBe("true");
      expect(ctx.activeBlockId.value).toBe(block.attributes("data-block-id"));
      expect(wrapper.findAll("[data-block-id].is-active").map(b => b.element)).toEqual([block.element]);
      expect(ctx.selectedFile.value).toBeNull();
      const panel = wrapper.get(".attachment-preview");
      expect(panel.get(".attachment-preview-name").text()).toBe(ctx.activeBlock.value?.title);
      expect(panel.find(".attachment-preview-count, .attachment-preview-open, [aria-label='More actions']").exists()).toBe(false);
      expect(panel.find(".attachment-preview-find").exists()).toBe(kind !== "mermaid");
      await expand.trigger("click"); await flushPromises();
      expect(ctx.previewOpen.value).toBe(false);
      expect(block.classes()).not.toContain("is-active");
      expect(expand.attributes("aria-expanded")).toBe("false");
      await expand.trigger("click"); await flushPromises();
      wrapper.get<HTMLButtonElement>(".attachment-preview [aria-label='Close preview']").element.focus();
      const focus = vi.spyOn(expand.element, "focus");
      expect(press("Escape").defaultPrevented).toBe(true); await nextTick();
      expect(ctx.activeBlock.value).toBeNull();
      expect(ctx.canGoBack.value).toBe(false);
      expect(focus).toHaveBeenCalledWith({ preventScroll: true });
    }
    expect(readCalls()).toHaveLength(0);
  });
});

it("shares Back with attachments, links inside expanded tables, other blocks and reply images", async () => {
  const { wrapper, ctx, delegate } = await popup();
  await wrapper.get(".attachment").trigger("click"); await flushPromises();
  await wrapper.get(".table-block .blk-expand").trigger("click");
  expect(ctx.canGoBack.value).toBe(true);
  await wrapper.get(".attachment-preview-back").trigger("click"); await flushPromises();
  expect(ctx.selectedFile.value).toBe(0);
  expect(wrapper.get(".attachment-preview-text").text()).toBe("File 0");
  await wrapper.get("a[href='linked.md']").trigger("click"); await flushPromises();
  expect(ctx.selectedFile.value).toBe(1);
  await wrapper.get(".table-block .blk-expand").trigger("click");
  await wrapper.get(".block-mode").trigger("click");
  const click = new MouseEvent("click", { bubbles: true, cancelable: true });
  wrapper.get(".inline-block-table a").element.dispatchEvent(click); await flushPromises();
  expect(click.defaultPrevented).toBe(true);
  expect(ctx.selectedFile.value).toBe(2);
  await wrapper.get(".attachment-preview-back").trigger("click");
  expect(ctx.activeBlock.value?.kind).toBe("table");
  expect(wrapper.get(".inline-block-table").classes()).toContain("is-card");
  await wrapper.get(".code-block .blk-expand").trigger("click");
  await wrapper.get(".attachment-preview-back").trigger("click");
  expect(ctx.activeBlock.value?.kind).toBe("table");
  await wrapper.get(".attachment-preview-back").trigger("click"); await flushPromises();
  expect(ctx.selectedFile.value).toBe(1);
  expect(wrapper.get(".attachment-preview-name").text()).toBe("linked.md");
  expect(ctx.canGoBack.value).toBe(false);
  ctx.imagesByQ.value[0] = [{ data: "image-data", mediaType: "image/png", filename: "reply.png" }];
  ctx.selectReplyImage(0, 0);
  await wrapper.get(".table-block .blk-expand").trigger("click");
  await wrapper.get(".attachment-preview-back").trigger("click");
  expect(ctx.isReplyPreview.value).toBe(true);
  expect(wrapper.get(".attachment-preview-name").text()).toBe("reply.png");
  expect(delegate.mock.calls).toEqual([[true]]);
  expect(readCalls().map(([, args]) => args.index)).toEqual([0, 1, 2]);
});

it("finds in expanded code, cards and Mermaid source and keeps mode controls out of the matches", async () => {
  const { wrapper, ctx } = await popup();
  const codeBlock = wrapper.get(".code-block:not(.mermaid-block)");
  await codeBlock.get(".blk-bar [aria-pressed]").trigger("click");
  await codeBlock.get(".blk-expand").trigger("click"); await flushPromises();
  expect(wrapper.get(".inline-block-code").classes()).toContain("is-wrapped");
  expect(press("f", true).defaultPrevented).toBe(true); await flushPromises();
  expect(ctx.find.value.findScope.value).toBe("attachment");
  const input = wrapper.get(".attachment-preview input[type=search]");
  await input.setValue("needle"); await flushPromises();
  expect(wrapper.findAll(".inline-block-code mark")).toHaveLength(2);
  await wrapper.get(".block-mode").trigger("click"); await flushPromises();
  expect(wrapper.get(".block-mode").attributes("aria-pressed")).toBe("false");
  expect(wrapper.findAll(".inline-block-code mark")).toHaveLength(2);
  await wrapper.get(".block-copy").trigger("click"); await flushPromises();
  expect(mocks.writeText).toHaveBeenLastCalledWith(code + "\n");
  expect(wrapper.get(".block-copy").text()).toBe("Copied");
  await wrapper.get(".table-block .blk-bar [aria-pressed]").trigger("click");
  await wrapper.get(".table-block .blk-expand").trigger("click"); await flushPromises();
  expect(wrapper.get(".inline-block-table").classes()).toContain("is-card");
  expect(wrapper.findAll(".inline-block-table mark")).toHaveLength(1);
  expect(wrapper.get(".block-copy").text()).toBe("Copy");
  await wrapper.get(".block-mode").trigger("click"); await flushPromises();
  expect(wrapper.get(".inline-block-table").classes()).toContain("has-sticky-col");
  expect(wrapper.findAll(".inline-block-table mark")).toHaveLength(1);
  await wrapper.get(".block-copy").trigger("click"); await flushPromises();
  expect(mocks.writeText).toHaveBeenLastCalledWith(ctx.activeBlock.value!.text);
  expect(ctx.activeBlock.value!.text).toContain("| needle | [related](related.md) | OK |");
  await input.setValue("Copy"); await flushPromises();
  expect(ctx.find.value.findTotal.value).toBe(0);
  await wrapper.get(".mermaid-block .blk-expand").trigger("click"); await flushPromises();
  expect(wrapper.find(".attachment-preview-find").exists()).toBe(false);
  expect(wrapper.find(".popup-find-status button").exists()).toBe(false);
  const frame = wrapper.get(".inline-block-mermaid iframe");
  expect(frame.attributes("sandbox")).toBe("");
  expect(frame.attributes("src")).toBe("about:blank");
  const zoomLabel = () => wrapper.get(".inline-block-mermaid .attachment-image-controls span").text();
  expect(zoomLabel()).toBe("50%");
  await wrapper.get("[aria-label='Zoom in']").trigger("click");
  expect(zoomLabel()).toBe("63%");
  await wrapper.get("[aria-label='Zoom out']").trigger("click");
  expect(zoomLabel()).toBe("50%");
  const zoomButtons = wrapper.findAll(".inline-block-mermaid .attachment-image-controls button");
  await zoomButtons[1].trigger("click");
  expect(zoomLabel()).toBe("100%");
  const surface = wrapper.get<HTMLElement>(".inline-block-mermaid .attachment-zoom-content");
  const viewport = wrapper.get<HTMLElement>(".inline-block-mermaid .attachment-image-viewport").element;
  surface.element.setPointerCapture = vi.fn();
  viewport.scrollLeft = 60; viewport.scrollTop = 80;
  surface.element.dispatchEvent(new PointerEvent("pointerdown", { button: 0, pointerId: 1, clientX: 80, clientY: 90 }));
  surface.element.dispatchEvent(new PointerEvent("pointermove", { pointerId: 1, clientX: 50, clientY: 40 }));
  expect([viewport.scrollLeft, viewport.scrollTop]).toEqual([90, 130]);
  surface.element.dispatchEvent(new PointerEvent("lostpointercapture", { pointerId: 1 }));
  await zoomButtons[0].trigger("click");
  expect(zoomLabel()).toBe("50%");
  await wrapper.get(".block-mode").trigger("click"); await flushPromises();
  expect(wrapper.find(".attachment-preview-find").exists()).toBe(true);
  await input.setValue("needle"); await flushPromises();
  expect(wrapper.get(".inline-block-code mark").text()).toBe("needle");
  await wrapper.get(".block-copy").trigger("click"); await flushPromises();
  expect(mocks.writeText).toHaveBeenLastCalledWith(mermaid + "\n");
  await wrapper.get(".block-mode").trigger("click"); await flushPromises();
  expect(wrapper.find(".inline-block-code").exists()).toBe(false);
  expect(readCalls()).toHaveLength(0);
});

it("expires copied feedback and closes the whole trail with the toolbar close button", async () => {
  const { wrapper, ctx } = await popup();
  await wrapper.get(".table-block .blk-expand").trigger("click"); await flushPromises();
  await wrapper.get(".code-block .blk-expand").trigger("click"); await flushPromises();
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  await wrapper.get(".block-copy").trigger("click"); await nextTick();
  expect(wrapper.get(".block-copy").text()).toBe("Copied");
  await vi.advanceTimersByTimeAsync(1500);
  expect(wrapper.get(".block-copy").text()).toBe("Copy");
  await wrapper.get("[aria-label='Close preview']").trigger("click");
  expect(ctx.previewOpen.value).toBe(false);
  expect(ctx.activeBlockId.value).toBeNull();
  expect(ctx.canGoBack.value).toBe(false);
  expect(readCalls()).toHaveLength(0);
});

it("clears inline navigation on a new popup request or history entry", async () => {
  const p = await popup(), h = await history();
  for (const { wrapper, ctx } of [p, h]) {
    await wrapper.get(".code-block .blk-expand").trigger("click");
    await wrapper.get(".table-block .blk-expand").trigger("click");
    expect(ctx.canGoBack.value).toBe(true);
  }
  p.ctx.request.value = { ...p.ctx.request.value!, id: "two" };
  h.entry.value = { ...h.entry.value, id: "next" };
  await flushPromises();
  for (const { ctx } of [p, h]) {
    expect(ctx.previewOpen.value).toBe(false);
    expect(ctx.activeBlock.value).toBeNull();
    expect(ctx.canGoBack.value).toBe(false);
  }
  expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_layout", expect.objectContaining({ requestId: "history:entry", open: false }));
  expect(readCalls()).toHaveLength(0);
});

it("restores focus to the owning request's re-rendered opener after following a table link", async () => {
  vi.stubGlobal("CSS", { escape: (value: string) => value });
  const first = await popup(), second = await popup("two");
  const selector = ".table-block .blk-expand";
  const original = second.wrapper.get<HTMLButtonElement>(selector);
  expect(first.wrapper.get(".table-block").attributes("data-block-id")).toBe(second.wrapper.get(".table-block").attributes("data-block-id"));
  await original.trigger("click");
  const link = second.wrapper.get<HTMLAnchorElement>(".inline-block-table a");
  link.element.focus();
  await link.trigger("click"); await flushPromises();
  expect(second.ctx.selectedFile.value).toBe(2);
  second.ctx.viewSource.value = true;
  await flushPromises();
  second.ctx.viewSource.value = false;
  await flushPromises();
  const replacement = second.wrapper.get<HTMLButtonElement>(selector);
  expect(original.element.isConnected).toBe(false);
  const focus = vi.spyOn(replacement.element, "focus");
  await second.wrapper.get("[aria-label='Close preview']").trigger("click");
  expect(focus).toHaveBeenCalledWith({ preventScroll: true });
  expect(document.activeElement).toBe(replacement.element);
});

it.each(["attachment", "reply", "block"])("keeps the newer %s selection when an earlier link resolves", async kind => {
  const { wrapper, ctx } = await popup();
  let resolveLink!: (value: unknown) => void;
  mocks.invoke.mockImplementationOnce(() => new Promise(resolve => { resolveLink = resolve; }));
  await wrapper.get("a[href='linked.md']").trigger("click");
  expect(mocks.invoke).toHaveBeenLastCalledWith("popup_preview_link", expect.objectContaining({ path: "/project/linked.md" }));
  if (kind === "attachment") await wrapper.get(".attachment").trigger("click");
  if (kind === "reply") {
    ctx.imagesByQ.value[0] = [{ data: "image-data", mediaType: "image/png", filename: "reply.png" }];
    ctx.selectReplyImage(0, 0);
  }
  if (kind === "block") await wrapper.get(".code-block .blk-expand").trigger("click");
  resolveLink({ kind: "file", index: 1, file: { ...file, path: "/project/linked.md" } });
  await flushPromises();
  expect(ctx.selectedFile.value).toBe(kind === "attachment" ? 0 : null);
  expect(ctx.isReplyPreview.value).toBe(kind === "reply");
  expect(ctx.isInlineBlockPreview.value).toBe(kind === "block");
  expect(ctx.canGoBack.value).toBe(false);
});

it("restores both axes of a block's viewport when Back remounts it", async () => {
  const { wrapper } = await popup();
  await wrapper.get(".table-block .blk-expand").trigger("click"); await flushPromises();
  const body = () => wrapper.get<HTMLElement>(".attachment-preview-body").element;
  const original = body();
  original.scrollTop = 140; original.scrollLeft = 85;
  await wrapper.get(".inline-block-table a").trigger("click"); await flushPromises();
  expect(body()).not.toBe(original);
  expect([body().scrollTop, body().scrollLeft]).toEqual([0, 0]);
  await wrapper.get(".attachment-preview-back").trigger("click"); await flushPromises();
  expect([body().scrollTop, body().scrollLeft]).toEqual([140, 85]);
});

it("fits a Mermaid diagram wider than its natural size and keeps its zoom and pan across Back", async () => {
  const { wrapper } = await popup();
  vi.spyOn(Element.prototype, "clientWidth", "get").mockReturnValue(932);
  await wrapper.get(".mermaid-block .blk-expand").trigger("click"); await flushPromises();
  const toolbar = () => wrapper.get(".inline-block-mermaid .attachment-image-controls");
  expect(toolbar().get("span").text()).toBe("150%");
  await toolbar().findAll("button")[1].trigger("click");
  expect(toolbar().get("span").text()).toBe("100%");
  await toolbar().findAll("button")[0].trigger("click"); await flushPromises();
  expect(toolbar().get("span").text()).toBe("150%");
  const viewport = () => wrapper.get<HTMLElement>(".inline-block-mermaid .attachment-image-viewport").element;
  viewport().scrollTop = 98;
  await wrapper.get(".table-block .blk-expand").trigger("click"); await flushPromises();
  await wrapper.get(".attachment-preview-back").trigger("click"); await flushPromises();
  expect(toolbar().get("span").text()).toBe("150%");
  expect(viewport().scrollTop).toBe(98);
});

it("omits the Card toggle on a header-only table in the message and panel", async () => {
  const { wrapper, ctx } = await popup();
  ctx.request.value = { ...ctx.request.value!, message: { ...message, text: "| Long header |\n| --- |" } };
  await flushPromises();
  expect(wrapper.get(".table-block .blk-bar").find("[aria-pressed]").exists()).toBe(false);
  await wrapper.get(".table-block .blk-expand").trigger("click");
  expect(wrapper.get(".inline-block-table thead").text()).toBe("Long header");
  expect(wrapper.find(".block-mode").exists()).toBe(false);
});

it("expands hydrated local images and unwraps transient highlights only in the table snapshot", async () => {
  const { wrapper, ctx } = await popup();
  vi.stubGlobal("IntersectionObserver", undefined);
  const invoke = mocks.invoke.getMockImplementation()!;
  mocks.invoke.mockImplementation((command, args) => {
    if (command === "local_image_create_scope") return Promise.resolve("scope");
    if (command === "local_image_prepare") return Promise.resolve({ token: "asset://display/chart", width: 120, height: 60 });
    return invoke(command, args);
  });
  ctx.request.value = { ...ctx.request.value!, message: { ...message, text: "| Chart | State |\n| --- | --- |\n| ![Trend](chart.png) | **OK** |" } };
  await flushPromises();
  const original = wrapper.get(".table-block");
  expect(original.get("img").attributes("src")).toBe("asset://display/chart");
  original.get("strong").element.innerHTML = '<span class="an-draft"><mark class="an-mark"><mark class="popup-find-hit">OK</mark></mark></span>';
  await original.get(".blk-expand").trigger("click");
  const snapshot = wrapper.get(".inline-block-table");
  expect(snapshot.get("img").attributes("src")).toBe("asset://display/chart");
  expect(snapshot.get("strong").text()).toBe("OK");
  expect(snapshot.find(".an-mark, .an-draft, .popup-find-hit").exists()).toBe(false);
  expect(original.findAll(".an-mark, .an-draft, .popup-find-hit")).toHaveLength(3);
  expect(ctx.activeBlock.value!.text).toContain("![Trend](/project/chart.png)");
});

it("reveals a panel Find hit obscured by both sticky table headers", async () => {
  const { wrapper } = await popup();
  await wrapper.get(".table-block .blk-expand").trigger("click"); await flushPromises();
  await wrapper.get(".attachment-preview-find").trigger("click"); await flushPromises();
  const body = wrapper.get<HTMLElement>(".attachment-preview-body").element;
  body.getBoundingClientRect = () => new DOMRect(0, 0, 332, 300);
  body.scrollLeft = 150; body.scrollTop = 300;
  const block = wrapper.get(".inline-block-table.has-sticky-col");
  block.get("thead").element.getBoundingClientRect = () => new DOMRect(0, 0, 700, 75);
  block.get("td").element.getBoundingClientRect = () => new DOMRect(0, 35, 95, 30);
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(15, 35, 50, 20));
  await wrapper.get(".attachment-preview input[type=search]").setValue("related"); await flushPromises();
  expect(block.get(".popup-find-hit-current").text()).toBe("related");
  expect(body.scrollLeft).toBe(58);
  expect(body.scrollTop).toBeLessThan(200);
});

it("applies fitting table column widths in the expanded preview panel when the wide panel fits", async () => {
  const { wrapper } = await popup();
  // First expand while narrow (message has overflow), then widen the panel so the expanded table fits.
  vi.spyOn(Element.prototype, "clientWidth", "get").mockImplementation(function (this: Element) {
    return this.closest(".inline-block-table") ? 800 : 332;
  });
  vi.spyOn(Element.prototype, "scrollWidth", "get").mockImplementation(function (this: Element) {
    if (this.closest(".inline-block-table")) return 480;
    return this.matches("table, pre, .attachment-image-viewport") ? 700 : 332;
  });
  const rectSpy = vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    if (this.matches(".inline-block-table")) return new DOMRect(0, 0, 799.75, 100);
    if (this.matches(".inline-block-table thead th")) {
      const idx = (this as HTMLTableCellElement).cellIndex;
      const widths = [160, 56, 240];
      return new DOMRect(0, 0, widths[idx] ?? 100, 32);
    }
    return new DOMRect(0, 0, 332, 100);
  });
  try {
    await wrapper.get(".table-block .blk-expand").trigger("click"); await flushPromises();
    const expanded = wrapper.get(".inline-block-table");
    expect(expanded.classes()).toContain("is-fit-table");
    expect(expanded.classes()).not.toContain("has-sticky-col");
    const cols = Array.from(expanded.element.querySelectorAll("colgroup[data-ah-table-cols] col"));
    expect(cols.map(col => (col as HTMLElement).style.width)).toEqual(["20.0063%", "7.0022%", ""]);
    // Toggling card mode removes the colgroup and fit class cleanly.
    await wrapper.get(".block-mode").trigger("click"); await flushPromises();
    expect(expanded.classes()).toContain("is-card");
    expect(expanded.classes()).not.toContain("is-fit-table");
    expect(expanded.element.querySelector("colgroup[data-ah-table-cols]")).toBeNull();
  } finally {
    rectSpy.mockRestore();
  }
});

it("highlights expanded labeled code blocks while preserving multi-token find marks across wrap toggles", async () => {
  await ensureCodeHighlightReady();
  const { wrapper } = await popup();
  const codeBlock = wrapper.get(".code-block:not(.mermaid-block)");
  await codeBlock.get(".blk-expand").trigger("click");
  await flushPromises();
  const expanded = wrapper.get(".inline-block-code");
  expect(expanded.findAll(".ah-hl").length).toBeGreaterThan(0);
  await wrapper.get(".attachment-preview-find").trigger("click");
  await flushPromises();
  // Single-token matches (2 occurrences of "needle").
  await wrapper.get(".attachment-preview input[type=search]").setValue("needle");
  await flushPromises();
  expect(expanded.findAll("mark[data-popup-find]")).toHaveLength(2);
  // Multi-token match spanning syntax spans ("needle <tag>").
  await wrapper.get(".attachment-preview input[type=search]").setValue("needle <tag>");
  await flushPromises();
  expect(expanded.findAll("mark[data-popup-find]")).toHaveLength(1);
  expect(expanded.findAll("mark.popup-find-hit-current").map(m => m.element.textContent).join("")).toBe("needle <tag>");
  // Toggling Wrap keeps the multi-token match and its current highlight intact.
  await wrapper.get(".block-mode").trigger("click");
  await flushPromises();
  expect(expanded.findAll("mark[data-popup-find]")).toHaveLength(1);
  expect(expanded.findAll("mark.popup-find-hit-current").map(m => m.element.textContent).join("")).toBe("needle <tag>");
});
