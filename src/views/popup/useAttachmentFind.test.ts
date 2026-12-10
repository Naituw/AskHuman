import { defineComponent, h, nextTick, ref } from "vue";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PanelContent } from "./useAttachments";
import type { HtmlFindHandle, HtmlFindResult } from "../../lib/htmlFind";
import AttachmentDiffPreview from "./AttachmentDiffPreview.vue";
import { useAttachmentFind } from "./useAttachmentFind";

const mocks = vi.hoisted(() => ({ invoke: vi.fn(async () => {}), handler: null as ((event: { payload: unknown }) => void) | null }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async (_name: string, handler: typeof mocks.handler) => { mocks.handler = handler; return () => { mocks.handler = null; }; }) }));
vi.mock("../../lib/platform", () => ({ isMac: true }));
enableAutoUnmount(afterEach);
beforeEach(() => { vi.clearAllMocks(); vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} }); });
afterEach(() => { vi.useRealTimers(); });
function setup(initial: PanelContent, frame: HtmlFindHandle | null = null) {
  const content = ref<PanelContent | null>(initial), index = ref<number | null>(0), raw = ref(false), active = ref(true), enabled = ref(true), loading = ref(false);
  const html = ref<HtmlFindHandle | null>(frame);
  const body = ref<HTMLElement | null>(null), top = ref(0);
  let result!: ReturnType<typeof useAttachmentFind>;
  const component = defineComponent({ setup() {
    result = useAttachmentFind({ requestId: ref("request"), index, content, loading, raw, active, enabled,
      body, nativeBody: ref(null), failed: ref(null), html, restoreScroll: async () => {}, syncNative: async () => {}, setTop: value => { top.value = value; },
    });
    return () => h("div", { ref: body }, content.value?.kind === "diff" && !raw.value
      ? h(AttachmentDiffPreview, { parsed: content.value.parsed, viewport: body.value, top: top.value, query: result.diffQuery.value, caseSensitive: result.diffCaseSensitive.value, current: result.diffCurrent.value })
      : h("pre", { class: "attachment-preview-text" }, content.value && "text" in content.value ? content.value.text : ""));
  }});
  const wrapper = mount(component, { attachTo: document.body });
  return { result, content, index, raw, active, enabled, loading, body, html, wrapper };
}
// A preview frame that finds `total` hits for any query but "none", and walks them like the real one.
function fakeFrame(total = 3) {
  let current = -1;
  const reply = (query: string): HtmlFindResult => ({ total: query === "none" ? 0 : total, current: query === "none" ? -1 : current });
  let lastQuery = "";
  return {
    find: vi.fn<HtmlFindHandle["find"]>(async (query, _caseSensitive, _navigate, start) => {
      lastQuery = query;
      current = Math.max(0, Math.min(start, total - 1));
      return reply(query);
    }),
    findGo: vi.fn<HtmlFindHandle["findGo"]>(async (delta) => { current = (current + delta + total) % total; return reply(lastQuery); }),
    findClear: vi.fn<HtmlFindHandle["findClear"]>(),
    findSelection: vi.fn<HtmlFindHandle["findSelection"]>(() => "from the page"),
    focusFrame: vi.fn<HtmlFindHandle["focusFrame"]>(),
  };
}
const htmlFile = (text = "<p>needle</p>"): PanelContent => ({ kind: "html", text });
const htmlBlock = (): PanelContent => ({ kind: "inlineBlock", block: { id: "b1", kind: "html", title: "Preview", text: "<p>needle</p>" } });
async function settle() { await flushPromises(); for (let i = 0; i < 4; i++) await nextTick(); }

describe("attachment content find", () => {
  it("indexes the entire virtual diff and mounts an offscreen final-line hit on navigation", async () => {
    const rows = Array.from({ length: 2000 }, (_, i) => ({ text: i === 1999 ? "+needle needle" : "+context", kind: "add" as const, old: null, new: String(i + 1) }));
    const { result, wrapper, body } = setup({ kind: "diff", text: "", parsed: { sections: [{ title: "file", rows }], notice: null } });
    expect(wrapper.findAll(".attachment-diff-line").length).toBeLessThan(100);
    result.adapter.search("needle", false, true); await settle();
    expect(result.adapter.state.value.total).toBe(2);
    expect(body.value!.scrollTop).toBeGreaterThan(40000);
    expect(wrapper.get(".popup-find-hit-current").text()).toBe("needle");
    await result.adapter.go(1); await settle(); expect(result.adapter.state.value.current).toBe(1);
    expect(wrapper.findAll(".popup-find-hit-current")).toHaveLength(1);
  });
  it("searches text safely, clears marks on pause, and refuses queued navigation after request deactivation", async () => {
    const { result, body, active } = setup({ kind: "text", text: "alpha <script> alpha" });
    result.adapter.search("alpha", false, true); await settle(); expect(result.adapter.state.value.total).toBe(2);
    expect(body.value!.querySelectorAll("mark")).toHaveLength(2);
    result.adapter.search("<script>", false, true); active.value = false; await settle();
    expect(body.value!.querySelectorAll("mark")).toHaveLength(0);
    expect(body.value!.querySelector("script")).toBeNull();
  });
  it("retains query through file loading, searches the replacement once, and preserves mode reading position", async () => {
    const { result, content, index, loading, raw, body } = setup({ kind: "text", text: "alpha alpha" });
    result.adapter.search("alpha", false, true); await settle();
    index.value = 1; loading.value = true; content.value = null; await settle();
    expect(result.adapter.state.value.status).toBe("loading");
    content.value = { kind: "markdown", text: "alpha", html: "<p>alpha</p>" }; loading.value = false; await settle();
    expect(result.adapter.state.value.total).toBe(1); expect(result.adapter.state.value.current).toBe(0);
    body.value!.scrollTop = 500; raw.value = true; await settle(); expect(body.value!.scrollTop).toBe(500);
  });
  it("separates unsupported capability from no matches", async () => {
    const { result } = setup({ kind: "image", url: "", width: 1, height: 1 });
    result.adapter.search("alpha", false, true); await settle();
    expect(result.adapter.state.value).toEqual({ total: 0, current: -1, status: "unsupported" });
  });
  it("rejects late PDF replies by query generation and request identity", async () => {
    vi.useFakeTimers();
    const { result, active } = setup({ kind: "native" }); await settle();
    result.adapter.search("old", false, true); await nextTick(); await vi.advanceTimersByTimeAsync(110);
    const first = (mocks.invoke.mock.calls[mocks.invoke.mock.calls.length - 1] as unknown as [string, { search: { generation: number } }])[1].search.generation;
    result.adapter.search("new", false, true); await nextTick(); await vi.advanceTimersByTimeAsync(110);
    const latest = (mocks.invoke.mock.calls[mocks.invoke.mock.calls.length - 1] as unknown as [string, { search: { generation: number } }])[1].search.generation;
    const reply = (generation: number, requestId = "request") => mocks.handler?.({ payload: { generation, requestId, index: 0, total: 12, current: 0, status: "ready" } });
    const waiting = { total: 0, current: -1, status: "ready", pending: true };
    reply(first); expect(result.adapter.state.value).toEqual(waiting);
    reply(latest, "other"); expect(result.adapter.state.value).toEqual(waiting);
    reply(latest); expect(result.adapter.state.value.total).toBe(12);
    active.value = false; await nextTick(); reply(latest); expect(result.adapter.state.value.total).toBe(12);
  });
});

describe("attachment content find in a native PDF preview", () => {
  const lastSearch = () => (mocks.invoke.mock.calls[mocks.invoke.mock.calls.length - 1] as unknown as [string, { search: { generation: number; action: string } }])[1].search;
  const type = async (result: ReturnType<typeof setup>["result"], query: string) => {
    result.adapter.search(query, false, true); await nextTick(); await vi.advanceTimersByTimeAsync(110);
    return lastSearch().generation;
  };
  const answer = (generation: number, total: number, status = "ready") =>
    mocks.handler?.({ payload: { generation, requestId: "request", index: 0, total, current: total ? 0 : -1, status } });

  it("never announces that it is working: the status stays ready, blank until the first answer", async () => {
    vi.useFakeTimers();
    const { result } = setup({ kind: "native" }); await settle();
    const generation = await type(result, "alpha");
    // The view says it is loading the file, then that it is searching: neither is shown.
    answer(generation, 0, "loading"); answer(generation, 0, "searching");
    expect(result.adapter.state.value).toEqual({ total: 0, current: -1, status: "ready", pending: true });
    answer(generation, 12);
    expect(result.adapter.state.value).toEqual({ total: 12, current: 0, status: "ready" });
  });

  it("keeps the last answer on show while the next keystroke is searched, and holds stepping back until it is in", async () => {
    vi.useFakeTimers();
    const { result } = setup({ kind: "native" }); await settle();
    answer(await type(result, "al"), 12);
    const next = await type(result, "alp");
    answer(next, 0, "searching");
    expect(result.adapter.state.value).toEqual({ total: 12, current: 0, status: "ready" });

    mocks.invoke.mockClear();
    await result.adapter.go(1);
    expect(mocks.invoke).not.toHaveBeenCalled();
    answer(next, 5);
    expect(result.adapter.state.value).toEqual({ total: 5, current: 0, status: "ready" });
    await result.adapter.go(1);
    expect(lastSearch().action).toBe("go");
  });

  it("keeps a problem with the file on show across keystrokes instead of flashing the row away and back", async () => {
    vi.useFakeTimers();
    const { result } = setup({ kind: "native" }); await settle();
    answer(await type(result, "al"), 0, "noText");
    expect(result.adapter.state.value.status).toBe("noText");
    const next = await type(result, "alp");
    expect(result.adapter.state.value.status).toBe("noText");
    answer(next, 0, "searching");
    expect(result.adapter.state.value.status).toBe("noText");
    answer(next, 0, "noText");
    expect(result.adapter.state.value.status).toBe("noText");
  });

  it("forgets what the last file answered when another file opens", async () => {
    vi.useFakeTimers();
    const { result, index } = setup({ kind: "native" }); await settle();
    answer(await type(result, "alpha"), 12);
    index.value = 1; await settle(); await vi.advanceTimersByTimeAsync(110);
    expect(result.adapter.state.value).toEqual({ total: 0, current: -1, status: "ready", pending: true });
  });
});

describe("attachment content find in a rendered HTML preview", () => {
  it("has the frame search, steps through its hits and reports its counts", async () => {
    const frame = fakeFrame();
    const { result } = setup(htmlFile(), frame);
    result.adapter.search("needle", false, true); await settle();
    expect(frame.find).toHaveBeenLastCalledWith("needle", false, true, 0);
    expect(result.adapter.state.value).toEqual({ total: 3, current: 0, status: "ready" });

    await result.adapter.go(1); await settle();
    expect(frame.findGo).toHaveBeenLastCalledWith(1);
    expect(result.adapter.state.value).toEqual({ total: 3, current: 1, status: "ready" });
    await result.adapter.go(1); await settle();
    expect(result.adapter.state.value.current).toBe(2);

    // A changed option searches again from the hit that was on show, without jumping there.
    result.adapter.search("needle", true, false, false); await settle();
    expect(frame.find).toHaveBeenLastCalledWith("needle", true, false, 2);
    expect(result.adapter.state.value.current).toBe(2);
  });

  it("treats no match as a finished search that has nothing to step through", async () => {
    const frame = fakeFrame();
    const { result } = setup(htmlFile(), frame);
    result.adapter.search("none", false, true); await settle();
    expect(result.adapter.state.value).toEqual({ total: 0, current: -1, status: "ready" });
    await result.adapter.go(1);
    expect(frame.findGo).not.toHaveBeenCalled();
  });

  it("stays blank until the frame answers, and drops an answer a newer search overtook", async () => {
    const frame = fakeFrame();
    const gates: Array<(result: HtmlFindResult | null) => void> = [];
    frame.find.mockImplementation(() => new Promise((resolve) => { gates.push(resolve); }));
    const { result } = setup(htmlFile(), frame);
    result.adapter.search("a", false, true); await settle();
    expect(result.adapter.state.value).toEqual({ total: 0, current: -1, status: "ready", pending: true });
    result.adapter.search("ab", false, true); await settle();

    gates[0]!({ total: 9, current: 4 }); await settle();
    expect(result.adapter.state.value).toEqual({ total: 0, current: -1, status: "ready", pending: true });
    gates[1]!({ total: 2, current: 0 }); await settle();
    expect(result.adapter.state.value).toEqual({ total: 2, current: 0, status: "ready" });
  });

  it("keeps the counts on show while the next keystroke is being searched", async () => {
    const frame = fakeFrame();
    const { result } = setup(htmlFile(), frame);
    result.adapter.search("a", false, true); await settle();
    expect(result.adapter.state.value).toEqual({ total: 3, current: 0, status: "ready" });

    let answer!: (result: HtmlFindResult | null) => void;
    frame.find.mockImplementationOnce(() => new Promise((resolve) => { answer = resolve; }));
    result.adapter.search("ab", false, true); await settle();
    expect(result.adapter.state.value).toEqual({ total: 3, current: 0, status: "ready" });
    answer({ total: 1, current: 0 }); await settle();
    expect(result.adapter.state.value).toEqual({ total: 1, current: 0, status: "ready" });

    // An emptied box starts over: the next first keystroke has nothing to show until the document answers.
    result.adapter.search("", false, true); await settle();
    frame.find.mockImplementationOnce(() => new Promise(() => {}));
    result.adapter.search("x", false, true); await settle();
    expect(result.adapter.state.value).toEqual({ total: 0, current: -1, status: "ready", pending: true });
  });

  it("keeps quiet when the frame answers null because something overtook the request", async () => {
    const frame = fakeFrame();
    frame.find.mockResolvedValueOnce(null);
    const { result } = setup(htmlFile(), frame);
    result.adapter.search("needle", false, true); await settle();
    expect(result.adapter.state.value).toEqual({ total: 0, current: -1, status: "ready", pending: true });
  });

  it("reports a failed search as an error", async () => {
    const frame = fakeFrame();
    frame.find.mockRejectedValueOnce(new Error("frame gone"));
    const { result } = setup(htmlFile(), frame);
    result.adapter.search("needle", false, true); await settle();
    expect(result.adapter.state.value).toEqual({ total: 0, current: -1, status: "error" });
  });

  it("waits for the frame to mount, then runs the search that was asked for meanwhile", async () => {
    const { result, html } = setup(htmlFile());
    result.adapter.search("needle", false, true); await settle();
    expect(result.adapter.state.value.status).toBe("loading");

    const frame = fakeFrame();
    html.value = frame; await settle();
    expect(frame.find).toHaveBeenCalledWith("needle", false, true, 0);
    expect(result.adapter.state.value).toEqual({ total: 3, current: 0, status: "ready" });
  });

  it("clears the frame for an empty query instead of searching for nothing", async () => {
    const frame = fakeFrame();
    const { result } = setup(htmlFile(), frame);
    result.adapter.search("needle", false, true); await settle();
    result.adapter.search("", false, true); await settle();
    expect(frame.find).toHaveBeenCalledTimes(1);
    expect(frame.findClear).toHaveBeenCalled();
    expect(result.adapter.state.value).toEqual({ total: 0, current: -1, status: "ready" });
  });

  it("hands selection, focus and clearing to the frame, and clears it when the request leaves", async () => {
    const frame = fakeFrame();
    const { result, active } = setup(htmlFile(), frame);
    expect(result.adapter.selection()).toBe("from the page");
    result.adapter.restoreFocus();
    expect(frame.focusFrame).toHaveBeenCalledTimes(1);

    result.adapter.search("needle", false, true); await settle();
    result.adapter.clear();
    expect(frame.findClear).toHaveBeenCalledTimes(1);

    result.adapter.search("needle", false, true); await settle();
    active.value = false; await nextTick();
    expect(frame.findClear).toHaveBeenCalledTimes(2);
  });

  it("searches an inline HTML block in its frame, and its source in the page", async () => {
    const frame = fakeFrame();
    const { result, raw, html } = setup(htmlBlock(), frame);
    result.adapter.search("needle", false, true); await settle();
    expect(frame.find).toHaveBeenCalledTimes(1);
    expect(result.adapter.state.value.total).toBe(3);

    // Source view: the frame is gone and the text is the page's own.
    raw.value = true; html.value = null; await settle();
    expect(frame.find).toHaveBeenCalledTimes(1);
    expect(result.adapter.state.value.status).toBe("ready");
  });

  it("searches an HTML file's source in the page when it is shown as source", async () => {
    const frame = fakeFrame();
    const { result, raw, html } = setup(htmlFile("<p>needle</p>"), frame);
    raw.value = true; html.value = null; await settle();
    result.adapter.search("needle", false, true); await settle();
    expect(frame.find).not.toHaveBeenCalled();
    expect(result.adapter.state.value).toMatchObject({ total: 1, current: 0, status: "ready" });
  });

  it("still cannot search a diagram, which has no text to read", async () => {
    const { result } = setup({ kind: "inlineBlock", block: { id: "m", kind: "mermaid", title: "d", text: "graph TD" } }, fakeFrame());
    result.adapter.search("graph", false, true); await settle();
    expect(result.adapter.state.value.status).toBe("unsupported");
  });
});
