import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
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
    sessionHistoryMock.mockReset();
    remoteHistoryLinkMock.mockReset();
    remoteAttachmentFetchMock.mockClear();
    eventListeners.clear();
  });

  afterEach(() => {
    wrappers.splice(0).forEach((w) => w.unmount());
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

    // Clicking the left cloud icon silently fetches without opening preview and turns the pill draggable.
    await thumbBtn.get("button.att-icon-action").trigger("click");
    await flushPromises();
    expect(remoteAttachmentFetchMock).toHaveBeenCalledWith(
      "popup-remote-history:remote/mac-a:r1::hp:rx-1:m:0",
      0,
    );
    expect(history.previewOpen.value).toBe(false);
    expect(thumbBtn.classes()).not.toContain("remote-pending");
    expect(thumbBtn.attributes("draggable")).toBe("true");

    // Right-clicking opens the native remote attachment menu.
    await thumbBtn.trigger("contextmenu");
    const { invoke } = await import("@tauri-apps/api/core");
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
    const { invoke } = await import("@tauri-apps/api/core");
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
});
