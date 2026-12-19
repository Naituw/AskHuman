import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { h, onMounted } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../i18n";
import type { HtmlTextPick, SandboxRenderEntry } from "../lib/htmlAnnotations";
import * as htmlSandbox from "../lib/htmlSandbox";
import type { HtmlFindHandle } from "../lib/htmlFind";
import { applyTheme } from "../lib/theme";
import HtmlSandboxFrame from "./HtmlSandboxFrame.vue";

const sandbox = vi.hoisted(() => ({ nonceSeq: 0, tokenSeq: 0, docs: new Map<string, string>() }));

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}`,
}));
vi.mock("../lib/ipc", () => ({
  openPath: vi.fn(async () => {}),
  htmlSandboxRegister: vi.fn(async (html: string) => {
    const token = `frame-${++sandbox.tokenSeq}`;
    sandbox.docs.set(token, html);
    return token;
  }),
  htmlSandboxRelease: vi.fn(async (token: string) => {
    sandbox.docs.delete(token);
  }),
}));
// A predictable nonce lets the test speak for the document: "nonce-1" is the first render, "nonce-2" the next.
vi.mock("../lib/htmlSandbox", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../lib/htmlSandbox")>()),
  createSandboxNonce: () => `nonce-${++sandbox.nonceSeq}`,
}));

enableAutoUnmount(afterEach);

beforeEach(() => {
  sandbox.nonceSeq = 0;
  sandbox.tokenSeq = 0;
  sandbox.docs.clear();
  i18n.global.locale.value = "en";
  applyTheme("light");
});

afterEach(() => applyTheme("system"));

async function mountFrame(props: Record<string, unknown> = {}, attachTo: HTMLElement = document.body) {
  const wrapper = mount(HtmlSandboxFrame, {
    props: { source: "<p>one</p>", ...props },
    global: { plugins: [i18n] },
    attachTo,
  });
  await flushPromises();
  const frame = wrapper.vm as unknown as HtmlFindHandle;
  // jsdom gives a navigated iframe a fresh window, so every window the frame has had is listened to.
  const calls: Array<Record<string, unknown>> = [];
  const watched = new WeakSet<Window>();
  const currentWindow = () => {
    const win = (wrapper.get("iframe").element as HTMLIFrameElement).contentWindow!;
    if (!watched.has(win)) {
      watched.add(win);
      vi.spyOn(win, "postMessage").mockImplementation((message: unknown) => { calls.push(message as Record<string, unknown>); });
    }
    return win;
  };
  currentWindow();
  // What the document says, as it arrives from the frame's window.
  const say = (data: unknown) => {
    const event = new MessageEvent("message", { data });
    Object.defineProperty(event, "source", { value: currentWindow() });
    window.dispatchEvent(event);
  };
  const sent = () => calls;
  return { wrapper, frame, say, sent };
}

describe("the theme of the mounted frame", () => {
  let host: HTMLElement;

  beforeEach(() => {
    host = document.createElement("div");
    document.body.append(host);
  });

  afterEach(() => {
    host.remove();
  });

  it("reads the panel surface and scoped variables for the very first document", async () => {
    host.className = "attachment-preview";
    host.style.backgroundColor = "rgb(26, 27, 31)";
    host.innerHTML = "<style>.attachment-preview { --accent: #41b883; --md-body: #fefefe; }</style>";
    await mountFrame({ presentation: "seamless" }, host);
    expect(sandbox.tokenSeq).toBe(1);
    const doc = sandbox.docs.get("frame-1");
    expect(doc).toContain("--background: rgb(26 27 31);");
    expect(doc).toContain("--primary: #41b883;");
    expect(doc).toContain("--foreground: #fefefe;");
  });

  it("publishes the dark panel surface behind a card while keeping its browser paper white", async () => {
    applyTheme("dark");
    host.className = "attachment-preview";
    host.innerHTML = `<style>
      .attachment-preview { background-color: rgb(26, 27, 31); }
      .html-sandbox-frame { background-color: rgb(255, 255, 255); }
    </style>`;
    const { wrapper } = await mountFrame({ presentation: "card" }, host);
    expect(getComputedStyle(wrapper.get("iframe").element).backgroundColor).toBe("rgb(255, 255, 255)");
    const doc = new DOMParser().parseFromString(sandbox.docs.get("frame-1")!, "text/html");
    const css = doc.querySelector("style[data-ah-sandbox-theme]")?.textContent;
    expect(css).toContain("--background: rgb(26 27 31);");
    expect(css).not.toContain("--background: rgb(255 255 255);");
    expect(css).not.toContain("color-scheme");
    expect(doc.querySelector('meta[name="color-scheme"]')).toBeNull();
  });

  it("uses the surrounding message's font size on initial mount", async () => {
    host.className = "markdown-body";
    host.style.fontSize = "15px";
    await mountFrame({ presentation: "seamless" }, host);
    expect(sandbox.docs.get("frame-1")).toContain("--font-size-base: 15px;");
  });

  it("rebuilds once when a theme change is reversed in the same flush", async () => {
    const { wrapper, say, sent } = await mountFrame({ presentation: "seamless", enableAnnotator: true }, host);
    applyTheme("dark");
    applyTheme("light");
    await flushPromises();

    expect([...sandbox.docs.keys()]).toEqual(["frame-2"]);
    expect(sandbox.docs.get("frame-2")).toContain("color-scheme: light;");
    expect(wrapper.get("iframe").attributes("src")).toBe("askhuman-html://localhost/frame-2");
    say({ type: "ah-html-ready", nonce: "nonce-2" });
    expect(sent()).toMatchObject([
      { type: "ah-html-set-tool", nonce: "nonce-2" },
      { type: "ah-html-sync-annotations", nonce: "nonce-2" },
    ]);
  });

  it("registers only the final theme when a sibling changes it during mount", async () => {
    const sibling = {
      setup() {
        onMounted(() => applyTheme("dark"));
        return () => null;
      },
    };
    const wrapper = mount({
      render: () => [h(HtmlSandboxFrame, { source: "<p>one</p>", presentation: "seamless" }), h(sibling)],
    }, { attachTo: host, global: { plugins: [i18n] } });
    await flushPromises();

    expect(sandbox.tokenSeq).toBe(1);
    expect(sandbox.docs.get("frame-1")).toContain("color-scheme: dark;");
    expect(sandbox.docs.get("frame-1")).toContain('var NONCE = "nonce-1";');
    expect(wrapper.get("iframe").attributes("src")).toBe("askhuman-html://localhost/frame-1");
    wrapper.unmount();
    expect(sandbox.docs.size).toBe(0);
  });

  it("resamples after prop and theme changes and releases each previous document", async () => {
    host.className = "markdown-body";
    const { wrapper } = await mountFrame({ presentation: "seamless" }, host);
    host.style.fontSize = "18px";
    await wrapper.setProps({ source: "<p>updated</p>" });
    await flushPromises();
    expect(sandbox.docs.get("frame-2")).toContain("--font-size-base: 18px;");
    host.style.backgroundColor = "rgb(33, 34, 35)";
    applyTheme("dark");
    await flushPromises();
    expect([...sandbox.docs.keys()]).toEqual(["frame-3"]);
    const doc = sandbox.docs.get("frame-3");
    expect(doc).toContain("color-scheme: dark;");
    expect(doc).toContain("--background: rgb(33 34 35);");
    expect(doc).toContain("<p>updated</p>");
  });
});

describe("HtmlSandboxFrame in-page find", () => {
  it("falls back to source and settles find when a bridge fails, then accepts a new document", async () => {
    const { wrapper, frame, say, sent } = await mountFrame();
    const pending = frame.find("foo", false, true, 0);
    const build = vi.spyOn(htmlSandbox, "buildSandboxedHtmlDocument").mockRejectedValueOnce(new Error("chunk unavailable"));
    await wrapper.setProps({ source: "<p>two</p>" });
    await flushPromises();
    build.mockRestore();
    expect(wrapper.get("pre").text()).toBe("<p>two</p>");
    expect(wrapper.find("iframe").exists()).toBe(false);
    await expect(pending).resolves.toBeNull();
    await expect(frame.find("two", false, true, 0)).resolves.toBeNull();
    await wrapper.setProps({ source: "<p>three</p>" });
    await flushPromises();
    say({ type: "ah-html-find-ready", nonce: "nonce-3" });
    expect(sent()).toHaveLength(0);
    const fresh = frame.find("three", false, true, 0);
    say({ type: "ah-html-find-result", nonce: "nonce-3", seq: sent()[0].seq, total: 1, current: 0 });
    await expect(fresh).resolves.toEqual({ total: 1, current: 0 });
  });

  it("holds a search until the document reports ready, then sends it once with the render's nonce", async () => {
    const { frame, say, sent } = await mountFrame();
    const pending = frame.find("foo", false, true, 0);
    expect(sent()).toEqual([]);

    say({ type: "ah-html-find-ready", nonce: "nonce-1" });
    expect(sent()).toHaveLength(1);
    expect(sent()[0]).toMatchObject({ type: "ah-html-find", nonce: "nonce-1", query: "foo", caseSensitive: false, navigate: true, current: 0 });

    say({ type: "ah-html-find-result", nonce: "nonce-1", seq: sent()[0].seq, total: 3, current: 1 });
    await expect(pending).resolves.toEqual({ total: 3, current: 1 });
  });

  it("answers null to a search a newer one overtook, and ignores the old answer", async () => {
    const { frame, say, sent } = await mountFrame();
    const first = frame.find("fo", false, true, 0);
    const second = frame.find("foo", false, true, 0);
    await expect(first).resolves.toBeNull();

    say({ type: "ah-html-find-ready", nonce: "nonce-1" });
    expect(sent().map((m) => m.query)).toEqual(["foo"]);

    say({ type: "ah-html-find-result", nonce: "nonce-1", seq: (sent()[0].seq as number) - 1, total: 9, current: 0 });
    say({ type: "ah-html-find-result", nonce: "nonce-1", seq: sent()[0].seq, total: 2, current: 0 });
    await expect(second).resolves.toEqual({ total: 2, current: 0 });
  });

  it("steps through hits only once there is a search to step through", async () => {
    const { frame, say, sent } = await mountFrame();
    say({ type: "ah-html-find-ready", nonce: "nonce-1" });
    await expect(frame.findGo(1)).resolves.toBeNull();
    expect(sent()).toEqual([]);

    const found = frame.find("foo", false, false, 0);
    say({ type: "ah-html-find-result", nonce: "nonce-1", seq: sent()[0].seq, total: 3, current: 0 });
    await found;
    const step = frame.findGo(-1);
    expect(sent()[1]).toMatchObject({ type: "ah-html-find-go", nonce: "nonce-1", delta: -1 });
    say({ type: "ah-html-find-result", nonce: "nonce-1", seq: sent()[1].seq, total: 3, current: 2 });
    await expect(step).resolves.toEqual({ total: 3, current: 2 });
  });

  it("clears the document, settles what was pending and forgets the search for later reloads", async () => {
    const { wrapper, frame, say, sent } = await mountFrame();
    say({ type: "ah-html-find-ready", nonce: "nonce-1" });
    const pending = frame.find("foo", false, true, 0);
    frame.findClear();
    await expect(pending).resolves.toBeNull();
    expect(sent().map((m) => m.type)).toEqual(["ah-html-find", "ah-html-find-clear"]);

    await wrapper.setProps({ source: "<p>two</p>" });
    await flushPromises();
    say({ type: "ah-html-find-ready", nonce: "nonce-2" });
    expect(sent()).toHaveLength(2);
  });

  it("restores the search quietly in a reloaded document before a step that was waiting", async () => {
    const { wrapper, frame, say, sent } = await mountFrame();
    say({ type: "ah-html-find-ready", nonce: "nonce-1" });
    const found = frame.find("foo", true, true, 1);
    say({ type: "ah-html-find-result", nonce: "nonce-1", seq: sent()[0].seq, total: 4, current: 2 });
    await found;

    await wrapper.setProps({ source: "<p>two</p>" });
    await flushPromises();
    const step = frame.findGo(1);
    // The old document can no longer speak for the new one.
    say({ type: "ah-html-find-ready", nonce: "nonce-1" });
    expect(sent()).toHaveLength(1);

    say({ type: "ah-html-find-ready", nonce: "nonce-2" });
    expect(sent().slice(1)).toMatchObject([
      { type: "ah-html-find", nonce: "nonce-2", query: "foo", caseSensitive: true, navigate: false, current: 2 },
      { type: "ah-html-find-go", nonce: "nonce-2", delta: 1 },
    ]);
    say({ type: "ah-html-find-result", nonce: "nonce-2", seq: sent()[2].seq, total: 4, current: 3 });
    await expect(step).resolves.toEqual({ total: 4, current: 3 });
  });

  it("restores the search of an idle document the moment it is ready", async () => {
    const { wrapper, frame, say, sent } = await mountFrame();
    say({ type: "ah-html-find-ready", nonce: "nonce-1" });
    const found = frame.find("foo", false, false, 0);
    say({ type: "ah-html-find-result", nonce: "nonce-1", seq: sent()[0].seq, total: 4, current: 3 });
    await found;

    await wrapper.setProps({ source: "<p>two</p>" });
    await flushPromises();
    say({ type: "ah-html-find-ready", nonce: "nonce-2" });
    expect(sent()).toHaveLength(2);
    expect(sent()[1]).toMatchObject({ type: "ah-html-find", nonce: "nonce-2", query: "foo", navigate: false, current: 3 });
  });

  it("keeps the latest selection from the document and the shortcut keys it forwards", async () => {
    const { wrapper, frame, say } = await mountFrame();
    expect(frame.findSelection()).toBe("");
    say({ type: "ah-html-find-selection", nonce: "nonce-1", text: "chosen words" });
    expect(frame.findSelection()).toBe("chosen words");
    say({ type: "ah-html-find-selection", nonce: "forged", text: "other" });
    expect(frame.findSelection()).toBe("chosen words");

    say({ type: "ah-html-find-key", nonce: "nonce-1", key: "g", metaKey: true, shiftKey: true });
    say({ type: "ah-html-find-key", nonce: "forged", key: "f", metaKey: true });
    say({ type: "ah-html-find-key", nonce: "nonce-1", key: "Delete", metaKey: true });
    expect(wrapper.emitted("findKey")).toEqual([
      [{ key: "g", metaKey: true, ctrlKey: false, shiftKey: true, altKey: false }],
    ]);

    await wrapper.setProps({ source: "<p>two</p>" });
    await flushPromises();
    expect(frame.findSelection()).toBe("");
  });

  it("can focus the document so keys typed afterwards go to it", async () => {
    const { wrapper, frame } = await mountFrame();
    const iframe = wrapper.get("iframe").element as HTMLIFrameElement;
    const focus = vi.spyOn(iframe, "focus");
    frame.focusFrame();
    expect(focus).toHaveBeenCalledTimes(1);
  });

  it("settles a pending search with null when it goes away", async () => {
    const { wrapper, frame } = await mountFrame();
    const pending = frame.find("foo", false, true, 0);
    wrapper.unmount();
    await expect(pending).resolves.toBeNull();
  });

  it("carries the find runtime in panel documents only, and only when find is wanted", async () => {
    const registered = () => {
      const docs = [...sandbox.docs.values()];
      return docs[docs.length - 1];
    };
    await mountFrame();
    expect(registered()).toContain("data-ah-sandbox-find");

    sandbox.docs.clear();
    await mountFrame({ enableFind: false });
    expect(registered()).not.toContain("data-ah-sandbox-find");

    sandbox.docs.clear();
    await mountFrame({ mode: "inline" });
    expect(registered()).not.toContain("data-ah-sandbox-find");
  });

  it("neither searches nor listens without the runtime", async () => {
    const { wrapper, frame, say, sent } = await mountFrame({ enableFind: false });
    await expect(frame.find("foo", false, true, 0)).resolves.toBeNull();
    await expect(frame.findGo(1)).resolves.toBeNull();
    say({ type: "ah-html-find-ready", nonce: "nonce-1" });
    say({ type: "ah-html-find-key", nonce: "nonce-1", key: "f", metaKey: true });
    say({ type: "ah-html-find-selection", nonce: "nonce-1", text: "x" });
    expect(sent()).toEqual([]);
    expect(wrapper.emitted("findKey")).toBeUndefined();
    expect(frame.findSelection()).toBe("");
  });
});

// A frame in a transparent window gets no canvas painted by the browser, so the page tells which colour its own scheme
// gives it and the host backs the frame with that (docs/specs/html-annotations.md H13).
describe("the paper behind the page", () => {
  const canvas = (color: unknown, nonce = "nonce-1") => ({ type: "ah-html-canvas", nonce, color });
  const paperOf = (wrapper: Awaited<ReturnType<typeof mountFrame>>["wrapper"]) =>
    (wrapper.get("iframe").element as HTMLIFrameElement).style.backgroundColor;

  it("is white until the page tells its canvas, then that colour", async () => {
    const { wrapper, say } = await mountFrame();
    expect(paperOf(wrapper)).toBe("");
    say(canvas("rgb(30, 30, 30)"));
    expect(paperOf(wrapper)).toBe("rgb(30, 30, 30)");
    say(canvas("rgb(255, 255, 255)"));
    expect(paperOf(wrapper)).toBe("rgb(255, 255, 255)");
  });

  it("takes nothing from another document and nothing that is not a plain colour", async () => {
    const { wrapper, say } = await mountFrame();
    say(canvas("rgb(30, 30, 30)", "forged"));
    say(canvas("url(https://example.com/x.png)"));
    say(canvas("red"));
    say(canvas("rgb(1, 2, 3); position: fixed"));
    expect(paperOf(wrapper)).toBe("");
  });

  it("goes back to white for the next document, which tells its own canvas", async () => {
    const { wrapper, say } = await mountFrame();
    say(canvas("rgb(30, 30, 30)"));
    await wrapper.setProps({ source: "<p>two</p>" });
    await flushPromises();
    expect(paperOf(wrapper)).toBe("");
    // The document that went away can no longer paint the frame.
    say(canvas("rgb(30, 30, 30)", "nonce-1"));
    expect(paperOf(wrapper)).toBe("");
    say(canvas("rgb(18, 18, 18)", "nonce-2"));
    expect(paperOf(wrapper)).toBe("rgb(18, 18, 18)");
  });

  it("carries the report in the attachment panel's document", async () => {
    await mountFrame();
    expect([...sandbox.docs.values()].pop()).toContain("ah-html-canvas");
  });
});

// The expanded view of an automatic preview is not paper: the page takes the app's colours and the surface behind the
// frame shows through, as it does behind the preview in the message (docs/specs/html-annotations.md H14).
describe("a seamless page in the panel", () => {
  const lastDocument = () => [...sandbox.docs.values()].pop() ?? "";

  it("takes the app's colours, has no paper to report, and leaves the frame transparent", async () => {
    const { wrapper } = await mountFrame({ presentation: "seamless" });
    const doc = lastDocument();
    expect(doc).toContain('<meta name="color-scheme"');
    expect(doc).toContain("color: var(--foreground)");
    expect(doc).not.toContain("ah-html-canvas");
    expect(wrapper.get("iframe").classes()).toEqual(expect.arrayContaining(["is-panel", "is-seamless"]));
  });

  it("is a page as it was written unless it is asked to be seamless", async () => {
    const { wrapper } = await mountFrame();
    expect(lastDocument()).not.toContain("color: var(--foreground)");
    expect(wrapper.get("iframe").classes()).not.toContain("is-seamless");
  });

  it("is built again when the look it is asked for changes", async () => {
    const { wrapper } = await mountFrame();
    expect(sandbox.docs.size).toBe(1);
    await wrapper.setProps({ presentation: "seamless" });
    await flushPromises();
    expect(lastDocument()).toContain("color: var(--foreground)");
    // The paper of the page that went away is not kept for the next one.
    expect((wrapper.get("iframe").element as HTMLIFrameElement).style.backgroundColor).toBe("");
  });
});

describe("HTML browse selection", () => {
  const selection = {
    type: "ah-html-selection-state", nonce: "nonce-1", hasSelection: true,
    anchorRect: { left: 120, top: 45, width: 80, height: 20 },
  };
  const pick: HtmlTextPick = {
    type: "pickText", quote: "two", label: "two", selector: "p",
    bbox: { x: 10, y: 15, w: 30, h: 20 }, anchorRect: selection.anchorRect, viewport: { width: 400, height: 600 },
  };

  it("drops an unopened selection when the source changes before ready", async () => {
    const { wrapper, say, sent } = await mountFrame({ source: "<p>two</p>", enableAnnotator: true });
    wrapper.vm.openSelection(pick);
    await wrapper.setProps({ source: "<p>another page</p>" });
    await flushPromises();
    say({ type: "ah-html-ready", nonce: "nonce-2" });
    expect(sent().map(message => message.type)).toEqual(["ah-html-set-tool", "ah-html-sync-annotations"]);
  });

  it("keeps an unopened selection across a theme-only reload", async () => {
    const { wrapper, say, sent } = await mountFrame({ source: "<p>two</p>", enableAnnotator: true });
    wrapper.vm.openSelection(pick);
    applyTheme("dark");
    await flushPromises();
    say({ type: "ah-html-ready", nonce: "nonce-2" });
    expect(sent().filter(message => message.type === "ah-html-open-selection")).toEqual([
      { type: "ah-html-open-selection", nonce: "nonce-2", pick },
    ]);
  });

  it("sends the new tool, annotations and selection only to the replacement document once ready", async () => {
    const { wrapper, say, sent } = await mountFrame({ enableAnnotator: true });
    say({ type: "ah-html-ready", nonce: "nonce-1" });
    expect(sent()).toHaveLength(2);
    sent().length = 0;

    const entries: SandboxRenderEntry[] = [{ id: "two", number: 1, kind: "text", quote: "two" }];
    // Deliver the selection during the same update, before the post-flush document rebuild.
    wrapper.vm.$watch(() => wrapper.props("source"), () => wrapper.vm.openSelection(pick));
    await wrapper.setProps({ source: "<p>two</p>", entries, tool: "element" });
    await flushPromises();
    say({ type: "ah-html-ready", nonce: "nonce-1" });
    expect(sent()).toEqual([]);

    say({ type: "ah-html-ready", nonce: "nonce-2" });
    expect(sent()).toMatchObject([
      { type: "ah-html-set-tool", nonce: "nonce-2", tool: "element" },
      { type: "ah-html-sync-annotations", nonce: "nonce-2", entries },
      { type: "ah-html-open-selection", nonce: "nonce-2", pick },
    ]);
  });

  it("keeps the selection for copy until the host button is pressed and clears stale offers", async () => {
    const { wrapper, say, sent } = await mountFrame({ enableAnnotator: true, offerSelection: true });
    const iframe = wrapper.get("iframe").element;
    Object.defineProperty(iframe, "clientHeight", { value: 300 });
    const action = () => iframe.parentElement!.querySelector<HTMLButtonElement>(".html-selection-action");
    say({ ...selection, nonce: "other" });
    expect(action()).toBeNull();
    say(selection);
    expect(action()?.textContent).toBe(i18n.global.t("popup.annotations.add"));
    expect(sent()).toEqual([]);
    expect(action()!.dispatchEvent(new MouseEvent("mousedown", { cancelable: true }))).toBe(false);
    action()!.click();
    expect(sent()).toEqual([{ type: "ah-html-capture-selection", nonce: "nonce-1" }]);
    expect(action()).toBeNull();
    say(selection);
    say({ ...selection, hasSelection: false });
    expect(action()).toBeNull();
    say(selection);
    await wrapper.setProps({ readonly: true });
    say(selection);
    expect(action()).toBeNull();
  });
});
