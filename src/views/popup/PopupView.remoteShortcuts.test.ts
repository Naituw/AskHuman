// The navbar shortcuts of a popup that came from another Mac (Mac Multiplex): the Agents window on the origin Mac's
// session, and the page's own todo list in place of the Todos window (the origin Mac's project has none here).
import { mount, flushPromises, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { ConfirmRequest, PopupInit, RemoteOrigin } from "../../lib/types";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, convertFileSrc: (path: string) => path }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setAlwaysOnTop: vi.fn(), setTitle: vi.fn() }) }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn() }));
import PopupView from "../PopupView.vue";

// jsdom has no CSS.escape, which the in-page find uses to address its segments.
if (typeof globalThis.CSS === "undefined") {
  (globalThis as unknown as { CSS: { escape: (s: string) => string } }).CSS = {
    escape: (s: string) => s.replace(/[^a-zA-Z0-9_-]/g, (c) => `\\${c}`),
  };
}

const AGENTS_TITLE = "View in Agent Window";
const TODOS_TITLE = "Project todos";

function remoteOrigin(patch: Partial<RemoteOrigin> = {}): RemoteOrigin {
  return {
    kind: "remote",
    hostId: "mac-a",
    hostName: "Studio Mac",
    originRequestId: "r-1",
    originProjectKey: "/work/app",
    displayProject: "app",
    originSequence: 1,
    agentKey: "claude:ns:sess:42",
    popupKind: "ask",
    bodyState: "ready",
    ...patch,
  };
}

const remoteBase = {
  theme: "light", alwaysOnTop: false, sourceName: "Claude Code", project: "mac:mac-a:/work/app", projectName: "app",
  agentKind: "claude", language: "en", warm: true,
};

function remoteAsk(patch: Record<string, unknown> = {}, origin: Partial<RemoteOrigin> = {}): PopupInit {
  return {
    ...remoteBase,
    interaction: { type: "ask", request: { id: "remote/ask-1", isMarkdown: true, selectOnly: false, single: false,
      outputFormat: "json", message: { text: "Pick the next step", files: [] },
      questions: [{ message: "Any feedback?", predefinedOptions: [] }] } },
    kind: "ask",
    // The id the origin Mac's request view named: the part of its agent key after "{kind}:".
    agentSessionId: "ns:sess:42",
    origin: remoteOrigin(origin),
    ...patch,
  } as PopupInit;
}

function remotePermission(): PopupInit {
  const request: ConfirmRequest = {
    id: "remote/perm-1", title: "Run command?", context: [], detail: { summary: "Needed", bodyMd: "`cargo test`" },
    choices: [
      { id: "allow", label: "Allow once", description: "", role: "primary" },
      { id: "deny", label: "Deny", description: "", role: "destructive" },
    ],
    presentation: { type: "singleSelectSubmit", submitLabel: "Submit" },
    dismissActionId: "deny", createdAtMs: 1, expiresAtMs: 2,
  };
  return {
    ...remoteBase,
    interaction: { type: "confirm", request },
    kind: "permission",
    agentSessionId: "ns:sess:42",
    origin: remoteOrigin({ popupKind: "permission" }),
  } as PopupInit;
}

function localAsk(patch: Record<string, unknown> = {}): PopupInit {
  return {
    theme: "light", alwaysOnTop: false, sourceName: "Codex", project: "/project", projectName: "project", language: "en",
    warm: true, agentKind: "codex", agentSessionId: "local-sess",
    interaction: { type: "ask", request: { id: "local-1", isMarkdown: true, selectOnly: false, single: false,
      outputFormat: "json", message: { text: "", files: [] }, questions: [{ message: "Anything?", predefinedOptions: [] }] } },
    ...patch,
  } as PopupInit;
}

describe("the navbar shortcuts of a remote popup", () => {
  const wrappers: VueWrapper[] = [];
  let init: PopupInit;
  let remoteTodos: () => Promise<unknown>;

  beforeEach(() => {
    vi.clearAllMocks();
    vi.stubGlobal("requestAnimationFrame", (f: FrameRequestCallback) => { queueMicrotask(() => f(0)); return 1; });
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    remoteTodos = async () => ({
      id: "proj-1", found: true, rev: 1, name: "app", canAuto: true,
      pending: [{ id: "td-1", text: "Fix flaky test", createdAtMs: 1 }],
    });
    mocks.invoke.mockImplementation(async (command: string) => {
      switch (command) {
        case "popup_init": return init;
        case "popup_remote_todos_get": return remoteTodos();
        case "popup_agent_resolved": return {};
        case "popup_update_state": return { available: false, pending: false };
        case "todos_list": return [];
        default: return false;
      }
    });
  });

  afterEach(() => {
    wrappers.splice(0).forEach((w) => { try { w.unmount(); } catch { /* already unmounted */ } });
    document.body.innerHTML = "";
    vi.unstubAllGlobals();
  });

  async function mountPopup() {
    const wrapper = mount(PopupView, {
      attachTo: document.body,
      global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] },
    });
    wrappers.push(wrapper);
    await flushPromises();
    return wrapper;
  }

  const calls = (command: string) => mocks.invoke.mock.calls.filter(([name]) => name === command).map(([, args]) => args);
  const navButton = (w: VueWrapper, title: string) => w.find(`.nav-actions .nav-btn[title='${title}']`);
  const addInput = (w: VueWrapper) => w.find<HTMLTextAreaElement>(".todo-add-input");

  it("opens the Agents window on the origin Mac and the session its request view named", async () => {
    init = remoteAsk();
    const wrapper = await mountPopup();
    expect(navButton(wrapper, AGENTS_TITLE).exists()).toBe(true);

    await navButton(wrapper, AGENTS_TITLE).trigger("click");
    await flushPromises();
    // A session id may contain colons itself: it is everything after the kind.
    expect(calls("open_console_target")).toEqual([{ targetHost: "mac-a", session: "ns:sess:42" }]);
    // The local shortcut only knows sessions the local daemon matched.
    expect(calls("open_agent_console")).toEqual([]);
  });

  it("keeps the Agents shortcut on a permission card, which has no todo list of its own", async () => {
    init = remotePermission();
    const wrapper = await mountPopup();
    expect(navButton(wrapper, AGENTS_TITLE).exists()).toBe(true);
    expect(navButton(wrapper, TODOS_TITLE).exists()).toBe(false);
  });

  it("has no Agents shortcut before the origin Mac has named the session", async () => {
    init = remoteAsk({ agentSessionId: undefined });
    const wrapper = await mountPopup();
    expect(navButton(wrapper, AGENTS_TITLE).exists()).toBe(false);
  });

  it("goes to the page's own todo list instead of a Todos window", async () => {
    init = remoteAsk();
    const wrapper = await mountPopup();
    expect(addInput(wrapper).exists()).toBe(false);
    expect(navButton(wrapper, TODOS_TITLE).exists()).toBe(true);

    await navButton(wrapper, TODOS_TITLE).trigger("click");
    await flushPromises();
    // The folded section opened and the caret is in its add row; the project is on another Mac, so no local window.
    expect(addInput(wrapper).exists()).toBe(true);
    expect(document.activeElement).toBe(addInput(wrapper).element);
    expect(calls("open_todos")).toEqual([]);
  });

  it("has no todo shortcut while the origin Mac's list could not be read", async () => {
    init = remoteAsk();
    remoteTodos = async () => { throw new Error("offline"); };
    const wrapper = await mountPopup();
    expect(navButton(wrapper, TODOS_TITLE).exists()).toBe(false);
    expect(navButton(wrapper, AGENTS_TITLE).exists()).toBe(true);
  });

  describe("a popup of this Mac", () => {
    it("still opens the session the local daemon matched, and the Todos window of its project", async () => {
      init = localAsk({ agentConsoleSessionId: "console-1" });
      const wrapper = await mountPopup();

      await navButton(wrapper, AGENTS_TITLE).trigger("click");
      await navButton(wrapper, TODOS_TITLE).trigger("click");
      await flushPromises();
      expect(calls("open_agent_console")).toHaveLength(1);
      expect(calls("open_console_target")).toEqual([]);
      expect(calls("open_todos")).toEqual([{ dir: "/project" }]);
    });

    it("has no Agents shortcut when the daemon matched no session", async () => {
      init = localAsk();
      const wrapper = await mountPopup();
      expect(navButton(wrapper, AGENTS_TITLE).exists()).toBe(false);
      expect(navButton(wrapper, TODOS_TITLE).exists()).toBe(true);
    });
  });
});
