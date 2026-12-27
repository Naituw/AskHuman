import { flushPromises, mount } from "@vue/test-utils";
import { computed, defineComponent, h, nextTick, ref, shallowRef } from "vue";
import { afterEach, describe, expect, it, vi } from "vitest";
import enPopup from "../../i18n/en.popup";
import enSecondary from "../../i18n/en.secondary";
import zhPopup from "../../i18n/zh.popup";
import zhSecondary from "../../i18n/zh.secondary";
import { createLocaleController } from "../../i18n";
import type { HistoryEntry, PopupSessionHistoryPage } from "../../lib/types";

const mocks = vi.hoisted(() => ({
  sessionHistory: vi.fn<() => Promise<PopupSessionHistoryPage>>(),
  widen: vi.fn<(lang: string | undefined) => Promise<void>>(),
}));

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
vi.mock("../../i18n", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../i18n")>();
  return {
    ...actual,
    widenLocaleToFull: (lang: string | undefined) => mocks.widen(lang),
  };
});
vi.mock("../../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/ipc")>()),
  popupSessionHistory: () => mocks.sessionHistory(),
  attachmentsExist: vi.fn(async (paths: string[]) => paths.map(() => true)),
  fileIconDataUrl: vi.fn(async () => ""),
}));

import SessionHistoryThread from "./SessionHistoryThread.vue";
import { usePopupSessionHistory, type PopupSessionHistory } from "./usePopupSessionHistory";

function noteTurn(): HistoryEntry {
  return {
    id: "h-note-1",
    project: "/work/sample",
    source: "Antigravity",
    agentKind: "antigravity",
    agentSessionId: "sess-1",
    action: "send",
    channel: "popup",
    isMarkdown: true,
    async: true,
    timestampMs: 1_700_000_000_000,
    message: { text: "Heads up from the agent.", files: [] },
    questions: [],
    answers: [],
    annotations: [],
  };
}

function questionTurn(): HistoryEntry {
  return {
    id: "h-q-1",
    project: "/work/sample",
    source: "Antigravity",
    agentKind: "antigravity",
    agentSessionId: "sess-1",
    action: "send",
    channel: "popup",
    isMarkdown: true,
    timestampMs: 1_700_000_060_000,
    message: { text: "Should we proceed?", files: [] },
    questions: [{ message: "Confirm?", predefinedOptions: [] }],
    answers: [{ selectedOptions: [], userInput: "Yes, go ahead.", images: [], files: [] }],
    annotations: [],
  };
}

afterEach(() => {
  document.body.innerHTML = "";
  vi.clearAllMocks();
});

describe("inline session history first expansion on slim popup catalogs", () => {
  it.each([
    ["en", "Note", "Copy", "Desktop popup"],
    ["zh", "留言", "复制", "桌面弹窗"],
  ] as const)("widens the %s catalog before rendering turns so no raw history.* keys appear", async (lang, noteLabel, copyLabel, channelLabel) => {
    let releaseSecondary!: () => void;
    const secondaryGate = new Promise<void>((resolve) => { releaseSecondary = resolve; });
    const controller = createLocaleController(
      {
        loadPopup: async (loc) => (loc === "zh" ? zhPopup : enPopup),
        loadSecondary: async (loc) => {
          await secondaryGate;
          return loc === "zh" ? zhSecondary : enSecondary;
        },
      },
      enPopup,
    );
    await controller.ensureLocaleReady("popup", lang);
    mocks.widen.mockImplementation((target) => controller.widenToFull(target));
    mocks.sessionHistory.mockResolvedValueOnce({
      origin: "local",
      items: [questionTurn(), noteTurn()],
      more: false,
      historyEnabled: true,
    });

    const scroller = document.createElement("div");
    document.body.appendChild(scroller);
    let history!: PopupSessionHistory;
    const Host = defineComponent({
      setup() {
        history = usePopupSessionHistory({
          requestId: computed(() => "req-1"),
          createdAtMs: ref(5000),
          isRemote: ref(false),
          popupActive: ref(true),
          projectPath: ref("/work/sample"),
          layout: vi.fn(async () => ({ revision: 1, side: "closed" as const, mainWidth: 560, mainHeight: 620 })),
          nativePreviewBlocked: ref(false),
          submitWithBareEnter: ref(false),
          find: shallowRef({ findActive: ref(false), findScope: ref("question" as const), openFind: vi.fn() }),
          registerAttachmentFind: () => () => undefined,
          refreshFind: vi.fn(),
          currentPreviewOpen: ref(false),
          onActivatePreview: vi.fn(),
        });
        return () => h(SessionHistoryThread, { history, requestId: "req-1", contentEl: scroller });
      },
    });

    const wrapper = mount(Host, {
      attachTo: scroller,
      global: { plugins: [controller.i18n] },
    });

    const opening = history.toggle();
    await flushPromises();
    // While secondary catalog is still loading, raw history.* keys must never appear.
    expect(wrapper.text()).not.toContain("history.note");
    expect(wrapper.text()).not.toContain("history.copy");
    expect(wrapper.text()).not.toContain("history.channel.popup");

    releaseSecondary();
    await opening;
    await flushPromises();
    await nextTick();

    const text = wrapper.text();
    expect(text).toContain(noteLabel);
    expect(text).toContain(copyLabel);
    expect(text).toContain(channelLabel);
    expect(text).not.toContain("history.note");
    expect(text).not.toContain("history.copy");
    expect(text).not.toContain("history.channel.popup");
    wrapper.unmount();
  });

  it("holds already-populated turns until SessionHistoryThread finishes widening a slim catalog", async () => {
    let releaseSecondary!: () => void;
    const secondaryGate = new Promise<void>((resolve) => { releaseSecondary = resolve; });
    const controller = createLocaleController(
      {
        loadPopup: async () => enPopup,
        loadSecondary: async () => {
          await secondaryGate;
          return enSecondary;
        },
      },
      enPopup,
    );
    await controller.ensureLocaleReady("popup", "en");
    mocks.widen.mockImplementation((target) => controller.widenToFull(target));

    const scroller = document.createElement("div");
    document.body.appendChild(scroller);
    let history!: PopupSessionHistory;
    const Host = defineComponent({
      setup() {
        history = usePopupSessionHistory({
          requestId: computed(() => "req-direct"),
          createdAtMs: ref(5000),
          isRemote: ref(false),
          popupActive: ref(true),
          projectPath: ref("/work/sample"),
          layout: vi.fn(async () => ({ revision: 1, side: "closed" as const, mainWidth: 560, mainHeight: 620 })),
          nativePreviewBlocked: ref(false),
          submitWithBareEnter: ref(false),
          find: shallowRef({ findActive: ref(false), findScope: ref("question" as const), openFind: vi.fn() }),
          registerAttachmentFind: () => () => undefined,
          refreshFind: vi.fn(),
          currentPreviewOpen: ref(false),
          onActivatePreview: vi.fn(),
        });
        history.turns.value = [
          { kind: "local", id: "h-note-1", at: 1_700_000_000_000, entry: noteTurn() },
          { kind: "local", id: "h-q-1", at: 1_700_000_060_000, entry: questionTurn() },
        ];
        history.open.value = true;
        return () => h(SessionHistoryThread, { history, requestId: "req-direct", contentEl: scroller });
      },
    });

    const wrapper = mount(Host, {
      attachTo: scroller,
      global: { plugins: [controller.i18n] },
    });
    await flushPromises();
    // Turns are already loaded, yet SessionHistoryThread must hold rendering until secondary strings land.
    expect(wrapper.find(".sh-list").exists()).toBe(false);
    expect(wrapper.text()).not.toContain("history.note");
    expect(wrapper.text()).not.toContain("history.copy");
    expect(wrapper.text()).not.toContain("history.channel.popup");

    releaseSecondary();
    await flushPromises();
    await nextTick();
    expect(wrapper.find(".sh-list").exists()).toBe(true);
    expect(wrapper.text()).toContain("Note");
    expect(wrapper.text()).toContain("Copy");
    expect(wrapper.text()).toContain("Desktop popup");
    wrapper.unmount();
  });
});
