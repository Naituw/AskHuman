// Inline HTML preview cards take part in the find of the question area they sit in: they carry the find runtime only
// where that find can reach them, are searchable once the runtime is up and while the card shows its preview, and
// hand the shortcuts typed in them to the page.
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import MarkdownContent from "./MarkdownContent.vue";
import { i18n } from "../i18n";
import * as htmlSandbox from "../lib/htmlSandbox";
import { HTML_SANDBOX_SCHEME } from "../lib/htmlSandbox";
import { findHighlightableHits } from "../lib/findInDom";

const registeredDocs = new Map<string, string>();
let tokenSeq = 0;

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}`,
  invoke: vi.fn(async () => undefined),
}));

vi.mock("../lib/ipc", () => ({
  openPath: vi.fn(async () => {}),
  htmlSandboxRegister: vi.fn(async (html: string) => {
    const token = `tok-${++tokenSeq}`;
    registeredDocs.set(token, html);
    return token;
  }),
  htmlSandboxRelease: vi.fn(async (token: string) => {
    registeredDocs.delete(token);
  }),
  localImageCreateScope: vi.fn(async () => "scope"),
  localImagePrepare: vi.fn(async (_s: string, path: string) => ({ token: path, width: 10, height: 10 })),
  localImageReleaseScope: vi.fn(async () => {}),
}));

const AUTO = ["Intro text", "", "```html preview", "<p>chart</p>", "```", "", "Outro text"].join("\n");
const MANUAL = ["Intro text", "", "```html", "<p>chart</p>", "```"].join("\n");

function mountContent(source: string, findable: boolean): VueWrapper {
  return mount(MarkdownContent, {
    props: { source, enableMermaid: false },
    attrs: findable ? { "data-find-seg": "message" } : {},
    global: { plugins: [i18n] },
    attachTo: document.body,
  });
}

function documentOf(wrapper: VueWrapper): string {
  const src = wrapper.get("iframe.html-preview-frame").attributes("src") ?? "";
  return registeredDocs.get(src.slice(`${HTML_SANDBOX_SCHEME}://localhost/`.length)) ?? "";
}

function nonceOf(doc: string): string {
  return /initAskHumanHtmlFind\(\{ nonce: "([^"]+)"/.exec(doc)?.[1] ?? "";
}

/** What the document's runtime says from inside the frame. */
function say(wrapper: VueWrapper, data: Record<string, unknown>, nonce = nonceOf(documentOf(wrapper))): void {
  const frame = wrapper.get("iframe.html-preview-frame").element as HTMLIFrameElement;
  window.dispatchEvent(new MessageEvent("message", { data: { ...data, nonce }, source: frame.contentWindow }));
}

const frames = (wrapper: VueWrapper) => findHighlightableHits(wrapper.element as HTMLElement, "x", false).frames;

describe("MarkdownContent inline HTML preview and find", () => {
  beforeEach(() => {
    i18n.global.locale.value = "en";
    registeredDocs.clear();
    tokenSeq = 0;
  });
  afterEach(() => {
    vi.restoreAllMocks();
    document.body.innerHTML = "";
  });

  it.each([["auto", AUTO], ["manual", MANUAL]])("restores searchable source after a failed %s bridge", async (_, source) => {
    const build = vi.spyOn(htmlSandbox, "buildSandboxedHtmlDocument");
    if (source === AUTO) build.mockRejectedValueOnce(new Error("chunk unavailable"));
    else build.mockImplementationOnce(() => { throw new Error("construction failed"); });
    const wrapper = mountContent(source, true);
    await flushPromises();
    if (source === MANUAL) await wrapper.get(".blk-html-preview").trigger("click");
    await flushPromises();
    expect(wrapper.find("iframe").exists()).toBe(false);
    expect(wrapper.get("pre").attributes("hidden")).toBeUndefined();
    expect(wrapper.get("pre").attributes("data-find-skip")).toBeUndefined();
    expect(frames(wrapper)).toHaveLength(0);
    await wrapper.get(source === AUTO ? ".html-source-toggle" : ".blk-html-preview").trigger("click");
    await flushPromises();
    expect(documentOf(wrapper)).toContain("data-ah-sandbox-find");
    wrapper.unmount();
  });

  it("carries the find runtime, and offers the card to find, only where the page's find can reach it", async () => {
    const plain = mountContent(AUTO, false);
    await flushPromises();
    expect(documentOf(plain)).not.toContain("data-ah-sandbox-find");
    // Even a runtime that spoke up would find no one listening.
    say(plain, { type: "ah-html-find-ready" }, "anything");
    expect(frames(plain)).toHaveLength(0);
    plain.unmount();

    const reachable = mountContent(AUTO, true);
    await flushPromises();
    expect(documentOf(reachable)).toContain("data-ah-sandbox-find");
    reachable.unmount();
  });

  it("is reached by the page's find when a block around the Markdown is what the page marks", async () => {
    // The History window marks a whole question, not the Markdown inside it.
    const block = document.createElement("div");
    block.setAttribute("data-find-seg", "q-0");
    document.body.appendChild(block);
    const inside = mount(MarkdownContent, {
      props: { source: AUTO, enableMermaid: false }, global: { plugins: [i18n] }, attachTo: block,
    });
    await flushPromises();
    expect(documentOf(inside)).toContain("data-ah-sandbox-find");
    say(inside, { type: "ah-html-find-ready" });
    expect(frames(inside)).toHaveLength(1);
    inside.unmount();

    // A block that is not marked leaves the card alone, whatever surrounds it.
    const bare = document.createElement("div");
    document.body.appendChild(bare);
    const outside = mount(MarkdownContent, {
      props: { source: AUTO, enableMermaid: false }, global: { plugins: [i18n] }, attachTo: bare,
    });
    await flushPromises();
    expect(documentOf(outside)).not.toContain("data-ah-sandbox-find");
    outside.unmount();
  });

  it("is searchable once the runtime is up, and only while the card shows its preview", async () => {
    const wrapper = mountContent(AUTO, true);
    await flushPromises();
    const updates = vi.fn();
    wrapper.element.addEventListener("markdown-content-updated", updates);
    expect(frames(wrapper)).toHaveLength(0);

    say(wrapper, { type: "ah-html-find-ready" });
    expect(frames(wrapper)).toHaveLength(1);
    // The page is told the card can be searched, so an open find picks it up.
    expect(updates).toHaveBeenCalledTimes(1);

    await wrapper.get(".html-source-toggle").trigger("click");
    await nextTick();
    expect(frames(wrapper)).toHaveLength(0);
    await wrapper.get(".html-source-toggle").trigger("click");
    await nextTick();
    expect(frames(wrapper)).toHaveLength(1);
    wrapper.unmount();
  });

  it("asks the document with its own nonce and ignores what carries another", async () => {
    const wrapper = mountContent(AUTO, true);
    await flushPromises();
    const frame = wrapper.get("iframe.html-preview-frame").element as HTMLIFrameElement;
    const posted = vi.spyOn(frame.contentWindow!, "postMessage");
    say(wrapper, { type: "ah-html-find-ready" });
    const card = frames(wrapper)[0]!.frame;

    const counted = card.find("chart", false, false, -1);
    const request = posted.mock.calls[0]![0] as Record<string, unknown>;
    expect(request).toMatchObject({ type: "ah-html-find", nonce: nonceOf(documentOf(wrapper)), query: "chart" });
    say(wrapper, { type: "ah-html-find-result", seq: request.seq, total: 9, current: -1 }, "forged");
    say(wrapper, { type: "ah-html-find-result", seq: request.seq, total: 2, current: -1 });
    await expect(counted).resolves.toEqual({ total: 2, current: -1 });
    wrapper.unmount();
  });

  it("hands the page the find shortcuts typed in the card, with the text selected there", async () => {
    const wrapper = mountContent(AUTO, true);
    await flushPromises();
    const heard: Array<{ key: unknown; selection: string }> = [];
    document.body.addEventListener("find-frame-key", (event) => heard.push((event as CustomEvent).detail));
    say(wrapper, { type: "ah-html-find-ready" });

    say(wrapper, { type: "ah-html-find-selection", text: "chosen words" });
    say(wrapper, { type: "ah-html-find-key", key: "f", metaKey: true });
    say(wrapper, { type: "ah-html-find-key", key: "f", metaKey: true }, "forged");
    expect(heard).toEqual([{ key: { key: "f", metaKey: true, ctrlKey: false, shiftKey: false, altKey: false }, selection: "chosen words" }]);
    wrapper.unmount();
  });

  it("covers a card previewed on demand the same way, and leaves find when it is removed", async () => {
    const wrapper = mountContent(MANUAL, true);
    await flushPromises();
    expect(wrapper.find("iframe.html-preview-frame").exists()).toBe(false);

    await wrapper.get(".blk-html-preview").trigger("click");
    await flushPromises();
    expect(documentOf(wrapper)).toContain("data-ah-sandbox-find");
    say(wrapper, { type: "ah-html-find-ready" });
    expect(frames(wrapper)).toHaveLength(1);
    const card = frames(wrapper)[0]!.frame;

    // Back to the code: the card is hidden and its code is what find reads.
    await wrapper.get(".blk-html-preview").trigger("click");
    await nextTick();
    expect(frames(wrapper)).toHaveLength(0);
    await wrapper.get(".blk-html-preview").trigger("click");
    await nextTick();
    expect(frames(wrapper)).toHaveLength(1);

    wrapper.unmount();
    expect(card.searchable()).toBe(false);
    await expect(card.find("x", false, false, -1)).resolves.toBeNull();
  });

  it("carries no runtime in a card previewed on demand where find cannot reach it", async () => {
    const wrapper = mountContent(MANUAL, false);
    await flushPromises();
    await wrapper.get(".blk-html-preview").trigger("click");
    await flushPromises();
    expect(documentOf(wrapper)).not.toContain("data-ah-sandbox-find");
    wrapper.unmount();
  });
});
