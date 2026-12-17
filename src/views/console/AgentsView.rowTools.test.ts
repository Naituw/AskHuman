// General session actions in the Agent Console (sidebar row right-click menu and detail header
// "more" menu), aligned with D128 across local and remote sessions.
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import { resetSessionMarksForTest } from "../../lib/sessionMarkStore";
import AgentsView from "../AgentsView.vue";

const mocks = vi.hoisted(() => {
  const listeners = new Map<string, Set<(event: { payload: unknown }) => void>>();
  const streams = new Set<(event: unknown) => void>();
  return {
    listeners,
    streams,
    invoke: vi.fn(),
    emitTauri(name: string, payload: unknown) {
      for (const fn of listeners.get(name) ?? []) fn({ payload });
    },
    emitStream(event: unknown) {
      for (const fn of [...streams]) fn(event);
    },
  };
});

vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => mocks.invoke(...args), Channel: class {} }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    let set = mocks.listeners.get(name);
    if (!set) mocks.listeners.set(name, (set = new Set()));
    set.add(handler);
    return () => {
      set?.delete(handler);
    };
  }),
}));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: vi.fn(async () => () => {}) }) }));
vi.mock("../../lib/desktopV7", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/desktopV7")>()),
  connectDesktopV7: vi.fn(async () => ({
    send: vi.fn(async () => undefined),
    uploadFiles: vi.fn(async () => []),
    onEvent: (handler: (event: unknown) => void) => {
      mocks.streams.add(handler);
      return () => mocks.streams.delete(handler);
    },
    close: () => undefined,
  })),
}));

const session = (patch: Record<string, unknown> = {}) => ({
  kind: "claude",
  sessionId: "sess-local-1",
  title: "Review context menus",
  cwd: "/work/app",
  startedAt: 1_700_000_000,
  lastActivity: 1_700_000_020,
  state: "idle",
  ...patch,
});

describe("AgentsView session tools in sidebar and header menus", () => {
  const wrappers: VueWrapper[] = [];
  const writeText = vi.fn(async () => undefined);

  beforeEach(() => {
    mocks.listeners.clear();
    mocks.streams.clear();
    mocks.invoke.mockReset();
    writeText.mockReset();
    localStorage.clear();
    resetSessionMarksForTest();
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "agents_init") return { theme: "light", lang: "en", newTaskSupported: true, popupSubmitKey: "cmdEnter" };
      if (cmd === "session_marks_load" || cmd === "session_marks_remote_load") return {};
      if (cmd === "session_title_pinned") return false;
      if (cmd === "todos_list" || cmd === "todos_projects" || cmd === "new_task_projects") return [];
      if (cmd === "away_cached") return { global: null, sessions: [], escalatedWaiting: 0 };
      if (cmd === "interject_peek") return { text: "", entries: 0, attachments: [] };
      return null;
    });
  });

  afterEach(() => {
    wrappers.splice(0).forEach((w) => w.unmount());
    document.body.innerHTML = "";
  });

  async function open(records: unknown[]) {
    const wrapper = mount(AgentsView, {
      attachTo: document.body,
      global: { plugins: [createI18n({ legacy: false, locale: "en", fallbackLocale: "en", messages: { en } })] },
    });
    wrappers.push(wrapper);
    await flushPromises();
    mocks.emitTauri("agents-updated", records);
    await flushPromises();
    return wrapper;
  }

  const menu = () => document.body.querySelector<HTMLElement>(".inbox-row-menu");
  const toolNames = () => [...(menu()?.querySelectorAll<HTMLElement>("[data-session-tool]") ?? [])].map((el) => el.dataset.sessionTool);
  const rightClickRow = async (w: VueWrapper) => {
    w.get(".sess").element.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 30, clientY: 40 }));
    await flushPromises();
  };

  it("offers D128 session tools on local sidebar rows and runs each action", async () => {
    const w = await open([session()]);
    await rightClickRow(w);
    expect(toolNames()).toEqual(["history", "todos", "folder", "terminal", "copyId"]);

    menu()!.querySelector<HTMLButtonElement>("[data-session-tool='copyId']")!.click();
    await flushPromises();
    expect(writeText).toHaveBeenCalledWith("sess-local-1");
    expect(w.get("[data-testid='console-toast']").text()).toBe("Session ID copied");

    await rightClickRow(w);
    menu()!.querySelector<HTMLButtonElement>("[data-session-tool='history']")!.click();
    await flushPromises();
    expect(mocks.invoke).toHaveBeenCalledWith("open_history_session", { agentKind: "claude", sessionId: "sess-local-1", fromMs: undefined, toMs: undefined });

    await rightClickRow(w);
    menu()!.querySelector<HTMLButtonElement>("[data-session-tool='todos']")!.click();
    await flushPromises();
    expect(mocks.invoke).toHaveBeenCalledWith("open_todos", { dir: "/work/app" });

    await rightClickRow(w);
    menu()!.querySelector<HTMLButtonElement>("[data-session-tool='folder']")!.click();
    await flushPromises();
    expect(mocks.invoke).toHaveBeenCalledWith("open_path", { path: "/work/app", requestId: undefined });

    await rightClickRow(w);
    menu()!.querySelector<HTMLButtonElement>("[data-session-tool='terminal']")!.click();
    await flushPromises();
    expect(mocks.invoke).toHaveBeenCalledWith("open_terminal_path", { path: "/work/app" });
  });

  it("offers history and copyId in the detail header menu, and omits local project tools for remote sessions", async () => {
    const w = await open([session()]);
    await w.get(".sess").trigger("click");
    await flushPromises();

    await w.get("[data-testid='console-more']").trigger("click");
    await flushPromises();
    expect(toolNames()).toEqual(["history", "folder", "terminal", "copyId"]);
    expect(menu()!.querySelector("[data-testid='console-todos']")).not.toBeNull();
    menu()!.querySelector<HTMLButtonElement>("[data-session-tool='copyId']")!.click();
    await flushPromises();
    expect(writeText).toHaveBeenCalledWith("sess-local-1");

    // Switch to a remote Mac session via consoleState.
    mocks.emitStream({
      event: "consoleState",
      hosts: [
        { hostId: "local", hostName: "This Mac", online: true, receivePaused: false, brokerConnected: true, recentProjects: [], agents: [] },
        {
          hostId: "mac-studio",
          hostName: "Studio Mac",
          online: true,
          receivePaused: false,
          brokerConnected: true,
          caps: { sessionMarks: true },
          recentProjects: [],
          away: null,
          agents: [
            {
              key: "codex:sess-remote-9",
              kind: "codex",
              kindLabel: "Codex",
              sessionId: "sess-remote-9",
              title: "Remote build",
              project: { key: "/work/remote-app", name: "remote-app" },
              state: "idle",
              startedAt: 1_700_000_000,
              lastActivityAt: 1_700_000_020,
              activeElapsedSecs: 0,
              turnSteps: 0,
            },
          ],
        },
      ],
    });
    await flushPromises();

    const remoteRow = w.findAll(".sess").find((row) => row.text().includes("Remote build"))!;
    remoteRow.element.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 30, clientY: 40 }));
    await flushPromises();
    expect(toolNames()).toEqual(["history", "copyId"]);
    menu()!.querySelector<HTMLButtonElement>("[data-session-tool='copyId']")!.click();
    await flushPromises();
    expect(writeText).toHaveBeenCalledWith("sess-remote-9");

    await remoteRow.trigger("click");
    await flushPromises();
    await w.get("[data-testid='console-more']").trigger("click");
    await flushPromises();
    expect(toolNames()).toEqual(["history", "copyId"]);
    expect(menu()!.querySelector("[data-testid='console-todos']")).toBeNull();
  });
});
