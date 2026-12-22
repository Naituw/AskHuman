// What the general actions of a row's right-click menu ask of the app (docs/specs/persistent-popup-inbox.md): each is addressed
// by the request the row shows, so a row that is not the open one acts for its own session and project. The History and Todos
// buttons at the foot of the sidebar are not addressed to anything: they open the windows as their reader left them.
import { onMounted } from "vue";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { PopupInboxRequest, RemoteOrigin } from "../../lib/types";

const mock = vi.hoisted(() => ({
  invoke: vi.fn(),
  writeText: vi.fn(async (_text: string) => undefined),
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: mock.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => undefined }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setFocus: vi.fn() }) }));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));
vi.mock("./PopupMember.vue", () => ({ default: fakePopupMember((scope) => onMounted(() => scope.ready(scope.requestId))) }));
vi.mock("./PopupRegions.vue", () => ({ default: fakePopupRegions() }));

import { fakePopupMember, fakePopupRegions } from "./PopupInboxView.testkit";
import InboxSidebar from "./InboxSidebar.vue";
import type { SessionTool } from "./sessionTools";
import PopupInboxView from "../PopupInboxView.vue";

const STUDIO: RemoteOrigin = { kind: "remote", hostId: "mac2", hostName: "Studio", originRequestId: "r1", originProjectKey: "/work/app", displayProject: "App", popupKind: "ask", bodyState: "ready" };

function request(id: string, patch: Partial<PopupInboxRequest> = {}): PopupInboxRequest {
  return {
    requestId: id, sequence: id.charCodeAt(0), project: "/work/app", source: "Claude Code", lang: "en", createdAtMs: 1,
    agentKind: "claude", agentSessionId: `session-${id}`, agentConsoleSessionId: `console-${id}`, agentSessionTitle: `Title ${id}`,
    interaction: { type: "ask", request: {
      id, isMarkdown: true, selectOnly: false, single: false, outputFormat: "text",
      message: { text: "", files: [] }, questions: [{ message: `Request ${id}`, predefinedOptions: [] }],
    } },
    ...patch,
  };
}

describe("the general actions of a row's right-click menu", () => {
  let wrapper: VueWrapper;

  beforeEach(() => {
    mock.invoke.mockReset();
    mock.writeText.mockClear();
    Object.defineProperty(navigator, "clipboard", { value: { writeText: mock.writeText }, configurable: true });
    vi.stubGlobal("CSS", { escape: (s: string) => s });
  });
  afterEach(() => {
    wrapper?.unmount();
    document.body.innerHTML = "";
    vi.unstubAllGlobals();
  });

  async function open(requests: PopupInboxRequest[], focused = requests[0].requestId) {
    mock.invoke.mockImplementation(async (command: string) => {
      if (command === "popup_inbox_init") return { persistent: true, recovered: false, focusedRequestId: focused, requests };
      if (command === "popup_inbox_layout") return { revision: 1, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0 };
      if (command === "session_marks_load" || command === "session_marks_remote_load") return {};
      return undefined;
    });
    wrapper = mount(PopupInboxView, {
      attachTo: document.body,
      global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] },
    });
    await flushPromises();
  }
  /** Chooses a tool of a row's menu, and gives back the calls it made to the app. */
  async function choose(id: string, tool: string) {
    wrapper.get(`[data-inbox-row="${id}"]`).element.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 40, clientY: 60 }));
    await flushPromises();
    const item = document.body.querySelector<HTMLButtonElement>(`.inbox-row-menu [data-session-tool="${tool}"]`);
    expect(item, tool).not.toBeNull();
    mock.invoke.mockClear();
    item!.click();
    await flushPromises();
    return mock.invoke.mock.calls.map(([command, args]) => [command, args]);
  }

  describe("Agent popover tools", () => {
    const cwd = "/Users/me/sample-app";
    async function dispatch(tool: SessionTool, hostId?: string) {
      mock.invoke.mockClear();
      wrapper.getComponent(InboxSidebar).vm.$emit("agentRowTool", tool, {
        hostId, cwd, kind: "codex", sessionId: " session-1 ", state: "working", startedAt: 60, lastActivity: 120,
      });
      await flushPromises();
      return mock.invoke.mock.calls.filter(([command]) => command.startsWith("open_"));
    }

    it.each(["local", "mac2"])("opens and copies the selected session on %s", async hostId => {
      await open([request("a")]);
      expect(await dispatch("console", hostId)).toEqual([["open_console_target", { targetHost: hostId, session: "session-1" }]]);
      expect(await dispatch("history", hostId)).toEqual([["open_history_session", { agentKind: "codex", sessionId: "session-1" }]]);
      expect(await dispatch("copyId", hostId)).toEqual([]);
      expect(mock.writeText).toHaveBeenCalledWith("session-1");
      expect(wrapper.get(".inbox-notice").text()).toBe("Session ID copied");
    });

    it("opens local project tools only on the owning Mac", async () => {
      await open([request("a")]);
      expect(await dispatch("todos")).toEqual([["open_todos", { dir: cwd }]]);
      expect(await dispatch("folder")).toEqual([["open_path", { path: cwd }]]);
      expect(await dispatch("terminal")).toEqual([["open_terminal_path", { path: cwd }]]);
      for (const tool of ["todos", "folder", "terminal"] as const) expect(await dispatch(tool, "mac2")).toEqual([]);
    });

    it("reports folder, terminal and clipboard failures", async () => {
      await open([request("a")]);
      const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
      try {
        mock.invoke.mockRejectedValueOnce(new Error("missing folder"));
        await dispatch("folder");
        expect(wrapper.get(".inbox-notice").text()).toBe("Could not open this folder.");
        mock.invoke.mockRejectedValueOnce(new Error("missing terminal"));
        await dispatch("terminal");
        expect(wrapper.get(".inbox-notice").text()).toBe("Could not open this directory in a terminal.");
        expect(warn).toHaveBeenCalledTimes(2);
        mock.writeText.mockRejectedValueOnce(new Error("denied"));
        await dispatch("copyId", "mac2");
        expect(wrapper.get(".inbox-notice").text()).toBe("Could not copy the session ID");
      } finally {
        warn.mockRestore();
      }
    });
  });

  it("opens the windows of the row's own session, though another row is the open one", async () => {
    await open([request("a"), request("b", { project: "/work/other" })], "a");
    expect(await choose("b", "console")).toEqual([["open_agent_console", { requestId: "b" }]]);
    expect(await choose("b", "history")).toEqual([["open_history", { requestId: "b" }]]);
    expect(await choose("b", "todos")).toEqual([["open_todos", { dir: "/work/other" }]]);
  });

  describe("and the History and Todos buttons at the foot of the sidebar", () => {
    /** Presses a button of the sidebar's tool bar, and gives back the calls it made to the app. */
    async function press(label: string) {
      const button = wrapper.findAll(".workspace-tools button").find((candidate) => candidate.text() === label);
      expect(button, label).toBeDefined();
      mock.invoke.mockClear();
      await button!.trigger("click");
      await flushPromises();
      return mock.invoke.mock.calls.map(([command, args]) => [command, args]);
    }

    it("open the windows as they were left, whichever page is the open one", async () => {
      await open([request("a"), request("b", { project: "/work/other" })], "a");
      expect(await press("History")).toEqual([["open_history", { requestId: null, keep: true }]]);
      expect(await press("Todos")).toEqual([["open_todos", { dir: null, keep: true }]]);
      // Another page changes nothing: the buttons name neither its session nor its project.
      await wrapper.get('[data-inbox-row="b"]').trigger("click");
      await flushPromises();
      expect(await press("History")).toEqual([["open_history", { requestId: null, keep: true }]]);
      expect(await press("Todos")).toEqual([["open_todos", { dir: null, keep: true }]]);
    });

    it("do so for a page of another Mac as well", async () => {
      await open([request("r", { origin: STUDIO, agentSessionId: "session-studio", agentConsoleSessionId: null })], "r");
      expect(await press("History")).toEqual([["open_history", { requestId: null, keep: true }]]);
      expect(await press("Todos")).toEqual([["open_todos", { dir: null, keep: true }]]);
    });
  });

  it("shows the row's project in the file manager and opens a terminal there", async () => {
    await open([request("a"), request("b", { project: "/work/other" })], "a");
    expect(await choose("b", "folder")).toEqual([["open_path", { path: "/work/other", requestId: "b" }]]);
    expect(await choose("b", "terminal")).toEqual([["popup_open_terminal", { requestId: "b", target: "project" }]]);
  });

  it("copies the id of the row's session and says so", async () => {
    await open([request("a"), request("b")], "a");
    expect(await choose("b", "copyId")).toEqual([]);
    expect(mock.writeText).toHaveBeenCalledWith("session-b");
    expect(wrapper.get(".inbox-notice").text()).toBe("Session ID copied");
  });

  it("opens the Agent window of a session of another Mac on that Mac", async () => {
    await open([request("a"), request("r", { origin: STUDIO, agentSessionId: "session-studio", agentConsoleSessionId: null })], "a");
    expect(await choose("r", "console")).toEqual([["open_console_target", { targetHost: "mac2", session: "session-studio" }]]);
    expect(await choose("r", "history")).toEqual([["open_history", { requestId: "r" }]]);
  });

  describe("when the app cannot do it", () => {
    it("says so for the terminal and for the folder, which would otherwise seem to do nothing", async () => {
      await open([request("a")]);
      mock.invoke.mockImplementation(async (command: string) => {
        if (command === "popup_open_terminal" || command === "open_path") throw new Error("no such directory");
        return undefined;
      });
      await choose("a", "terminal");
      expect(wrapper.get(".inbox-notice").text()).toBe("Could not open this directory in a terminal.");
      await choose("a", "folder");
      expect(wrapper.get(".inbox-notice").text()).toBe("Could not open this folder.");
    });

    it("says so when the id cannot be copied", async () => {
      await open([request("a")]);
      mock.writeText.mockRejectedValueOnce(new Error("denied"));
      await choose("a", "copyId");
      expect(wrapper.get(".inbox-notice").text()).toBe("Could not copy the session ID");
    });

    it("leaves a window that does not open to say so itself", async () => {
      await open([request("a")]);
      mock.invoke.mockImplementation(async (command: string) => {
        if (command === "open_history") throw new Error("popup request is no longer pending");
        return undefined;
      });
      const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
      await choose("a", "history");
      expect(warn).toHaveBeenCalled();
      expect(wrapper.find(".inbox-notice").exists()).toBe(false);
      warn.mockRestore();
    });
  });
});
