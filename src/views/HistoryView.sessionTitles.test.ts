import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HistoryEntry, HistorySessionTitleRequest, ProjectInfo } from "../lib/types";

const mocks = vi.hoisted(() => ({
  entries: [] as HistoryEntry[],
  projects: [] as ProjectInfo[],
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
  resolveTitles: vi.fn<
    (requests: HistorySessionTitleRequest[], force?: boolean) => Promise<Array<{ token: string; title: string }>>
  >(),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async () => undefined),
  convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (event: string, handler: (event: { payload: unknown }) => void) => {
    mocks.listeners.set(event, handler);
    return () => {
      mocks.listeners.delete(event);
    };
  }),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => ({ close: vi.fn(async () => {}) }),
}));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn(async () => {}) }));
vi.mock("../lib/ipc", async () => ({
  clearAllHistory: vi.fn(async () => 0),
  deleteHistoryEntries: vi.fn(async () => 0),
  ...(await import("./history/testHistoryAdapter")).createHistoryAdapter(() => mocks.entries, () => mocks.projects),
  historyInit: vi.fn(async () => ({
    theme: "light",
    lang: "zh",
    project: "/work/HumanInLoop",
    projectName: "HumanInLoop",
  })),
  resolveHistorySessionTitles: mocks.resolveTitles,
  resolveHistoryTitleTimelines: vi.fn(async () => []),
  searchSessionTitles: vi.fn(async () => []),
  fileIconDataUrl: vi.fn(async () => ""),
  openPath: vi.fn(async () => {}),
  readImageDataUrl: vi.fn(async () => ""),
  showAttachmentMenu: vi.fn(async () => {}),
  localImageCreateScope: vi.fn(async () => "scope"),
  localImagePrepare: vi.fn(async (_scope: string, path: string) => ({ token: path, width: 10, height: 10 })),
  localImageReleaseAsset: vi.fn(async () => {}),
  localImageReleaseScope: vi.fn(async () => {}),
}));

import HistoryView from "./HistoryView.vue";
import { i18n } from "../i18n";

function entry(over: Partial<HistoryEntry> & { id: string }): HistoryEntry {
  return {
    timestampMs: 1_700_000_000_000,
    project: "/work/HumanInLoop",
    source: "Codex",
    agentKind: "codex",
    agentSessionId: "session-1234567890",
    mcpInstanceId: null,
    channel: "popup",
    action: "send",
    isMarkdown: false,
    message: { text: "Question body", files: [] },
    questions: [{ message: "Proceed?", predefinedOptions: [] }],
    answers: [{ selectedOptions: [], userInput: "Yes", images: [], files: [] }],
    ...over,
  };
}

let wrapper: VueWrapper | undefined;

async function mountHistory() {
  wrapper = mount(HistoryView, { attachTo: document.body, global: { plugins: [i18n] } });
  await flushPromises();
  await flushPromises();
  await nextTick();
  return wrapper;
}

describe("HistoryView layered session titles", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.listeners.clear();
    mocks.projects = [{ key: "/work/HumanInLoop", name: "HumanInLoop", count: 2, lastMs: 200 }];
    mocks.entries = [];
    mocks.resolveTitles.mockResolvedValue([]);
    i18n.global.locale.value = "zh";
  });

  afterEach(() => {
    wrapper?.unmount();
    wrapper = undefined;
  });

  it("refreshes session titles live on history-titles-updated and clears removed titles", async () => {
    const token = JSON.stringify(["agent", "codex", "session-1234567890"]);
    mocks.entries = [
      entry({ id: "e1", timestampMs: 200, sessionTitle: "旧任务标题" }),
    ];
    mocks.resolveTitles.mockResolvedValueOnce([{ token, title: "旧任务标题" }]);

    const view = await mountHistory();
    expect(mocks.resolveTitles).toHaveBeenCalledWith(
      [{ token, agentKind: "codex", sessionId: "session-1234567890" }],
      true
    );
    expect(view.get(".meta-session").text()).toContain("旧任务标题");
    expect(view.find(".meta-session-current").exists()).toBe(false);

    // Explicit rename fires history-titles-updated: scope picker + detail inline current title update immediately.
    mocks.resolveTitles.mockResolvedValueOnce([{ token, title: "新任务标题" }]);
    mocks.listeners.get("history-titles-updated")?.({ payload: null });
    await flushPromises();
    await nextTick();

    await view.get(".scope-btn").trigger("click");
    await nextTick();
    expect(view.get(".scope-session-label").text()).toContain("新任务标题");
    expect(view.get(".meta-session").text()).toBe("会话 · 旧任务标题（现：新任务标题） · session-…");
    expect(view.get(".meta-session-current").text()).toBe("（现：新任务标题）");

    // Clearing the title removes the stale current-title annotation.
    mocks.resolveTitles.mockResolvedValueOnce([]);
    mocks.listeners.get("history-titles-updated")?.({ payload: null });
    await flushPromises();
    await nextTick();
    expect(view.find(".meta-session-current").exists()).toBe(false);
    expect(view.get(".meta-session").text()).toBe("会话 · 旧任务标题 · session-…");
  });

  it("shows recorded task titles per row, falls back for legacy entries, and searches both titles", async () => {
    const token = JSON.stringify(["agent", "codex", "session-1234567890"]);
    mocks.entries = [
      entry({ id: "e-new", timestampMs: 300, sessionTitle: "排查历史标题", message: { text: "New task", files: [] } }),
      entry({ id: "e-old", timestampMs: 200, sessionTitle: "修复推送重复", message: { text: "Old task", files: [] } }),
      entry({ id: "e-legacy", timestampMs: 100, sessionTitle: undefined, message: { text: "Legacy entry", files: [] } }),
    ];
    mocks.resolveTitles.mockResolvedValue([{ token, title: "排查历史标题" }]);

    const view = await mountHistory();
    const rows = view.findAll(".entry");
    expect(rows).toHaveLength(3);
    expect(rows[0].get(".ws-name").text()).toBe("HumanInLoop");
    expect(rows[0].get(".ws-title").text()).toBe("排查历史标题");
    expect(rows[1].get(".ws-title").text()).toBe("修复推送重复");
    // Legacy entry without a snapshot falls back to the current session title.
    expect(rows[2].get(".ws-title").text()).toBe("排查历史标题");

    // Selecting the older task entry shows its recorded title plus the inline current session title.
    await rows[1].trigger("click");
    await flushPromises();
    expect(view.get(".meta-session").text()).toBe("会话 · 修复推送重复（现：排查历史标题） · session-…");

    // Selecting the legacy entry shows only the current title without a redundant "(now: ...)" suffix.
    await rows[2].trigger("click");
    await flushPromises();
    expect(view.find(".meta-session-current").exists()).toBe(false);
    expect(view.get(".meta-session").text()).toBe("会话 · 排查历史标题 · session-…");

    // Searching by the historical task title matches only the entry recorded under that task and highlights it.
    await view.get(".search-input").setValue("推送重复");
    await nextTick();
    const matchedOld = view.findAll(".entry");
    expect(matchedOld).toHaveLength(1);
    expect(matchedOld[0].get(".ws-title mark").text()).toBe("推送重复");

    // Searching by the current session title finds all entries belonging to that session.
    await view.get(".search-input").setValue("历史标题");
    await nextTick();
    expect(view.findAll(".entry")).toHaveLength(3);
  });

  it("refreshes titles on window focus after the throttle interval", async () => {
    const token = JSON.stringify(["agent", "codex", "session-1234567890"]);
    mocks.entries = [entry({ id: "e1", timestampMs: 200, sessionTitle: "Initial" })];
    mocks.resolveTitles.mockResolvedValueOnce([{ token, title: "Initial" }]);

    const nowSpy = vi.spyOn(Date, "now");
    nowSpy.mockReturnValue(10_000);
    const view = await mountHistory();
    expect(mocks.resolveTitles).toHaveBeenCalledTimes(1);

    // Focus right after mount is throttled.
    nowSpy.mockReturnValue(10_500);
    window.dispatchEvent(new Event("focus"));
    await flushPromises();
    expect(mocks.resolveTitles).toHaveBeenCalledTimes(1);

    // Focus after the throttle window forces a fresh resolve so native client renames appear.
    nowSpy.mockReturnValue(13_000);
    mocks.resolveTitles.mockResolvedValueOnce([{ token, title: "Native Rename" }]);
    window.dispatchEvent(new Event("focus"));
    await flushPromises();
    await nextTick();

    expect(mocks.resolveTitles).toHaveBeenCalledTimes(2);
    expect(view.get(".meta-session-current").text()).toBe("（现：Native Rename）");
    nowSpy.mockRestore();
  });
});
