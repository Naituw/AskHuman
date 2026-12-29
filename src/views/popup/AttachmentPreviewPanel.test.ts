import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { computed, nextTick, ref, shallowRef } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import { openPath, popupRemoteDocumentImage } from "../../lib/ipc";
import { ensureCodeHighlightReady } from "../../lib/markdown";
import { desktopPlatform } from "../../lib/platform";
import type { FileAttachment } from "../../lib/types";
import { AttachmentPanelKey, type AttachmentPanelContext } from "./attachmentPanelContext";
import type { AttachmentFindAdapter } from "./attachmentFind";
import { useAttachmentAnnotations } from "./useAttachmentAnnotations";
import { newReadingState } from "./useAttachmentContent";
import { workspaceKey } from "./inboxWorkspace";
import AttachmentPreviewPanel from "./AttachmentPreviewPanel.vue";
import TodoRefPanel from "./TodoRefPanel.vue";

const sandboxDocs = new Map<string, string>();
let sandboxSeq = 0;

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}`,
  invoke: vi.fn(async () => undefined),
}));
vi.mock("../../lib/ipc", () => ({
  popupRemoteDocumentImage: vi.fn(async () => ({
    index: 5, assetId: "img", name: "chart.jpg", size: 30, thumbDataUrl: "_9j_2Q", readyExportPath: null,
  })),
  openPath: vi.fn(async () => {}),
  htmlSandboxRegister: vi.fn(async (html: string) => {
    const token = `panel-${++sandboxSeq}`;
    sandboxDocs.set(token, html);
    return token;
  }),
  htmlSandboxRelease: vi.fn(async (token: string) => {
    sandboxDocs.delete(token);
  }),
}));
// Keep Mermaid out of unit tests for panel chrome so mounting a diagram block never loads the full bundle.
const mermaid = vi.hoisted(() => {
  const renderMermaid = vi.fn(async () => ({
    documentUrl: "about:blank",
    width: 600,
    height: 380,
    accTitle: "A diagram",
    accDescription: "",
    findText: "",
  }));
  const loadMermaidAdapter = vi.fn(async () => ({ renderMermaid }));
  return { renderMermaid, loadMermaidAdapter };
});
vi.mock("../../lib/mermaidLoader", () => ({
  loadMermaidAdapter: mermaid.loadMermaidAdapter,
}));
// Keep what the panel hands the native hook, to see when it tells the view to step aside.
const native = vi.hoisted(() => ({ deps: undefined as undefined | { blocked: { value: boolean }; corner?: { value: HTMLElement | null } } }));
vi.mock("./useNativeAttachmentPreview", async () => {
  const { ref } = await import("vue");
  return {
    useNativeAttachmentPreview: (deps: typeof native.deps) => {
      native.deps = deps;
      return { nativeFailed: ref(false), syncNativePreview: vi.fn(async () => {}) };
    },
  };
});

enableAutoUnmount(afterEach);

const guide: FileAttachment = { path: "/project/docs/guide.md", name: "guide.md", size: 120, isImage: false };

const html = [
  '<p><a href="" data-local-link="sibling.md">sibling</a>',
  '<a href="" data-local-link="../notes/a%20b.md:3">notes</a>',
  '<a href="" data-local-link="/abs/chart.png">abs</a>',
  '<a href="#sec">top</a>',
  '<a href="https://example.com/">web</a>',
  '<a href="">dead</a></p><h2 id="sec">Sec</h2>',
].join("");

function setup(overrides: Record<string, unknown> = {}, extras: { props?: Record<string, unknown>; stubs?: Record<string, boolean>; persistent?: boolean } = {}) {
  const calls = {
    activateLink: vi.fn(), showLinkMenu: vi.fn(), goBack: vi.fn(), showPreview: vi.fn(), stopPreview: vi.fn(),
  };
  const context = {
    activeBlock: ref(null), activeTodoId: ref(null), blockMode: ref(false), isInlineBlockPreview: ref(false),
    previewFile: ref<FileAttachment | null>(guide), previewIndex: ref<number | null>(2), previewName: ref("guide.md"),
    previewCount: ref(3), previewKey: ref("a:2"), isReplyPreview: ref(false),
    showPreview: calls.showPreview, stopPreview: calls.stopPreview, openFile: vi.fn(), openPreviewFile: vi.fn(),
    primaryBrowser: ref(false), browserOpening: ref(false), browserActionError: ref(null), browserErrorIndex: ref(null),
    showPreviewMenu: vi.fn(), revealFile: vi.fn(),
    remoteReadyPaths: shallowRef<Record<number, string>>({}),
    remoteSaved: shallowRef<Record<number, { path: string; fileName: string }>>({}),
    remoteSavedBannerIndex: ref<number | null>(null),
    remoteDownloading: ref(false),
    remoteDownloadError: ref<string | null>(null),
    remoteAttachmentState: () => "ready",
    fetchRemoteAttachment: vi.fn(async () => {}),
    downloadRemoteAttachment: vi.fn(async () => {}),
    saveRemoteAttachmentAs: vi.fn(async () => {}),
    openRemoteAttachment: vi.fn(async () => {}),
    revealRemoteSaved: vi.fn(async () => {}),
    dismissRemoteSavedNotice: vi.fn(),
    popupActive: ref(true), panelContent: shallowRef({ kind: "markdown", text: "", html }), panelLoading: ref(false),
    panelReadingState: ref(newReadingState()), readingState: () => newReadingState(),
    onAttachmentDragStart: vi.fn(), previewActionError: ref(false), ownerId: ref("a"), nativePreviewBlocked: ref(false),
    previewTransition: ref(null), previewLayout: ref({ revision: 1 }), submitWithBareEnter: ref(false),
    registerNativePreviewSync: vi.fn(), findSupported: false, findActive: ref(false), findScope: ref("attachment"),
    openFind: vi.fn(), refreshFind: vi.fn(), registerAttachmentFind: vi.fn(),
    isLinkedPreview: ref(false), canGoBack: ref(false), goBack: calls.goBack,
    activateLink: calls.activateLink, showLinkMenu: calls.showLinkMenu, activeLinkPaths: ref(new Set<string>()),
    ...overrides,
  } as unknown as AttachmentPanelContext;
  const wrapper = mount(AttachmentPreviewPanel, {
    props: extras.props,
    global: {
      plugins: [i18n], stubs: extras.stubs,
      provide: { [AttachmentPanelKey as symbol]: context, ...(extras.persistent ? { [workspaceKey as symbol]: ref(true) } : {}) },
    },
    attachTo: document.body,
  });
  return { wrapper, context, ...calls };
}
const mouse = (type: string, init: MouseEventInit = {}) => new MouseEvent(type, { bubbles: true, cancelable: true, ...init });
const anchors = (wrapper: ReturnType<typeof setup>["wrapper"]) => wrapper.findAll(".attachment-preview-markdown a");

describe("AttachmentPreviewPanel and the files the text links to", () => {
  const originalScrollIntoView = Object.getOwnPropertyDescriptor(Element.prototype, "scrollIntoView");
  beforeEach(() => {
    vi.mocked(openPath).mockClear();
    mermaid.renderMermaid.mockClear();
    mermaid.loadMermaidAdapter.mockReset().mockImplementation(async () => ({ renderMermaid: mermaid.renderMermaid }));
    i18n.global.locale.value = "en";
    Object.defineProperty(Element.prototype, "scrollIntoView", { configurable: true, writable: true, value: vi.fn() });
    vi.stubGlobal("CSS", { escape: (value: string) => value });
    vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    if (originalScrollIntoView) Object.defineProperty(Element.prototype, "scrollIntoView", originalScrollIntoView);
    else Reflect.deleteProperty(Element.prototype, "scrollIntoView");
  });

  it("steps through attachments with a count and arrows", async () => {
    const { wrapper, showPreview } = setup();
    await flushPromises();
    expect(wrapper.get(".attachment-preview-count").text()).toBe("3 / 3");
    const prev = wrapper.get(`button[aria-label="${i18n.global.t("popup.prev")}"]`);
    const next = wrapper.get(`button[aria-label="${i18n.global.t("popup.next")}"]`);
    expect(next.attributes("disabled")).toBeDefined();
    await prev.trigger("click");
    expect(showPreview).toHaveBeenCalledWith(1);
    expect(wrapper.find(".attachment-preview-back").exists()).toBe(false);
  });

  it("counts and steps through image cards before file pills while retaining original indices", async () => {
    const previewIndex = ref(1);
    const { wrapper, showPreview } = setup({ previewIndex, attachmentVisualOrder: ref([1, 0, 2]) });
    showPreview.mockImplementation((index: number) => { previewIndex.value = index; });
    const prev = wrapper.get(`button[aria-label="${i18n.global.t("popup.prev")}"]`);
    const next = wrapper.get(`button[aria-label="${i18n.global.t("popup.next")}"]`);
    const count = () => wrapper.get(".attachment-preview-count").text();
    expect(count()).toBe("1 / 3");
    expect(prev.attributes("disabled")).toBeDefined();
    await next.trigger("click");
    expect(count()).toBe("2 / 3");
    await next.trigger("click");
    expect(count()).toBe("3 / 3");
    expect(next.attributes("disabled")).toBeDefined();
    await prev.trigger("click");
    await prev.trigger("click");
    expect(showPreview.mock.calls).toEqual([[0], [2], [0], [1]]);
  });

  it.each(["remote", "remoteReadOnly"])("blocks receiver files in an expanded %s table and preserves other links", async flag => {
    const block = {
      id: "table", kind: "table", title: "Links", text: "",
      html: '<table><tr><td id="section"><a href="/Users/me/file.md">local</a><a href="https://example.com/">web</a><a href="mailto:dev@example.invalid">mail</a><a href="#section">jump</a></td></tr></table>',
    };
    const { wrapper, activateLink } = setup({
      [flag]: ref(true), activeBlock: ref(block), blockMode: ref(true), isInlineBlockPreview: ref(true),
      panelContent: ref({ kind: "inlineBlock", block }),
    });
    const [local, web, mail, jump] = wrapper.findAll(".inline-block-table a");
    const event = mouse("click");
    local.element.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(true);
    expect(openPath).not.toHaveBeenCalled();
    expect(activateLink).not.toHaveBeenCalled();
    await web.trigger("click");
    await mail.trigger("click");
    await jump.trigger("click");
    expect(vi.mocked(openPath).mock.calls).toEqual([["https://example.com/"], ["mailto:dev@example.invalid"]]);
    expect(Element.prototype.scrollIntoView).toHaveBeenCalledOnce();
  });

  it("shows a linked file on its own: no count, no arrows, the same close, open and menu", async () => {
    const { wrapper, stopPreview } = setup({ isLinkedPreview: ref(true) });
    await flushPromises();
    expect(wrapper.find(".attachment-preview-count").exists()).toBe(false);
    expect(wrapper.find(`button[aria-label="${i18n.global.t("popup.prev")}"]`).exists()).toBe(false);
    expect(wrapper.find(`button[aria-label="${i18n.global.t("popup.next")}"]`).exists()).toBe(false);
    expect(wrapper.find(".attachment-preview-open").exists()).toBe(true);
    expect(wrapper.find(`button[aria-label="${i18n.global.t("popup.preview.more")}"]`).exists()).toBe(true);
    await wrapper.get(`button[aria-label="${i18n.global.t("popup.preview.close")}"]`).trigger("click");
    expect(stopPreview).toHaveBeenCalled();
  });

  it("shows a todo on its own: its panel, Back and close, and none of the controls of a file", async () => {
    const { wrapper, stopPreview, goBack } = setup(
      { activeTodoId: ref("todo-1"), previewKey: ref("todo-todo-1"), canGoBack: ref(true), submitWithBareEnter: ref(true) },
      { stubs: { TodoRefPanel: true } },
    );
    await flushPromises();
    const aside = wrapper.get("aside.attachment-preview.todo-ref-view");
    expect(aside.attributes("aria-label")).toBe("Todo");
    expect(wrapper.get(".attachment-preview-name").text()).toBe("Todo");
    const panel = wrapper.getComponent(TodoRefPanel);
    expect(panel.props()).toEqual({ id: "todo-1", submitWithBareEnter: true });
    // Nothing to step through, open, reveal, find or switch to source.
    for (const selector of [".attachment-preview-count", ".attachment-preview-open", ".attachment-preview-find", ".attachment-preview-mode", ".attachment-preview-markdown"]) {
      expect(wrapper.find(selector).exists(), selector).toBe(false);
    }
    expect(wrapper.find(`button[aria-label="${i18n.global.t("popup.preview.more")}"]`).exists()).toBe(false);
    await wrapper.get(".attachment-preview-back").trigger("click");
    expect(goBack).toHaveBeenCalledTimes(1);
    await wrapper.get(`button[aria-label="${i18n.global.t("popup.preview.close")}"]`).trigger("click");
    expect(stopPreview).toHaveBeenCalledTimes(1);
  });

  it("tells the todo panel which project the message was written for", async () => {
    const { wrapper } = setup(
      { activeTodoId: ref("todo-1"), previewKey: ref("todo-todo-1"), ownerProject: ref("/work/app") },
      { stubs: { TodoRefPanel: true } },
    );
    await flushPromises();
    expect(wrapper.getComponent(TodoRefPanel).props("ownerProject")).toBe("/work/app");
  });

  it("shows no Back on a todo that nothing was on show before", async () => {
    const { wrapper } = setup({ activeTodoId: ref("todo-1"), previewKey: ref("todo-todo-1") }, { stubs: { TodoRefPanel: true } });
    await flushPromises();
    expect(wrapper.find(".attachment-preview-back").exists()).toBe(false);
  });

  it("offers Back only while there is somewhere to go back to", async () => {
    const canGoBack = ref(false);
    const { wrapper, goBack } = setup({ isLinkedPreview: ref(true), canGoBack });
    await flushPromises();
    expect(wrapper.find(".attachment-preview-back").exists()).toBe(false);
    canGoBack.value = true;
    await flushPromises();
    const back = wrapper.get(".attachment-preview-back");
    expect(back.text()).toContain(i18n.global.t("popup.preview.back"));
    expect(back.attributes("aria-label")).toBe(i18n.global.t("popup.preview.back"));
    await back.trigger("click");
    expect(goBack).toHaveBeenCalledTimes(1);
  });

  it("opens a link in the previewed Markdown file relative to that file, as a jump inside the panel", async () => {
    const { wrapper, activateLink } = setup();
    await flushPromises();
    const [sibling, notes, abs] = anchors(wrapper);
    const click = mouse("click", { metaKey: true });
    sibling.element.dispatchEvent(click);
    expect(click.defaultPrevented).toBe(true);
    expect(activateLink).toHaveBeenCalledExactlyOnceWith("/project/docs/sibling.md", click, true);
    notes.element.dispatchEvent(mouse("click"));
    // Folding `..` is the backend's job when it registers the path.
    expect(activateLink).toHaveBeenLastCalledWith("/project/docs/../notes/a b.md", expect.any(MouseEvent), true);
    abs.element.dispatchEvent(mouse("click"));
    expect(activateLink).toHaveBeenLastCalledWith("/abs/chart.png", expect.any(MouseEvent), true);
    expect(openPath).not.toHaveBeenCalled();
  });

  it("resolves a link relative to a Windows file, whatever prefix the canonical path carries", async () => {
    const { wrapper, activateLink } = setup({
      previewFile: ref<FileAttachment>({ path: "\\\\?\\C:\\project\\docs\\guide.md", name: "guide.md", size: 1, isImage: false }),
    });
    await flushPromises();
    anchors(wrapper)[0].element.dispatchEvent(mouse("click"));
    // The verbatim prefix does not survive into the base, and the file's own separator style does.
    expect(activateLink).toHaveBeenCalledExactlyOnceWith("C:\\project\\docs\\sibling.md", expect.any(MouseEvent), true);
  });

  it("keeps in-page anchors, web links and dead links as they were", async () => {
    const { wrapper, activateLink } = setup();
    await flushPromises();
    const [, , , top, web, dead] = anchors(wrapper);
    const anchor = mouse("click");
    top.element.dispatchEvent(anchor);
    expect(anchor.defaultPrevented).toBe(true);
    expect(Element.prototype.scrollIntoView).toHaveBeenCalledTimes(1);
    web.element.dispatchEvent(mouse("click"));
    expect(openPath).toHaveBeenCalledExactlyOnceWith("https://example.com/");
    const inert = mouse("click");
    dead.element.dispatchEvent(inert);
    expect(inert.defaultPrevented).toBe(true);
    expect(activateLink).not.toHaveBeenCalled();
  });

  it("does nothing with a link while no file is on show", async () => {
    const { wrapper, activateLink } = setup({ previewFile: ref(null) });
    await flushPromises();
    const click = mouse("click");
    anchors(wrapper)[0].element.dispatchEvent(click);
    expect(click.defaultPrevented).toBe(true);
    expect(activateLink).not.toHaveBeenCalled();
  });

  it("opens the same menu on a right click of a local link, and leaves everything else to the system", async () => {
    const { wrapper, showLinkMenu } = setup();
    await flushPromises();
    const [sibling, , , top, web] = anchors(wrapper);
    const right = mouse("contextmenu");
    sibling.element.dispatchEvent(right);
    expect(right.defaultPrevented).toBe(true);
    expect(showLinkMenu).toHaveBeenCalledExactlyOnceWith("/project/docs/sibling.md");
    for (const other of [top, web]) {
      const event = mouse("contextmenu");
      other.element.dispatchEvent(event);
      expect(event.defaultPrevented).toBe(false);
    }
    const text = mouse("contextmenu");
    wrapper.get(".attachment-preview-markdown h2").element.dispatchEvent(text);
    expect(text.defaultPrevented).toBe(false);
    expect(showLinkMenu).toHaveBeenCalledTimes(1);
  });

  it("renders .html attachments in a sandboxed iframe by default and toggles to raw source", async () => {
    const { wrapper } = setup({
      previewFile: ref<FileAttachment>({ path: "/project/demo.html", name: "demo.html", size: 24, isImage: false }),
      previewName: ref("demo.html"),
      panelContent: ref({ kind: "html", text: "<h1>Live Demo</h1>" }),
    });
    await flushPromises();

    const iframe = wrapper.get("iframe.html-sandbox-frame");
    expect(iframe.attributes("sandbox")).toBe("allow-scripts");
    expect(iframe.attributes("referrerpolicy")).toBe("no-referrer");
    const src = iframe.attributes("src") ?? "";
    expect(src.startsWith("askhuman-html://localhost/")).toBe(true);
    const token = src.slice("askhuman-html://localhost/".length);
    expect(sandboxDocs.get(token)).toContain("<h1>Live Demo</h1>");

    const modeBtn = wrapper.get(".attachment-preview-mode");
    await modeBtn.trigger("click");
    await flushPromises();

    expect(wrapper.find("iframe.html-sandbox-frame").exists()).toBe(false);
    expect(sandboxDocs.has(token)).toBe(false);
    expect(wrapper.get(".attachment-preview-text").text()).toBe("<h1>Live Demo</h1>");
    await ensureCodeHighlightReady();
    expect(wrapper.find(".ah-src-code .ah-hl").exists()).toBe(true);
    expect(wrapper.find(".ah-src-code h1").exists()).toBe(false);

    wrapper.unmount();
  });

  it("highlights raw Markdown and keeps Wrap confined to source mode", async () => {
    const { wrapper } = setup({
      previewName: ref("README"),
      panelContent: ref({ kind: "markdown", text: "# Title", html: "<h1>Title</h1>" }),
    });
    expect(wrapper.find(".attachment-preview-wrap").exists()).toBe(false);
    await wrapper.get(".attachment-preview-mode").trigger("click");
    await ensureCodeHighlightReady();
    expect(wrapper.get(".ah-src-code").text()).toBe("# Title");
    expect(wrapper.find(".ah-src-code .ah-hl").exists()).toBe(true);
    await wrapper.get(".attachment-preview-wrap").trigger("click");
    await wrapper.get(".attachment-preview-mode").trigger("click");
    expect(wrapper.find(".attachment-preview-wrap").exists()).toBe(false);
    await wrapper.get(".attachment-preview-mode").trigger("click");
    expect(wrapper.get(".ah-src-root").classes()).toContain("is-wrapped");
  });

  it("retains the toolbar Wrap setting independently for each file", async () => {
    const states = ref([newReadingState(), newReadingState()]);
    const previewIndex = ref(0);
    const { wrapper } = setup({
      previewIndex, previewKey: computed(() => String(previewIndex.value)),
      previewName: ref("example.txt"), panelContent: ref({ kind: "text", text: "Example" }),
      panelReadingState: computed(() => states.value[previewIndex.value]),
    });
    const toggle = () => wrapper.get(".attachment-preview-actions .attachment-preview-wrap");
    expect(toggle().attributes("aria-pressed")).toBe("false");
    await toggle().trigger("click");
    expect(toggle().attributes("aria-pressed")).toBe("true");
    expect(wrapper.get(".ah-src-root").classes()).toContain("is-wrapped");
    previewIndex.value = 1;
    await nextTick();
    expect(toggle().attributes("aria-pressed")).toBe("false");
    expect(wrapper.get(".ah-src-root").classes()).not.toContain("is-wrapped");
    previewIndex.value = 0;
    await nextTick();
    expect(toggle().attributes("aria-pressed")).toBe("true");
    expect(wrapper.get(".ah-src-root").classes()).toContain("is-wrapped");
  });

  // The expanded view of an automatic preview is the page the message shows, larger; a manual preview and an attached
  // file are pages drawn the way they were written (docs/specs/html-annotations.md H13, H14).
  describe("the look of an HTML page in the panel", () => {
    const lastDocument = () => [...sandboxDocs.values()].pop() ?? "";
    const expanded = (htmlPreview?: "auto" | "manual") => {
      const block = { id: "h", kind: "html", title: "Preview", text: "<p>x</p>", ...(htmlPreview ? { htmlPreview } : {}) };
      return setup({ activeBlock: ref(block), isInlineBlockPreview: ref(true), panelContent: ref({ kind: "inlineBlock", block }) });
    };

    it("keeps an automatic preview in the app's colours when it is expanded", async () => {
      const { wrapper } = expanded("auto");
      await flushPromises();
      const doc = lastDocument();
      expect(doc).toContain('<meta name="color-scheme"');
      expect(doc).toContain("color: var(--foreground)");
      expect(doc).not.toContain("ah-html-canvas");
      expect(wrapper.get("iframe.html-sandbox-frame").classes()).toContain("is-seamless");
    });

    it("draws a manual preview, a block that does not say, and an attached file as they were written", async () => {
      for (const setupPanel of [
        () => expanded("manual"),
        () => expanded(),
        () => setup({
          previewFile: ref<FileAttachment>({ path: "/project/demo.html", name: "demo.html", size: 24, isImage: false }),
          previewName: ref("demo.html"),
          panelContent: ref({ kind: "html", text: "<p>x</p>" }),
        }),
      ]) {
        const { wrapper } = setupPanel();
        await flushPromises();
        const doc = lastDocument();
        expect(doc).not.toContain('<meta name="color-scheme"');
        expect(doc).not.toContain("color: var(--foreground)");
        expect(doc).toContain("ah-html-canvas");
        expect(wrapper.get("iframe.html-sandbox-frame").classes()).not.toContain("is-seamless");
        wrapper.unmount();
      }
    });
  });

  describe("find inside a rendered HTML preview", () => {
    const htmlFile = (extra: Record<string, unknown> = {}) => ({
      previewFile: ref<FileAttachment>({ path: "/project/demo.html", name: "demo.html", size: 24, isImage: false }),
      previewName: ref("demo.html"),
      panelContent: ref({ kind: "html", text: "<h1>Live Demo</h1>" }),
      ...extra,
    });
    const registeredDocument = () => {
      const docs = [...sandboxDocs.values()];
      return docs[docs.length - 1] ?? "";
    };
    // The key goes in as the window's primary modifier: Command on a Mac, Control elsewhere.
    const primary = desktopPlatform === "mac" ? { metaKey: true } : { ctrlKey: true };
    function sayFromFrame(wrapper: ReturnType<typeof setup>["wrapper"], data: Record<string, unknown>) {
      const nonce = /initAskHumanHtmlFind\(\{ nonce: "([^"]+)"/.exec(registeredDocument())?.[1];
      expect(nonce).toBeTruthy();
      const event = new MessageEvent("message", { data: { nonce, ...data } });
      Object.defineProperty(event, "source", { value: (wrapper.get("iframe").element as HTMLIFrameElement).contentWindow });
      window.dispatchEvent(event);
    }
    const key = (name: string, extra: Record<string, unknown> = {}) =>
      ({ type: "ah-html-find-key", key: name, metaKey: false, ctrlKey: false, shiftKey: false, altKey: false, ...extra });

    it("offers the find button and loads the search runtime into the sandbox", async () => {
      const { wrapper, context } = setup(htmlFile({ findSupported: true }));
      await flushPromises();
      expect(registeredDocument()).toContain("data-ah-sandbox-find");
      await wrapper.get(".attachment-preview-find").trigger("click");
      expect(context.openFind).toHaveBeenCalledExactlyOnceWith(true, "attachment");
    });

    it("keeps the button and the runtime out of a window that cannot search", async () => {
      const { wrapper } = setup(htmlFile({ findSupported: false }));
      await flushPromises();
      expect(wrapper.find(".attachment-preview-find").exists()).toBe(false);
      expect(registeredDocument()).not.toContain("data-ah-sandbox-find");
    });

    it("no longer hides the button for the preview, only for a diagram or the reply image", async () => {
      const diagram = setup({
        findSupported: true,
        activeBlock: ref({ id: "m", kind: "mermaid", title: "d", text: "graph TD" }),
        isInlineBlockPreview: ref(true),
        panelContent: ref({ kind: "inlineBlock", block: { id: "m", kind: "mermaid", title: "d", text: "graph TD" } }),
      });
      await flushPromises();
      expect(diagram.wrapper.find(".attachment-preview-find").exists()).toBe(false);
      diagram.wrapper.unmount();

      const block = { id: "h", kind: "html", title: "Preview", text: "<p>x</p>" };
      const inline = setup({
        findSupported: true, activeBlock: ref(block), isInlineBlockPreview: ref(true),
        panelContent: ref({ kind: "inlineBlock", block }),
      });
      await flushPromises();
      expect(inline.wrapper.find(".attachment-preview-find").exists()).toBe(true);
      expect(registeredDocument()).toContain("data-ah-sandbox-find");
    });

    it("opens the attachment find when the shortcut is typed inside the preview", async () => {
      const { wrapper, context } = setup(htmlFile({ findSupported: true }));
      await flushPromises();
      sayFromFrame(wrapper, key("f", primary));
      expect(context.openFind).toHaveBeenCalledExactlyOnceWith(true, "attachment");

      // Another modifier, Alt or Shift is not the find shortcut.
      const other = desktopPlatform === "mac" ? { ctrlKey: true } : { metaKey: true };
      sayFromFrame(wrapper, key("f", other));
      sayFromFrame(wrapper, key("f", { ...primary, altKey: true }));
      sayFromFrame(wrapper, key("f", { ...primary, shiftKey: true }));
      expect(context.openFind).toHaveBeenCalledTimes(1);
    });

    it("steps and closes the attachment find from inside the preview only while it is open", async () => {
      const find = { goFind: vi.fn(async () => {}), closeFind: vi.fn() };
      const findActive = ref(false);
      const { wrapper } = setup(htmlFile({ findSupported: true, findActive, findScope: ref("attachment") }), {
        props: { find }, stubs: { FindBar: true },
      });
      await flushPromises();
      sayFromFrame(wrapper, key("g", primary));
      sayFromFrame(wrapper, key("Escape"));
      expect(find.goFind).not.toHaveBeenCalled();
      expect(find.closeFind).not.toHaveBeenCalled();

      findActive.value = true;
      sayFromFrame(wrapper, key("g", primary));
      sayFromFrame(wrapper, key("g", { ...primary, shiftKey: true }));
      sayFromFrame(wrapper, key("Escape"));
      expect(find.goFind.mock.calls).toEqual([[1], [-1]]);
      expect(find.closeFind).toHaveBeenCalledTimes(1);
    });

    it("leaves the keys alone while a dialog or the question's own find has the window", async () => {
      const find = { goFind: vi.fn(async () => {}), closeFind: vi.fn() };
      const blocked = ref(true);
      const scope = ref("attachment");
      const { wrapper, context } = setup(htmlFile({
        findSupported: true, findActive: ref(true), findScope: scope, nativePreviewBlocked: blocked,
      }), { props: { find }, stubs: { FindBar: true } });
      await flushPromises();
      sayFromFrame(wrapper, key("f", primary));
      sayFromFrame(wrapper, key("g", primary));
      sayFromFrame(wrapper, key("Escape"));
      expect(context.openFind).not.toHaveBeenCalled();
      expect(find.goFind).not.toHaveBeenCalled();
      expect(find.closeFind).not.toHaveBeenCalled();

      blocked.value = false;
      scope.value = "question";
      sayFromFrame(wrapper, key("g", primary));
      sayFromFrame(wrapper, key("Escape"));
      expect(find.goFind).not.toHaveBeenCalled();
      expect(find.closeFind).not.toHaveBeenCalled();
    });

    it("ignores shortcut messages that do not come from its frame or carry its nonce", async () => {
      const { wrapper, context } = setup(htmlFile({ findSupported: true }));
      await flushPromises();
      const forged = new MessageEvent("message", { data: { nonce: "forged", ...key("f", primary) } });
      Object.defineProperty(forged, "source", { value: (wrapper.get("iframe").element as HTMLIFrameElement).contentWindow });
      window.dispatchEvent(forged);
      const stranger = new MessageEvent("message", { data: { nonce: /nonce: "([^"]+)"/.exec(registeredDocument())?.[1], ...key("f", primary) } });
      Object.defineProperty(stranger, "source", { value: window });
      window.dispatchEvent(stranger);
      expect(context.openFind).not.toHaveBeenCalled();
    });
  });

  it("virtualizes degraded source and searches through line 30,000 without a mode toggle", async () => {
    const source = Array.from({ length: 30_000 }, (_, line) => `line ${line}`).join("\n");
    let adapter!: AttachmentFindAdapter;
    const { wrapper } = setup({
      previewFile: ref<FileAttachment>({ path: "/project/big.md", name: "big.md", size: source.length, isImage: false }),
      previewName: ref("big.md"),
      panelContent: ref({ kind: "text", text: source, degraded: true }),
      findActive: ref(true), registerAttachmentFind: (value: AttachmentFindAdapter) => { adapter = value; },
    });
    await flushPromises();

    expect(wrapper.get('[data-testid="attachment-degraded-notice"]').text()).toBe(i18n.global.t("popup.preview.degraded"));
    expect(wrapper.findAll(".ah-src-row").length).toBeLessThan(400);
    expect(wrapper.find('.ah-src-row[data-line="30000"]').exists()).toBe(false);
    expect(wrapper.find(".attachment-preview-mode").exists()).toBe(false);
    adapter.search("line ", false, true);
    await flushPromises();
    expect(adapter.state.value).toEqual({ total: 30_000, current: 0, status: "ready" });
    await adapter.go(-1);
    expect(adapter.state.value.current).toBe(29_999);
    expect(wrapper.get('.ah-src-row[data-line="30000"] .popup-find-hit-current').text()).toBe("line");
    expect(wrapper.findAll(".ah-src-row").length).toBeLessThan(400);
    adapter.refresh();
    await flushPromises();
    expect(adapter.state.value.current).toBe(29_999);
    adapter.clear();
    await nextTick();
    expect(wrapper.find(".popup-find-hit").exists()).toBe(false);
  });

  it("shows ordinary plain text without the degraded notice", async () => {
    const { wrapper } = setup({
      previewFile: ref<FileAttachment>({ path: "/project/run.log", name: "run.log", size: 5, isImage: false }),
      previewName: ref("run.log"),
      panelContent: ref({ kind: "text", text: "hello" }),
    });
    await flushPromises();

    expect(wrapper.get(".attachment-preview-text").text()).toBe("hello");
    expect(wrapper.find('[data-testid="attachment-degraded-notice"]').exists()).toBe(false);
  });

  it("opens a relocated raw note from rendered Markdown, then saves a selection beyond the first chunk", async () => {
    const attachmentAnnotations = useAttachmentAnnotations({ enabled: ref(true) });
    const target = { kind: "attachment" as const, path: guide.path, index: 2 };
    const note = attachmentAnnotations.addTextNote({ target, viewMode: "raw", quote: "passage", note: "saved" })!;
    attachmentAnnotations.addTextNote({ target, viewMode: "raw", quote: "missing", note: "orphan" });
    const text = "line\r\n".repeat(1_000) + "passage\r\nmore\r\ntext";
    let adapter!: AttachmentFindAdapter;
    const { wrapper } = setup({
      attachmentAnnotations, panelContent: ref({ kind: "markdown", text, html: "<p>Preview</p>" }),
      registerAttachmentFind: (value: AttachmentFindAdapter) => { adapter = value; },
    });
    attachmentAnnotations.locateTextNote(note.id);
    await flushPromises();
    expect(attachmentAnnotations.pendingLocate.value).toBeNull();
    expect(attachmentAnnotations.textNotes.value[0]).toMatchObject({ anchored: true, start: 6000, end: 6007 });
    expect(attachmentAnnotations.textNotes.value[1].anchored).toBe(false);
    expect(wrapper.get('.ah-src-row[data-line="1001"] .an-flash').text()).toBe("passage");
    const range = document.createRange();
    range.setStart(wrapper.get('.ah-src-row[data-line="1002"] .ah-src-code').element, 0);
    const last = wrapper.get('.ah-src-row[data-line="1003"] .ah-src-code').element;
    range.setEnd(last, last.childNodes.length);
    const rect = new DOMRect(45, 50, 30, 21);
    Object.assign(range, { getClientRects: () => [rect], getBoundingClientRect: () => rect });
    const selection = window.getSelection()!;
    selection.removeAllRanges();
    selection.addRange(range);
    expect(adapter.selection()).toBe("more\r\ntext");
    await wrapper.get(".attachment-preview-body").trigger("mouseup");
    await wrapper.get(".doc-an-fab").trigger("click");
    expect(wrapper.findAll(".an-draft").map(mark => mark.text()).join("")).toBe("moretext");
    await wrapper.get(".doc-an-editor-input").setValue("new note");
    await wrapper.get(".doc-an-btn-primary").trigger("click");
    expect(attachmentAnnotations.textNotes.value[2]).toMatchObject({
      start: 6009, end: 6019, lineStart: 1002, lineEnd: 1003, quote: "more text", note: "new note", viewMode: "raw",
    });
    expect(wrapper.find(".an-draft").exists()).toBe(false);
  });

  it("clears imageFailed when panelContent reloads under the same previewKey", async () => {
    const panelContent = shallowRef<Record<string, unknown> | null>({
      kind: "image",
      url: "askhuman-image://localhost/token-1",
      width: 40,
      height: 30,
    });
    const { wrapper } = setup({
      previewFile: ref<FileAttachment>({ path: "remote:mac-a:a1", name: "shot.png", size: 120, isImage: true }),
      previewName: ref("shot.png"),
      previewKey: ref("question-0"),
      panelContent,
    });
    await flushPromises();

    await wrapper.get("img").trigger("error");
    await flushPromises();
    expect(wrapper.get(".attachment-preview-status").text()).toContain(i18n.global.t("popup.preview.imageFailed"));

    panelContent.value = null;
    await flushPromises();
    panelContent.value = {
      kind: "image",
      url: "askhuman-image://localhost/token-1",
      width: 40,
      height: 30,
    };
    await flushPromises();
    expect(wrapper.get("img").attributes("src")).toBe("askhuman-image://localhost/token-1");
  });

  it("skips rendering a Mermaid diagram if the panel unmounts before the adapter finishes loading", async () => {
    let resolveAdapter!: (adapter: { renderMermaid: typeof mermaid.renderMermaid }) => void;
    mermaid.loadMermaidAdapter.mockImplementationOnce(
      () => new Promise((resolve) => { resolveAdapter = resolve; }),
    );
    const { wrapper } = setup({
      activeBlock: ref({ id: "m", kind: "mermaid", title: "d", text: "graph TD" }),
      isInlineBlockPreview: ref(true),
      panelContent: ref({ kind: "inlineBlock", block: { id: "m", kind: "mermaid", title: "d", text: "graph TD" } }),
    });
    wrapper.unmount();
    resolveAdapter({ renderMermaid: mermaid.renderMermaid });
    await flushPromises();
    expect(mermaid.renderMermaid).not.toHaveBeenCalled();
  });
});

describe("AttachmentPreviewPanel: the file name as the attachment picker", () => {
  const list = [
    { name: "plan.pdf", size: "1.2 MB", missing: false, notes: 0 },
    { name: "design.png", size: "88 KB", thumb: "asset://localhost/design", missing: false, notes: 2 },
    { name: "guide.md", size: "120 B", missing: false, notes: 0 },
    { name: "gone.txt", size: "0 B", missing: true, notes: 0 },
  ];
  const several = () => ({ previewList: ref(list), previewCount: ref(list.length) });
  const picker = (wrapper: ReturnType<typeof setup>["wrapper"]) => wrapper.find<HTMLButtonElement>(".attachment-preview-picker");
  const menu = () => document.body.querySelector(".attachment-picker");
  const entries = () => [...document.body.querySelectorAll<HTMLButtonElement>(".attachment-picker [role=menuitemradio]")];
  beforeEach(() => { i18n.global.locale.value = "en"; });
  afterEach(() => { document.body.querySelectorAll(".inbox-row-menu").forEach(node => node.remove()); });

  it("lists the attachments under the name, marks the one on show, and shows another on a pick", async () => {
    const { wrapper, showPreview } = setup(several(), { persistent: true });
    await flushPromises();
    expect(picker(wrapper).attributes("aria-expanded")).toBe("false");
    await picker(wrapper).trigger("click");
    await flushPromises();
    expect(menu()).not.toBeNull();
    expect(picker(wrapper).attributes("aria-expanded")).toBe("true");
    expect(entries().map(item => item.querySelector(".att-name")?.textContent)).toEqual(["plan.pdf", "design.png", "guide.md", "gone.txt"]);
    // The file on show (index 2) is checked and holds the focus; the thumbnail, the notes badge and the missing file show.
    expect(entries().map(item => item.getAttribute("aria-checked"))).toEqual(["false", "false", "true", "false"]);
    expect(document.activeElement).toBe(entries()[2]);
    expect(entries()[1].querySelector("img")?.getAttribute("src")).toBe("asset://localhost/design");
    expect(entries()[1].querySelector(".att-notes")?.textContent).toBe("2");
    expect(entries()[3].classList.contains("missing")).toBe(true);
    expect(entries()[3].querySelector("small")?.textContent).toBe(i18n.global.t("popup.preview.missing"));
    expect(entries()[0].querySelector("small")?.textContent).toBe("1.2 MB");

    entries()[0].click();
    await flushPromises();
    expect(showPreview).toHaveBeenCalledWith(0);
    expect(menu()).toBeNull();
    // The focus goes back to the name, so the keyboard can pick again.
    expect(document.activeElement).toBe(picker(wrapper).element);
  });

  it("orders the picker by visual position and picks by original index", async () => {
    const { wrapper, showPreview } = setup({ ...several(), attachmentVisualOrder: ref([1, 0, 2, 3]) }, { persistent: true });
    await picker(wrapper).trigger("click");
    await flushPromises();
    expect(entries().map(item => item.dataset.attachmentIndex)).toEqual(["1", "0", "2", "3"]);
    entries()[0].click();
    expect(showPreview).toHaveBeenCalledWith(1);
  });

  it("opens with the down arrow, and closes on Esc without leaving the preview", async () => {
    const { wrapper, stopPreview } = setup(several(), { persistent: true });
    await flushPromises();
    picker(wrapper).element.focus();
    await picker(wrapper).trigger("keydown", { key: "ArrowDown" });
    await flushPromises();
    expect(menu()).not.toBeNull();
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await flushPromises();
    expect(menu()).toBeNull();
    expect(stopPreview).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(picker(wrapper).element);
  });

  it("is only a name where there is nothing to pick: one file, a linked file, a reply image, a block, a window without the list", async () => {
    const plain = async (overrides: Record<string, unknown>, persistent = true) => {
      const { wrapper } = setup(overrides, { persistent });
      await flushPromises();
      const found = picker(wrapper).exists();
      wrapper.unmount();
      return found;
    };
    expect(await plain(several())).toBe(true);
    expect(await plain({ ...several(), previewList: ref(list.slice(0, 1)), previewCount: ref(1) })).toBe(false);
    expect(await plain({ ...several(), isLinkedPreview: ref(true) })).toBe(false);
    expect(await plain({ ...several(), isReplyPreview: ref(true) })).toBe(false);
    expect(await plain({ ...several(), isInlineBlockPreview: ref(true) })).toBe(false);
    expect(await plain({ previewCount: ref(list.length) })).toBe(false);
    // Outside the persistent window the answer's own list is not behind a scrim, and the name stays a name.
    expect(await plain(several(), false)).toBe(false);
  });

  it("closes when there is no longer anything to pick", async () => {
    const previewList = ref(list);
    const { wrapper } = setup({ previewList, previewCount: ref(list.length) }, { persistent: true });
    await flushPromises();
    await picker(wrapper).trigger("click");
    await flushPromises();
    expect(menu()).not.toBeNull();
    previewList.value = list.slice(0, 1);
    await flushPromises();
    expect(menu()).toBeNull();
    expect(picker(wrapper).exists()).toBe(false);
  });

  it("tells a native view to step aside while the list is open or the drawer moves", async () => {
    const { wrapper } = setup(several(), { persistent: true, props: { moving: false } });
    await flushPromises();
    expect(native.deps?.blocked.value).toBe(false);
    await picker(wrapper).trigger("click");
    await flushPromises();
    expect(native.deps?.blocked.value).toBe(true);
    entries()[0].click();
    await flushPromises();
    expect(native.deps?.blocked.value).toBe(false);
    await wrapper.setProps({ moving: true });
    expect(native.deps?.blocked.value).toBe(true);
    await wrapper.setProps({ moving: false });
    expect(native.deps?.blocked.value).toBe(false);
  });

  it("hands the native view its own element, whose rounded corner clips it", async () => {
    const { wrapper } = setup();
    await flushPromises();
    expect(native.deps?.corner?.value).toBe(wrapper.get("aside.attachment-preview").element);
  });
});

describe("AttachmentPreviewPanel remote download & drag actions", () => {
  it("passes the remote Markdown owner and parent index through to the document image", async () => {
    const visitRemoteDocumentImage = vi.fn();
    const { wrapper } = setup({
      remote: ref(true), visitRemoteDocumentImage,
      panelContent: shallowRef({ kind: "markdown", text: "", html: '<img data-md-image="chart.jpg">' }),
    });
    await flushPromises();
    expect(popupRemoteDocumentImage).toHaveBeenCalledWith("a", 2, expect.any(String));
    await wrapper.get(".markdown-remote-figure").trigger("click");
    expect(visitRemoteDocumentImage).toHaveBeenCalledWith(5, { path: "img", name: "chart.jpg", size: 30, isImage: true });
  });

  it("shows Download primary button, more menu, and saved reveal notice for remote attachments", async () => {
    const downloadRemoteAttachment = vi.fn(async () => {});
    const revealRemoteSaved = vi.fn(async () => {});
    const showPreviewMenu = vi.fn();
    const { wrapper } = setup({
      remote: ref(true),
      previewIndex: ref(0),
      downloadRemoteAttachment,
      revealRemoteSaved,
      showPreviewMenu,
      remoteSaved: shallowRef({ 0: { path: "/Users/me/Downloads/guide.md", fileName: "guide.md" } }),
      remoteSavedBannerIndex: ref(0),
    });
    await flushPromises();
    const dlBtn = wrapper.get(".attachment-preview-open");
    expect(dlBtn.text()).toBe(i18n.global.t("popup.preview.download"));
    await dlBtn.trigger("click");
    expect(downloadRemoteAttachment).toHaveBeenCalledTimes(1);

    await wrapper.get(`[aria-label="${i18n.global.t("popup.preview.more")}"]`).trigger("click");
    expect(showPreviewMenu).toHaveBeenCalledTimes(1);

    const notice = wrapper.get(".attachment-preview-saved-notice");
    expect(notice.text()).toContain("guide.md");
    await notice.get("button").trigger("click");
    expect(revealRemoteSaved).toHaveBeenCalledTimes(1);
  });

  it("shows Download and Save As on unpreviewable remote files, and hides them when tooLarge", async () => {
    const downloadRemoteAttachment = vi.fn(async () => {});
    const saveRemoteAttachmentAs = vi.fn(async () => {});
    const unsupported = setup({
      remote: ref(true),
      previewIndex: ref(0),
      panelContent: shallowRef({ kind: "unavailable", reason: "unsupported" }),
      downloadRemoteAttachment,
      saveRemoteAttachmentAs,
    });
    await flushPromises();
    const buttons = unsupported.wrapper.findAll(".attachment-preview-file-actions button");
    expect(buttons.map((b) => b.text())).toEqual([
      i18n.global.t("popup.preview.download"),
      i18n.global.t("popup.preview.saveAs"),
    ]);
    await buttons[0].trigger("click");
    await buttons[1].trigger("click");
    expect(downloadRemoteAttachment).toHaveBeenCalledTimes(1);
    expect(saveRemoteAttachmentAs).toHaveBeenCalledTimes(1);
    unsupported.wrapper.unmount();

    const tooLarge = setup({
      remote: ref(true),
      previewIndex: ref(0),
      panelContent: shallowRef({ kind: "unavailable", reason: "tooLarge" }),
    });
    await flushPromises();
    expect(tooLarge.wrapper.find(".attachment-preview-open").exists()).toBe(false);
    expect(tooLarge.wrapper.find(".attachment-preview-file-actions").exists()).toBe(false);
    expect(tooLarge.wrapper.get(".attachment-preview-status").text()).toContain("10 MB");
  });

  it("enables dragging remote images from the image preview once materialized locally", async () => {
    const prevRO = globalThis.ResizeObserver;
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
    try {
      const onAttachmentDragStart = vi.fn();
      const { wrapper } = setup({
        remote: ref(true),
        previewIndex: ref(0),
        remoteReadyPaths: shallowRef({ 0: "/tmp/askhuman-remote-exports/h0/chart.png" }),
        panelContent: shallowRef({ kind: "image", url: "askhuman-image://localhost/t", width: 200, height: 100 }),
        onAttachmentDragStart,
      });
      await flushPromises();
      const img = wrapper.get("img");
      expect(img.attributes("draggable")).toBe("true");
      await img.trigger("dragstart");
      expect(onAttachmentDragStart).toHaveBeenCalledTimes(1);
    } finally {
      globalThis.ResizeObserver = prevRO;
    }
  });

  it("keeps live reply images action-free, while historical reply images with replyPreviewFileActions support open, menu, and drag", async () => {
    const prevRO = globalThis.ResizeObserver;
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
    try {
      // Live unsent base64 reply image: no file actions and non-draggable.
      const live = setup({
        isReplyPreview: ref(true),
        previewFile: ref(null),
        previewName: ref("unsent.png"),
        panelContent: shallowRef({ kind: "image", url: "data:image/png;base64,AA==", width: 100, height: 100 }),
      });
      await flushPromises();
      expect(live.wrapper.find(".attachment-preview-open").exists()).toBe(false);
      expect(live.wrapper.find(`button[aria-label="${i18n.global.t("popup.preview.more")}"]`).exists()).toBe(false);
      expect(live.wrapper.get("img").attributes("draggable")).toBe("false");
      live.wrapper.unmount();

      // Recorded historical reply image: exposes open, ⋯ menu, and drag-out via replyPreviewFileActions.
      const open = vi.fn();
      const showMenu = vi.fn();
      const reveal = vi.fn();
      const onDragStart = vi.fn();
      const historical = setup({
        isReplyPreview: ref(true),
        previewFile: ref(null),
        previewName: ref("recorded.png"),
        panelContent: shallowRef({ kind: "image", url: "askhuman-image://localhost/recorded", width: 100, height: 100 }),
        replyPreviewFileActions: {
          available: ref(true),
          open,
          showMenu,
          reveal,
          onDragStart,
        },
      });
      await flushPromises();
      await historical.wrapper.get(".attachment-preview-open").trigger("click");
      expect(open).toHaveBeenCalledTimes(1);
      await historical.wrapper.get(`button[aria-label="${i18n.global.t("popup.preview.more")}"]`).trigger("click");
      expect(showMenu).toHaveBeenCalledTimes(1);
      const img = historical.wrapper.get("img");
      expect(img.attributes("draggable")).toBe("true");
      await img.trigger("dragstart");
      expect(onDragStart).toHaveBeenCalledTimes(1);
      await img.trigger("contextmenu");
      expect(showMenu).toHaveBeenCalledTimes(2);
      historical.wrapper.unmount();
    } finally {
      globalThis.ResizeObserver = prevRO;
    }
  });

  it("styles attachment preview scrollbars as slim translucent pills with dark/light color-scheme", async () => {
    const fsModule = "node:fs";
    const { readFileSync } = (await import(/* @vite-ignore */ fsModule)) as {
      readFileSync(path: string, encoding: "utf8"): string;
    };
    const popupCss = readFileSync("src/views/popup/popup.css", "utf8");
    const tokensCss = readFileSync("src/styles/tokens.css", "utf8");
    expect(popupCss).toMatch(/\.attachment-preview-body::-webkit-scrollbar,\s*\.attachment-image-viewport::-webkit-scrollbar\s*\{[^}]*width:\s*11px;[^}]*height:\s*11px;/);
    expect(popupCss).toMatch(/\.attachment-preview-body::-webkit-scrollbar-thumb,\s*\.attachment-image-viewport::-webkit-scrollbar-thumb\s*\{[^}]*border:\s*3px solid transparent;[^}]*var\(--text-primary\)/);
    expect(tokensCss).toMatch(/\.theme-dark\s*\{[^}]*color-scheme:\s*dark;/);
    expect(tokensCss).toMatch(/:root:not\(\.theme-light\)\s*\{[^}]*color-scheme:\s*dark;/);
  });
});
