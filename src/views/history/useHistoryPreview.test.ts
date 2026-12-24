import { defineComponent, h, ref, shallowRef, type Ref } from "vue";
import { mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HistoryEntry } from "../../lib/types";
import type { AttachmentFindAdapter } from "../popup/attachmentFind";

const mocks = vi.hoisted(() => ({
  content: { kind: "text", text: "hello" } as Record<string, unknown>,
  invoke: vi.fn(),
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
  closeWindow: vi.fn(async () => {}),
  link: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: mocks.invoke,
  convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    mocks.listeners.set(name, handler);
    return () => { mocks.listeners.delete(name); };
  }),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({ getCurrentWebviewWindow: () => ({ close: mocks.closeWindow }) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn(async () => {}) }));
vi.mock("../../lib/ipc", () => ({
  fileIconDataUrl: vi.fn(async () => ""),
  attachmentsExist: vi.fn(async (paths: string[]) => paths.map(() => true)),
  openPath: vi.fn(async () => {}),
  readImageDataUrl: vi.fn(async () => ""),
  showAttachmentMenu: vi.fn(async () => {}),
  popupPreviewLink: mocks.link,
  popupRemoteAttachmentStates: vi.fn(),
  localImageCreateScope: vi.fn(async () => "scope"),
  localImagePrepare: vi.fn(async (_scope: string, path: string) => ({ token: path, width: 10, height: 10 })),
  localImageReleaseAsset: vi.fn(async () => {}),
  localImageReleaseScope: vi.fn(async () => {}),
}));
import { attachmentsExist, localImagePrepare, localImageReleaseScope, openPath, popupRemoteAttachmentStates } from "../../lib/ipc";
import { desktopPlatform } from "../../lib/platform";
import { useHistoryPreview, type HistoryPreview } from "./useHistoryPreview";

function entryOf(id: string, files: string[] = [], replyImages: string[][] = []): HistoryEntry {
  return {
    id, timestampMs: 1, project: "", source: "", channel: "popup", action: "send", isMarkdown: false,
    message: { text: "", files: files.map(path => ({ path, name: path.split("/").pop()!, size: 1, isImage: false })) },
    questions: replyImages.map(() => ({ message: "question", predefinedOptions: [] })),
    answers: replyImages.map(images => ({ selectedOptions: [], userInput: null, images, files: [] })),
  };
}

// jsdom has no CSS.escape; the segment ids here are plain identifiers, so a minimal escape suffices.
if (typeof globalThis.CSS === "undefined") {
  (globalThis as unknown as { CSS: { escape: (s: string) => string } }).CSS = {
    escape: (s: string) => s.replace(/[^a-zA-Z0-9_-]/g, c => `\\${c}`),
  };
}

let wrappers: VueWrapper[] = [];
function host(entry: Ref<HistoryEntry | null>, blocked = ref(false), contentRef: Ref<HTMLElement | null> = ref(null)) {
  let preview!: HistoryPreview;
  const wrapper = mount(defineComponent({
    setup() { preview = useHistoryPreview({ entry, blocked, contentRef }); return () => h("div"); },
  }), { attachTo: document.body });
  wrappers.push(wrapper);
  return { preview, wrapper };
}
async function settle() { for (let i = 0; i < 40; i++) await Promise.resolve(); }
function layoutCalls(requestId?: string) {
  return mocks.invoke.mock.calls.filter(([command, args]) =>
    command === "popup_preview_layout" && (requestId === undefined || args.requestId === requestId));
}
const last = <T,>(items: T[]) => items[items.length - 1];
function press(key: string) {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
  window.dispatchEvent(event);
  return event;
}

describe("history attachment preview controller", () => {
  beforeEach(() => {
    vi.clearAllMocks(); mocks.listeners.clear(); document.body.replaceChildren();
    mocks.content = { kind: "text", text: "hello" };
    // The backend registers a linked file after the entry's own attachments, here always as the third file.
    mocks.link.mockImplementation(async (_owner: string, path: string) =>
      ({ kind: "file", index: 2, file: { path, name: path.split("/").pop()!, size: 1, isImage: false } }));
    mocks.invoke.mockImplementation(async (command: string, args: Record<string, unknown>) => {
      if (command === "popup_preview_prepare" || command === "popup_preview_layout") {
        return { revision: args.version, side: args.open ? "right" : "closed", mainWidth: 600, mainHeight: 620 };
      }
      if (command === "popup_preview_read") {
        return { requestId: args.requestId, index: args.index, generation: args.generation, content: mocks.content };
      }
      return undefined;
    });
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => { callback(0); return 1; });
    vi.stubGlobal("Image", class {
      onload: (() => void) | null = null;
      onerror: (() => void) | null = null;
      naturalWidth = 40;
      naturalHeight = 30;
      set src(value: string) { if (value) queueMicrotask(() => this.onload?.()); }
    });
  });
  afterEach(() => { for (const wrapper of wrappers) wrapper.unmount(); wrappers = []; });

  it("previews the entry on screen under a history owner id and reads its files by that id", async () => {
    const { preview } = host(ref(entryOf("a", ["/tmp/a.md", "/tmp/b.md"])));
    expect(preview.ownerId.value).toBe("history:a");
    preview.attach.selectFile(1); await settle();
    expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_prepare", expect.objectContaining({ requestId: "history:a", open: true }));
    expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_layout", expect.objectContaining({ requestId: "history:a", open: true }));
    expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_read", expect.objectContaining({ requestId: "history:a", index: 1 }));
    expect(preview.attach.previewLayout.value.side).toBe("right");
    expect(preview.attach.previewFile.value?.path).toBe("/tmp/b.md");
  });

  it("takes layouts from the History window's own event, never the popup's", async () => {
    host(ref(null)); await settle();
    expect(mocks.listeners.has("history-preview-layout")).toBe(true);
    expect(mocks.listeners.has("popup-preview-layout")).toBe(false);
    expect(mocks.listeners.has("popup-preview-native-key")).toBe(true);
  });

  it("hands the panel an owner-bound context with the window's find, not yet open", () => {
    const { preview } = host(ref(entryOf("a", ["/tmp/a.md"])));
    expect(preview.panel.ownerId.value).toBe("history:a");
    expect(preview.panel.findSupported).toBe(true);
    expect(preview.panel.findActive).toBe(preview.find.findActive);
    expect(preview.panel.findScope).toBe(preview.find.findScope);
    expect(preview.panel.findActive.value).toBe(false);
    expect(preview.panel.popupActive.value).toBe(true);
  });

  it("closes the local split on a remote entry without probing files or live remote state", async () => {
    const entry = shallowRef(entryOf("local", ["/tmp/local.png"]));
    const { preview } = host(entry);
    preview.attach.selectFile(0);
    await settle();
    expect(preview.attach.previewLayout.value.side).toBe("right");
    vi.clearAllMocks();
    const inline = { refKeys: ["first", "alias"], status: "file" as const };
    entry.value = {
      ...entryOf("remote", ["remote:origin:asset:0"], [["/tmp/reply.png"]]),
      remote: { hostId: "origin", hostName: "", outcome: "answered", inlineAssets: [inline] },
    };
    await preview.attach.loadThumbs();
    preview.openReplyImageClick(0, 0);
    preview.openReplyFile("/tmp/reply.txt");
    await settle();
    expect(preview.panel.remote?.value).toBe(true);
    expect(preview.panel.remoteReadOnly?.value).toBe(true);
    expect(preview.panel.remoteHostName?.value).toBe("origin");
    expect(preview.panel.remoteInlineAssets?.value).toEqual(new Map([["first", inline], ["alias", inline]]));
    expect(preview.attach.previewOpen.value).toBe(false);
    expect(preview.attach.previewLayout.value.side).toBe("closed");
    expect(last(layoutCalls("history:local"))[1]).toMatchObject({ open: false });
    expect(popupRemoteAttachmentStates).not.toHaveBeenCalled();
    expect(attachmentsExist).not.toHaveBeenCalled();
    expect(localImagePrepare).not.toHaveBeenCalled();
    expect(openPath).not.toHaveBeenCalled();
    expect(mocks.invoke.mock.calls.map(([cmd]) => cmd)).not.toContain("popup_preview_thumbnail");

    entry.value = entryOf("other", ["/tmp/other.png"]);
    await settle();
    expect(preview.panel.remoteReadOnly?.value).toBe(false);
    expect(preview.panel.remoteInlineAssets?.value.size).toBe(0);
    expect(attachmentsExist).toHaveBeenCalledExactlyOnceWith(["/tmp/other.png"]);
  });

  it("acquires split layout for an expanded Markdown table in remote history", async () => {
    const entry = entryOf("remote");
    entry.remote = { hostId: "origin", hostName: "Studio", outcome: "answered" };
    const { preview } = host(ref(entry));
    preview.panel.activateBlock({ id: "table-1", kind: "table", title: "Table", text: "A | B" });
    await settle();
    expect(preview.attach.previewOpen.value).toBe(true);
    expect(preview.attach.previewLayout.value.side).toBe("right");
    expect(last(layoutCalls("history:remote"))[1]).toMatchObject({ open: true });
    expect(popupRemoteAttachmentStates).not.toHaveBeenCalled();
  });

  it("tells the panel the project the entry on screen was recorded for, and follows the entry", async () => {
    const entry = shallowRef<HistoryEntry | null>({ ...entryOf("a"), project: "/work/app" });
    const { preview } = host(entry);
    expect(preview.panel.ownerProject?.value).toBe("/work/app");
    // The panel follows the owner, which moves to the next entry only once its panel has collapsed.
    entry.value = { ...entryOf("b"), project: "/work/other" };
    await settle();
    expect(preview.panel.ownerProject?.value).toBe("/work/other");
    entry.value = null;
    await settle();
    expect(preview.panel.ownerProject?.value).toBe("");
  });

  it("collapses under the old owner id before another entry takes over, which starts closed", async () => {
    const entry = shallowRef<HistoryEntry | null>(entryOf("a", ["/tmp/a.md"]));
    const { preview } = host(entry);
    preview.attach.selectFile(0); await settle();
    expect(preview.attach.previewOpen.value).toBe(true);
    entry.value = entryOf("b", ["/tmp/c.md"]);
    expect(preview.attach.previewOpen.value).toBe(false);
    expect(preview.ownerId.value).toBe("history:b");
    await settle();
    expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_prepare", expect.objectContaining({ requestId: "history:a", open: false }));
    expect(last(layoutCalls("history:a"))[1]).toMatchObject({ open: false });
    expect(layoutCalls("history:b")).toHaveLength(0);
    expect(preview.attach.previewLayout.value.side).toBe("closed");
  });

  it("collapses when the entry on screen goes away", async () => {
    const entry = shallowRef<HistoryEntry | null>(entryOf("a", ["/tmp/a.md"]));
    const { preview } = host(entry);
    preview.attach.selectFile(0); await settle();
    entry.value = null;
    expect(preview.attach.previewOpen.value).toBe(false);
    expect(preview.ownerId.value).toBe("history:");
    await settle();
    expect(last(layoutCalls("history:a"))[1]).toMatchObject({ open: false });
  });

  it("keeps an open preview where it is when a reload brings the same entry again", async () => {
    const entry = shallowRef<HistoryEntry | null>(entryOf("a", ["/tmp/a.md", "/tmp/b.md"]));
    const { preview } = host(entry);
    preview.attach.selectFile(1); await settle();
    const calls = mocks.invoke.mock.calls.length;
    entry.value = entryOf("a", ["/tmp/a.md", "/tmp/b.md"]); await settle();
    expect(preview.attach.previewIndex.value).toBe(1);
    expect(preview.attach.previewFile.value?.path).toBe("/tmp/b.md");
    expect(mocks.invoke.mock.calls.length).toBe(calls);
  });

  it("shows a reply image through its display URL and keeps it selected across a reload", async () => {
    mocks.content = { kind: "text", text: "unused" };
    const entry = shallowRef<HistoryEntry | null>(entryOf("a", [], [["/tmp/x.png", "/tmp/y.png"]]));
    const { preview } = host(entry);
    preview.attach.selectReplyImage(0, 1); await settle();
    expect(preview.attach.isReplyPreview.value).toBe(true);
    expect(preview.attach.previewName.value).toBe("y.png");
    expect(localImagePrepare).toHaveBeenCalledWith("scope", "/tmp/y.png");
    expect(preview.attach.panelContent.value).toEqual({ kind: "image", url: "askhuman-image://localhost//tmp/y.png", width: 40, height: 30 });
    // No file read for a reply image: its path never leaves the history record.
    expect(mocks.invoke.mock.calls.filter(([command]) => command === "popup_preview_read")).toHaveLength(0);

    entry.value = entryOf("a", [], [["/tmp/x.png", "/tmp/y.png"]]); await settle();
    expect(preview.attach.isReplyPreview.value).toBe(true);
    expect(preview.attach.selectedReplyImage.value).toBe(1);
    expect(preview.attach.previewName.value).toBe("y.png");

    entry.value = entryOf("b", [], [["/tmp/z.png"]]); await settle();
    expect(preview.attach.previewOpen.value).toBe(false);
    expect(preview.attach.isReplyPreview.value).toBe(false);
    // The display resources of the entry that left are released with it.
    expect(localImageReleaseScope).toHaveBeenCalledWith("scope");
  });

  it("closes the panel with Escape wherever the focus is, and leaves keys alone while an overlay is up", async () => {
    const blocked = ref(false);
    const { preview } = host(ref(entryOf("a", ["/tmp/a.md"])), blocked);
    preview.attach.selectFile(0); await settle();
    blocked.value = true;
    expect(press("Escape").defaultPrevented).toBe(false);
    expect(preview.attach.previewOpen.value).toBe(true);
    blocked.value = false;
    expect(press("Escape").defaultPrevented).toBe(true);
    expect(preview.attach.previewOpen.value).toBe(false);
    expect(press("Escape").defaultPrevented).toBe(false);
  });

  it("answers the keys the native system preview forwards, for its own entry and file only", async () => {
    const { preview } = host(ref(entryOf("a", ["/tmp/a.pdf", "/tmp/b.pdf"])));
    mocks.content = { kind: "native", imageCount: null };
    preview.attach.selectFile(0); await settle();
    expect(preview.attach.panelContent.value?.kind).toBe("native");
    const native = mocks.listeners.get("popup-preview-native-key")!;
    native({ payload: { requestId: "history:other", index: 0, key: "Escape", metaKey: false } });
    native({ payload: { requestId: "history:a", index: 1, key: "Escape", metaKey: false } });
    native({ payload: { requestId: "history:a", index: 0, key: "interaction", metaKey: false } });
    expect(preview.attach.previewOpen.value).toBe(true);
    native({ payload: { requestId: "history:a", index: 0, key: "w", metaKey: true } });
    expect(mocks.closeWindow).toHaveBeenCalledTimes(1);
    native({ payload: { requestId: "history:a", index: 0, key: "Escape", metaKey: false } });
    expect(preview.attach.previewOpen.value).toBe(false);
  });

  it("ignores forwarded keys when the shown file is not a native preview", async () => {
    const { preview } = host(ref(entryOf("a", ["/tmp/a.md"])));
    preview.attach.selectFile(0); await settle();
    mocks.listeners.get("popup-preview-native-key")!({ payload: { requestId: "history:a", index: 0, key: "Escape", metaKey: false } });
    expect(preview.attach.previewOpen.value).toBe(true);
  });

  it("drops its listeners and window keys when the window goes", async () => {
    const { preview, wrapper } = host(ref(entryOf("a", ["/tmp/a.md"]))); await settle();
    expect(mocks.listeners.size).toBeGreaterThan(0);
    wrapper.unmount(); wrappers = [];
    expect(mocks.listeners.size).toBe(0);
    preview.attach.selectFile(0);
    expect(press("Escape").defaultPrevented).toBe(false);
  });

  describe("a file the entry's text links to", () => {
    const click = { detail: 1, metaKey: false, ctrlKey: false };
    const linked = "/tmp/linked.md";

    it("is registered under the history owner id and read by the index the backend hands back", async () => {
      const { preview } = host(ref(entryOf("a", ["/tmp/a.md", "/tmp/b.md"])));
      preview.attach.activateLink(linked, click); await settle();
      expect(mocks.link).toHaveBeenCalledExactlyOnceWith("history:a", linked);
      expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_read", expect.objectContaining({ requestId: "history:a", index: 2 }));
      expect(preview.attach.previewFile.value?.path).toBe(linked);
      expect(preview.attach.isLinkedPreview.value).toBe(true);
      expect(preview.attach.activeLinkPaths.value.has(linked)).toBe(true);
      // The panel is handed the very same state, so the text and the panel agree.
      expect(preview.panel.activeLinkPaths).toBe(preview.attach.activeLinkPaths);
      expect(preview.panel.isLinkedPreview).toBe(preview.attach.isLinkedPreview);
      expect(preview.panel.activateLink).toBe(preview.attach.activateLink);
    });

    it("collapses, with its selection and registration, when another entry takes the window", async () => {
      const entry = shallowRef<HistoryEntry | null>(entryOf("a", ["/tmp/a.md", "/tmp/b.md"]));
      const { preview } = host(entry);
      preview.attach.activateLink(linked, click); await settle();
      entry.value = entryOf("b", ["/tmp/c.md"]);
      expect(preview.attach.previewOpen.value).toBe(false);
      expect(preview.attach.previewFile.value).toBeNull();
      expect(preview.attach.activeLinkPaths.value.size).toBe(0);
      expect(preview.attach.fileAt(2)).toBeNull();
      await settle();
      preview.attach.activateLink(linked, click); await settle();
      expect(mocks.link).toHaveBeenLastCalledWith("history:b", linked);
    });

    it("stays on show when a reload brings the same entry again", async () => {
      const entry = shallowRef<HistoryEntry | null>(entryOf("a", ["/tmp/a.md", "/tmp/b.md"]));
      const { preview } = host(entry);
      preview.attach.activateLink(linked, click); await settle();
      entry.value = entryOf("a", ["/tmp/a.md", "/tmp/b.md"]); await settle();
      expect(preview.attach.previewFile.value?.path).toBe(linked);
      expect(preview.attach.activeLinkPaths.value.has(linked)).toBe(true);
      expect(mocks.link).toHaveBeenCalledTimes(1);
    });

    it("is opened with the system by ⌘ / Ctrl + click, which leaves the panel alone", async () => {
      const { openPath } = await import("../../lib/ipc");
      const { preview } = host(ref(entryOf("a", ["/tmp/a.md"])));
      // The one modifier the platform advertises: ⌘ on macOS, Ctrl elsewhere.
      const modified = desktopPlatform === "mac"
        ? { detail: 1, metaKey: true, ctrlKey: false } : { detail: 1, metaKey: false, ctrlKey: true };
      preview.attach.activateLink(linked, modified); await settle();
      expect(openPath).toHaveBeenCalledExactlyOnceWith(linked);
      expect(mocks.link).not.toHaveBeenCalled();
      expect(preview.attach.previewOpen.value).toBe(false);
    });

    it("opens an attachment's original with ⌘ / Ctrl + click on its chip, and previews it with a plain click", async () => {
      const { openPath } = await import("../../lib/ipc");
      const { preview } = host(ref(entryOf("a", ["/tmp/a.md", "/tmp/b.md"])));
      const mac = desktopPlatform === "mac";
      preview.attach.selectFile(1, new MouseEvent("click", { metaKey: mac, ctrlKey: !mac })); await settle();
      expect(openPath).toHaveBeenCalledExactlyOnceWith("/tmp/b.md");
      expect(preview.attach.previewOpen.value).toBe(false);
      preview.attach.selectFile(1, new MouseEvent("click")); await settle();
      expect(preview.attach.previewFile.value?.path).toBe("/tmp/b.md");
      expect(preview.attach.isLinkedPreview.value).toBe(false);
      expect(openPath).toHaveBeenCalledTimes(1);
    });
  });

  describe("in-page find", () => {
    const mod = desktopPlatform === "mac" ? { metaKey: true } : { ctrlKey: true };
    const pressKey = (key: string, init: KeyboardEventInit = {}) => {
      const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init });
      window.dispatchEvent(event);
      return event;
    };
    // The detail pane as HistoryDetail marks it: blocks that hold text carry data-find-seg, chrome is skipped.
    function record(blocks: Record<string, string>): HTMLElement {
      const pane = document.createElement("div");
      pane.innerHTML = Object.entries(blocks)
        .map(([id, html]) => `<div data-find-seg="${id}">${html}</div>`).join("");
      document.body.appendChild(pane);
      return pane;
    }
    const hits = (pane: HTMLElement) => pane.querySelectorAll("mark[data-popup-find]").length;
    function fakeAdapter() {
      return {
        state: ref({ total: 0, current: -1, status: "ready" as const }),
        search: vi.fn(), go: vi.fn(), refresh: vi.fn(), clear: vi.fn(), selection: () => "", restoreFocus: vi.fn(),
      } satisfies AttachmentFindAdapter;
    }

    it("searches the blocks the record marks, in reading order, and not the chrome around them", async () => {
      const pane = record({ message: "alpha one <b>alpha</b> two", "q-0": "<span data-find-skip>alpha label</span>alpha answer" });
      const { preview } = host(ref(entryOf("a")), ref(false), ref(pane));
      expect(pressKey("f", mod).defaultPrevented).toBe(true);
      expect(preview.find.findActive.value).toBe(true);
      expect(preview.find.findScope.value).toBe("question");

      preview.find.onFindQueryInput("alpha"); await settle();
      expect(preview.find.findTotal.value).toBe(3);
      expect(hits(pane)).toBe(3);
      expect(preview.find.findCurrent.value).toBe(0);
      expect(pressKey("g", mod).defaultPrevented).toBe(true); await settle();
      expect(preview.find.findCurrent.value).toBe(1);
      pressKey("g", { ...mod, shiftKey: true }); await settle();
      expect(preview.find.findCurrent.value).toBe(0);

      expect(pressKey("Escape").defaultPrevented).toBe(true);
      expect(preview.find.findActive.value).toBe(false);
      expect(hits(pane)).toBe(0);
    });

    it("counts a block nested in another one with the outer block only", async () => {
      const pane = record({ outer: 'alpha <span data-find-seg="inner">alpha</span>' });
      const { preview } = host(ref(entryOf("a")), ref(false), ref(pane));
      pressKey("f", mod); preview.find.onFindQueryInput("alpha"); await settle();
      expect(preview.find.findTotal.value).toBe(2);
    });

    it("takes no find shortcut with no record on screen, nor while an overlay is up", async () => {
      const pane = record({ message: "alpha" });
      const entry = ref<HistoryEntry | null>(null);
      const blocked = ref(false);
      const { preview } = host(entry, blocked, ref(pane));
      expect(pressKey("f", mod).defaultPrevented).toBe(false);
      expect(preview.find.findActive.value).toBe(false);
      entry.value = entryOf("a");
      blocked.value = true;
      expect(pressKey("f", mod).defaultPrevented).toBe(false);
      blocked.value = false;
      expect(pressKey("f", mod).defaultPrevented).toBe(true);
    });

    it("keeps its bar and words across records and starts the new record at its first hit", async () => {
      const pane = record({ message: "alpha beta alpha beta alpha" });
      const entry = shallowRef<HistoryEntry | null>(entryOf("a"));
      const { preview } = host(entry, ref(false), ref(pane));
      pressKey("f", mod); preview.find.onFindQueryInput("beta"); await settle();
      pressKey("g", mod); await settle();
      expect(preview.find.findCurrent.value).toBe(1);

      pane.innerHTML = '<div data-find-seg="message">beta then beta and beta</div>';
      entry.value = entryOf("b"); await settle();
      expect(preview.find.findActive.value).toBe(true);
      expect(preview.find.findQuery.value).toBe("beta");
      expect(preview.find.findTotal.value).toBe(3);
      expect(preview.find.findCurrent.value).toBe(0);
      expect(hits(pane)).toBe(3);
    });

    it("marks again, keeping the hit it was on, when a reload brings the same record with other text", async () => {
      const pane = record({ message: "beta beta" });
      const entry = shallowRef<HistoryEntry | null>(entryOf("a"));
      const { preview } = host(entry, ref(false), ref(pane));
      pressKey("f", mod); preview.find.onFindQueryInput("beta"); await settle();
      pressKey("g", mod); await settle();
      expect(preview.find.findCurrent.value).toBe(1);

      pane.innerHTML = '<div data-find-seg="message">beta beta beta</div>';
      entry.value = entryOf("a"); await settle();
      expect(preview.find.findTotal.value).toBe(3);
      expect(preview.find.findCurrent.value).toBe(1);
    });

    it("closes the bar with Escape before the panel, and the panel with the next one", async () => {
      const pane = record({ message: "alpha" });
      const { preview } = host(ref(entryOf("a", ["/tmp/a.md"])), ref(false), ref(pane));
      preview.attach.selectFile(0); await settle();
      // Opening the preview made it the region; a click on the record takes the reader back to it.
      preview.find.noteFindRegion("question");
      pressKey("f", mod); await settle();
      expect(preview.find.findActive.value).toBe(true);
      expect(preview.find.findScope.value).toBe("question");

      expect(pressKey("Escape").defaultPrevented).toBe(true);
      expect(preview.find.findActive.value).toBe(false);
      expect(preview.attach.previewOpen.value).toBe(true);
      expect(pressKey("Escape").defaultPrevented).toBe(true);
      expect(preview.attach.previewOpen.value).toBe(false);
    });

    it("searches the attachment on show once it is the region last worked in, and gives the bar up with it", async () => {
      const pane = record({ message: "alpha" });
      const { preview } = host(ref(entryOf("a", ["/tmp/a.md"])), ref(false), ref(pane));
      preview.attach.selectFile(0); await settle();
      const adapter = fakeAdapter();
      const unregister = preview.panel.registerAttachmentFind(adapter) as () => void;
      // Opening the preview made it the region: ⌘F goes to the attachment, and its adapter does the searching.
      pressKey("f", mod); await settle();
      expect(preview.find.findScope.value).toBe("attachment");
      preview.find.onFindQueryInput("needle");
      expect(adapter.search).toHaveBeenLastCalledWith("needle", false, true);
      pressKey("g", mod); await settle();
      expect(adapter.go).toHaveBeenLastCalledWith(1);

      preview.attach.stopPreview(); await settle();
      expect(preview.find.findActive.value).toBe(false);
      unregister();
      expect(adapter.clear).toHaveBeenCalled();
    });

    it("answers the find keys the native system preview forwards, and notes where the reader is working", async () => {
      const pane = record({ message: "alpha" });
      const { preview } = host(ref(entryOf("a", ["/tmp/a.pdf"])), ref(false), ref(pane));
      mocks.content = { kind: "native", imageCount: null };
      preview.attach.selectFile(0); await settle();
      const adapter = fakeAdapter();
      preview.panel.registerAttachmentFind(adapter);
      const native = mocks.listeners.get("popup-preview-native-key")!;
      const key = (name: string, extra: Record<string, unknown> = {}) =>
        native({ payload: { requestId: "history:a", index: 0, key: name, metaKey: true, ...extra } });

      // A bar open on the record, then the reader asks the native view: the bar moves to the attachment.
      preview.find.noteFindRegion("question");
      pressKey("f", mod); await settle();
      expect(preview.find.findScope.value).toBe("question");
      key("f", { selection: "ignored" });
      expect(preview.find.findScope.value).toBe("attachment");
      key("Escape", { metaKey: false });
      expect(preview.find.findActive.value).toBe(false);

      // A click in the native view makes it the region ⌘F means, and what is selected there fills the bar.
      preview.find.noteFindRegion("question");
      key("interaction", { metaKey: false });
      pressKey("f", mod); await settle();
      expect(preview.find.findScope.value).toBe("attachment");
      preview.find.closeFind();
      key("f", { selection: "needle" });
      expect(preview.find.findScope.value).toBe("attachment");
      expect(preview.find.findQuery.value).toBe("needle");
      expect(adapter.search).toHaveBeenCalledWith("needle", false, true);

      // The native view is macOS's, which reports ⌘; the session reads the platform's own modifier, so the test
      // sends the one it expects (jsdom is not a Mac).
      const primary = { metaKey: mod.metaKey ?? false, ctrlKey: mod.ctrlKey ?? false };
      key("g", primary); expect(adapter.go).toHaveBeenLastCalledWith(1);
      key("g", { ...primary, shiftKey: true }); expect(adapter.go).toHaveBeenLastCalledWith(-1);
      // Escape ends the search first, then the preview.
      key("Escape", { metaKey: false });
      expect(preview.find.findActive.value).toBe(false);
      expect(preview.attach.previewOpen.value).toBe(true);
      key("Escape", { metaKey: false });
      expect(preview.attach.previewOpen.value).toBe(false);
    });

    it("hands the find keys of an embedded HTML card to the session, as the Popup does", async () => {
      const pane = record({ message: "alpha" });
      const blocked = ref(false);
      const { preview } = host(ref(entryOf("a")), blocked, ref(pane));
      const forwarded = (key: string) => preview.onFindFrameKey(new CustomEvent("find-frame-key", {
        detail: { key: { key, metaKey: mod.metaKey ?? false, ctrlKey: mod.ctrlKey ?? false, shiftKey: false, altKey: false }, selection: "chosen" },
      }));
      blocked.value = true; forwarded("f");
      expect(preview.find.findActive.value).toBe(false);
      blocked.value = false; forwarded("f"); await settle();
      expect(preview.find.findActive.value).toBe(true);
      expect(preview.find.findQuery.value).toBe("chosen");
    });
  });

  it("routes reply-attachment context menu callbacks and exposes preview panel actions for historical reply images", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    const entry = entryOf("entry-r", ["/tmp/agent.md"], [["/tmp/reply-shot.png", "/tmp/reply-shot-2.png"]]);
    entry.answers[0].files = ["/tmp/reply-notes.md"];
    const { preview } = host(ref(entry));
    await settle();

    // Quick Look on a reply image opens reply preview (preserving reply-image mode) and enables panel file actions.
    mocks.listeners.get("popup-preview-show")?.({
      payload: { requestId: "history:reply:answer:image:0::entry-r", index: 0 },
    });
    await settle();
    expect(preview.attach.previewOpen.value).toBe(true);
    expect(preview.attach.isReplyPreview.value).toBe(true);
    expect(preview.attach.previewName.value).toBe("reply-shot.png");
    expect(preview.panel.replyPreviewFileActions?.available.value).toBe(true);

    preview.panel.replyPreviewFileActions?.open();
    expect(openPath).toHaveBeenCalledWith("/tmp/reply-shot.png");
    preview.panel.replyPreviewFileActions?.showMenu();
    expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_menu", {
      requestId: "history:reply:answer:image:0::entry-r",
      index: 0,
    });
    await preview.panel.replyPreviewFileActions?.reveal();
    expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_reveal", {
      requestId: "history:reply:answer:image:0::entry-r",
      index: 0,
    });

    // Quick Look on a reply file opens it in the right preview panel via popupPreviewLink,
    // and repeating Quick Look keeps it open instead of toggling closed.
    mocks.listeners.get("popup-preview-show")?.({
      payload: { requestId: "history:reply:answer:file:0::entry-r", index: 0 },
    });
    await settle();
    expect(mocks.link).toHaveBeenCalledWith("history:entry-r", "/tmp/reply-notes.md");
    expect(preview.attach.previewOpen.value).toBe(true);
    mocks.listeners.get("popup-preview-show")?.({
      payload: { requestId: "history:reply:answer:file:0::entry-r", index: 0 },
    });
    await settle();
    expect(preview.attach.previewOpen.value).toBe(true);

    // Windows/Linux action failures for the displayed reply image set previewActionError,
    // and navigating to another reply image clears that error.
    mocks.listeners.get("popup-preview-show")?.({
      payload: { requestId: "history:reply:answer:image:0::entry-r", index: 0 },
    });
    await settle();
    expect(preview.attach.previewActionError.value).toBe(false);
    mocks.listeners.get("popup-preview-action-failed")?.({
      payload: { requestId: "history:reply:answer:image:0::entry-r", index: 0 },
    });
    expect(preview.attach.previewActionError.value).toBe(true);
    preview.attach.openReplyImage(0, 1);
    await settle();
    expect(preview.attach.previewActionError.value).toBe(false);

    // Copy Path copies the recorded reply file path directly.
    mocks.listeners.get("popup-preview-copy-path")?.({
      payload: { requestId: "history:reply:answer:file:0::entry-r", index: 0 },
    });
    expect(writeText).toHaveBeenCalledWith("/tmp/reply-notes.md");

    // Open in Browser invokes popup_preview_open_browser and reports failure via replyBrowserError.
    mocks.invoke.mockImplementationOnce(async () => { throw "readFailed"; });
    mocks.listeners.get("popup-preview-open-browser")?.({
      payload: { requestId: "history:reply:answer:file:0::entry-r", index: 0 },
    });
    await settle();
    expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_open_browser", {
      requestId: "history:reply:answer:file:0::entry-r",
      index: 0,
    });
    expect(preview.replyBrowserError.value).toEqual({
      path: "/tmp/reply-notes.md",
      name: "reply-notes.md",
      reason: "readFailed",
    });
  });
});
