import { computed, ref } from "vue";
import { mount } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import en from "../../i18n/en";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { FileAttachment, ImageAttachment } from "../../lib/types";
import fallbackDragIcon from "../../../src-tauri/icons/32x32.png?inline";
const mocks = vi.hoisted(() => ({
  invoke: vi.fn(async (_command: string, args: { open: boolean; version: number }) => ({
    revision: args.version, side: args.open ? "right" : "closed", mainWidth: 560, mainHeight: 620,
  })),
  openPath: vi.fn(async () => {}),
  startDrag: vi.fn(async () => {}),
  fileIconDataUrl: vi.fn(async (_path: string) => ""),
  attachmentsExist: vi.fn(async (paths: string[]) => paths.map(() => true)),
  // The backend numbers linked files after the three attachments, in the order they are first asked for.
  popupPreviewLink: vi.fn(async (_owner: string, path: string): Promise<unknown> => ({
    kind: "file", index: 3, file: { path, name: path.split("/").pop(), size: 7, isImage: false },
  })),
  popupRemoteCachedImage: vi.fn(async () => ({ token: "thumb", width: 512, height: 256 })),
  popupRemoteAttachmentStates: vi.fn(async () => ({ readyPaths: {}, savedFiles: {}, historyReadyPaths: {} })),
  popupRemoteAttachmentFetch: vi.fn(async (_id: string, index: number) => ({
    exportPath: `/tmp/askhuman-remote-exports/hash/${index}.patch`, name: `${index}.patch`, size: 128,
  })),
  popupRemoteAttachmentDownload: vi.fn(async (_id: string, index: number) => ({
    path: `/Users/me/Downloads/${index}.patch`, fileName: `${index}.patch`,
    exportPath: `/tmp/askhuman-remote-exports/hash/${index}.patch`,
  })),
  popupRemoteAttachmentSaveAs: vi.fn(async () => null),
  popupRemoteAttachmentOpen: vi.fn(async (_id: string, index: number) => ({
    exportPath: `/tmp/askhuman-remote-exports/hash/${index}.patch`, name: `${index}.patch`, size: 128,
  })),
  popupRemoteAttachmentRevealSaved: vi.fn(async () => {}),
  platform: { value: "mac" as "mac" | "windows" | "linux" },
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}` }));
vi.mock("../../lib/ipc", () => ({
  fileIconDataUrl: mocks.fileIconDataUrl, openPath: mocks.openPath, attachmentsExist: mocks.attachmentsExist,
  readImageDataUrl: vi.fn(async () => ""), showAttachmentMenu: vi.fn(async () => {}), popupPreviewLink: mocks.popupPreviewLink,
  popupRemoteCachedImage: mocks.popupRemoteCachedImage,
  popupRemoteAttachmentStates: mocks.popupRemoteAttachmentStates,
  popupRemoteAttachmentFetch: mocks.popupRemoteAttachmentFetch,
  popupRemoteAttachmentDownload: mocks.popupRemoteAttachmentDownload,
  popupRemoteAttachmentSaveAs: mocks.popupRemoteAttachmentSaveAs,
  popupRemoteAttachmentOpen: mocks.popupRemoteAttachmentOpen,
  popupRemoteAttachmentRevealSaved: mocks.popupRemoteAttachmentRevealSaved,
}));
vi.mock("../../lib/platform", async importOriginal => {
  const actual = await importOriginal<typeof import("../../lib/platform")>();
  return { ...actual, get isMac() { return mocks.platform.value === "mac"; },
    primaryModifierPressed: (event: Pick<KeyboardEvent, "metaKey" | "ctrlKey">) => actual.primaryModifierPressed(event, mocks.platform.value) };
});
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
  mocks.listeners.set(name, handler); return () => mocks.listeners.delete(name);
}) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: mocks.startDrag }));
import { useAttachments } from "./useAttachments";
import MessageSection from "./MessageSection.vue";
import { PopupCtxKey, type PopupContext } from "./context";
const files: FileAttachment[] = [0, 1, 2].map(i => ({ path: `/tmp/${i}.patch`, name: `${i}.patch`, size: 128, isImage: false }));
function setup(attachments = files, replyImages = ref<ImageAttachment[][]>([])) {
  const requestId = ref("request-1");
  const state = useAttachments({ attachments: computed(() => attachments), requestId: computed(() => requestId.value), replyImages });
  const elements = files.map((_, i) => {
    const el = document.createElement("div"); el.className = "attachment"; el.tabIndex = 0;
    el.dataset.attachmentIndex = String(i); document.body.appendChild(el); state.setAttRef(el, i); return el;
  });
  return { state, elements, requestId, replyImages };
}
function key(el: HTMLElement, value: string, extra: KeyboardEventInit = {}) {
  const event = new KeyboardEvent("keydown", { key: value, bubbles: true, cancelable: true, ...extra });
  el.dispatchEvent(event); return event;
}
async function settle() { await vi.dynamicImportSettled(); }
function focusInsidePreview() {
  const panel = document.createElement("div"); panel.className = "attachment-preview";
  const close = document.createElement("button"); panel.appendChild(close); document.body.appendChild(panel); close.focus();
}
describe("same-window attachment activation", () => {
  beforeEach(() => {
    vi.clearAllMocks(); mocks.listeners.clear(); document.body.replaceChildren(); mocks.platform.value = "mac";
    mocks.attachmentsExist.mockImplementation(async paths => paths.map(() => true));
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => { callback(0); return 1; });
  });
  it("shares one expanded panel while keeping question and reply navigation separate", async () => {
    const replies = ref([[0, 1].map(i => ({ data: `data:image/png;base64,${i}`, mediaType: "image/png", filename: `${i}.png` })),
      [{ data: "data:image/png;base64,other", mediaType: "image/png", filename: "other.png" }]]);
    const { state } = setup(files, replies);
    state.showPreview(2); await settle();
    state.selectReplyImage(0, 0); await settle();
    expect(state.selectedFile.value).toBeNull();
    expect(state.previewCount.value).toBe(2);
    expect(state.previewName.value).toBe("0.png");
    state.showPreview(1); state.showPreview(2);
    expect(state.previewIndex.value).toBe(1);
    expect(state.previewName.value).toBe("1.png");
    state.selectReplyImage(1, 0);
    expect(state.previewCount.value).toBe(1);
    expect(state.previewName.value).toBe("other.png");
    state.selectFile(0); await settle();
    expect(state.isReplyPreview.value).toBe(false);
    expect(state.selectedFile.value).toBe(0);
    expect(state.previewCount.value).toBe(3);
    expect(mocks.invoke.mock.calls.filter(([cmd]) => cmd === "popup_preview_layout")).toHaveLength(1);
    expect(mocks.openPath).not.toHaveBeenCalled();
    state.disposeAttachments();
  });
  it("tracks the selected reply by identity, chooses a neighbor on deletion and closes after the last image", async () => {
    const replies = ref([[0, 1, 2].map(i => ({ data: `${i}`, mediaType: "image/png", filename: `${i}.png` }))]);
    const { state } = setup([], replies);
    state.selectReplyImage(0, 1); await settle();
    replies.value[0].splice(0, 1);
    expect(state.previewIndex.value).toBe(0); expect(state.previewName.value).toBe("1.png");
    replies.value[0].splice(0, 1);
    expect(state.previewIndex.value).toBe(0); expect(state.previewName.value).toBe("2.png");
    replies.value[0].splice(0, 1); await settle();
    expect(state.previewOpen.value).toBe(false); expect(state.selectedReplyImage.value).toBeNull();
    expect(mocks.invoke).toHaveBeenLastCalledWith("popup_preview_layout", expect.objectContaining({ open: false }));
    state.disposeAttachments();
  });
  it("handles reply toolbar arrows and Escape, ignores repeated clicks, and does not reopen a closed preview on deletion", async () => {
    const replies = ref([[0, 1].map(i => ({ data: `${i}`, mediaType: "image/png" }))]);
    const { state } = setup([], replies);
    state.selectReplyImage(0, 0, new MouseEvent("click", { detail: 1 }));
    state.selectReplyImage(0, 0, new MouseEvent("click", { detail: 2 }));
    expect(state.previewOpen.value).toBe(true);
    const toolbar = document.createElement("div"); toolbar.className = "attachment-preview-toolbar";
    expect(state.handleAttachmentKey(key(toolbar, "ArrowRight"))).toBe(true);
    expect(state.selectedReplyImage.value).toBe(1);
    const thumb = document.createElement("button"); thumb.className = "thumb-preview";
    thumb.dataset.questionIndex = "0"; thumb.dataset.imageIndex = "1";
    expect(state.handleAttachmentKey(key(thumb, "ArrowLeft"))).toBe(true);
    expect(state.selectedReplyImage.value).toBe(0);
    expect(state.handleAttachmentKey(key(toolbar, "Escape"))).toBe(true);
    replies.value[0].splice(0, 1);
    expect(state.previewOpen.value).toBe(false);
    state.selectReplyImage(0, 0);
    expect(state.previewOpen.value).toBe(true);
    state.disposeAttachments();
  });
  it("routes a question menu preview back from replies and clears reply selection for a new request", async () => {
    const { state, requestId } = setup(files, ref([[{ data: "png", mediaType: "image/png" }]]));
    await state.initAttachmentPreviewListeners(); state.selectReplyImage(0, 0);
    mocks.listeners.get("popup-preview-show")!({ payload: { requestId: "request-1", index: 2 } });
    expect(state.selectedFile.value).toBe(2); expect(state.isReplyPreview.value).toBe(false);
    state.selectReplyImage(0, 0); requestId.value = "request-2";
    expect(state.previewOpen.value).toBe(false); expect(state.selectedReplyImage.value).toBeNull();
    state.disposeAttachments();
  });
  it("expands once while switching files, then toggles closed without opening an external app", async () => {
    const { state } = setup(); state.selectFile(0); await settle();
    state.selectFile(1); state.selectFile(2); await settle();
    expect(state.selectedFile.value).toBe(2); expect(mocks.invoke.mock.calls.filter(([command]) => command === "popup_preview_layout")).toHaveLength(1);
    state.selectFile(2); await settle();
    expect(state.selectedFile.value).toBeNull();
    expect(mocks.invoke).toHaveBeenLastCalledWith("popup_preview_layout", expect.objectContaining({ open: false }));
    expect(mocks.openPath).not.toHaveBeenCalled();
  });
  it("routes arrows to attachment focus while leaving the body and editor native", () => {
    const { state, elements } = setup(); state.selectFile(0);
    expect(state.handleAttachmentKey(key(elements[0], "ArrowRight"))).toBe(true);
    expect(state.selectedFile.value).toBe(1); expect(document.activeElement).toBe(elements[1]);
    const body = document.createElement("div"); body.className = "attachment-preview-body";
    const editor = document.createElement("textarea");
    expect(state.handleAttachmentKey(key(body, "ArrowRight"))).toBe(false);
    expect(state.handleAttachmentKey(key(editor, " "))).toBe(false);
    expect(state.selectedFile.value).toBe(1);
  });
  it("keeps reading active while answering and closes with Escape without stealing focus", () => {
    const { state } = setup(); state.selectFile(0);
    const editor = document.createElement("textarea"); document.body.appendChild(editor); editor.focus();
    state.onBackgroundClick({ target: editor } as unknown as MouseEvent);
    expect(state.selectedFile.value).toBe(0);
    expect(state.handleAttachmentKey(key(editor, "Escape"))).toBe(true);
    expect(state.selectedFile.value).toBeNull(); expect(document.activeElement).toBe(editor);
  });
  it("returns the focus to the attachment that opened the preview without scrolling the page to it", async () => {
    const { state, elements } = setup(); state.selectFile(1); await settle();
    focusInsidePreview();
    const focus = vi.spyOn(elements[1], "focus");
    state.stopPreview(); await settle();
    expect(focus).toHaveBeenCalledTimes(1); expect(focus).toHaveBeenCalledWith({ preventScroll: true });
    expect(document.activeElement).toBe(elements[1]);
    state.disposeAttachments();
  });
  it("returns the focus to the reply image that opened the preview without scrolling the page to it", async () => {
    const thumb = document.createElement("button"); document.body.appendChild(thumb);
    const replies = ref([[{ data: "0", mediaType: "image/png" }]]);
    const state = useAttachments({
      attachments: computed(() => []), requestId: computed(() => "request-1"), replyImages: replies, replyImageElement: () => thumb,
    });
    state.selectReplyImage(0, 0); await settle();
    focusInsidePreview();
    const focus = vi.spyOn(thumb, "focus");
    state.stopPreview(); await settle();
    expect(focus).toHaveBeenCalledTimes(1); expect(focus).toHaveBeenCalledWith({ preventScroll: true });
    expect(document.activeElement).toBe(thumb);
    state.disposeAttachments();
  });
  it("leaves IME and modified keys alone", () => {
    const { state, elements } = setup(); state.selectFile(0);
    expect(state.handleAttachmentKey(key(elements[0], "Escape", { isComposing: true }))).toBe(false);
    expect(state.handleAttachmentKey(key(elements[0], "ArrowRight", { metaKey: true }))).toBe(false);
    expect(state.selectedFile.value).toBe(0);
  });
  it.each([null, 0, 1])("treats a rendered attachment double click as one immediate toggle when selected is %s", async (initial) => {
    const { state } = setup();
    const wrapper = mount(MessageSection, {
      global: {
        plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })],
        provide: { [PopupCtxKey as symbol]: {
          ...state, attachments: computed(() => files), request: ref(null), showDescription: ref(true),
          messageText: ref(""), viewSource: ref(false), copiedMessage: ref(false), copyMessage: vi.fn(),
        } as unknown as PopupContext },
      },
    });
    try {
      if (initial !== null) state.showPreview(initial);
      await settle();
      const previousLayouts = mocks.invoke.mock.calls.filter(([command]) => command === "popup_preview_layout").length;
      const attachment = wrapper.findAll(".attachment")[0];
      const expected = initial === 0 ? null : 0;
      attachment.element.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
      expect(state.selectedFile.value).toBe(expected);
      await settle();
      attachment.element.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 2 }));
      attachment.element.dispatchEvent(new MouseEvent("dblclick", { bubbles: true, detail: 2 }));
      attachment.element.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 3 }));
      await settle();
      expect(state.selectedFile.value).toBe(expected);
      expect(mocks.openPath).not.toHaveBeenCalled();
      expect(mocks.invoke.mock.calls.filter(([command]) => command === "popup_preview_layout"))
        .toHaveLength(previousLayouts + (initial === 1 ? 0 : 1));
      attachment.element.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
      expect(state.selectedFile.value).toBe(expected === null ? 0 : null);
    } finally { wrapper.unmount(); state.disposeAttachments(); }
  });
  it("binds native actions to the request and selected original attachment", async () => {
    const { state } = setup(); state.selectFile(2);
    await state.revealFile(); state.showPreviewMenu();
    expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_reveal", { requestId: "request-1", index: 2 });
    expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_menu", { requestId: "request-1", index: 2 });
    state.openFile(files[2]);
    expect(mocks.openPath).toHaveBeenCalledWith(files[2].path);
  });
  it("shows native action failures only for the active request and attachment", async () => {
    const { state } = setup(); await state.initAttachmentPreviewListeners(); state.showPreview(1);
    const error = mocks.listeners.get("popup-preview-action-failed")!;
    error({ payload: { requestId: "old-request", index: 1 } });
    error({ payload: { requestId: "request-1", index: 0 } });
    expect(state.previewActionError.value).toBe(false);
    error({ payload: { requestId: "request-1", index: 1 } });
    expect(state.previewActionError.value).toBe(true);
    state.showPreview(2); await settle(); expect(state.previewActionError.value).toBe(false);
    state.disposeAttachments(); expect(mocks.listeners.has("popup-preview-action-failed")).toBe(false);
  });
  it("drops queued geometry work when disposed and uses a PNG fallback for drag-out", async () => {
    const { state } = setup(); state.selectFile(0); state.disposeAttachments(); await settle();
    expect(mocks.invoke).not.toHaveBeenCalled();
    await state.onAttachmentDragStart(files[0], new Event("dragstart", { cancelable: true }) as DragEvent);
    expect(mocks.startDrag).toHaveBeenCalledWith(expect.objectContaining({ item: [files[0].path], icon: expect.stringContaining("data:image/png;base64,") }), expect.any(Function));
  });
  it("prepares only the pressed chip, shares the pending lookup and never waits for Finder to drag", async () => {
    const file = { ...files[0], path: "/tmp/intent.patch" };
    const list = [files[0], file];
    const { state } = setup(list);
    const wrapper = mount(MessageSection, {
      global: {
        plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })],
        provide: { [PopupCtxKey as symbol]: {
          ...state, attachments: computed(() => list), request: ref(null), showDescription: ref(true),
          messageText: ref(""), viewSource: ref(false), copiedMessage: ref(false), copyMessage: vi.fn(),
        } as unknown as PopupContext },
      },
    });
    try {
      const chip = wrapper.get('[data-attachment-index="1"]');
      const svg = chip.get(".att-icon svg").element;
      await chip.trigger("click");
      await settle();
      expect(mocks.fileIconDataUrl).not.toHaveBeenCalled();
      let resolve!: (icon: string) => void;
      mocks.fileIconDataUrl.mockReturnValueOnce(new Promise(done => { resolve = done; }));
      await chip.get(".att-name").trigger("pointerdown");
      expect(mocks.fileIconDataUrl).toHaveBeenCalledExactlyOnceWith(file.path);
      await chip.trigger("dragstart");
      await settle();
      expect(mocks.startDrag).toHaveBeenCalledExactlyOnceWith({ item: [file.path], icon: fallbackDragIcon }, expect.any(Function));
      const icon = "data:image/png;base64,custom";
      resolve(icon);
      await settle();
      expect(chip.get(".att-icon svg").element).toBe(svg);
      const other = setup([file]).state;
      await other.onAttachmentDragStart(file, new Event("dragstart") as DragEvent);
      expect(mocks.startDrag).toHaveBeenLastCalledWith({ item: [file.path], icon }, expect.any(Function));
      expect(mocks.fileIconDataUrl).toHaveBeenCalledOnce();
      other.disposeAttachments();
    } finally { wrapper.unmount(); state.disposeAttachments(); }
  });
  it("uses the bundled PNG for a failed preview drag lookup and skips unsupported platforms", async () => {
    const file = { ...files[0], path: "/tmp/preview.png" };
    const { state } = setup([file]);
    mocks.fileIconDataUrl.mockRejectedValueOnce(new Error("unavailable"));
    await state.onAttachmentDragStart(file, new Event("dragstart") as DragEvent);
    mocks.platform.value = "linux";
    await state.onAttachmentDragStart(file, new Event("dragstart") as DragEvent);
    expect(mocks.fileIconDataUrl).toHaveBeenCalledExactlyOnceWith(file.path);
    expect(mocks.startDrag).toHaveBeenCalledTimes(2);
    expect(mocks.startDrag).toHaveBeenLastCalledWith({ item: [file.path], icon: fallbackDragIcon }, expect.any(Function));
    state.disposeAttachments();
  });
  it("uses the reading mode for the primary action while Enter keeps the source", async () => {
    const markdown = [{ ...files[0], path: "/tmp/报告 space.MD", name: "报告 space.MD" }];
    const { state, elements } = setup(markdown);
    state.showPreview(0); await settle();
    state.previewContent.value = { kind: "markdown", text: "# Title", html: "<h1>Title</h1>" };
    state.openPreviewFile(); await settle();
    expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_open_browser", { requestId: "request-1", index: 0 });
    expect(mocks.openPath).not.toHaveBeenCalled();
    state.currentReadingState.value!.raw = true;
    state.openPreviewFile();
    expect(mocks.openPath).toHaveBeenLastCalledWith(markdown[0].path);
    state.currentReadingState.value!.raw = false;
    mocks.openPath.mockClear();
    state.handleAttachmentKey(key(elements[0], "Enter"));
    expect(mocks.openPath).toHaveBeenCalledExactlyOnceWith(markdown[0].path);
    expect(state.primaryBrowser.value).toBe(true);
    state.disposeAttachments();
  });
  it("opens the browser menu action even in source mode and ignores stale menu events", async () => {
    const { state } = setup(); await state.initAttachmentPreviewListeners(); state.showPreview(1); await settle();
    state.currentReadingState.value!.raw = true;
    const event = mocks.listeners.get("popup-preview-open-browser")!;
    event({ payload: { requestId: "old", index: 1 } });
    event({ payload: { requestId: "request-1", index: 99 } });
    expect(mocks.invoke.mock.calls.filter(([cmd]) => cmd === "popup_preview_open_browser")).toHaveLength(0);
    event({ payload: { requestId: "request-1", index: 1 } }); await settle();
    expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_open_browser", { requestId: "request-1", index: 1 });
    expect(state.currentReadingState.value!.raw).toBe(true);
    state.disposeAttachments(); expect(mocks.listeners.has("popup-preview-open-browser")).toBe(false);
  });
  it.each(["limit", "browser launch failed"])("reports %s without changing attachment, falling back or issuing duplicate opens", async (failure) => {
    const { state } = setup(); state.showPreview(0); await settle();
    let reject!: (reason: string) => void;
    const original = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation((command, args) => command === "popup_preview_open_browser"
      ? new Promise((_, fail) => { reject = fail; }) : original(command, args));
    const opening = state.openBrowser(2); void state.openBrowser(2);
    expect(state.browserOpening.value).toBe(true);
    expect(mocks.invoke.mock.calls.filter(([cmd]) => cmd === "popup_preview_open_browser")).toHaveLength(1);
    reject(failure); await opening; await settle();
    expect(state.selectedFile.value).toBe(0); expect(state.browserActionError.value).toBe(failure === "limit" ? "limit" : "browserFailed");
    expect(state.browserErrorFile.value).toEqual(files[2]); expect(state.browserErrorIndex.value).toBe(2);
    expect(state.browserOpening.value).toBe(false); expect(mocks.openPath).not.toHaveBeenCalled();
    state.showPreview(1); await settle(); expect(state.browserActionError.value).toBeNull();
    mocks.invoke.mockImplementation(original); state.disposeAttachments();
  });
  it("drops browser results after a new request replaces the question", async () => {
    const { state, requestId } = setup(); state.showPreview(0); await settle();
    let reject!: (reason: string) => void;
    const original = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation((command, args) => command === "popup_preview_open_browser"
      ? new Promise((_, fail) => { reject = fail; }) : original(command, args));
    const opening = state.openBrowser(); requestId.value = "request-2";
    reject("failed"); await opening; await settle();
    expect(state.browserActionError.value).toBeNull(); expect(state.browserOpening.value).toBe(false);
    mocks.invoke.mockImplementation(original); state.disposeAttachments();
  });
  describe("an attachment whose file is gone", () => {
    const dragEvent = () => new Event("dragstart", { cancelable: true }) as DragEvent;
    const gone = (...indexes: number[]) => mocks.attachmentsExist.mockImplementation(async paths =>
      paths.map(path => !indexes.some(i => path === files[i].path)));
    it("is marked when the list is shown, from one look at every path in order", async () => {
      gone(1);
      const { state } = setup(); await settle();
      expect(mocks.attachmentsExist).toHaveBeenCalledExactlyOnceWith(files.map(file => file.path));
      expect([...state.missing.value]).toEqual([files[1].path]);
      state.disposeAttachments();
    });
    it("is looked for again when the request's list changes, and a list without files is not looked at", async () => {
      const list = ref(files);
      const requestId = ref("request-1");
      const state = useAttachments({ attachments: computed(() => list.value), requestId: computed(() => requestId.value) });
      await settle(); gone(0);
      requestId.value = "request-2"; await settle();
      expect([...state.missing.value]).toEqual([files[0].path]);
      mocks.attachmentsExist.mockClear(); list.value = []; await settle();
      expect(mocks.attachmentsExist).not.toHaveBeenCalled();
      expect(state.missing.value.size).toBe(0);
      state.disposeAttachments();
    });
    it.each([
      ["a failed look", () => mocks.attachmentsExist.mockRejectedValue(new Error("no ipc"))],
      ["an answer that does not match what was asked", () => mocks.attachmentsExist.mockResolvedValue([false, false])],
      ["no answer at all", () => mocks.attachmentsExist.mockResolvedValue(undefined as unknown as boolean[])],
    ])("marks nothing after %s", async (_, arrange) => {
      arrange();
      const { state } = setup(); await settle();
      expect(state.missing.value.size).toBe(0);
      const event = dragEvent();
      await state.onAttachmentDragStart(files[1], event);
      expect(mocks.startDrag).toHaveBeenCalledOnce();
      expect(state.refusedDrag.value).toBeNull();
      state.disposeAttachments();
    });
    it("is refused a drag, which says so instead of starting nothing in silence", async () => {
      gone(1);
      const { state } = setup(); await settle();
      const event = dragEvent();
      await state.onAttachmentDragStart(files[1], event);
      expect(event.defaultPrevented).toBe(true);
      expect(mocks.startDrag).not.toHaveBeenCalled();
      expect(state.draggingOut.value).toBe(false);
      expect(state.refusedDrag.value).toEqual(files[1]);
      // The file that is still there drags as before.
      await state.onAttachmentDragStart(files[0], dragEvent());
      expect(mocks.startDrag).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ item: [files[0].path] }), expect.any(Function));
      expect(state.draggingOut.value).toBe(true);
      state.disposeAttachments();
    });
    it("is refused at once when already marked, without another look", async () => {
      gone(1);
      const { state } = setup(); await settle(); mocks.attachmentsExist.mockClear();
      await state.onAttachmentDragStart(files[1], dragEvent());
      expect(mocks.attachmentsExist).not.toHaveBeenCalled();
      expect(state.refusedDrag.value).toEqual(files[1]);
      state.disposeAttachments();
    });
    it("is found out when a drag starts for a file that went after the list was shown", async () => {
      const { state } = setup(); await settle();
      expect(state.missing.value.size).toBe(0);
      gone(2);
      await state.onAttachmentDragStart(files[2], dragEvent());
      expect(mocks.attachmentsExist).toHaveBeenLastCalledWith([files[2].path]);
      expect(mocks.startDrag).not.toHaveBeenCalled();
      expect(state.refusedDrag.value).toEqual(files[2]);
      expect([...state.missing.value]).toEqual([files[2].path]);
      state.disposeAttachments();
    });
    it("takes back the refusal notice after a while and when another request takes the list", async () => {
      vi.useFakeTimers();
      try {
        gone(1);
        const { state, requestId } = setup(); await vi.advanceTimersByTimeAsync(0);
        await state.onAttachmentDragStart(files[1], dragEvent());
        expect(state.refusedDrag.value).toEqual(files[1]);
        await vi.advanceTimersByTimeAsync(5999); expect(state.refusedDrag.value).toEqual(files[1]);
        await vi.advanceTimersByTimeAsync(1); expect(state.refusedDrag.value).toBeNull();
        await state.onAttachmentDragStart(files[1], dragEvent());
        expect(state.refusedDrag.value).toEqual(files[1]);
        requestId.value = "request-2"; await vi.advanceTimersByTimeAsync(0);
        expect(state.refusedDrag.value).toBeNull();
        state.disposeAttachments();
      } finally { vi.useRealTimers(); }
    });
    it("shows on the chip and under the list in the popup's message section", async () => {
      gone(1);
      const { state } = setup(); await settle();
      const wrapper = mount(MessageSection, {
        global: {
          plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })],
          provide: { [PopupCtxKey as symbol]: {
            ...state, attachments: computed(() => files), request: ref(null), showDescription: ref(true),
            messageText: ref(""), viewSource: ref(false), copiedMessage: ref(false), copyMessage: vi.fn(),
          } as unknown as PopupContext },
        },
      });
      try {
        const chips = wrapper.findAll(".attachment");
        expect(chips.map(chip => chip.classes("missing"))).toEqual([false, true, false]);
        expect(chips[1].find(".att-size").text()).toBe("The file no longer exists");
        expect(chips[0].find(".att-size").text()).toBe("128 B");
        expect(wrapper.find(".attachment-browser-error").exists()).toBe(false);
        await chips[1].trigger("dragstart"); await settle();
        const notice = wrapper.find(".attachment-browser-error");
        expect(notice.attributes("role")).toBe("alert");
        expect(notice.text()).toBe("1.patch — The file no longer exists");
      } finally { wrapper.unmount(); state.disposeAttachments(); }
    });
  });
  describe("⌘ / Ctrl click on an attachment", () => {
    it("opens the original with the system and leaves the panel and the selection as they are", async () => {
      const { state } = setup(); state.selectFile(1); await settle();
      const layouts = () => mocks.invoke.mock.calls.filter(([command]) => command === "popup_preview_layout").length;
      const before = layouts();
      state.selectFile(0, new MouseEvent("click", { metaKey: true, detail: 1 }));
      expect(mocks.openPath).toHaveBeenCalledExactlyOnceWith(files[0].path);
      expect(state.selectedFile.value).toBe(1);
      expect(state.focusedFile.value).toBe(0);
      expect(layouts()).toBe(before);
      // The second click of a double click does nothing, as for a plain click.
      state.selectFile(0, new MouseEvent("click", { metaKey: true, detail: 2 }));
      expect(mocks.openPath).toHaveBeenCalledTimes(1);
      // Even with the panel closed it does not open it.
      state.stopPreview(); await settle();
      state.selectFile(2, new MouseEvent("click", { metaKey: true, detail: 1 }));
      expect(mocks.openPath).toHaveBeenLastCalledWith(files[2].path);
      expect(state.previewOpen.value).toBe(false);
      state.disposeAttachments();
    });

    it("is ⌘ on macOS and Ctrl on Windows and Linux, and the other key is a plain click", async () => {
      const { state } = setup();
      // Ctrl-click is a right click on macOS.
      state.selectFile(0, new MouseEvent("click", { ctrlKey: true, detail: 1 }));
      expect(state.selectedFile.value).toBe(0); expect(mocks.openPath).not.toHaveBeenCalled();
      mocks.platform.value = "windows";
      state.selectFile(1, new MouseEvent("click", { ctrlKey: true, detail: 1 }));
      expect(mocks.openPath).toHaveBeenCalledExactlyOnceWith(files[1].path);
      state.selectFile(2, new MouseEvent("click", { metaKey: true, detail: 1 }));
      expect(state.selectedFile.value).toBe(2); expect(mocks.openPath).toHaveBeenCalledTimes(1);
      state.disposeAttachments();
    });

    it("works on a rendered chip", async () => {
      const { state } = setup();
      const wrapper = mount(MessageSection, {
        global: {
          plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })],
          provide: { [PopupCtxKey as symbol]: {
            ...state, attachments: computed(() => files), request: ref(null), showDescription: ref(true),
            messageText: ref(""), viewSource: ref(false), copiedMessage: ref(false), copyMessage: vi.fn(),
          } as unknown as PopupContext },
        },
      });
      try {
        const chip = wrapper.findAll(".attachment")[1];
        chip.element.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1, metaKey: true }));
        expect(mocks.openPath).toHaveBeenCalledExactlyOnceWith(files[1].path);
        expect(state.previewOpen.value).toBe(false);
        chip.element.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
        expect(state.selectedFile.value).toBe(1);
      } finally { wrapper.unmount(); state.disposeAttachments(); }
    });
  });
  describe("a todo the text refers to", () => {
    function chip() {
      const anchor = document.createElement("a"); anchor.href = "#"; document.body.appendChild(anchor); return anchor;
    }

    it("opens beside the message like a block and closes on a second click on the same chip", async () => {
      const { state } = setup();
      state.activateTodo("todo-1", chip()); await settle();
      expect(state.previewOpen.value).toBe(true);
      expect(state.activeTodoId.value).toBe("todo-1");
      expect(state.previewKey.value).toBe("todo-todo-1");
      // Neither a file nor a block: none of their controls apply to it.
      expect(state.selectedFile.value).toBeNull();
      expect(state.isInlineBlockPreview.value).toBe(false);
      expect(state.isLinkedPreview.value).toBe(false);
      expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_layout", expect.objectContaining({ open: true }));
      state.activateTodo("todo-1"); await settle();
      expect(state.previewOpen.value).toBe(false);
      expect(state.activeTodoId.value).toBeNull();
      expect(mocks.invoke).toHaveBeenLastCalledWith("popup_preview_layout", expect.objectContaining({ open: false }));
      expect(mocks.openPath).not.toHaveBeenCalled();
      state.disposeAttachments();
    });

    it("is replaced by another todo without closing the panel", async () => {
      const { state } = setup();
      state.activateTodo("todo-1"); await settle();
      const opened = mocks.invoke.mock.calls.filter(([cmd]) => cmd === "popup_preview_layout").length;
      state.activateTodo("todo-2"); await settle();
      expect(state.activeTodoId.value).toBe("todo-2");
      expect(state.previewKey.value).toBe("todo-todo-2");
      expect(mocks.invoke.mock.calls.filter(([cmd]) => cmd === "popup_preview_layout")).toHaveLength(opened);
      state.disposeAttachments();
    });

    it("returns the focus to the chip that opened it without scrolling the page to it", async () => {
      const { state } = setup(); const opener = chip();
      state.activateTodo("todo-1", opener); await settle();
      focusInsidePreview();
      const focus = vi.spyOn(opener, "focus");
      state.stopPreview(); await settle();
      expect(focus).toHaveBeenCalledExactlyOnceWith({ preventScroll: true });
      expect(document.activeElement).toBe(opener);
      state.disposeAttachments();
    });

    it("goes Back to the file that was on show before it", async () => {
      const { state } = setup();
      state.selectFile(1); await settle();
      state.activateTodo("todo-1"); await settle();
      expect(state.canGoBack.value).toBe(true);
      state.goBack(); await settle();
      expect(state.activeTodoId.value).toBeNull();
      expect(state.selectedFile.value).toBe(1);
      expect(state.canGoBack.value).toBe(false);
      state.disposeAttachments();
    });

    it("is closed by Escape from the panel, like every other preview", async () => {
      const { state } = setup();
      state.activateTodo("todo-1"); await settle();
      const toolbar = document.createElement("div"); toolbar.className = "attachment-preview-toolbar";
      expect(state.handleAttachmentKey(key(toolbar, "Escape"))).toBe(true);
      expect(state.previewOpen.value).toBe(false);
      state.disposeAttachments();
    });

    it("is closed when another request takes the window", async () => {
      const { state, requestId } = setup();
      state.activateTodo("todo-1"); await settle();
      requestId.value = "request-2"; await settle();
      expect(state.previewOpen.value).toBe(false);
      expect(state.activeTodoId.value).toBeNull();
      state.disposeAttachments();
    });
  });

  describe("a file the text links to", () => {
    const link = "/proj/docs/report.md";
    const click = () => new MouseEvent("click", { detail: 1 });
    async function openLinked(state: ReturnType<typeof setup>["state"]) { state.activateLink(link, click()); await settle(); }

    it("is shown by the index the backend gave and handled by every command like an attachment", async () => {
      const { state } = setup(); await openLinked(state);
      expect(mocks.popupPreviewLink).toHaveBeenCalledExactlyOnceWith("request-1", link);
      expect(state.selectedFile.value).toBe(3);
      expect(state.previewFile.value).toMatchObject({ path: link, name: "report.md" });
      expect(state.previewName.value).toBe("report.md");
      expect(state.isLinkedPreview.value).toBe(true);
      expect(state.activeLinkPaths.value).toEqual(new Set([link]));
      expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_read", expect.objectContaining({ requestId: "request-1", index: 3 }));
      state.showPreviewMenu(); await state.revealFile();
      expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_menu", { requestId: "request-1", index: 3 });
      expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_reveal", { requestId: "request-1", index: 3 });
      state.openPreviewFile();
      expect(mocks.openPath).toHaveBeenCalledExactlyOnceWith(link);
      state.disposeAttachments();
    });

    it("gives way to an attachment chip, which brings the attachment navigation back", async () => {
      const { state } = setup(); await openLinked(state);
      state.selectFile(1); await settle();
      expect(state.selectedFile.value).toBe(1);
      expect(state.isLinkedPreview.value).toBe(false);
      expect(state.previewCount.value).toBe(3);
      expect(state.activeLinkPaths.value.has(link)).toBe(false);
      // The same link opens it again, through the backend.
      state.activateLink(link, click()); await settle();
      expect(state.selectedFile.value).toBe(3);
      expect(mocks.popupPreviewLink).toHaveBeenCalledTimes(2);
      state.disposeAttachments();
    });

    it("collapses on a second click on the link, as an attachment's chip does", async () => {
      const { state } = setup(); await openLinked(state);
      state.activateLink(link, click()); await settle();
      expect(state.previewOpen.value).toBe(false);
      expect(mocks.invoke).toHaveBeenLastCalledWith("popup_preview_layout", expect.objectContaining({ open: false }));
      expect(state.activeLinkPaths.value.size).toBe(0);
      state.disposeAttachments();
    });

    it("is not stepped through by the toolbar's arrows", async () => {
      const { state } = setup(); await openLinked(state);
      const toolbar = document.createElement("div"); toolbar.className = "attachment-preview-toolbar";
      expect(state.handleAttachmentKey(key(toolbar, "ArrowLeft"))).toBe(false);
      expect(state.handleAttachmentKey(key(toolbar, "ArrowRight"))).toBe(false);
      expect(state.selectedFile.value).toBe(3);
      // Escape still closes the panel.
      expect(state.handleAttachmentKey(key(toolbar, "Escape"))).toBe(true);
      expect(state.previewOpen.value).toBe(false);
      state.disposeAttachments();
    });

    it("follows the menu's quick look and copy-path actions by index, once registered by this window", async () => {
      const { state } = setup(); await state.initAttachmentPreviewListeners();
      const write = vi.fn(async () => {});
      Object.defineProperty(navigator, "clipboard", { value: { writeText: write }, configurable: true });
      // The menu was asked for after the link was registered: the quick look finds the file.
      state.activateLink(link, click()); await settle();
      state.stopPreview(); await settle();
      mocks.listeners.get("popup-preview-show")!({ payload: { requestId: "request-1", index: 3 } });
      expect(state.selectedFile.value).toBe(3);
      mocks.listeners.get("popup-preview-copy-path")!({ payload: { requestId: "request-1", index: 3 } });
      expect(write).toHaveBeenCalledExactlyOnceWith(link);
      // An index nobody registered here names nothing.
      state.stopPreview(); await settle();
      mocks.listeners.get("popup-preview-show")!({ payload: { requestId: "request-1", index: 9 } });
      expect(state.previewOpen.value).toBe(false);
      mocks.listeners.get("popup-preview-copy-path")!({ payload: { requestId: "request-1", index: 9 } });
      expect(write).toHaveBeenCalledTimes(1);
      state.disposeAttachments();
    });

    it("reports a failed browser open for the linked file on the owner it was asked of", async () => {
      const { state } = setup(); await openLinked(state);
      const original = mocks.invoke.getMockImplementation()!;
      mocks.invoke.mockImplementation(async (command, args) => {
        if (command === "popup_preview_open_browser") throw "limit";
        return original(command, args);
      });
      await state.openBrowser(); await settle();
      expect(state.browserErrorFile.value).toMatchObject({ path: link });
      expect(state.browserActionError.value).toBe("limit");
      mocks.invoke.mockImplementation(original); state.disposeAttachments();
    });

    it("is forgotten when another owner takes the window, and the next click is asked of the new owner", async () => {
      const { state, requestId } = setup(); await openLinked(state);
      requestId.value = "request-2"; await settle();
      expect(state.fileAt(3)).toBeNull();
      expect(state.previewFile.value).toBeNull();
      expect(state.activeLinkPaths.value.size).toBe(0);
      state.activateLink(link, click()); await settle();
      expect(mocks.popupPreviewLink).toHaveBeenLastCalledWith("request-2", link);
      state.disposeAttachments();
    });

    it("opens the system's way when the link names something the backend would not register", async () => {
      const error = vi.spyOn(console, "error").mockImplementation(() => {});
      const { state } = setup();
      mocks.popupPreviewLink.mockRejectedValueOnce("too many linked files");
      state.activateLink(link, click()); await settle();
      expect(mocks.openPath).toHaveBeenCalledExactlyOnceWith(link);
      expect(state.previewOpen.value).toBe(false);
      error.mockRestore(); state.disposeAttachments();
    });
  });

  describe("remote Mac-to-Mac attachments", () => {
    it("keeps original indices in visual order and upgrades ready images once", async () => {
      const attachments = computed(() => ["a.md", "shot.png", "b.md"].map((name, index) => ({
        name, path: "remote:studio:" + index, size: 100, isImage: index === 1,
      })));
      const remoteAttachments = computed(() => attachments.value.map((file, index) => ({
        ...file, assetId: String(index), mime: file.isImage ? "image/png" : "text/markdown",
      })));
      const state = useAttachments({ attachments, remoteAttachments, remote: ref(true), requestId: computed(() => "r") });
      state.thumbs.value[attachments.value[1].path] = "data:image/jpeg;base64,AAAA";
      await state.initAttachmentPreviewListeners();
      const wrapper = mount(MessageSection, {
        attachTo: document.body,
        global: {
          plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })],
          provide: { [PopupCtxKey as symbol]: {
            ...state, attachments, isRemote: ref(true), request: ref(null), showDescription: ref(true),
            messageText: ref(""), viewSource: ref(false), copiedMessage: ref(false), copyMessage: vi.fn(),
          } },
        },
      });
      try {
        const chips = wrapper.findAll<HTMLElement>(".attachment");
        expect(chips.map(chip => chip.attributes("data-attachment-index"))).toEqual(["1", "0", "2"]);
        expect(wrapper.findAll(".att-list .attachment")).toHaveLength(2);
        const card = wrapper.get(".att-image-cards .att-image-card");
        expect(card.find(".att-cloud-scrim").exists()).toBe(false);
        await card.get(".att-card-media button.att-card-dl").trigger("click");
        await settle();
        expect(mocks.popupRemoteAttachmentFetch).toHaveBeenCalledExactlyOnceWith("r", 1);
        expect(state.selectedFile.value).toBeNull();
        expect(state.remoteAssetStateById("1")).toBe("ready");
        expect(card.find(".att-card-dl").exists()).toBe(false);
        expect(card.get("img").attributes("src")).toBe("askhuman-image://localhost/thumb");
        expect(state.remoteCachedImageUrls.value["1"]).toBeUndefined();
        mocks.listeners.get("popup-remote-attachment-ready")!({ payload: { requestId: "r", index: 1, exportPath: "/tmp/new.png" } });
        await settle();
        expect(mocks.popupRemoteCachedImage).toHaveBeenCalledExactlyOnceWith("r", 1, true);
        await card.get("img").trigger("error");
        expect(state.thumbs.value[attachments.value[1].path]).toBeUndefined();
        expect(card.find("img").exists()).toBe(false);
        expect(card.find(".att-card-media > svg").exists()).toBe(true);
        state.showPreview(1);
        expect(state.activeLinkPaths.value.has("1")).toBe(true);
        state.handleAttachmentKey(key(chips[0].element, "ArrowRight"));
        expect(state.selectedFile.value).toBe(0);
        state.handleAttachmentKey(key(chips[1].element, "ArrowRight"));
        expect(state.selectedFile.value).toBe(2);
        state.handleAttachmentKey(key(chips[2].element, "ArrowLeft"));
        expect(state.selectedFile.value).toBe(0);
        state.visitRemoteDocumentImage(5, { name: "chart.png", path: "chart", isImage: true, size: 20 });
        expect(state.previewFile.value?.path).toBe("chart");
        expect(state.canGoBack.value).toBe(true);
        state.goBack();
        expect(state.selectedFile.value).toBe(0);
      } finally { wrapper.unmount(); state.disposeAttachments(); }
    });

    it("retries a failed card on the next ready event for the same export path", async () => {
      const file = { path: "remote:studio:photo", name: "photo.png", size: 2000, isImage: true };
      const state = useAttachments({
        requestId: computed(() => "r"), remote: ref(true), attachments: computed(() => [file]),
        remoteAttachments: ref([{ ...file, assetId: "photo", mime: "image/png" }]),
      });
      await state.initAttachmentPreviewListeners();
      const ready = () => mocks.listeners.get("popup-remote-attachment-ready")!({
        payload: { requestId: "r", index: 0, exportPath: "/tmp/photo.png" },
      });
      ready();
      await settle();
      expect(state.thumbs.value[file.path]).toBe("askhuman-image://localhost/thumb");
      state.failThumb(file.path);
      expect(state.thumbs.value[file.path]).toBeUndefined();
      mocks.popupRemoteCachedImage.mockResolvedValueOnce({ token: "replacement", width: 512, height: 256 });
      ready();
      await settle();
      expect(state.thumbs.value[file.path]).toBe("askhuman-image://localhost/replacement");
      ready();
      await settle();
      expect(mocks.popupRemoteCachedImage.mock.calls).toEqual([["r", 0, true], ["r", 0, true]]);
      state.disposeAttachments();
    });

    it("keeps the original for Markdown when the same remote image also has a card", async () => {
      const file = { path: "remote:studio:photo", name: "photo.gif", size: 2000, isImage: true };
      const asset = { ...file, assetId: "photo", mime: "image/gif" };
      mocks.popupRemoteAttachmentStates.mockResolvedValueOnce({ readyPaths: { 0: "/tmp/photo.gif" }, savedFiles: {}, historyReadyPaths: {} });
      mocks.popupRemoteCachedImage.mockResolvedValueOnce({ token: "card", width: 512, height: 256 })
        .mockResolvedValueOnce({ token: "animated", width: 2048, height: 1024 });
      const state = useAttachments({
        requestId: computed(() => "r"), remote: ref(true), attachments: computed(() => [file]),
        remoteAttachments: ref([asset]),
        remoteInlineAssets: ref(new Map([["photo.gif", { refKeys: ["photo.gif"], status: "file" as const, asset }]])),
      });
      await settle();
      expect(mocks.popupRemoteCachedImage.mock.calls).toEqual([["r", 0, true], ["r", 0]]);
      expect(state.thumbs.value[file.path]).toBe("askhuman-image://localhost/card");
      state.failThumb(file.path);
      expect(state.remoteCachedImageUrls.value.photo).toBe("askhuman-image://localhost/animated");
      state.disposeAttachments();
    });

    it("starts uncached pills non-draggable, fetches silently on cloud icon click, and enables 0ms drag once ready", async () => {
      const remoteFiles: FileAttachment[] = [
        { path: "a1", name: "spec.md", size: 2048, isImage: false },
        { path: "a2", name: "huge.mov", size: 15 * 1024 * 1024, isImage: false },
      ];
      const remoteMeta = ref([
        { assetId: "a1", name: "spec.md", size: 2048, mime: "text/markdown", isImage: false, tooLarge: false, gone: false },
        { assetId: "a2", name: "huge.mov", size: 15 * 1024 * 1024, mime: "video/quicktime", isImage: false, tooLarge: true, gone: false },
      ]);
      const state = useAttachments({
        attachments: computed(() => remoteFiles),
        requestId: computed(() => "remote/mac:r1"),
        remote: ref(true),
        remoteAttachments: remoteMeta,
      });
      await state.initAttachmentPreviewListeners();
      const wrapper = mount(MessageSection, {
        global: {
          plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })],
          provide: {
            [PopupCtxKey as symbol]: {
              ...state,
              isRemote: ref(true),
              attachments: computed(() => remoteFiles),
              request: ref(null),
              showDescription: ref(true),
              messageText: ref(""),
              viewSource: ref(false),
              copiedMessage: ref(false),
              copyMessage: vi.fn(),
            } as unknown as PopupContext,
          },
        },
      });
      try {
        await settle();
        const chips = wrapper.findAll(".attachment");
        // First pill: remote-pending, non-draggable, exposes left cloud-fetch button.
        expect(chips[0].classes()).toContain("remote-pending");
        expect(chips[0].attributes("draggable")).toBe("false");
        expect(chips[0].find("button.att-icon-action").exists()).toBe(true);
        // Dragging an uncached remote pill does not call startDrag.
        await chips[0].trigger("dragstart");
        expect(mocks.startDrag).not.toHaveBeenCalled();

        // Second pill: tooLarge, calm unavailable state, no cloud button, non-draggable.
        expect(chips[1].classes()).toContain("remote-too-large");
        expect(chips[1].attributes("draggable")).toBe("false");
        expect(chips[1].find("button.att-icon-action").exists()).toBe(false);
        expect(chips[1].find(".att-size").text()).toContain("Over 10 MB");

        // Right-clicking a remote pill opens the native remote attachment menu.
        await chips[0].trigger("contextmenu");
        expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_menu", { requestId: "remote/mac:r1", index: 0 });

        // Clicking the left cloud icon silently fetches without opening preview.
        await chips[0].get("button.att-icon-action").trigger("click");
        await settle();
        expect(mocks.popupRemoteAttachmentFetch).toHaveBeenCalledExactlyOnceWith("remote/mac:r1", 0);
        expect(state.selectedFile.value).toBeNull();
        expect(chips[0].classes()).not.toContain("remote-pending");
        expect(chips[0].attributes("draggable")).toBe("true");

        // Dragging the now-ready pill immediately passes the persistent exportPath to startDrag.
        await chips[0].trigger("dragstart");
        expect(mocks.startDrag).toHaveBeenCalledExactlyOnceWith(
          { item: ["/tmp/askhuman-remote-exports/hash/0.patch"], icon: fallbackDragIcon },
          expect.any(Function),
        );
      } finally {
        wrapper.unmount();
        state.disposeAttachments();
      }
    });

    it("hydrates already-cached remote attachments and tracks backend ready/saved events", async () => {
      mocks.popupRemoteAttachmentStates.mockResolvedValueOnce({
        readyPaths: { 0: "/tmp/askhuman-remote-exports/h0/0.patch" },
        savedFiles: { 0: { path: "/Users/me/Downloads/0.patch", fileName: "0.patch" } },
        historyReadyPaths: {},
      });
      const state = useAttachments({
        attachments: computed(() => files),
        requestId: computed(() => "remote/mac:r2"),
        remote: ref(true),
      });
      await state.initAttachmentPreviewListeners();
      await settle();
      expect(state.remoteAttachmentState(0)).toBe("ready");
      expect(state.remoteAttachmentState(1)).toBe("remote");
      expect(state.remoteSaved.value[0]?.fileName).toBe("0.patch");

      // Backend event from preview read marks index 1 ready without needing a separate fetch.
      mocks.listeners.get("popup-remote-attachment-ready")!({
        payload: { requestId: "remote/mac:r2", index: 1, exportPath: "/tmp/askhuman-remote-exports/h1/1.patch" },
      });
      expect(state.remoteAttachmentState(1)).toBe("ready");

      // Download action records saved state and sets the saved banner for the selected attachment.
      state.showPreview(1);
      await state.downloadRemoteAttachment(1);
      expect(mocks.popupRemoteAttachmentDownload).toHaveBeenCalledWith("remote/mac:r2", 1);
      expect(state.remoteSaved.value[1]?.fileName).toBe("1.patch");
      expect(state.remoteSavedBannerIndex.value).toBe(1);
      await state.revealFile(1);
      expect(mocks.popupRemoteAttachmentRevealSaved).toHaveBeenCalledWith("remote/mac:r2", 1);
      state.disposeAttachments();
    });

    it("isolates per-index download busy/error state, surfaces off-preview notices, and keeps nested cloud button Enter/Space local", async () => {
      let resolveFirst!: (value: { path: string; fileName: string; exportPath: string }) => void;
      mocks.popupRemoteAttachmentDownload.mockImplementationOnce(
        () => new Promise((resolve) => { resolveFirst = resolve; }),
      );
      mocks.popupRemoteAttachmentFetch.mockRejectedValueOnce("notFound");
      const remoteFiles: FileAttachment[] = [
        { path: "a1", name: "alpha.pdf", size: 2048, isImage: false },
        { path: "a2", name: "beta.png", size: 4096, isImage: true },
      ];
      const remoteMeta = ref([
        { assetId: "a1", name: "alpha.pdf", size: 2048, mime: "application/pdf", isImage: false, tooLarge: false, gone: false },
        { assetId: "a2", name: "beta.png", size: 4096, mime: "image/png", isImage: true, tooLarge: false, gone: false },
      ]);
      const state = useAttachments({
        attachments: computed(() => remoteFiles),
        requestId: computed(() => "remote/mac:r3"),
        remote: ref(true),
        remoteAttachments: remoteMeta,
      });
      await state.initAttachmentPreviewListeners();
      const wrapper = mount(MessageSection, {
        global: {
          plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })],
          provide: {
            [PopupCtxKey as symbol]: {
              ...state,
              isRemote: ref(true),
              attachments: computed(() => remoteFiles),
              request: ref(null),
              showDescription: ref(true),
              messageText: ref(""),
              viewSource: ref(false),
              copiedMessage: ref(false),
              copyMessage: vi.fn(),
            } as unknown as PopupContext,
          },
        },
      });
      try {
        await settle();

        // 1. Pressing Enter/Space on the inner cloud button must not be intercepted by handleAttachmentKey.
        const cloudBtn = wrapper.findAll(".attachment")[0].get("button.att-icon-action").element;
        const enterEvent = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true });
        Object.defineProperty(enterEvent, "target", { value: cloudBtn });
        expect(state.handleAttachmentKey(enterEvent)).toBe(false);
        expect(state.selectedFile.value).toBeNull();

        // 2. Cloud fetch failure with wire error `notFound` renders off-preview missing notice on the card.
        await state.fetchRemoteAttachment(1);
        await settle();
        expect(state.remoteErrors.value[1]).toBe("missing");
        expect(wrapper.find(".attachment-browser-error").text()).toContain("beta.png");
        expect(wrapper.find(".attachment-browser-error").text()).toContain("no longer exists");

        // 3. Starting download on index 0 while selecting index 1 keeps busy flag isolated to index 0.
        state.showPreview(0);
        const dlPromise = state.downloadRemoteAttachment(0);
        expect(state.remoteDownloading.value).toBe(true);
        state.showPreview(1);
        expect(state.remoteDownloading.value).toBe(false);
        expect(state.isRemoteDownloading(0)).toBe(true);

        // 4. Completing download on index 0 while preview is closed renders off-preview saved notice with Reveal.
        state.stopPreview();
        resolveFirst({
          path: "/Users/me/Downloads/alpha.pdf",
          fileName: "alpha.pdf",
          exportPath: "/tmp/askhuman-remote-exports/h0/alpha.pdf",
        });
        await dlPromise;
        await settle();
        expect(state.isRemoteDownloading(0)).toBe(false);
        expect(wrapper.find(".attachment-saved-notice").text()).toContain("alpha.pdf");

        // 5. Clicking Reveal after the saved file was deleted clears the stale saved notice and reports missing.
        mocks.popupRemoteAttachmentRevealSaved.mockRejectedValueOnce("saved attachment no longer exists");
        await wrapper.get(".attachment-saved-notice button").trigger("click");
        await settle();
        expect(wrapper.find(".attachment-saved-notice").exists()).toBe(false);
        expect(state.remoteErrors.value[0]).toBe("missing");
      } finally {
        wrapper.unmount();
        state.disposeAttachments();
      }
    });
  });
});
