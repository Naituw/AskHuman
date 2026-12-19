import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { defineComponent, h, nextTick, onMounted, onUpdated, ref } from "vue";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import type { TranscriptEventJson } from "../../lib/types";
import TranscriptPane from "./TranscriptPane.vue";

const consoleTranscript = vi.hoisted(() => vi.fn());
vi.mock("../../lib/ipc", () => ({ consoleTranscript }));

const mounted = vi.fn();
const updated = vi.fn();
function announce(child: Element, heightDelta: number) {
  child.dispatchEvent(new CustomEvent("markdown-content-updated", { bubbles: true, detail: { heightDelta } }));
}

const MarkdownContent = defineComponent({
  props: { source: String },
  setup(props) {
    const el = ref<HTMLElement>();
    onMounted(async () => {
      mounted(props.source);
      await nextTick();
      announce(el.value!, 4);
    });
    onUpdated(() => updated(props.source));
    return () => h("div", { ref: el }, props.source);
  },
});
const global = { plugins: [i18n], stubs: { MarkdownContent } };
const messages = (n: number, label: string): TranscriptEventJson[] =>
  Array.from({ length: n }, (_, i) => ({ type: "assistant", text: label + i }));
const ask = { type: "ask", message: "long question ".repeat(25), questions: [] } as const;

let view: VueWrapper;
function trackScroll() {
  const el = view.get(".tx-root").element;
  let top = 0;
  const readHeight = vi.fn(() => el.querySelectorAll(".tx-list > *").length * 30);
  const writeTop = vi.fn((value: number) => { top = value; });
  Object.defineProperties(el, {
    scrollHeight: { get: readHeight },
    scrollTop: { get: () => top, set: writeTop },
    clientHeight: { value: 100 },
  });
  return { el, readHeight, writeTop };
}
beforeEach(() => {
  i18n.global.locale.value = "en";
  mounted.mockClear();
  updated.mockClear();
});
afterEach(() => view.unmount());

it("coalesces 200 Markdown mounts with initial positioning, then handles late images and diagrams", async () => {
  consoleTranscript.mockResolvedValue({ events: messages(200, "item"), start: 0, total: 200, truncatedHead: false });
  view = mount(TranscriptPane, { props: { kind: "codex", sessionId: "a" }, global });
  const { el, readHeight, writeTop } = trackScroll();
  await flushPromises();
  expect(mounted).toHaveBeenCalledTimes(200);
  expect(readHeight).toHaveBeenCalledTimes(1);
  expect(writeTop.mock.calls).toEqual([[6000]]);
  const children = view.findAll(".tx-assistant");
  for (const child of children) announce(child.element, 10);
  await flushPromises();
  expect(readHeight).toHaveBeenCalledTimes(2);
  expect(writeTop).toHaveBeenCalledTimes(2);

  el.scrollTop = 300;
  el.dispatchEvent(new Event("scroll"));
  writeTop.mockClear();
  readHeight.mockClear();
  vi.spyOn(children[2].element, "getBoundingClientRect").mockReturnValue({ bottom: 90 } as DOMRect);
  announce(children[0].element, 24);
  announce(children[1].element, -4);
  announce(children[2].element, 50);
  await flushPromises();
  expect(writeTop.mock.calls).toEqual([[320]]);
  expect(readHeight).not.toHaveBeenCalled();
});

it("pins the first visible row when an offscreen image grows across the viewport edge", async () => {
  consoleTranscript.mockResolvedValue({ events: messages(20, "item"), start: 0, total: 20, truncatedHead: false });
  view = mount(TranscriptPane, { props: { kind: "codex", sessionId: "a" }, global });
  const { el, writeTop } = trackScroll();
  await flushPromises();
  const rows = view.findAll(".tx-assistant");
  let growth = 0;
  vi.spyOn(el, "getBoundingClientRect").mockReturnValue({ top: 50, bottom: 150 } as DOMRect);
  rows.forEach(({ element }, index) => {
    vi.spyOn(element, "getBoundingClientRect").mockImplementation(() => {
      const top = 50 + index * 30 - el.scrollTop + (index > 2 ? growth : 0);
      return { top, bottom: top + 30 + (index === 2 ? growth : 0) } as DOMRect;
    });
  });
  el.scrollTop = 105;
  el.dispatchEvent(new Event("scroll"));
  expect(rows[3].element.getBoundingClientRect().top).toBe(35);
  writeTop.mockClear();
  growth = 80;
  expect(rows[2].element.getBoundingClientRect().bottom).toBeGreaterThan(50);
  announce(rows[2].element, 80);
  announce(rows[7].element, 90);
  await flushPromises();
  expect(writeTop.mock.calls).toEqual([[185]]);
  expect(rows[3].element.getBoundingClientRect().top).toBe(35);
});

it("prepends 50 remote events without remounting, updating or moving expanded messages", async () => {
  const fetchRemote = vi.fn()
    .mockResolvedValueOnce({ events: [...messages(50, "recent"), ask], nextCursor: "older" })
    .mockResolvedValueOnce({ events: [ask, ...messages(49, "older")], nextCursor: null });
  view = mount(TranscriptPane, {
    props: { kind: "codex", sessionId: "a", hostId: "mac-a", fetchRemote },
    global,
  });
  const { el, writeTop } = trackScroll();
  await flushPromises();
  await view.get(".ask-expand").trigger("click");
  expect(view.get(".ask-md").classes()).not.toContain("clamped");
  const original = view.findAll(".tx-assistant").map(child => child.element);
  const question = view.get(".ask-md").element;
  mounted.mockClear();
  updated.mockClear();
  el.scrollTop = 40;
  el.dispatchEvent(new Event("scroll"));
  writeTop.mockClear();
  await view.get(".load-btn").trigger("click");
  await flushPromises();
  expect(fetchRemote).toHaveBeenLastCalledWith("older", 1);
  expect(mounted).toHaveBeenCalledTimes(50);
  expect(updated).not.toHaveBeenCalled();
  const after = view.findAll(".tx-assistant").slice(49);
  original.forEach((node, i) => expect(after[i].element).toBe(node));
  const questions = view.findAll(".ask-md");
  expect(questions[0].classes()).toContain("clamped");
  expect(questions[1].element).toBe(question);
  expect(questions[1].classes()).not.toContain("clamped");
  expect(writeTop.mock.calls).toEqual([[1540]]);
});
