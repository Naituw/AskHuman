// Right-click menus on History request rows and title-search session rows (aligned with D128):
// session filter, cross-window jumps, project folder/terminal, Copy Session ID, and session marks.
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HistoryEntry, ProjectInfo, SessionTitleSearchHit } from "../lib/types";
import { resetSessionMarksForTest } from "../lib/sessionMarkStore";

const mocks = vi.hoisted(() => ({
  entries: [] as HistoryEntry[],
  projects: [] as ProjectInfo[],
  titleHits: [] as SessionTitleSearchHit[],
  openConsoleTarget: vi.fn(async (_host?: string | null, _session?: string | null) => undefined),
  openTodos: vi.fn(async (_dir: string | null) => undefined),
  openPath: vi.fn(async (_path: string) => undefined),
  openTerminalPath: vi.fn(async (_path: string) => undefined),
  sessionEditMark: vi.fn(async (_agent: string, _sid: string, mark: unknown) => ({ mark })),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async () => undefined),
  convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => undefined),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({ getCurrentWebviewWindow: () => ({ close: vi.fn(async () => {}) }) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn(async () => {}) }));
vi.mock("../lib/ipc", async () => ({
  clearAllHistory: vi.fn(async () => 0),
  deleteHistoryEntries: vi.fn(async () => 0),
  ...(await import("./history/testHistoryAdapter")).createHistoryAdapter(() => mocks.entries, () => mocks.projects),
  historyInit: vi.fn(async () => ({ theme: "light", lang: "en", project: "/work/app", projectName: "app" })),
  openConsoleTarget: (host?: string | null, session?: string | null) => mocks.openConsoleTarget(host, session),
  openTodos: (dir: string | null) => mocks.openTodos(dir),
  openPath: (path: string) => mocks.openPath(path),
  openTerminalPath: (path: string) => mocks.openTerminalPath(path),
  resolveHistorySessionTitles: vi.fn(async () => []),
  resolveHistoryTitleTimelines: vi.fn(async () => []),
  searchSessionTitles: vi.fn(async () => mocks.titleHits),
  sessionMarksLoad: vi.fn(async () => ({})),
  sessionMarksRemoteLoad: vi.fn(async () => ({})),
  sessionEditMark: (...args: Parameters<typeof mocks.sessionEditMark>) => mocks.sessionEditMark(...args),
  sessionEditTitle: vi.fn(async () => ({ title: "", pinned: false, layers: [] })),
  sessionTitlePinned: vi.fn(async () => false),
  fileIconDataUrl: vi.fn(async () => ""),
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
    project: "/work/app",
    source: "Codex",
    agentKind: "codex",
    agentSessionId: "sess-hist-1",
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

describe("HistoryView right-click context menu", () => {
  let wrapper: VueWrapper | undefined;
  const writeText = vi.fn(async () => undefined);

  beforeEach(() => {
    vi.clearAllMocks();
    writeText.mockReset();
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    mocks.projects = [{ key: "/work/app", name: "app", count: 2, lastMs: 300 }] as ProjectInfo[];
    mocks.entries = [];
    mocks.titleHits = [];
    resetSessionMarksForTest();
    i18n.global.locale.value = "en";
  });

  afterEach(() => {
    wrapper?.unmount();
    wrapper = undefined;
    document.body.innerHTML = "";
  });

  async function mountHistory() {
    wrapper = mount(HistoryView, { attachTo: document.body, global: { plugins: [i18n] } });
    await flushPromises();
    await flushPromises();
    await nextTick();
    return wrapper;
  }

  const menu = () => document.body.querySelector<HTMLElement>(".inbox-row-menu");
  const toolNames = () => [...(menu()?.querySelectorAll<HTMLElement>("[data-session-tool]") ?? [])].map((el) => el.dataset.sessionTool);
  const rightClick = async (el: Element) => {
    el.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 50, clientY: 60 }));
    await flushPromises();
    await nextTick();
  };

  it("offers D128 tools, session filter, Copy Session ID, and session marks on local Agent entries", async () => {
    mocks.entries = [
      entry({ id: "e1", timestampMs: 300, agentSessionId: "sess-hist-1" }),
      entry({ id: "e2", timestampMs: 200, agentSessionId: "sess-hist-2" }),
    ];
    const view = await mountHistory();
    const firstRow = view.findAll(".entry")[0];
    await rightClick(firstRow.element);

    expect(menu()!.querySelector("[data-history-tool='filterSession']")).not.toBeNull();
    expect(toolNames()).toEqual(["console", "todos", "folder", "terminal", "copyId"]);
    expect(menu()!.querySelectorAll("[role='menuitemradio']")).toHaveLength(10);

    // Copy Session ID copies the full id and shows top-bar notice.
    menu()!.querySelector<HTMLButtonElement>("[data-session-tool='copyId']")!.click();
    await flushPromises();
    expect(writeText).toHaveBeenCalledWith("sess-hist-1");
    expect(view.get(".hist-notice").text()).toBe("Session ID copied");

    // Cross-window & project tools dispatch the expected IPC commands.
    await rightClick(firstRow.element);
    menu()!.querySelector<HTMLButtonElement>("[data-session-tool='console']")!.click();
    await flushPromises();
    expect(mocks.openConsoleTarget).toHaveBeenCalledWith(null, "sess-hist-1");

    await rightClick(firstRow.element);
    menu()!.querySelector<HTMLButtonElement>("[data-session-tool='todos']")!.click();
    await flushPromises();
    expect(mocks.openTodos).toHaveBeenCalledWith("/work/app");

    await rightClick(firstRow.element);
    menu()!.querySelector<HTMLButtonElement>("[data-session-tool='folder']")!.click();
    await flushPromises();
    expect(mocks.openPath).toHaveBeenCalledWith("/work/app");

    await rightClick(firstRow.element);
    menu()!.querySelector<HTMLButtonElement>("[data-session-tool='terminal']")!.click();
    await flushPromises();
    expect(mocks.openTerminalPath).toHaveBeenCalledWith("/work/app");

    // Session mark edit opens the mark editor at the pointer.
    await rightClick(firstRow.element);
    Array.from(menu()!.querySelectorAll<HTMLButtonElement>("[role='menuitem']"))
      .find((item) => item.textContent!.includes("Edit mark"))!
      .click();
    await flushPromises();
    expect(document.body.querySelector("[data-testid='session-mark-editor']")).not.toBeNull();
    document.body.querySelector<HTMLButtonElement>("[data-testid='session-mark-editor'] button")!.click();

    // Filter to this session narrows the list to e1 only.
    await rightClick(firstRow.element);
    menu()!.querySelector<HTMLButtonElement>("[data-history-tool='filterSession']")!.click();
    await flushPromises();
    expect(view.findAll(".entry")).toHaveLength(1);
  });

  it("handles remote entries without local project tools and MCP-only entries without Copy Session ID", async () => {
    mocks.entries = [
      entry({
        id: "remote-1",
        timestampMs: 400,
        agentSessionId: "sess-studio-7",
        remote: { hostId: "studio", hostName: "Mac Studio", outcome: "answered", by: null },
      }),
      entry({
        id: "mcp-1",
        timestampMs: 300,
        agentKind: null,
        agentSessionId: null,
        mcpInstanceId: "mcp-inst-42",
      }),
    ];
    const view = await mountHistory();
    const [remoteRow, mcpRow] = view.findAll(".entry");

    await rightClick(remoteRow.element);
    expect(toolNames()).toEqual(["console", "copyId"]);
    menu()!.querySelector<HTMLButtonElement>("[data-session-tool='console']")!.click();
    await flushPromises();
    expect(mocks.openConsoleTarget).toHaveBeenCalledWith("studio", "sess-studio-7");

    await rightClick(remoteRow.element);
    menu()!.querySelector<HTMLButtonElement>("[data-session-tool='copyId']")!.click();
    await flushPromises();
    expect(writeText).toHaveBeenCalledWith("sess-studio-7");

    // MCP-only entry omits console, copyId, and session marks, keeping local project tools.
    await rightClick(mcpRow.element);
    expect(toolNames()).toEqual(["todos", "folder", "terminal"]);
    expect(menu()!.querySelectorAll("[role='menuitemradio']")).toHaveLength(0);
  });

  it("supports right-click Copy Session ID and tools on title-search session rows", async () => {
    vi.useFakeTimers();
    try {
      mocks.entries = [entry({ id: "other", timestampMs: 100, agentSessionId: "sess-other" })];
      mocks.titleHits = [
        {
          agentKind: "claude",
          sessionId: "sess-title-hit-99",
          project: "/work/app",
          currentTitle: "Historical search title",
          titleCount: 1,
          lastActiveMs: 1_700_000_500_000,
          matches: [{ title: "Historical search title", fromMs: 1_700_000_000_000, toMs: null, src: "manual" }],
        },
      ];
      const view = await mountHistory();
      await view.get(".search-input").setValue("Historical");
      vi.advanceTimersByTime(200);
      await flushPromises();
      await nextTick();

      const sessionRow = view.get("[data-testid='history-session-row']");
      await rightClick(sessionRow.element);
      expect(toolNames()).toEqual(["console", "todos", "folder", "terminal", "copyId"]);
      expect(menu()!.querySelectorAll("[role='menuitemradio']")).toHaveLength(10);

      menu()!.querySelector<HTMLButtonElement>("[data-session-tool='copyId']")!.click();
      await flushPromises();
      expect(writeText).toHaveBeenCalledWith("sess-title-hit-99");
    } finally {
      vi.useRealTimers();
    }
  });
});
