import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import { createI18n } from "vue-i18n";
import { computed, defineComponent, h, nextTick, ref, shallowRef } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { HistoryEntry, PopupSessionHistoryPage, RemoteSessionExchange } from "../../lib/types";

const sessionHistoryMock = vi.fn<
  (requestId: string, beforeMs: number, beforeId?: string | null, limit?: number) => Promise<PopupSessionHistoryPage>
>();
const remoteHistoryLinkMock = vi.fn();
const remoteAttachmentStatesMock = vi.fn(async (_requestId: string) => ({
  readyPaths: {},
  savedFiles: {},
  historyReadyPaths: {},
}));
const remoteAttachmentFetchMock = vi.fn(async (_requestId: string, _index: number) => ({
  exportPath: "/tmp/askhuman-remote-exports/hist/preview.png",
  name: "preview.png",
  size: 4096,
}));

const eventListeners = new Map<string, (e: { payload: unknown }) => void>();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async () => ({ revision: 1, side: "right", mainWidth: 560, mainHeight: 620 })),
  convertFileSrc: (p: string) => `asset://${p}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, cb: (e: { payload: unknown }) => void) => {
    eventListeners.set(name, cb);
    return () => {
      if (eventListeners.get(name) === cb) eventListeners.delete(name);
    };
  }),
}));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({
  startDrag: vi.fn(async () => undefined),
}));
vi.mock("../../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/ipc")>()),
  popupSessionHistory: (...args: Parameters<typeof sessionHistoryMock>) => sessionHistoryMock(...args),
  popupRemoteHistoryLink: (...args: unknown[]) => remoteHistoryLinkMock(...args),
  popupRemoteAttachmentStates: (requestId: string) => remoteAttachmentStatesMock(requestId),
  popupRemoteAttachmentFetch: (requestId: string, index: number) => remoteAttachmentFetchMock(requestId, index),
  attachmentsExist: vi.fn(async (paths: string[]) => paths.map(() => true)),
  fileIconDataUrl: vi.fn(async () => ""),
  openPath: vi.fn(async () => undefined),
}));

import SessionHistoryThread from "./SessionHistoryThread.vue";
import { createCascade } from "./cssCascade.testkit";
import { underlyingPopupOwnerId, usePopupSessionHistory, type PopupSessionHistory } from "./usePopupSessionHistory";

function makeEntry(overrides: Partial<HistoryEntry> & { id: string; timestampMs: number }): HistoryEntry {
  return {
    project: "/work/sample",
    source: "Antigravity",
    agentKind: "antigravity",
    agentSessionId: "sess-1",
    action: "send",
    channel: "popup",
    isMarkdown: true,
    message: { text: "Short earlier message.", files: [] },
    questions: [
      {
        message: "Which approach should we take?",
        predefinedOptions: [
          { text: "Option A", recommended: true },
          { text: "Option B", recommended: false },
        ],
      },
    ],
    answers: [{ selectedOptions: ["Option A"], userInput: "Go with A.", images: [], files: [] }],
    annotations: [],
    ...overrides,
  };
}

describe("SessionHistoryThread & usePopupSessionHistory", () => {
  const wrappers: VueWrapper[] = [];

  beforeEach(() => {
    vi.mocked(invoke).mockReset();
    sessionHistoryMock.mockReset();
    remoteHistoryLinkMock.mockReset();
    remoteAttachmentFetchMock.mockClear();
    eventListeners.clear();
  });

  afterEach(() => {
    wrappers.splice(0).forEach((w) => w.unmount());
    vi.unstubAllGlobals();
    document.body.innerHTML = "";
  });

  function mountThread(
    options: {
      requestId?: string;
      isRemote?: boolean;
      openHistoryWindow?: () => void;
      currentCreatedAtMs?: number;
      agentKind?: string | null;
      agentLabel?: string;
      sourceName?: string;
      onDraggingOutChange?: (dragging: boolean) => void;
    } = {},
  ) {
    const requestId = ref(options.requestId ?? "req-current");
    const isRemote = ref(options.isRemote ?? false);
    const currentPreviewOpen = ref(false);
    const onActivatePreview = vi.fn();
    const layoutDelegate = vi.fn(async (open: boolean) => ({
      revision: 1,
      side: open ? ("right" as const) : ("closed" as const),
      mainWidth: 560,
      mainHeight: 620,
    }));
    const openHistoryWindow = options.openHistoryWindow ?? vi.fn();
    const scroller = document.createElement("div");
    Object.defineProperty(scroller, "clientHeight", { configurable: true, value: 400 });
    Object.defineProperty(scroller, "scrollHeight", { configurable: true, writable: true, value: 900 });
    scroller.scrollTo = vi.fn((arg?: ScrollToOptions | number, y?: number) => {
      if (typeof arg === "object" && arg && typeof arg.top === "number") scroller.scrollTop = arg.top;
      else if (typeof y === "number") scroller.scrollTop = y;
    }) as unknown as HTMLElement["scrollTo"];
    document.body.appendChild(scroller);

    let history!: PopupSessionHistory;
    const farAboveEvents: boolean[] = [];

    const Host = defineComponent({
      setup() {
        history = usePopupSessionHistory({
          requestId: computed(() => requestId.value),
          createdAtMs: ref(5000),
          isRemote,
          popupActive: ref(true),
          projectPath: ref("/work/sample"),
          layout: layoutDelegate,
          nativePreviewBlocked: ref(false),
          submitWithBareEnter: ref(false),
          find: shallowRef({
            findActive: ref(false),
            findScope: ref("question" as const),
            openFind: vi.fn(),
          }),
          registerAttachmentFind: () => () => undefined,
          refreshFind: vi.fn(),
          currentPreviewOpen,
          onActivatePreview,
          onDraggingOutChange: options.onDraggingOutChange,
        });
        return () =>
          h(SessionHistoryThread, {
            history,
            requestId: requestId.value,
            contentEl: scroller,
            currentCreatedAtMs: options.currentCreatedAtMs,
            agentKind: options.agentKind,
            agentLabel: options.agentLabel,
            sourceName: options.sourceName,
            openHistoryWindow,
            onFarAboveChange: (v: boolean) => farAboveEvents.push(v),
          });
      },
    });

    const wrapper = mount(Host, {
      attachTo: scroller,
      global: {
        plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })],
      },
    });
    wrappers.push(wrapper);
    return { wrapper, history, scroller, openHistoryWindow, onActivatePreview, layoutDelegate, farAboveEvents };
  }

  it("renders nothing while closed, and shows a calm empty topbar when 0 earlier records exist", async () => {
    sessionHistoryMock.mockResolvedValueOnce({
      origin: "local",
      items: [],
      more: false,
      historyEnabled: true,
    });
    const { wrapper, history, openHistoryWindow } = mountThread();
    expect(wrapper.find("[data-session-history-thread]").exists()).toBe(false);

    await history.toggle();
    await flushPromises();

    expect(wrapper.find("[data-session-history-thread]").exists()).toBe(true);
    expect(wrapper.text()).toContain("No earlier records in this session");
    expect(wrapper.find(".sh-current-divider").exists()).toBe(false);

    const openBtn = wrapper.findAll(".sh-tb-btn").find((b) => b.text().includes("History window"));
    expect(openBtn).toBeTruthy();
    await openBtn!.trigger("click");
    expect(openHistoryWindow).toHaveBeenCalledTimes(1);

    await history.toggle();
    expect(wrapper.find("[data-session-history-thread]").exists()).toBe(false);
  });

  it("moves focus and preview together across a turn's image and file rows", async () => {
    const files = ["a.md", "shot.png", "b.md"].map(name => ({
      name, path: "/work/sample/" + name, size: 100, isImage: name.endsWith(".png"),
    }));
    const entry = makeEntry({ id: "mixed", timestampMs: 1000, message: { text: "Files", files } });
    sessionHistoryMock.mockResolvedValueOnce({ origin: "local", items: [entry], more: false, historyEnabled: true });
    const { wrapper, history } = mountThread();
    await history.toggle();
    await flushPromises();
    const cards = wrapper.findAll<HTMLElement>(".sh-attachments .attachment");
    expect(cards.map(item => item.get(".att-name").text())).toEqual(["shot.png", "a.md", "b.md"]);
    cards[0].element.focus();
    await cards[0].trigger("keydown", { key: "ArrowRight" });
    expect(document.activeElement).toBe(cards[1].element);
    expect(history.previewPanelContext.previewIndex.value).toBe(0);
    expect(history.previewPanelContext.attachmentVisualOrder?.value).toEqual([1, 0, 2]);
    await cards[1].trigger("keydown", { key: "ArrowRight" });
    expect(history.previewPanelContext.previewIndex.value).toBe(2);
    await cards[2].trigger("keydown", { key: "ArrowLeft" });
    expect(history.previewPanelContext.previewIndex.value).toBe(0);
  });

  it("renders native read-only turns chronologically without a redundant Reply caption, highlights inline annotations, and opens shared preview with origin label", async () => {
    const older = makeEntry({
      id: "e1",
      timestampMs: 1_700_000_000_000,
      message: { text: "First turn summary.", files: [] },
    });
    const newer = makeEntry({
      id: "e2",
      timestampMs: 1_700_000_060_000,
      message: {
        text: "Annotated sentence stays highlighted directly on the original message text.",
        files: [{ path: "/work/sample/spec.md", name: "spec.md", size: 2048, isImage: false }],
      },
      annotations: [
        { quote: "highlighted directly on the original message", note: "Read-only note in place." },
      ],
      attachmentAnnotations: [
        {
          kind: "text",
          target: { kind: "attachment", index: 0, path: "/work/sample/spec.md" },
          entries: [{ quote: "scroll anchor", note: "Keep position steady", viewMode: "rendered" }],
        },
      ],
    });
    // Backend returns newest-first; thread displays oldest -> newest.
    sessionHistoryMock.mockResolvedValueOnce({
      origin: "local",
      items: [newer, older],
      more: false,
      historyEnabled: true,
    });

    const { wrapper, history, onActivatePreview } = mountThread();
    await history.toggle();
    await flushPromises();
    await nextTick();

    const turnEls = wrapper.findAll("[data-sh-turn]");
    expect(turnEls.map((el) => el.attributes("data-sh-turn"))).toEqual(["e1", "e2"]);
    expect(wrapper.find(".sh-current-divider").text()).toContain("Current request");
    // User annotation #1: no redundant "Reply" caption above the read-only reply box.
    expect(wrapper.find(".reply-caption").exists()).toBe(false);
    expect(wrapper.find(".sh-reply-text").text()).toBe("Go with A.");

    // In-place purple <mark class="an-mark"> applied directly on the historical message text.
    const mark = turnEls[1].find("mark.an-mark");
    expect(mark.exists()).toBe(true);
    expect(mark.attributes("data-annotation-n")).toBe("1");
    await mark.trigger("click");
    await nextTick();
    const pop = document.querySelector(".sh-an-popover");
    expect(pop?.textContent).toContain("Read-only note in place.");

    // Attachment chip shows purple badge (1) and hands off to the shared right preview with origin label.
    const attChip = turnEls[1].find(".sh-att-chip");
    expect(attChip.find(".att-an-badge").text()).toBe("1");
    await attChip.trigger("click");
    await flushPromises();
    expect(onActivatePreview).toHaveBeenCalledTimes(1);
    expect(history.previewOpen.value).toBe(true);
    expect(history.previewOwnerId.value).toBe("popup-history:req-current::e2");
    expect(history.previewOriginLabel.value).toContain("From earlier turn");
    expect(history.previewPanelContext.attachmentAnnotations?.readonly).toBe(true);
  });

  it("folds long messages while keeping replies visible, and anchors scrollHeight when loading older pages", async () => {
    const turn2 = makeEntry({
      id: "e2",
      timestampMs: 2000,
      message: { text: "Line\n".repeat(40), files: [] },
    });
    const turn1 = makeEntry({
      id: "e1",
      timestampMs: 1000,
      message: { text: "Older turn message.", files: [] },
    });
    sessionHistoryMock.mockResolvedValueOnce({ origin: "local", items: [turn2], more: true, historyEnabled: true });

    const { wrapper, history, scroller } = mountThread();
    await history.toggle();
    await flushPromises();

    // Simulate a tall rendered message (> 215px threshold).
    const measureEl = wrapper.find(".sh-msg-inner").element as HTMLElement;
    Object.defineProperty(measureEl, "scrollHeight", { configurable: true, value: 360 });
    await wrapper.find(".sh-msg-wrap").trigger("markdown-content-updated");
    await nextTick();

    expect(wrapper.find(".sh-msg-wrap").classes()).toContain("is-clipped");
    expect(wrapper.find(".sh-expand-link").exists()).toBe(true);
    // Reply remains visible while message is clipped, and unselected options have a disclosure button.
    expect(wrapper.find(".sh-reply-text").text()).toBe("Go with A.");
    expect(wrapper.find(".sh-opt-more").text()).toContain("Show 1 unselected options");

    // Expanding full message unclips while unselected options stay independently folded until clicked.
    await wrapper.find(".sh-expand-link").trigger("click");
    await nextTick();
    expect(wrapper.find(".sh-msg-wrap").classes()).not.toContain("is-clipped");
    expect(wrapper.findAll(".sh-opt-row").length).toBe(1);
    await wrapper.find(".sh-opt-more").trigger("click");
    await nextTick();
    expect(wrapper.findAll(".sh-opt-row").length).toBe(2);

    // Load older page and verify scrollHeight delta anchoring preserves scroll position.
    scroller.scrollTop = 120;
    Object.defineProperty(scroller, "scrollHeight", { configurable: true, writable: true, value: 900 });
    let resolveOlder!: (page: PopupSessionHistoryPage) => void;
    sessionHistoryMock.mockImplementationOnce(
      () => new Promise<PopupSessionHistoryPage>((resolve) => { resolveOlder = resolve; }),
    );
    const loadMoreBtn = wrapper.find(".sh-load-more");
    await loadMoreBtn.trigger("click");
    // Simulate new content increasing scrollHeight by 350px once prepended.
    Object.defineProperty(scroller, "scrollHeight", { configurable: true, writable: true, value: 1250 });
    resolveOlder({ origin: "local", items: [turn1], more: false, historyEnabled: true });
    await flushPromises();
    await nextTick();

    expect(wrapper.findAll("[data-sh-turn]").map((el) => el.attributes("data-sh-turn"))).toEqual(["e1", "e2"]);
    expect(scroller.scrollTop).toBe(470);
    expect(wrapper.text()).toContain("Start of this session");
  });

  it("releases full reply scopes on navigation and close without releasing list thumbnails", async () => {
    const path = "/tmp/photo.gif";
    const entry = makeEntry({
      id: "photos", timestampMs: 1000,
      answers: [{ selectedOptions: [], images: [path, "/tmp/other.png"], files: [] }],
    });
    sessionHistoryMock.mockResolvedValueOnce({ origin: "local", items: [entry], more: false, historyEnabled: true });
    let scopes = 0;
    vi.mocked(invoke).mockImplementation(async cmd => {
      if (cmd === "local_image_create_scope") return `scope-${++scopes}`;
      if (cmd === "local_image_prepare") return { token: `token-${scopes}`, width: 800, height: 600 };
    });
    const probes: HTMLImageElement[] = [];
    vi.stubGlobal("Image", function () {
      const img = document.createElement("img");
      Object.defineProperties(img, { naturalWidth: { value: 800 }, naturalHeight: { value: 600 } });
      probes.push(img);
      return img;
    });
    const { history } = mountThread();
    await history.toggle();
    await flushPromises();
    expect(invoke).toHaveBeenCalledWith("local_image_prepare", expect.objectContaining({ path, scope: "scope-1", thumbnail: true }));

    history.openLocalReplyImage(entry, 0, 0);
    await flushPromises();
    expect(invoke).toHaveBeenCalledWith("local_image_prepare", { path, scope: "scope-2", requestId: undefined, project: undefined });
    probes[0].dispatchEvent(new Event("load"));
    history.previewPanelContext.showPreview(1);
    await flushPromises();
    expect(invoke).toHaveBeenCalledWith("local_image_release_scope", { scope: "scope-2" });
    history.previewPanelContext.showPreview(0);
    await flushPromises();
    expect(invoke).toHaveBeenCalledWith("local_image_release_scope", { scope: "scope-3" });
    expect(probes[2].getAttribute("src")).toBe("asset://token-4");
    history.stopPreview();
    await flushPromises();
    expect(invoke).toHaveBeenCalledWith("local_image_release_scope", { scope: "scope-4" });
    expect(invoke).not.toHaveBeenCalledWith("local_image_release_scope", { scope: "scope-1" });
  });

  it("recovers cached and newly downloaded history pictures, skips wire thumbnails and resets failures", async () => {
    const message = { assetId: "message", name: "shot.png", size: 1200, mime: "image/png", isImage: true };
    const reply = { ...message, assetId: "reply" };
    const wire = { ...message, assetId: "wire", thumb: "AAAA" };
    const turn: RemoteSessionExchange = {
      id: "rx", at: 1000, channel: "popup", markdown: true, message: "Images",
      pictures: [message, wire], qs: [{ text: "Reply", pictures: [reply] }],
    };
    const page: PopupSessionHistoryPage = { origin: "remote", items: [turn], more: false };
    const cached = { readyPaths: {}, savedFiles: {}, historyReadyPaths: { message: "/tmp/shot.png", wire: "/tmp/wire.png" } };
    remoteAttachmentStatesMock.mockResolvedValueOnce(cached);
    sessionHistoryMock.mockResolvedValueOnce(page);
    const cachedUrl = "data:image/png;base64,BBBB";
    const downloadedUrl = "data:image/png;base64,CCCC";
    vi.mocked(invoke).mockResolvedValueOnce(cachedUrl).mockResolvedValueOnce(downloadedUrl);
    const { wrapper, history } = mountThread({ isRemote: true });
    await history.toggle();
    await flushPromises();
    const cards = wrapper.findAll(".sh-attachments .att-card-media");
    const replyThumb = wrapper.get(".sh-reply-thumbs .thumb");
    expect(cards[0].get("img").attributes("src")).toBe(cachedUrl);
    expect(cards[1].get("img").attributes("src")).toBe("data:image/jpeg;base64,AAAA");
    expect(replyThumb.find("img").exists()).toBe(false);
    await replyThumb.get(".thumb-cloud-action").trigger("click");
    await flushPromises();
    expect(replyThumb.get("img").attributes("src")).toBe(downloadedUrl);
    expect(vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "popup_preview_thumbnail")).toEqual([
      ["popup_preview_thumbnail", { requestId: "popup-remote-history:req-current::message", index: 0 }],
      ["popup_preview_thumbnail", { requestId: "popup-remote-history:req-current::reply", index: 0 }],
    ]);
    vi.mocked(invoke).mockResolvedValueOnce(cachedUrl);
    await cards[1].get("img").trigger("error");
    await flushPromises();
    expect(cards[1].get("img").attributes("src")).toBe(cachedUrl);
    await cards[1].get("img").trigger("error");
    await replyThumb.get("img").trigger("error");
    expect(cards[1].find("svg").exists()).toBe(true);
    expect(replyThumb.find(".thumb-preview svg").exists()).toBe(true);
    expect(history.remoteThumbFor(wire)).toBeNull();
    expect(history.remoteThumbFor(reply)).toBeNull();

    history.reset();
    expect(history.remoteThumbFor(message)).toBeNull();
    expect(history.remoteThumbFor(wire)).toBe("data:image/jpeg;base64,AAAA");
    sessionHistoryMock.mockResolvedValueOnce(page);
    remoteAttachmentStatesMock.mockResolvedValueOnce({ ...cached, historyReadyPaths: { reply: "/tmp/reply.png" } });
    vi.mocked(invoke).mockResolvedValueOnce(downloadedUrl);
    await history.toggle();
    await flushPromises();
    expect(history.remoteThumbFor(reply)).toBe(downloadedUrl);
  });

  it("replaces a broken wire thumbnail after the original is downloaded", async () => {
    const pic = { assetId: "shot", name: "shot.png", size: 1200, mime: "image/png", isImage: true, thumb: "AAAA" };
    sessionHistoryMock.mockResolvedValueOnce({
      origin: "remote", more: false,
      items: [{ id: "rx", at: 1000, channel: "popup", markdown: true, message: "Photo", pictures: [pic], qs: [] }],
    });
    const { wrapper, history } = mountThread({ isRemote: true });
    await history.toggle();
    await flushPromises();
    const card = wrapper.get(".sh-attachments .att-card-media");
    await card.get("img").trigger("error");
    expect(card.find("img").exists()).toBe(false);
    expect(invoke).not.toHaveBeenCalledWith("popup_preview_thumbnail", expect.anything());

    const recovered = "data:image/png;base64,BBBB";
    vi.mocked(invoke).mockResolvedValueOnce(recovered);
    await card.get(".att-card-dl").trigger("click");
    await flushPromises();
    expect(invoke).toHaveBeenCalledWith("popup_preview_thumbnail", { requestId: "popup-remote-history:req-current::shot", index: 0 });
    expect(card.get("img").attributes("src")).toBe(recovered);
  });

  it("checks each cached picture once across pages and ignores late thumbnail results after reset", async () => {
    const pic = { assetId: "first", name: "shot.png", size: 1200, mime: "image/png", isImage: true };
    const older = { ...pic, assetId: "older" };
    const turn: RemoteSessionExchange = {
      id: "first", at: 2000, channel: "popup", markdown: true, message: "Photo", pictures: [pic], qs: [],
    };
    sessionHistoryMock
      .mockResolvedValueOnce({ origin: "remote", items: [turn], more: true })
      .mockResolvedValueOnce({ origin: "remote", items: [{ ...turn, id: "older", at: 1000, pictures: [older] }], more: false });
    remoteAttachmentStatesMock.mockResolvedValueOnce({
      readyPaths: {}, savedFiles: {}, historyReadyPaths: { first: "/tmp/first.png", older: "/tmp/older.png" },
    });
    let finish!: (url: string) => void;
    vi.mocked(invoke).mockResolvedValueOnce(null).mockReturnValueOnce(new Promise<string>(resolve => { finish = resolve; }));
    const { history } = mountThread({ isRemote: true });
    await history.initPreviewListeners();
    await history.toggle();
    await flushPromises();
    await history.loadOlder();
    await flushPromises();
    expect(history.remoteThumbFor(pic)).toBeNull();
    expect(vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "popup_preview_thumbnail")).toHaveLength(2);
    expect(invoke).toHaveBeenCalledWith("popup_preview_thumbnail", { requestId: "popup-remote-history:req-current::older", index: 0 });
    const ready = (exportPath: string) => eventListeners.get("popup-remote-attachment-ready")!({
      payload: { requestId: "popup-remote-history:req-current::first", parentRequestId: "req-current", assetId: "first", index: 0, exportPath },
    });
    vi.mocked(invoke).mockRejectedValueOnce(new Error("missing")).mockResolvedValueOnce("data:image/png;base64,CCCC");
    ready("/tmp/second.png");
    await flushPromises();
    expect(history.remoteThumbFor(pic)).toBeNull();
    ready("/tmp/third.png");
    await flushPromises();
    expect(history.remoteThumbFor(pic)).toBe("data:image/png;base64,CCCC");
    expect(vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "popup_preview_thumbnail")).toHaveLength(4);
    history.reset();
    finish("data:image/png;base64,AAAA");
    await flushPromises();
    expect(history.remoteThumbFor(older)).toBeNull();
  });

  it("renders remote Mac SessionExchange turns and routes picture clicks to remote history preview", async () => {
    const remoteTurn: RemoteSessionExchange = {
      id: "rx-1",
      at: 1_700_000_120_000,
      channel: "ios",
      markdown: true,
      message: "Remote exchange from origin Mac.",
      attachments: 2,
      pictures: [
        {
          assetId: "hp:rx-1:m:0",
          name: "shot.png",
          size: 1200,
          mime: "image/png",
          isImage: true,
          thumb: "AAAA",
        },
      ],
      qs: [{ text: "Ship it?", selected: ["Yes"], input: "Looks good", images: 0, files: 0, pictures: [] }],
      notes: 1,
      attachmentAnnotations: [
        {
          kind: "image",
          name: "shot.png",
          pictureId: "hp:rx-1:m:0",
          marks: [{ number: 1, geometry: { kind: "pin", x: 0.5, y: 0.5 }, note: "Check corner" }],
        },
      ],
    };
    sessionHistoryMock.mockResolvedValueOnce({
      origin: "remote",
      items: [remoteTurn],
      more: false,
    });

    const { wrapper, history } = mountThread({ requestId: "remote/mac-a:r1", isRemote: true });
    await history.toggle();
    await flushPromises();

    expect(wrapper.find("[data-sh-turn='rx-1']").exists()).toBe(true);
    expect(wrapper.find(".sh-reply-text").text()).toBe("Looks good");
    expect(wrapper.find(".sh-an-chip").text()).toContain("Notes 2");
    expect(wrapper.find(".sh-meta-pill").text()).toContain("1 files");

    const thumbBtn = wrapper.find(".sh-att-thumb");
    expect(thumbBtn.find(".att-an-badge").text()).toBe("1");
    expect(thumbBtn.classes()).toContain("remote-pending");
    expect(thumbBtn.attributes("draggable")).toBe("false");

    expect(thumbBtn.classes()).toContain("att-image-card");
    expect(thumbBtn.find(".att-cloud-scrim").exists()).toBe(false);
    expect(thumbBtn.find(".att-card-media .att-card-dl").exists()).toBe(true);
    await thumbBtn.get("button.att-icon-action").trigger("click");
    await flushPromises();
    expect(remoteAttachmentFetchMock).toHaveBeenCalledWith(
      "popup-remote-history:remote/mac-a:r1::hp:rx-1:m:0",
      0,
    );
    expect(history.previewOpen.value).toBe(false);
    expect(thumbBtn.classes()).not.toContain("remote-pending");
    expect(thumbBtn.attributes("draggable")).toBe("true");
    expect(thumbBtn.find(".att-card-dl").exists()).toBe(false);

    // Right-clicking opens the native remote attachment menu.
    await thumbBtn.trigger("contextmenu");
    expect(invoke).toHaveBeenCalledWith("popup_preview_menu", {
      requestId: "popup-remote-history:remote/mac-a:r1::hp:rx-1:m:0",
      index: 0,
    });

    await thumbBtn.trigger("click");
    await flushPromises();

    expect(history.previewOpen.value).toBe(true);
    expect(history.previewOwnerId.value).toBe("popup-remote-history:remote/mac-a:r1::hp:rx-1:m:0");
    expect(history.previewPanelContext.remote?.value).toBe(true);
  });

  it("handles Quick Look from history context menus, remote reply pictures, and underlying owner IDs", async () => {
    expect(underlyingPopupOwnerId("popup-history:req-1::e2")).toBe("req-1");
    expect(underlyingPopupOwnerId("popup-remote-history:remote/mac:r1::hp:rx:0")).toBe("remote/mac:r1");
    expect(underlyingPopupOwnerId("plain-req")).toBe("plain-req");

    const remoteTurn: RemoteSessionExchange = {
      id: "rx-reply",
      at: 1_700_000_130_000,
      channel: "popup",
      markdown: true,
      message: "Check the reply picture.",
      attachments: 0,
      pictures: [],
      qs: [
        {
          text: "Attach screenshot",
          selected: [],
          input: "Here it is",
          images: 1,
          files: 0,
          pictures: [
            {
              assetId: "hp:rx-reply:q0:0",
              name: "reply-shot.png",
              size: 2400,
              mime: "image/png",
              isImage: true,
              thumb: "AAAA",
            },
          ],
        },
      ],
      notes: 0,
      attachmentAnnotations: [],
    };
    sessionHistoryMock.mockResolvedValueOnce({
      origin: "remote",
      items: [remoteTurn],
      more: false,
    });

    const { wrapper, history } = mountThread({ requestId: "remote/mac-a:r2", isRemote: true });
    await history.initPreviewListeners();
    await history.toggle();
    await flushPromises();

    // Remote reply picture exposes silent cloud fetch, deterministic drag gating, and right-click menu.
    const replyThumb = wrapper.find(".sh-reply-thumbs .thumb");
    expect(replyThumb.classes()).toContain("remote-pending");
    expect(replyThumb.attributes("draggable")).toBe("false");
    await replyThumb.get("button.thumb-cloud-action").trigger("click");
    await flushPromises();
    expect(remoteAttachmentFetchMock).toHaveBeenCalledWith(
      "popup-remote-history:remote/mac-a:r2::hp:rx-reply:q0:0",
      0,
    );
    expect(history.previewOpen.value).toBe(false);
    expect(replyThumb.classes()).not.toContain("remote-pending");
    expect(replyThumb.attributes("draggable")).toBe("true");

    // Quick Look from the native context menu opens preview even when nothing was previewed yet,
    // and invoking Quick Look a second time keeps the preview open instead of toggling closed.
    const showHandler = eventListeners.get("popup-preview-show");
    expect(showHandler).toBeDefined();
    showHandler!({
      payload: { requestId: "popup-remote-history:remote/mac-a:r2::hp:rx-reply:q0:0", index: 0 },
    });
    await flushPromises();
    expect(history.previewOpen.value).toBe(true);
    expect(history.previewOwnerId.value).toBe("popup-remote-history:remote/mac-a:r2::hp:rx-reply:q0:0");

    showHandler!({
      payload: { requestId: "popup-remote-history:remote/mac-a:r2::hp:rx-reply:q0:0", index: 0 },
    });
    await flushPromises();
    expect(history.previewOpen.value).toBe(true);

    // Collapsing while an async history link lookup is in flight cancels the outgoing remote read
    // and ignores the stale link result.
    let resolveDelayedLink!: (v: unknown) => void;
    remoteHistoryLinkMock.mockImplementationOnce(
      () => new Promise((resolve) => { resolveDelayedLink = resolve; }),
    );
    const pendingLink = history.openRemoteLinkedFile(remoteTurn, "docs/late.md");
    history.collapse();
    await flushPromises();
    expect(invoke).toHaveBeenCalledWith(
      "popup_preview_cancel_read",
      expect.objectContaining({ requestId: "popup-remote-history:remote/mac-a:r2::hp:rx-reply:q0:0" }),
    );
    resolveDelayedLink({
      kind: "file",
      index: 0,
      file: { path: "hi:rx-reply:0", name: "late.md", size: 10, isImage: false },
    });
    await pendingLink;
    await flushPromises();
    expect(history.previewOpen.value).toBe(false);
  });

  it("keeps the current request anchored with zero drift during open/folding, peeks a modest sliver, and restores scroll position on close", async () => {
    const turn = makeEntry({ id: "e1", timestampMs: 1_700_000_000_000 });
    sessionHistoryMock.mockResolvedValueOnce({
      origin: "local",
      items: [turn],
      more: false,
      historyEnabled: true,
    });

    const rafQueue: FrameRequestCallback[] = [];
    const flushRafFrame = (ts: number) => {
      const batch = rafQueue.splice(0);
      for (const cb of batch) cb(ts);
    };
    const rafSpy = vi
      .spyOn(window, "requestAnimationFrame")
      .mockImplementation((cb: FrameRequestCallback) => {
        rafQueue.push(cb);
        return rafQueue.length;
      });
    try {
      const { wrapper, history, scroller } = mountThread();
      // Add a sibling representing the current active request inside `.content` with live geometry.
      let threadHeight = 1400;
      const mountedHeight = () => (wrapper.find("[data-session-history-thread]").exists() ? threadHeight : 0);
      const currentEl = document.createElement("div");
      currentEl.className = "message";
      scroller.appendChild(currentEl);
      scroller.getBoundingClientRect = () => new DOMRect(0, 0, 560, 400);
      currentEl.getBoundingClientRect = () =>
        new DOMRect(0, 16 + mountedHeight() - scroller.scrollTop, 520, 900);
      Object.defineProperty(scroller, "scrollHeight", {
        configurable: true,
        get: () => 16 + mountedHeight() + 900,
      });

      // Start at the top of the current request (scrollTop = 0, currentEl at viewport Y = 16).
      scroller.scrollTop = 0;

      await history.toggle();
      await flushPromises();
      await nextTick();

      const threadEl = wrapper.find("[data-session-history-thread]").element as HTMLElement;
      const dividerEl = wrapper.find(".sh-current-divider").element as HTMLElement;
      threadEl.getBoundingClientRect = () => new DOMRect(0, 16 - scroller.scrollTop, 520, mountedHeight());
      dividerEl.getBoundingClientRect = () =>
        new DOMRect(0, 16 + mountedHeight() - 40 - scroller.scrollTop, 520, 24);

      // Simulate Turn 4 folding from 1400 -> 1040 before Frame 1 commits.
      threadHeight = 1040;
      await nextTick();
      await nextTick();

      // Frame 1: commits the anchored scrollTop so currentEl stays pinned at Y = 16 (0px drift).
      expect(rafQueue.length).toBeGreaterThan(0);
      flushRafFrame(16);
      expect(scroller.scrollTop).toBe(1040);
      expect(currentEl.getBoundingClientRect().top).toBe(16);

      // Frame 2: gently glides from 1040 -> dividerTop (1016) - peek (108) = 908.
      expect(rafQueue.length).toBeGreaterThan(0);
      flushRafFrame(32);
      expect(scroller.scrollTop).toBe(908);

      // Close while browsing history -> restores pre-open scrollTop (0).
      scroller.scrollTop = 180;
      history.collapse();
      await nextTick();
      expect(scroller.scrollTop).toBe(0);

      // Scroll partway down the current request (260), re-open (cached), and verify close restores 260.
      scroller.scrollTop = 260;
      await history.toggle();
      await nextTick();
      const reopenedThreadEl = wrapper.find("[data-session-history-thread]").element as HTMLElement;
      const reopenedDividerEl = wrapper.find(".sh-current-divider").element as HTMLElement;
      reopenedThreadEl.getBoundingClientRect = () => new DOMRect(0, 16 - scroller.scrollTop, 520, mountedHeight());
      reopenedDividerEl.getBoundingClientRect = () =>
        new DOMRect(0, 16 + mountedHeight() - 40 - scroller.scrollTop, 520, 24);
      await nextTick();
      await nextTick();
      // Frame 1 holds currentEl at its exact pre-open viewport Y (16 - 260 = -244 -> scrollTop = 1300).
      flushRafFrame(48);
      expect(scroller.scrollTop).toBe(1300);
      // Frame 2 smoothly glides upward above the divider so the history is immediately revealed.
      flushRafFrame(64);
      expect(scroller.scrollTop).toBe(908);

      // Closing restores 260.
      history.collapse();
      await nextTick();
      expect(scroller.scrollTop).toBe(260);

      // Re-open and scroll deep inside the current request (> span 1040 + 8) -> preserves 310 on close.
      await history.toggle();
      await nextTick();
      const thirdThreadEl = wrapper.find("[data-session-history-thread]").element as HTMLElement;
      const thirdDividerEl = wrapper.find(".sh-current-divider").element as HTMLElement;
      thirdThreadEl.getBoundingClientRect = () => new DOMRect(0, 16 - scroller.scrollTop, 520, mountedHeight());
      thirdDividerEl.getBoundingClientRect = () =>
        new DOMRect(0, 16 + mountedHeight() - 40 - scroller.scrollTop, 520, 24);
      await nextTick();
      await nextTick();
      flushRafFrame(80);
      flushRafFrame(96);

      scroller.scrollTop = 1040 + 310;
      history.collapse();
      await nextTick();
      expect(scroller.scrollTop).toBe(310);
    } finally {
      rafSpy.mockRestore();
    }
  });

  it("folds all unselected options behind a lightweight link when the user replied with free text only (0 selected)", async () => {
    const turn = makeEntry({
      id: "e-free-text",
      timestampMs: 1_700_000_030_000,
      questions: [
        {
          message: "Pick a layout direction?",
          predefinedOptions: [
            { text: "Option 1", recommended: true },
            { text: "Option 2", recommended: false },
            { text: "Option 3", recommended: false },
          ],
        },
      ],
      answers: [{ selectedOptions: [], userInput: "Refine typography without extra cards.", images: [], files: [] }],
    });
    sessionHistoryMock.mockResolvedValueOnce({
      origin: "local",
      items: [turn],
      more: false,
      historyEnabled: true,
    });

    const { wrapper, history } = mountThread();
    await history.toggle();
    await flushPromises();
    await nextTick();

    // Initially collapsed behind the lightweight inline link (no .options container, reply stays visible).
    expect(wrapper.find(".sh-opt-fold-link").exists()).toBe(true);
    expect(wrapper.find(".sh-opt-fold-link").text()).toContain("Show 3 unselected options");
    expect(wrapper.find(".sh-options-group").exists()).toBe(false);
    expect(wrapper.findAll(".sh-opt-row").length).toBe(0);
    expect(wrapper.find(".sh-reply-text").text()).toBe("Refine typography without extra cards.");

    // Expanding shows the native .options list and a collapse row.
    await wrapper.find(".sh-opt-fold-link").trigger("click");
    await nextTick();
    expect(wrapper.find(".sh-opt-fold-link").exists()).toBe(false);
    expect(wrapper.findAll(".sh-opt-row").length).toBe(3);
    expect(wrapper.find(".sh-opt-more").text()).toContain("Hide unselected options");

    // Collapsing returns to the lightweight inline link.
    await wrapper.find(".sh-opt-more").trigger("click");
    await nextTick();
    expect(wrapper.find(".sh-opt-fold-link").exists()).toBe(true);
    expect(wrapper.find(".sh-options-group").exists()).toBe(false);
  });

  it("restores pre-open scroll position when closing an empty-history notice", async () => {
    sessionHistoryMock.mockResolvedValueOnce({
      origin: "local",
      items: [],
      more: false,
      historyEnabled: true,
    });
    const { history, scroller } = mountThread();
    scroller.scrollTop = 320;

    await history.toggle();
    await flushPromises();
    await nextTick();
    // Empty notice scrolls to top so the user can see "No earlier records in this session".
    expect(scroller.scrollTop).toBe(0);

    history.collapse();
    await nextTick();
    expect(scroller.scrollTop).toBe(320);
  });

  it("ignores out-of-flow QuestionSkipLink siblings when anchoring open and measuring span on close", async () => {
    const turn = makeEntry({ id: "e-skip", timestampMs: 1_700_000_000_000 });
    sessionHistoryMock.mockResolvedValueOnce({
      origin: "local",
      items: [turn],
      more: false,
      historyEnabled: true,
    });

    const rafQueue: FrameRequestCallback[] = [];
    const flushRafFrame = (ts: number) => {
      const batch = rafQueue.splice(0);
      for (const cb of batch) cb(ts);
    };
    const rafSpy = vi
      .spyOn(window, "requestAnimationFrame")
      .mockImplementation((cb: FrameRequestCallback) => {
        rafQueue.push(cb);
        return rafQueue.length;
      });
    try {
      const { wrapper, history, scroller } = mountThread();
      const threadHeight = 1040;
      const mountedHeight = () => (wrapper.find("[data-session-history-thread]").exists() ? threadHeight : 0);

      // Simulate PopupRegions mixed page: an out-of-flow QuestionSkipLink precedes the real content.
      const skipLink = document.createElement("button");
      skipLink.className = "question-skip";
      skipLink.style.position = "absolute";
      skipLink.getBoundingClientRect = () => new DOMRect(0, 0, 120, 24);
      scroller.appendChild(skipLink);

      const currentEl = document.createElement("div");
      currentEl.className = "message";
      scroller.appendChild(currentEl);

      scroller.getBoundingClientRect = () => new DOMRect(0, 0, 560, 400);
      currentEl.getBoundingClientRect = () =>
        new DOMRect(0, 16 + mountedHeight() - scroller.scrollTop, 520, 900);
      Object.defineProperty(scroller, "scrollHeight", {
        configurable: true,
        get: () => 16 + mountedHeight() + 900,
      });

      scroller.scrollTop = 0;
      await history.toggle();
      await flushPromises();
      await nextTick();

      const threadEl = wrapper.find("[data-session-history-thread]").element as HTMLElement;
      const dividerEl = wrapper.find(".sh-current-divider").element as HTMLElement;
      threadEl.getBoundingClientRect = () => new DOMRect(0, 16 - scroller.scrollTop, 520, mountedHeight());
      dividerEl.getBoundingClientRect = () =>
        new DOMRect(0, 16 + mountedHeight() - 40 - scroller.scrollTop, 520, 24);

      await nextTick();
      await nextTick();
      flushRafFrame(16);
      expect(scroller.scrollTop).toBe(1040);
      expect(currentEl.getBoundingClientRect().top).toBe(16);

      flushRafFrame(32);
      expect(scroller.scrollTop).toBe(908);

      // Scroll inside current request and close: span calculation must also ignore QuestionSkipLink.
      scroller.scrollTop = 1040 + 310;
      history.collapse();
      await nextTick();
      expect(scroller.scrollTop).toBe(310);
    } finally {
      rafSpy.mockRestore();
    }
  });

  it("anchors slow remote fetches after wheel events during loading and after Retry", async () => {
    vi.useFakeTimers();
    const rafQueue: FrameRequestCallback[] = [];
    const flushRafFrame = (ts: number) => {
      const batch = rafQueue.splice(0);
      for (const cb of batch) cb(ts);
    };
    const rafSpy = vi
      .spyOn(window, "requestAnimationFrame")
      .mockImplementation((cb: FrameRequestCallback) => {
        rafQueue.push(cb);
        return rafQueue.length;
      });
    try {
      const remoteTurn: RemoteSessionExchange = {
        id: "rx-slow",
        at: 1_700_000_120_000,
        channel: "popup",
        markdown: true,
        message: "Remote turn arriving after loading bar appeared.",
        attachments: 0,
        pictures: [],
        qs: [{ text: "Proceed?", selected: ["Yes"], input: "", images: 0, files: 0, pictures: [] }],
        notes: 0,
      };

      // Part 1: Slow remote fetch (>120ms) with a wheel event while waiting.
      let resolveSlow!: (page: PopupSessionHistoryPage) => void;
      sessionHistoryMock.mockImplementationOnce(
        () => new Promise<PopupSessionHistoryPage>((resolve) => { resolveSlow = resolve; }),
      );
      const { wrapper, history, scroller, farAboveEvents } = mountThread({
        requestId: "remote/mac-a:slow-1",
        isRemote: true,
      });
      const threadHeight = () => {
        if (!wrapper.find("[data-session-history-thread]").exists()) return 0;
        return history.turns.value.length > 0 ? 1040 : 60;
      };
      const currentEl = document.createElement("div");
      currentEl.className = "message";
      scroller.appendChild(currentEl);
      scroller.getBoundingClientRect = () => new DOMRect(0, 0, 560, 400);
      currentEl.getBoundingClientRect = () =>
        new DOMRect(0, 16 + threadHeight() - scroller.scrollTop, 520, 900);
      Object.defineProperty(scroller, "scrollHeight", {
        configurable: true,
        get: () => 16 + threadHeight() + 900,
      });

      const togglePromise = history.toggle();
      // Advance past the 120ms threshold so the loading topbar mounts visibly at scrollTop = 0.
      vi.advanceTimersByTime(150);
      await nextTick();
      expect(history.open.value).toBe(true);
      expect(scroller.scrollTop).toBe(0);

      // User wheels during the remote wait (previously dropped activePin and left scrollTop at 0).
      scroller.dispatchEvent(new WheelEvent("wheel", { deltaY: 12 }));

      resolveSlow({ origin: "remote", items: [remoteTurn], more: false });
      await togglePromise;
      await flushPromises();
      await nextTick();

      const threadEl = wrapper.find("[data-session-history-thread]").element as HTMLElement;
      const dividerEl = wrapper.find(".sh-current-divider").element as HTMLElement;
      threadEl.getBoundingClientRect = () => new DOMRect(0, 16 - scroller.scrollTop, 520, threadHeight());
      dividerEl.getBoundingClientRect = () =>
        new DOMRect(0, 16 + threadHeight() - 40 - scroller.scrollTop, 520, 24);

      await nextTick();
      await nextTick();
      flushRafFrame(16);
      expect(scroller.scrollTop).toBe(1040);
      expect(currentEl.getBoundingClientRect().top).toBe(16);
      flushRafFrame(32);
      expect(scroller.scrollTop).toBe(908);
      expect(farAboveEvents[farAboveEvents.length - 1] ?? false).toBe(false);

      // Part 2: Initial remote fetch fails, then user clicks Retry while thread is already open.
      let rejectFirst!: (err: Error) => void;
      sessionHistoryMock.mockImplementationOnce(
        () => new Promise<PopupSessionHistoryPage>((_, reject) => { rejectFirst = reject; }),
      );
      const retryMount = mountThread({ requestId: "remote/mac-a:retry-1", isRemote: true });
      const retryHeight = () => {
        if (!retryMount.wrapper.find("[data-session-history-thread]").exists()) return 0;
        return retryMount.history.turns.value.length > 0 ? 1040 : 60;
      };
      const retryCurrent = document.createElement("div");
      retryCurrent.className = "message";
      retryMount.scroller.appendChild(retryCurrent);
      retryMount.scroller.getBoundingClientRect = () => new DOMRect(0, 0, 560, 400);
      retryCurrent.getBoundingClientRect = () =>
        new DOMRect(0, 16 + retryHeight() - retryMount.scroller.scrollTop, 520, 900);
      Object.defineProperty(retryMount.scroller, "scrollHeight", {
        configurable: true,
        get: () => 16 + retryHeight() + 900,
      });

      const firstAttempt = retryMount.history.toggle();
      vi.advanceTimersByTime(150);
      await nextTick();
      rejectFirst(new Error("remote session history request timed out"));
      await firstAttempt;
      await flushPromises();
      await nextTick();
      expect(retryMount.history.open.value).toBe(true);
      expect(retryMount.history.error.value).toContain("timed out");

      let resolveRetry!: (page: PopupSessionHistoryPage) => void;
      sessionHistoryMock.mockImplementationOnce(
        () => new Promise<PopupSessionHistoryPage>((resolve) => { resolveRetry = resolve; }),
      );
      retryMount.history.retry();
      await nextTick();
      resolveRetry({ origin: "remote", items: [remoteTurn], more: false });
      await flushPromises();
      await nextTick();

      const retryThreadEl = retryMount.wrapper.find("[data-session-history-thread]").element as HTMLElement;
      const retryDividerEl = retryMount.wrapper.find(".sh-current-divider").element as HTMLElement;
      retryThreadEl.getBoundingClientRect = () =>
        new DOMRect(0, 16 - retryMount.scroller.scrollTop, 520, retryHeight());
      retryDividerEl.getBoundingClientRect = () =>
        new DOMRect(0, 16 + retryHeight() - 40 - retryMount.scroller.scrollTop, 520, 24);

      await nextTick();
      await nextTick();
      flushRafFrame(48);
      expect(retryMount.scroller.scrollTop).toBe(1040);
      flushRafFrame(64);
      expect(retryMount.scroller.scrollTop).toBe(908);
    } finally {
      rafSpy.mockRestore();
      vi.useRealTimers();
    }
  });

  it("compensates off-screen turn resizes only for uncompensated drift without double-shifting native scroll anchoring", async () => {
    const t1 = makeEntry({ id: "e-top", timestampMs: 1_700_000_000_000 });
    const t2 = makeEntry({ id: "e-bot", timestampMs: 1_700_000_060_000 });
    sessionHistoryMock.mockResolvedValueOnce({
      origin: "local",
      items: [t2, t1],
      more: false,
      historyEnabled: true,
    });

    const observers: Array<{ callback: ResizeObserverCallback; targets: Set<Element> }> = [];
    const OriginalRO = globalThis.ResizeObserver;
    class FakeResizeObserver {
      private record: { callback: ResizeObserverCallback; targets: Set<Element> };
      constructor(cb: ResizeObserverCallback) {
        this.record = { callback: cb, targets: new Set() };
        observers.push(this.record);
      }
      observe(el: Element) {
        this.record.targets.add(el);
      }
      unobserve(el: Element) {
        this.record.targets.delete(el);
      }
      disconnect() {
        this.record.targets.clear();
      }
    }
    globalThis.ResizeObserver = FakeResizeObserver as unknown as typeof ResizeObserver;

    const rafQueue: FrameRequestCallback[] = [];
    const flushRafFrame = (ts: number) => {
      const batch = rafQueue.splice(0);
      for (const cb of batch) cb(ts);
    };
    const rafSpy = vi
      .spyOn(window, "requestAnimationFrame")
      .mockImplementation((cb: FrameRequestCallback) => {
        rafQueue.push(cb);
        return rafQueue.length;
      });
    try {
      const { wrapper, history, scroller } = mountThread();
      let turn1Height = 500;
      const turn2Height = 540;
      const threadHeight = () =>
        wrapper.find("[data-session-history-thread]").exists() ? turn1Height + turn2Height : 0;

      const currentEl = document.createElement("div");
      currentEl.className = "message";
      scroller.appendChild(currentEl);
      scroller.getBoundingClientRect = () => new DOMRect(0, 0, 560, 400);
      currentEl.getBoundingClientRect = () =>
        new DOMRect(0, 16 + threadHeight() - scroller.scrollTop, 520, 900);
      Object.defineProperty(scroller, "scrollHeight", {
        configurable: true,
        get: () => 16 + threadHeight() + 900,
      });

      await history.toggle();
      await flushPromises();
      await nextTick();

      const threadEl = wrapper.find("[data-session-history-thread]").element as HTMLElement;
      const dividerEl = wrapper.find(".sh-current-divider").element as HTMLElement;
      const turn1El = wrapper.find("[data-sh-turn='e-top']").element as HTMLElement;
      const turn2El = wrapper.find("[data-sh-turn='e-bot']").element as HTMLElement;

      threadEl.getBoundingClientRect = () => new DOMRect(0, 16 - scroller.scrollTop, 520, threadHeight());
      turn1El.getBoundingClientRect = () => new DOMRect(0, 16 - scroller.scrollTop, 520, turn1Height);
      turn2El.getBoundingClientRect = () =>
        new DOMRect(0, 16 + turn1Height - scroller.scrollTop, 520, turn2Height);
      dividerEl.getBoundingClientRect = () =>
        new DOMRect(0, 16 + threadHeight() - 40 - scroller.scrollTop, 520, 24);

      await nextTick();
      await nextTick();
      flushRafFrame(16);
      flushRafFrame(32);
      // Settled after Frame 2 peek (scrollTop = 908, divider viewport Y = 108).
      expect(scroller.scrollTop).toBe(908);
      expect(dividerEl.getBoundingClientRect().top).toBe(108);
      // Dispatch scroll event so lastDividerViewportY snapshots the post-peek coordinate.
      scroller.dispatchEvent(new Event("scroll"));

      const turnObserver = observers.find((o) => o.targets.has(turn1El));
      expect(turnObserver).toBeTruthy();

      // Case A: Engine without native scroll anchoring — Turn 1 grows +300px off-screen, drifting divider by +300px.
      turn1Height += 300;
      turnObserver!.callback([{ target: turn1El } as unknown as ResizeObserverEntry], {} as ResizeObserver);
      expect(scroller.scrollTop).toBe(1208);
      expect(dividerEl.getBoundingClientRect().top).toBe(108);

      // Case B: Engine WITH native scroll anchoring — Turn 1 grows +300px AND browser already moved scrollTop +300px.
      turn1Height += 300;
      scroller.scrollTop += 300;
      expect(dividerEl.getBoundingClientRect().top).toBe(108);
      turnObserver!.callback([{ target: turn1El } as unknown as ResizeObserverEntry], {} as ResizeObserver);
      // Must NOT double-compensate beyond 1508.
      expect(scroller.scrollTop).toBe(1508);
      expect(dividerEl.getBoundingClientRect().top).toBe(108);
    } finally {
      rafSpy.mockRestore();
      globalThis.ResizeObserver = OriginalRO;
    }
  });

  it("adds an exact bottom scroll runway on short active bodies so reveal animation runs for both tall and short history, shrinks as content grows, and clears on close", async () => {
    const turn = makeEntry({ id: "e-short-body", timestampMs: 1_700_000_000_000 });
    sessionHistoryMock.mockResolvedValueOnce({
      origin: "local",
      items: [turn],
      more: false,
      historyEnabled: true,
    });

    const observers: Array<{ callback: ResizeObserverCallback; targets: Set<Element> }> = [];
    const OriginalRO = globalThis.ResizeObserver;
    class FakeResizeObserver {
      private record: { callback: ResizeObserverCallback; targets: Set<Element> };
      constructor(cb: ResizeObserverCallback) {
        this.record = { callback: cb, targets: new Set() };
        observers.push(this.record);
      }
      observe(el: Element) {
        this.record.targets.add(el);
      }
      unobserve(el: Element) {
        this.record.targets.delete(el);
      }
      disconnect() {
        this.record.targets.clear();
      }
    }
    globalThis.ResizeObserver = FakeResizeObserver as unknown as typeof ResizeObserver;

    const rafQueue: FrameRequestCallback[] = [];
    const flushRafFrame = (ts: number) => {
      const batch = rafQueue.splice(0);
      for (const cb of batch) cb(ts);
    };
    const rafSpy = vi
      .spyOn(window, "requestAnimationFrame")
      .mockImplementation((cb: FrameRequestCallback) => {
        rafQueue.push(cb);
        return rafQueue.length;
      });
    try {
      // Part 1: Short body (120px) + tall history (1040px) in a 500px viewport.
      const { wrapper, history, scroller } = mountThread();
      const threadHeight = 1040;
      let currentHeight = 120;
      const mountedHeight = () => (wrapper.find("[data-session-history-thread]").exists() ? threadHeight : 0);
      const runwayPx = () =>
        scroller.hasAttribute("data-sh-runway")
          ? parseFloat(scroller.style.getPropertyValue("--sh-bottom-runway")) || 0
          : 0;

      scroller.style.paddingBottom = "12px";
      Object.defineProperty(scroller, "clientHeight", { configurable: true, value: 500 });
      scroller.getBoundingClientRect = () => new DOMRect(0, 0, 560, 500);

      const currentEl = document.createElement("div");
      currentEl.className = "message";
      scroller.appendChild(currentEl);
      currentEl.getBoundingClientRect = () =>
        new DOMRect(0, 16 + mountedHeight() - scroller.scrollTop, 520, currentHeight);
      Object.defineProperty(scroller, "scrollHeight", {
        configurable: true,
        // Mirror CSSOM View: scrollHeight is never smaller than clientHeight.
        get: () => Math.max(500, 16 + mountedHeight() + currentHeight + 12 + runwayPx()),
      });

      scroller.scrollTop = 0;
      await history.toggle();
      await flushPromises();
      await nextTick();

      const threadEl = wrapper.find("[data-session-history-thread]").element as HTMLElement;
      const dividerEl = wrapper.find(".sh-current-divider").element as HTMLElement;
      threadEl.getBoundingClientRect = () => new DOMRect(0, 16 - scroller.scrollTop, 520, mountedHeight());
      dividerEl.getBoundingClientRect = () =>
        new DOMRect(0, 16 + mountedHeight() - 40 - scroller.scrollTop, 520, 24);

      await nextTick();
      await nextTick();

      // Exact deficit: (500 - 16) - (120 + 12) = 352px.
      expect(scroller.hasAttribute("data-sh-runway")).toBe(true);
      expect(scroller.style.getPropertyValue("--sh-bottom-runway")).toBe("352px");

      // Frame 1 pins currentEl at its exact pre-open Y = 16 (scrollTop = 1040, never clamped).
      flushRafFrame(16);
      expect(scroller.scrollTop).toBe(1040);
      expect(currentEl.getBoundingClientRect().top).toBe(16);

      // Frame 2 smoothly glides upward to reveal the divider + sliver of history.
      const scrollToSpy = scroller.scrollTo as unknown as ReturnType<typeof vi.fn>;
      scrollToSpy.mockClear();
      flushRafFrame(32);
      expect(scrollToSpy).toHaveBeenCalledWith({ top: 906, behavior: "smooth" });
      expect(scroller.scrollTop).toBe(906);

      // Current body grows +100px (e.g. user types reply) -> runway shrinks by 100px.
      const runwayObserver = observers.find((o) => o.targets.has(currentEl));
      expect(runwayObserver).toBeTruthy();
      currentHeight = 220;
      runwayObserver!.callback([{ target: currentEl } as unknown as ResizeObserverEntry], {} as ResizeObserver);
      expect(scroller.style.getPropertyValue("--sh-bottom-runway")).toBe("252px");

      // Current body grows past full viewport -> runway clears automatically.
      currentHeight = 520;
      runwayObserver!.callback([{ target: currentEl } as unknown as ResizeObserverEntry], {} as ResizeObserver);
      expect(scroller.hasAttribute("data-sh-runway")).toBe(false);
      expect(scroller.style.getPropertyValue("--sh-bottom-runway")).toBe("");

      // Shrink back, verify runway restores, then collapse clears runway and restores scrollTop = 0.
      currentHeight = 120;
      runwayObserver!.callback([{ target: currentEl } as unknown as ResizeObserverEntry], {} as ResizeObserver);
      expect(scroller.style.getPropertyValue("--sh-bottom-runway")).toBe("352px");
      history.collapse();
      await nextTick();
      expect(scroller.hasAttribute("data-sh-runway")).toBe(false);
      expect(scroller.style.getPropertyValue("--sh-bottom-runway")).toBe("");
      expect(scroller.scrollTop).toBe(0);

      // Part 2: Short body (120px) + SHORT history (160px) where total natural height < clientHeight (500px).
      sessionHistoryMock.mockResolvedValueOnce({
        origin: "local",
        items: [makeEntry({ id: "e-tiny", timestampMs: 1_700_000_000_000 })],
        more: false,
        historyEnabled: true,
      });
      const tiny = mountThread({ requestId: "req-tiny" });
      const tinyThreadH = 160;
      const tinyMountedH = () => (tiny.wrapper.find("[data-session-history-thread]").exists() ? tinyThreadH : 0);
      const tinyRunwayPx = () =>
        tiny.scroller.hasAttribute("data-sh-runway")
          ? parseFloat(tiny.scroller.style.getPropertyValue("--sh-bottom-runway")) || 0
          : 0;
      tiny.scroller.style.paddingBottom = "12px";
      Object.defineProperty(tiny.scroller, "clientHeight", { configurable: true, value: 500 });
      tiny.scroller.getBoundingClientRect = () => new DOMRect(0, 0, 560, 500);
      const tinyCurrentEl = document.createElement("div");
      tinyCurrentEl.className = "message";
      tiny.scroller.appendChild(tinyCurrentEl);
      tinyCurrentEl.getBoundingClientRect = () =>
        new DOMRect(0, 16 + tinyMountedH() - tiny.scroller.scrollTop, 520, 120);
      Object.defineProperty(tiny.scroller, "scrollHeight", {
        configurable: true,
        get: () => Math.max(500, 16 + tinyMountedH() + 120 + 12 + tinyRunwayPx()),
      });

      tiny.scroller.scrollTop = 0;
      await tiny.history.toggle();
      await flushPromises();
      await nextTick();
      const tinyThreadEl = tiny.wrapper.find("[data-session-history-thread]").element as HTMLElement;
      const tinyDividerEl = tiny.wrapper.find(".sh-current-divider").element as HTMLElement;
      tinyThreadEl.getBoundingClientRect = () => new DOMRect(0, 16 - tiny.scroller.scrollTop, 520, tinyMountedH());
      tinyDividerEl.getBoundingClientRect = () =>
        new DOMRect(0, 16 + tinyMountedH() - 40 - tiny.scroller.scrollTop, 520, 24);
      await nextTick();
      await nextTick();

      flushRafFrame(48);
      expect(tiny.scroller.scrollTop).toBe(160);
      expect(tinyCurrentEl.getBoundingClientRect().top).toBe(16);
      const tinyScrollTo = tiny.scroller.scrollTo as unknown as ReturnType<typeof vi.fn>;
      tinyScrollTo.mockClear();
      flushRafFrame(64);
      expect(tinyScrollTo).toHaveBeenCalledWith({ top: 26, behavior: "smooth" });
      expect(tiny.scroller.scrollTop).toBe(26);

      // Part 3: Empty history on a short body must NOT add any bottom runway.
      sessionHistoryMock.mockResolvedValueOnce({
        origin: "local",
        items: [],
        more: false,
        historyEnabled: true,
      });
      const empty = mountThread({ requestId: "req-empty-short" });
      empty.scroller.style.paddingBottom = "12px";
      Object.defineProperty(empty.scroller, "clientHeight", { configurable: true, value: 500 });
      empty.scroller.getBoundingClientRect = () => new DOMRect(0, 0, 560, 500);
      const emptyCurrentEl = document.createElement("div");
      emptyCurrentEl.className = "message";
      emptyCurrentEl.getBoundingClientRect = () => new DOMRect(0, 16, 520, 120);
      empty.scroller.appendChild(emptyCurrentEl);

      await empty.history.toggle();
      await flushPromises();
      await nextTick();
      expect(empty.scroller.hasAttribute("data-sh-runway")).toBe(false);
      expect(empty.scroller.style.getPropertyValue("--sh-bottom-runway")).toBe("");
    } finally {
      rafSpy.mockRestore();
      globalThis.ResizeObserver = OriginalRO;
    }
  });

  it("renders staggered dual cards with ask/reply timestamps, places annotations in Human header and 0-selected fold link below written reply, hides ack-only notes, and renders quiet elapsed gaps", async () => {
    const base = 1_700_000_000_000;
    const min = 60_000;
    const ackNote = makeEntry({
      id: "t-ack-note",
      askedAtMs: base,
      timestampMs: base,
      async: true,
      message: { text: "Background check finished.", files: [] },
      questions: [],
      answers: [],
    });
    const askWithZeroSelected = makeEntry({
      id: "t-ask-1",
      askedAtMs: base + 2 * min,
      timestampMs: base + 6 * min,
      message: { text: "Choose a rollout style.", files: [] },
      questions: [
        {
          message: "Preferred style?",
          predefinedOptions: [
            { text: "Option A", recommended: true },
            { text: "Option B", recommended: false },
          ],
        },
      ],
      answers: [{ selectedOptions: [], userInput: "Custom free-text answer", images: [], files: [] }],
      annotations: [{ quote: "rollout style", note: "Keep it subtle" }],
    });
    const repliedNote = makeEntry({
      id: "t-replied-note",
      askedAtMs: base + 12 * min,
      timestampMs: base + 14 * min,
      async: true,
      message: { text: "Updated CSS tokens.", files: [] },
      questions: [],
      answers: [],
      noteReply: {
        delivery: "interject",
        text: "Also check dark mode contrast.",
        attachments: [],
        annotations: [],
      },
    });

    sessionHistoryMock.mockResolvedValueOnce({
      origin: "local",
      // Server returns newest-first.
      items: [repliedNote, askWithZeroSelected, ackNote],
      more: false,
      historyEnabled: true,
    });

    const { wrapper, history } = mountThread({
      currentCreatedAtMs: base + 19 * min,
      agentKind: "codex",
      sourceName: "Codex",
    });
    await history.toggle();
    await flushPromises();
    await nextTick();

    const turns = wrapper.findAll("[data-sh-turn]");
    expect(turns).toHaveLength(3);

    // 1. Ack-only note: Agent-only card (no Human card, no "Received" pill, and no elapsed gap after it).
    expect(turns[0].classes()).toContain("is-agent-only");
    expect(turns[0].find(".sh-agent-card.is-note-card").exists()).toBe(true);
    expect(turns[0].find(".sh-human-card").exists()).toBe(false);
    expect(turns[0].find(".sh-note-received").exists()).toBe(false);

    // 2. Ask turn with 0 selected options: annotation chip lives in right Human header,
    //    single question renders "?" prefix badge, and "Show 2 unselected options" sits AFTER the written reply.
    const askTurn = turns[1];
    expect(askTurn.find(".sh-agent-card .sh-an-chip").exists()).toBe(false);
    expect(askTurn.find(".sh-human-head .sh-an-chip").exists()).toBe(true);
    expect(askTurn.find(".sh-human-head .sh-human-name").text()).toBe("Human");
    expect(askTurn.find(".sh-human-head .sh-human-avatar").exists()).toBe(true);
    expect(askTurn.find(".sh-q-head .workspace-index.is-single").text().trim()).toBe("?");
    const humanIdentityEl = askTurn.find(".sh-human-head .sh-human-identity").element;
    const humanToolsEl = askTurn.find(".sh-human-head .sh-human-tools").element;
    expect(Boolean(humanIdentityEl.compareDocumentPosition(humanToolsEl) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);
    const ansStack = askTurn.find(".sh-ans-stack").element;
    const replyEl = askTurn.find(".sh-reply-text").element;
    const foldBtn = askTurn.find(".sh-opt-fold-link").element;
    expect(ansStack.contains(replyEl)).toBe(true);
    expect(Boolean(replyEl.compareDocumentPosition(foldBtn) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);

    // 3. Replied note: Agent card keeps green note tint, Human card stays unified blue (no .is-note on reply).
    const noteTurn = turns[2];
    expect(noteTurn.classes()).not.toContain("is-agent-only");
    expect(noteTurn.find(".sh-agent-card.is-note-card").exists()).toBe(true);
    expect(noteTurn.find(".sh-human-card .sh-reply-text").text()).toBe("Also check dark mode contrast.");
    expect(noteTurn.find(".sh-reply-text.is-note").exists()).toBe(false);

    // 4. Elapsed gaps: omitted after ack-only note, shown between ask -> repliedNote (6m later),
    //    and shown above Current Request divider (5m later).
    const elapsedLabels = wrapper.findAll(".sh-elapsed-gap").map((n) => n.text().trim());
    expect(elapsedLabels).toEqual(["6m later", "5m later"]);
  });

  it("converts base64url remote thumbnails to padded standard base64 and shows '?' prefix on single remote question", async () => {
    // Unpadded base64url containing both `-` and `_` (for bytes [0xFB, 0xEF, 0xBE, 0xFF, 0xFF]).
    const b64u = "--_-_--";
    const expectedDataUrl = "data:image/jpeg;base64,++/+/++=";
    sessionHistoryMock.mockResolvedValueOnce({
      origin: "remote",
      more: false,
      items: [
        {
          id: "rx-thumb-1",
          at: 2_000_000,
          askedAt: 1_990_000,
          channel: "ios",
          markdown: true,
          message: "Attached comparison renders.",
          pictures: [
            {
              assetId: "hp:rx-thumb-1:m:0",
              name: "light.png",
              size: 513_300,
              mime: "image/png",
              isImage: true,
              thumb: b64u,
            },
          ],
          qs: [
            {
              text: "What next?",
              input: "Looks good",
              pictures: [
                {
                  assetId: "hp:rx-thumb-1:q:0:0",
                  name: "image.png",
                  size: 42_000,
                  mime: "image/png",
                  isImage: true,
                  thumb: b64u,
                },
              ],
            },
          ],
        },
      ],
    });

    const { wrapper, history } = mountThread({ isRemote: true });
    await history.toggle();
    await flushPromises();
    await nextTick();

    const turn = wrapper.find("[data-sh-turn='rx-thumb-1']");
    expect(turn.find(".sh-q-head .workspace-index.is-single").text().trim()).toBe("?");
    const imgs = turn.findAll("img");
    expect(imgs).toHaveLength(2);
    expect(imgs[0].attributes("src")).toBe(expectedDataUrl);
    expect(imgs[1].attributes("src")).toBe(expectedDataUrl);
  });

  it("hides unselected project todo options in history disclosures while keeping a selected todo visible", async () => {
    const unselectedTodoTurn = makeEntry({
      id: "h-todo-unselected",
      timestampMs: 2_000_000,
      questions: [
        {
          message: "What next?",
          predefinedOptions: [
            { text: "Commit changes", recommended: true },
            { text: "Run todo: Fix debugger", recommended: false, todoId: "todo-1" },
            { text: "Run todo: Speed up indexing", recommended: false, todoId: "todo-2" },
            { text: "End turn", recommended: false },
          ],
        },
      ],
      answers: [{ selectedOptions: [], userInput: "Custom direction", images: [], files: [] }],
    });
    const selectedTodoTurn = makeEntry({
      id: "h-todo-selected",
      timestampMs: 2_060_000,
      questions: [
        {
          message: "What next?",
          predefinedOptions: [
            { text: "Commit changes", recommended: true },
            { text: "Run todo: Fix debugger", recommended: false, todoId: "todo-1" },
            { text: "Run todo: Speed up indexing", recommended: false, todoId: "todo-2" },
          ],
        },
      ],
      answers: [{ selectedOptions: ["Run todo: Fix debugger"], userInput: "", images: [], files: [] }],
    });
    sessionHistoryMock.mockResolvedValueOnce({
      origin: "local",
      items: [selectedTodoTurn, unselectedTodoTurn],
      more: false,
      historyEnabled: true,
    });

    const { wrapper, history } = mountThread();
    await history.toggle();
    await flushPromises();
    await nextTick();

    // 1. 0-selected turn: only the 2 non-todo options are counted and expanded.
    const t0 = wrapper.find("[data-sh-turn='h-todo-unselected']");
    expect(t0.find(".sh-opt-fold-link").text()).toContain("2");
    await t0.find(".sh-opt-fold-link").trigger("click");
    await nextTick();
    expect(t0.findAll(".sh-opt-row").map((n) => n.text())).toEqual([
      expect.stringContaining("Commit changes"),
      expect.stringContaining("End turn"),
    ]);

    // 2. Selected-todo turn: selected todo stays visible; only 1 non-todo unselected option remains in the disclosure.
    const t1 = wrapper.find("[data-sh-turn='h-todo-selected']");
    expect(t1.findAll(".sh-opt-row.selected").map((n) => n.text())).toEqual([
      expect.stringContaining("Run todo: Fix debugger"),
    ]);
    expect(t1.find(".sh-opt-more").text()).toContain("1");
    await t1.find(".sh-opt-more").trigger("click");
    await nextTick();
    expect(t1.findAll(".sh-opt-row").map((n) => n.text())).toEqual([
      expect.stringContaining("Commit changes"),
      expect.stringContaining("Run todo: Fix debugger"),
    ]);
  });

  it("distinguishes regular notes, away reports, and away auto-replies with distinct card classes", async () => {
    const regularNote = makeEntry({
      id: "h-note-regular",
      timestampMs: 2_000_000,
      async: true,
      awayReport: false,
      message: { text: "Progress update.", files: [] },
      questions: [],
      answers: [],
    });
    const awayReportTurn = makeEntry({
      id: "h-note-away-report",
      timestampMs: 2_060_000,
      async: true,
      awayReport: true,
      message: { text: "Completed overnight verification.", files: [] },
      questions: [],
      answers: [],
    });
    const awayAutoReply = makeEntry({
      id: "h-ask-away-auto",
      timestampMs: 2_120_000,
      async: false,
      channel: "away",
      message: { text: "Need confirmation to continue.", files: [] },
      questions: [{ message: "Proceed?", predefinedOptions: [] }],
      answers: [{ selectedOptions: [], userInput: "Auto-replied while away.", images: [], files: [] }],
    });
    sessionHistoryMock.mockResolvedValueOnce({
      origin: "local",
      items: [awayAutoReply, awayReportTurn, regularNote],
      more: false,
      historyEnabled: true,
    });

    const { wrapper, history } = mountThread();
    await history.toggle();
    await flushPromises();
    await nextTick();

    const noteEl = wrapper.find("[data-sh-turn='h-note-regular']");
    expect(noteEl.classes()).not.toContain("is-away");
    expect(noteEl.find(".sh-agent-card").classes()).toContain("is-note-card");
    expect(noteEl.find(".sh-agent-card").classes()).not.toContain("is-away-card");
    expect(noteEl.find(".sh-turn-kind").classes()).not.toContain("is-away");

    const reportEl = wrapper.find("[data-sh-turn='h-note-away-report']");
    expect(reportEl.classes()).not.toContain("is-away");
    expect(reportEl.find(".sh-agent-card").classes()).toContain("is-away-card");
    expect(reportEl.find(".sh-agent-card").classes()).not.toContain("is-note-card");
    expect(reportEl.find(".sh-turn-kind").classes()).toContain("is-away");

    const autoEl = wrapper.find("[data-sh-turn='h-ask-away-auto']");
    expect(autoEl.classes()).toContain("is-away");
    expect(autoEl.find(".sh-agent-card").classes()).not.toContain("is-note-card");
    expect(autoEl.find(".sh-agent-card").classes()).not.toContain("is-away-card");
    expect(autoEl.find(".sh-turn-kind").classes()).toContain("is-away");
    expect(autoEl.find(".sh-reply-text").classes()).toContain("is-away");
  });

  it("keeps note and away-report card tints, fold fade, and table overlays intact across light, dark, and system-dark themes", async () => {
    const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
    const popupCss = readFileSync("src/views/popup/popup.css", "utf8");
    const workspaceCss = readFileSync("src/views/popup/workspace.css", "utf8");
    // Strip `@media (prefers-color-scheme: dark)` blocks when simulating a light OS so forced
    // `.theme-dark` and `system-light` are exercised independently of system-dark media rules.
    const stripDarkMedia = (css: string): string => {
      let out = "";
      const re = /@media\s*\(\s*prefers-color-scheme\s*:\s*dark\s*\)\s*\{/g;
      let cursor = 0;
      for (let match = re.exec(css); match; match = re.exec(css)) {
        out += css.slice(cursor, match.index);
        let depth = 1;
        let i = re.lastIndex;
        for (; i < css.length && depth > 0; i++) {
          if (css[i] === "{") depth++;
          else if (css[i] === "}") depth--;
        }
        cursor = i;
        re.lastIndex = i;
      }
      return out + css.slice(cursor);
    };
    const orders = [
      ["popup before workspace", `${popupCss}\n${workspaceCss}`],
      ["workspace before popup", `${workspaceCss}\n${popupCss}`],
    ] as const;
    const themes = [
      { label: "system-light", rootClass: "", osDark: false, expectDark: false },
      { label: "explicit-light-on-dark-os", rootClass: "theme-light", osDark: true, expectDark: false },
      { label: "explicit-dark-on-light-os", rootClass: "theme-dark", osDark: false, expectDark: true },
      { label: "explicit-dark-on-dark-os", rootClass: "theme-dark", osDark: true, expectDark: true },
      { label: "system-dark", rootClass: "", osDark: true, expectDark: true },
    ] as const;

    const prevRootClass = document.documentElement.className;
    try {
      for (const [orderLabel, sheet] of orders) {
        const lightOsCascade = createCascade(stripDarkMedia(sheet));
        const darkOsCascade = createCascade(sheet);
        for (const theme of themes) {
          const cascade = theme.osDark ? darkOsCascade : lightOsCascade;
          document.documentElement.className = theme.rootClass;
          document.body.innerHTML = `
            <div class="inbox-root inbox-workspace">
              <div class="content">
                <div class="sh-list">
                  <section class="sh-turn" data-kind="ask">
                    <div class="sh-agent-card">
                      <div class="sh-msg-wrap is-clipped"><div class="table-block"></div></div>
                    </div>
                    <div class="sh-qa-stack"><div class="table-block"></div></div>
                  </section>
                  <section class="sh-turn" data-kind="note">
                    <div class="sh-agent-card is-note-card">
                      <div class="sh-msg-wrap is-clipped"><div class="table-block"></div></div>
                    </div>
                  </section>
                  <section class="sh-turn" data-kind="away-report">
                    <div class="sh-agent-card is-away-card">
                      <div class="sh-msg-wrap is-clipped"><div class="table-block"></div></div>
                    </div>
                  </section>
                </div>
              </div>
            </div>`;

          const ctx = `${orderLabel} / ${theme.label}`;
          const askTurn = document.querySelector("[data-kind='ask']")!;
          const askCard = askTurn.querySelector(".sh-agent-card")!;
          const humanCard = askTurn.querySelector(".sh-qa-stack")!;
          const noteCard = document.querySelector("[data-kind='note'] .sh-agent-card")!;
          const awayCard = document.querySelector("[data-kind='away-report'] .sh-agent-card")!;

          // Default Agent surface tokens switch cleanly on `.sh-turn` between light and dark themes.
          const expectedAgentMix = theme.expectDark ? "#fff" : "var(--text-primary)";
          expect(cascade(askTurn, "--sh-agent-bg"), ctx).toContain(expectedAgentMix);
          expect(cascade(askTurn, "--sh-agent-border"), ctx).toContain(expectedAgentMix);
          expect(cascade(askCard, "--sh-card-bg"), ctx).toBe("var(--sh-agent-bg)");
          expect(cascade(askCard, "--sh-card-border"), ctx).toBe("var(--sh-agent-border)");
          expect(cascade(askCard, "background"), ctx).toBe("var(--sh-card-bg)");
          expect(cascade(askCard, "border"), ctx).toContain("var(--sh-card-border)");
          expect(cascade(askCard, "border-color"), ctx).toBeUndefined();

          // Note and away-report modifiers keep their theme colors even under `:root:not(.theme-light)`.
          expect(cascade(noteCard, "--sh-card-bg"), ctx).toContain("var(--note)");
          expect(cascade(noteCard, "--sh-card-border"), ctx).toContain("var(--note)");
          expect(cascade(noteCard, "background"), ctx).toBe("var(--sh-card-bg)");
          expect(cascade(noteCard, "border"), ctx).toContain("var(--sh-card-border)");
          expect(cascade(noteCard, "border-color"), ctx).toBeUndefined();

          expect(cascade(awayCard, "--sh-card-bg"), ctx).toContain("var(--away)");
          expect(cascade(awayCard, "--sh-card-border"), ctx).toContain("var(--away)");
          expect(cascade(awayCard, "background"), ctx).toBe("var(--sh-card-bg)");
          expect(cascade(awayCard, "border"), ctx).toContain("var(--sh-card-border)");
          expect(cascade(awayCard, "border-color"), ctx).toBeUndefined();

          // Fold fade gradient and sticky table overlays inherit `--sh-card-bg` on every card variant.
          for (const card of [askCard, noteCard, awayCard]) {
            const clipped = card.querySelector(".sh-msg-wrap.is-clipped")!;
            expect(cascade(clipped, "background", "::after"), ctx).toContain("var(--sh-card-bg");
            expect(cascade(card.querySelector(".table-block")!, "--surface-overlay"), ctx).toBe("var(--sh-card-bg)");
          }
          expect(cascade(humanCard.querySelector(".table-block")!, "--surface-overlay"), ctx).toBe("var(--sh-card-bg)");
          expect(cascade(humanCard, "background"), ctx).toBe("var(--sh-card-bg)");
          expect(cascade(humanCard, "--sh-card-bg"), ctx).toContain(theme.expectDark ? "10%" : "6%");
        }
      }
    } finally {
      document.documentElement.className = prevRootClass;
      document.body.innerHTML = "";
    }
  });

  it("supports drag-out, right-click menus, missing-file refusal, and off-preview callbacks for all 4 local history attachment kinds", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    const ipc = await import("../../lib/ipc");
    const { startDrag } = await import("@crabnebula/tauri-plugin-drag");
    vi.mocked(ipc.attachmentsExist).mockImplementation(async (paths: string[]) =>
      paths.map((p) => !p.includes("missing")),
    );
    vi.mocked(ipc.fileIconDataUrl).mockResolvedValue("data:image/png;base64,iVBORw0KGgo=");

    const askTurn = makeEntry({
      id: "e-ask",
      timestampMs: 2_000_000,
      message: {
        text: "Review [spec](/tmp/linked-spec.md) and attachments.",
        files: [
          { path: "/tmp/design.md", name: "design.md", size: 512, isImage: false },
          { path: "/tmp/missing-agent.txt", name: "missing-agent.txt", size: 64, isImage: false },
        ],
      },
      answers: [{
        selectedOptions: ["Option A"],
        userInput: "Attached reply.",
        images: ["/tmp/reply-shot.png"],
        files: ["/tmp/reply-notes.md"],
      }],
    });
    const noteTurn = makeEntry({
      id: "e-note",
      timestampMs: 1_000_000,
      async: true,
      message: {
        text: "Background note.",
        files: [{ path: "/tmp/note-msg.txt", name: "note-msg.txt", size: 120, isImage: false }],
      },
      questions: [],
      answers: [],
      noteReply: {
        delivery: "wake",
        text: "Please check this.",
        attachments: [{ path: "/tmp/note-reply.log", name: "note-reply.log", size: 240, isImage: false }],
        annotations: [],
      },
    });
    sessionHistoryMock.mockResolvedValueOnce({
      origin: "local",
      items: [askTurn, noteTurn],
      more: false,
      historyEnabled: true,
    });

    const draggingStates: boolean[] = [];
    const { wrapper, history } = mountThread({
      requestId: "req-local",
      onDraggingOutChange: (dragging) => draggingStates.push(dragging),
    });
    await history.initPreviewListeners();
    await history.toggle();
    await flushPromises();

    const noteEl = wrapper.get("[data-sh-turn='e-note']");
    const askEl = wrapper.get("[data-sh-turn='e-ask']");

    // 1. Agent attachment & note reply attachment are draggable divs (not <button>), with missing state.
    const askAgentAtts = askEl.findAll(".sh-agent-card .attachment");
    expect(askAgentAtts).toHaveLength(2);
    expect(askAgentAtts[0].element.tagName).toBe("DIV");
    expect(askAgentAtts[0].attributes("draggable")).toBe("true");
    expect(askAgentAtts[1].classes()).toContain("missing");

    const noteReplyAtt = noteEl.get(".sh-human-card .attachment");
    expect(noteReplyAtt.element.tagName).toBe("DIV");
    expect(noteReplyAtt.attributes("draggable")).toBe("true");

    // 2. Reply image & reply file are draggable with right-click menus.
    const replyThumb = askEl.get(".sh-reply-thumbs .thumb");
    const replyFile = askEl.get(".sh-reply-files .reply-file");
    expect(replyThumb.attributes("draggable")).toBe("true");
    expect(replyFile.element.tagName).toBe("DIV");
    expect(replyFile.attributes("draggable")).toBe("true");

    // Right-click menus address the exact owner & index without switching previewSource.
    await askAgentAtts[0].trigger("contextmenu");
    expect(invoke).toHaveBeenCalledWith("popup_preview_menu", {
      requestId: "popup-history:req-local::e-ask",
      index: 0,
    });
    await noteReplyAtt.trigger("contextmenu");
    expect(invoke).toHaveBeenCalledWith("popup_preview_menu", {
      requestId: "popup-history:req-local::e-note",
      index: 1,
    });
    await replyThumb.trigger("contextmenu");
    expect(invoke).toHaveBeenCalledWith("popup_preview_menu", {
      requestId: "popup-history:req-local::reply:answer:image:0::e-ask",
      index: 0,
    });
    await replyFile.trigger("contextmenu");
    expect(invoke).toHaveBeenCalledWith("popup_preview_menu", {
      requestId: "popup-history:req-local::reply:answer:file:0::e-ask",
      index: 0,
    });
    expect(history.previewOpen.value).toBe(false);

    // Dragging existing attachments starts native drag; dragging a missing attachment refuses with alert.
    vi.mocked(startDrag).mockClear();
    await askAgentAtts[0].trigger("dragstart");
    await flushPromises();
    expect(vi.mocked(startDrag).mock.calls[0][0].item).toEqual(["/tmp/design.md"]);

    await noteReplyAtt.trigger("dragstart");
    await flushPromises();
    expect(vi.mocked(startDrag).mock.calls[1][0].item).toEqual(["/tmp/note-reply.log"]);

    await replyThumb.trigger("dragstart");
    await flushPromises();
    expect(vi.mocked(startDrag).mock.calls[2][0].item).toEqual(["/tmp/reply-shot.png"]);

    await replyFile.trigger("dragstart");
    await flushPromises();
    expect(vi.mocked(startDrag).mock.calls[3][0].item).toEqual(["/tmp/reply-notes.md"]);

    vi.mocked(startDrag).mockClear();
    await askAgentAtts[1].trigger("dragstart");
    await flushPromises();
    expect(startDrag).not.toHaveBeenCalled();
    expect(askEl.get(".attachment-browser-error").text()).toContain("missing-agent.txt");

    // Off-preview menu callbacks work BEFORE preview is opened and keep preview open on repeat Quick Look.
    const showHandler = eventListeners.get("popup-preview-show")!;
    const copyHandler = eventListeners.get("popup-preview-copy-path")!;
    const browserHandler = eventListeners.get("popup-preview-open-browser")!;

    copyHandler({ payload: { requestId: "popup-history:req-local::e-note", index: 1 } });
    expect(writeText).toHaveBeenCalledWith("/tmp/note-reply.log");

    copyHandler({ payload: { requestId: "popup-history:req-local::reply:answer:file:0::e-ask", index: 0 } });
    expect(writeText).toHaveBeenCalledWith("/tmp/reply-notes.md");

    showHandler({ payload: { requestId: "popup-history:req-local::e-ask", index: 0 } });
    await flushPromises();
    expect(history.previewOpen.value).toBe(true);
    expect(history.previewOwnerId.value).toBe("popup-history:req-local::e-ask");
    // Repeat Quick Look keeps the preview open instead of toggling it closed.
    showHandler({ payload: { requestId: "popup-history:req-local::e-ask", index: 0 } });
    await flushPromises();
    expect(history.previewOpen.value).toBe(true);

    // Quick Look on a local reply image opens reply preview with preview panel file actions enabled.
    showHandler({ payload: { requestId: "popup-history:req-local::reply:answer:image:0::e-ask", index: 0 } });
    await flushPromises();
    expect(history.previewPanelContext.isReplyPreview.value).toBe(true);
    expect(history.previewPanelContext.replyPreviewFileActions?.available.value).toBe(true);

    // Cross-turn Quick Look from turn A's reply image to another turn's reply file preserves the new owner
    // while popup_preview_link resolves, and repeating Quick Look keeps it open instead of collapsing.
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "popup_preview_link") {
        return { kind: "file", index: 4, file: { path: "/tmp/reply-notes.md", name: "reply-notes.md", size: 88, isImage: false } };
      }
      return { revision: 1, side: "right", mainWidth: 560, mainHeight: 620 };
    });
    showHandler({ payload: { requestId: "popup-history:req-local::reply:answer:file:0::e-ask", index: 0 } });
    await flushPromises();
    expect(history.previewOpen.value).toBe(true);
    expect(history.previewOwnerId.value).toBe("popup-history:req-local::e-ask");
    showHandler({ payload: { requestId: "popup-history:req-local::reply:answer:file:0::e-ask", index: 0 } });
    await flushPromises();
    expect(history.previewOpen.value).toBe(true);

    // Action failures on the displayed local reply image surface previewActionError.
    showHandler({ payload: { requestId: "popup-history:req-local::reply:answer:image:0::e-ask", index: 0 } });
    await flushPromises();
    expect(history.previewPanelContext.previewActionError.value).toBe(false);
    eventListeners.get("popup-preview-action-failed")?.({
      payload: { requestId: "popup-history:req-local::reply:answer:image:0::e-ask", index: 0 },
    });
    expect(history.previewPanelContext.previewActionError.value).toBe(true);

    // Open in Browser on an inactive turn's reply Markdown file calls popup_preview_open_browser and reports failure.
    vi.mocked(invoke).mockImplementationOnce(async () => { throw "unsupported"; });
    browserHandler({ payload: { requestId: "popup-history:req-local::reply:answer:file:0::e-ask", index: 0 } });
    await flushPromises();
    expect(invoke).toHaveBeenCalledWith("popup_preview_open_browser", {
      requestId: "popup-history:req-local::reply:answer:file:0::e-ask",
      index: 0,
    });
    expect(askEl.findAll(".attachment-browser-error").map((el) => el.text()).join("\n")).toContain("reply-notes.md");

    // Local Markdown link right-click menu on an inactive turn registers under popup-history:<req>::<entryId>.
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "popup_preview_link") {
        return { kind: "file", index: 5, file: { path: "/tmp/linked-spec.md", name: "linked-spec.md", size: 99, isImage: false } };
      }
      return { revision: 1, side: "right", mainWidth: 560, mainHeight: 620 };
    });
    history.stopPreview();
    await flushPromises();
    await history.showLocalLinkedFileMenu(askTurn, "/tmp/linked-spec.md");
    expect(invoke).toHaveBeenCalledWith("popup_preview_link", {
      requestId: "popup-history:req-local::e-ask",
      path: "/tmp/linked-spec.md",
    });
    expect(invoke).toHaveBeenCalledWith("popup_preview_menu", {
      requestId: "popup-history:req-local::e-ask",
      index: 5,
    });
    expect(draggingStates).toContain(true);
  });

  it("preserves cross-turn reply-file Quick Look across owner switches and cancels drag if owner disappears mid-probe", async () => {
    const ipc = await import("../../lib/ipc");
    const { startDrag } = await import("@crabnebula/tauri-plugin-drag");

    const turnA = makeEntry({
      id: "e-a",
      timestampMs: 1_000_000,
      message: { text: "A", files: [{ path: "/tmp/a.md", name: "a.md", size: 12, isImage: false }] },
      answers: [{ selectedOptions: [], userInput: "A", images: ["/tmp/a.png"], files: [] }],
    });
    const turnB = makeEntry({
      id: "e-b",
      timestampMs: 2_000_000,
      message: { text: "B", files: [] },
      answers: [{ selectedOptions: [], userInput: "B", images: [], files: ["/tmp/b.md"] }],
    });
    sessionHistoryMock.mockResolvedValueOnce({
      origin: "local",
      items: [turnB, turnA],
      more: false,
      historyEnabled: true,
    });
    vi.mocked(ipc.attachmentsExist).mockImplementation(async (paths: string[]) => paths.map(() => true));
    const readCalls: Array<{ requestId?: string; index?: number }> = [];
    vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) => {
      if (cmd === "popup_preview_link") {
        return { kind: "file", index: 0, file: { path: "/tmp/b.md", name: "b.md", size: 42, isImage: false } };
      }
      if (cmd === "popup_preview_read") {
        readCalls.push((args ?? {}) as { requestId?: string; index?: number });
        return { requestId: (args as { requestId: string }).requestId, index: 0, generation: 1, content: { kind: "text", text: "loaded" } };
      }
      return { revision: 1, side: "right", mainWidth: 560, mainHeight: 620 };
    });

    const { wrapper, history, layoutDelegate } = mountThread({ requestId: "req-cross" });
    await history.initPreviewListeners();
    await history.toggle();
    await flushPromises();

    // 1. Open turn A's attachment 0 (numeric index), then Quick Look turn B's reply file (which also gets index 0):
    //    must clear turn A's stale numeric selection before registering B's linked file and load B cleanly.
    const showHandler = eventListeners.get("popup-preview-show")!;
    showHandler({ payload: { requestId: "popup-history:req-cross::e-a", index: 0 } });
    await flushPromises();
    expect(history.previewOwnerId.value).toBe("popup-history:req-cross::e-a");
    readCalls.length = 0;

    showHandler({ payload: { requestId: "popup-history:req-cross::reply:answer:file:0::e-b", index: 0 } });
    await flushPromises();
    expect(history.previewOwnerId.value).toBe("popup-history:req-cross::e-b");
    expect(history.previewOpen.value).toBe(true);
    expect(history.previewPanelContext.previewFile.value?.path).toBe("/tmp/b.md");
    expect(readCalls).toEqual([{ requestId: "popup-history:req-cross::e-b", index: 0, generation: expect.any(Number) }]);

    // 2. Closing inline history preview via panel stopPreview releases window layout (`delegate(false)`).
    layoutDelegate.mockClear();
    history.previewPanelContext.stopPreview();
    await flushPromises();
    expect(history.previewOpen.value).toBe(false);
    expect(layoutDelegate).toHaveBeenCalledWith(false);
    expect(history.previewOwnerId.value).toBe("");

    // 3. Cross-turn Quick Look from turn A's reply image to turn B's reply file also works cleanly,
    //    and Cmd/Ctrl-clicking a link opens externally without closing the active preview.
    showHandler({ payload: { requestId: "popup-history:req-cross::reply:answer:image:0::e-a", index: 0 } });
    await flushPromises();
    expect(history.previewOwnerId.value).toBe("popup-history:req-cross::e-a");
    expect(history.previewPanelContext.isReplyPreview.value).toBe(true);

    const { isMac } = await import("../../lib/platform");
    history.openLocalLinkedFile(turnB, "/tmp/b.md", {
      detail: 1,
      metaKey: isMac,
      ctrlKey: !isMac,
    });
    await flushPromises();
    expect(ipc.openPath).toHaveBeenCalledWith("/tmp/b.md");
    expect(history.previewOpen.value).toBe(true);
    expect(history.previewOwnerId.value).toBe("popup-history:req-cross::e-a");

    showHandler({ payload: { requestId: "popup-history:req-cross::reply:answer:file:0::e-b", index: 0 } });
    await flushPromises();
    expect(history.previewOwnerId.value).toBe("popup-history:req-cross::e-b");
    expect(history.previewOpen.value).toBe(true);
    expect(history.previewPanelContext.isReplyPreview.value).toBe(false);

    // 4. If the popup unmounts while the drag-start existence check is in flight, startDrag must never fire.
    let resolveProbe!: (value: boolean[]) => void;
    vi.mocked(ipc.attachmentsExist).mockImplementationOnce(
      () => new Promise<boolean[]>((resolve) => { resolveProbe = resolve; }),
    );
    vi.mocked(startDrag).mockClear();
    const dragPromise = history.onLocalAttachmentDragStart(
      "e-b",
      { path: "/tmp/b.md", name: "b.md" },
      new Event("dragstart", { cancelable: true }) as DragEvent,
    );
    history.dispose();
    resolveProbe([true]);
    await dragPromise;
    expect(startDrag).not.toHaveBeenCalled();
    wrapper.unmount();
  });
});
