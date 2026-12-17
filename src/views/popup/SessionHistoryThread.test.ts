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

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async () => ({ revision: 1, side: "right", mainWidth: 560, mainHeight: 620 })),
  convertFileSrc: (p: string) => `asset://${p}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => undefined),
}));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({
  startDrag: vi.fn(async () => undefined),
}));
vi.mock("../../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/ipc")>()),
  popupSessionHistory: (...args: Parameters<typeof sessionHistoryMock>) => sessionHistoryMock(...args),
  popupRemoteHistoryLink: (...args: unknown[]) => remoteHistoryLinkMock(...args),
  attachmentsExist: vi.fn(async (paths: string[]) => paths.map(() => true)),
  fileIconDataUrl: vi.fn(async () => ""),
  openPath: vi.fn(async () => undefined),
}));

import SessionHistoryThread from "./SessionHistoryThread.vue";
import { usePopupSessionHistory, type PopupSessionHistory } from "./usePopupSessionHistory";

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
  });

  afterEach(() => {
    wrappers.splice(0).forEach((w) => w.unmount());
    document.body.innerHTML = "";
  });

  function mountThread(options: { requestId?: string; isRemote?: boolean; openHistoryWindow?: () => void } = {}) {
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
    await thumbBtn.trigger("click");
    await flushPromises();

    expect(history.previewOpen.value).toBe(true);
    expect(history.previewOwnerId.value).toBe("popup-remote-history:remote/mac-a:r1::hp:rx-1:m:0");
    expect(history.previewPanelContext.remote?.value).toBe(true);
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
      // Frame 2 peeks above the divider.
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
});
