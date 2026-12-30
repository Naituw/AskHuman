// The navbar shortcuts of a popup that came from another Mac (Mac Multiplex): the Agents window on the origin Mac's
// session, and for the todos either this Mac's own Todos window (todo sync joins the origin Mac's project with one of
// its projects) or, without such a project, the page's own todo list.
import { mount, flushPromises, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import { markdownReady } from "../../lib/markdown";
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
  let todosProject: () => Promise<string | null>;
  let todosOpen: () => Promise<boolean>;
  let refStates: (ids: string[]) => Promise<Array<{ id: string; state: string; project: string }>>;
  let refDetail: (id: string, project: string | null) => Promise<unknown>;
  let agentStates: (ids: string[], hostId: string | null) => Promise<unknown[]>;
  let agentMentions: (hostId: string | null) => Promise<unknown[]>;

  beforeEach(() => {
    vi.clearAllMocks();
    vi.stubGlobal("requestAnimationFrame", (f: FrameRequestCallback) => { queueMicrotask(() => f(0)); return 1; });
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    remoteTodos = async () => ({
      id: "proj-1", found: true, rev: 1, name: "app",
      pending: [{ id: "td-1", text: "Fix flaky test", createdAtMs: 1 }],
    });
    todosProject = async () => null;
    todosOpen = async () => true;
    refStates = async (ids) => ids.map((id) => ({ id, state: "gone", project: "" }));
    refDetail = async () => null;
    agentStates = async (ids) =>
      ids.map((id) => ({ id, resolvedId: null, agentKind: null, title: null, state: "gone", ambiguous: false }));
    agentMentions = async () => [];
    mocks.invoke.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
      switch (command) {
        case "popup_init": return init;
        case "popup_remote_todos_get": return remoteTodos();
        case "popup_remote_todos_project": return todosProject();
        case "popup_remote_todos_open": return todosOpen();
        case "popup_agent_resolved": return {};
        case "popup_update_state": return { available: false, pending: false };
        case "todos_list": return [];
        case "todos_ref_states": return refStates((args?.ids as string[]) ?? []);
        case "todos_get_ref": return refDetail(String(args?.id ?? ""), (args?.project as string | null) ?? null);
        case "agent_ref_states":
          return agentStates((args?.ids as string[]) ?? [], (args?.hostId as string | null) ?? null);
        case "agent_mention_list":
          return agentMentions((args?.hostId as string | null) ?? null);
        case "popup_preview_prepare":
        case "popup_preview_layout":
          return { side: args?.open ? "right" : "closed", mainWidth: 500, previewWidth: 420, revision: 1 };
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

  it("keeps a remote claim distinct from the creator and lists the available choice first", async () => {
    init = remoteAsk();
    remoteTodos = async () => ({
      id: "proj-1", found: true, rev: 1, name: "app",
      pending: [
        { id: "held", text: "Taken", createdAtMs: 1, agent: "cursor", claimedBy: "codex", att: 1, thread: 3 },
        { id: "free", text: "Available", createdAtMs: 2, agent: "claude" },
      ],
    });
    const wrapper = await mountPopup();
    await wrapper.get(".todo-toggle").trigger("click");
    const rows = wrapper.findAll(".todo-option");
    expect(rows.map((row) => row.attributes("data-todo-id"))).toEqual(["free", "held"]);
    expect(rows[0].find(".todo-claim-badge").exists()).toBe(false);
    expect(rows[1].get("[data-badge]").attributes("data-badge")).toBe("codex");
    expect(rows[0].find(".todo-counts").exists()).toBe(false);
    expect(rows[1].findAll(".todo-counts [role=img]").map((icon) => icon.text())).toEqual(["1", "3"]);
  });

  it("has no todo shortcut while the origin Mac's list could not be read", async () => {
    init = remoteAsk();
    remoteTodos = async () => { throw new Error("offline"); };
    const wrapper = await mountPopup();
    expect(navButton(wrapper, TODOS_TITLE).exists()).toBe(false);
    expect(navButton(wrapper, AGENTS_TITLE).exists()).toBe(true);
  });

  describe("when todo sync joins the project with one of this Mac's own", () => {
    const REPO = "github.com/acme/app";

    it("opens this Mac's Todos window on it, and leaves the page's own list alone", async () => {
      init = remoteAsk({}, { originRepo: REPO });
      todosProject = async () => "/Users/me/app";
      const wrapper = await mountPopup();
      expect(calls("popup_remote_todos_project")).toEqual([{ requestId: "remote/ask-1" }]);

      await navButton(wrapper, TODOS_TITLE).trigger("click");
      await flushPromises();
      expect(calls("popup_remote_todos_open")).toEqual([{ requestId: "remote/ask-1" }]);
      expect(addInput(wrapper).exists()).toBe(false);
      // The backend opens it from the key it resolved; the origin's path means nothing to this Mac's `open_todos`.
      expect(calls("open_todos")).toEqual([]);
    });

    it("offers the shortcut although the origin Mac's own list could not be read", async () => {
      init = remoteAsk({}, { originRepo: REPO });
      todosProject = async () => "icloud:github.com/acme/app";
      remoteTodos = async () => { throw new Error("offline"); };
      const wrapper = await mountPopup();
      expect(navButton(wrapper, TODOS_TITLE).exists()).toBe(true);

      await navButton(wrapper, TODOS_TITLE).trigger("click");
      await flushPromises();
      expect(calls("popup_remote_todos_open")).toHaveLength(1);
    });

    it("falls back to the page's own list when the window could not be opened for it any more", async () => {
      init = remoteAsk({}, { originRepo: REPO });
      todosProject = async () => "/Users/me/app";
      todosOpen = async () => false;
      const wrapper = await mountPopup();

      await navButton(wrapper, TODOS_TITLE).trigger("click");
      await flushPromises();
      expect(calls("popup_remote_todos_open")).toHaveLength(1);
      expect(addInput(wrapper).exists()).toBe(true);
      expect(document.activeElement).toBe(addInput(wrapper).element);
    });

    it("is not what a project that this Mac has no todo of gets: the page's own list", async () => {
      init = remoteAsk({}, { originRepo: REPO });
      todosProject = async () => null;
      const wrapper = await mountPopup();
      expect(calls("popup_remote_todos_project")).toHaveLength(1);

      await navButton(wrapper, TODOS_TITLE).trigger("click");
      await flushPromises();
      expect(calls("popup_remote_todos_open")).toEqual([]);
      expect(addInput(wrapper).exists()).toBe(true);
    });

    it("has no shortcut at all when it is unknown here and the origin Mac's list could not be read", async () => {
      init = remoteAsk({}, { originRepo: REPO });
      todosProject = async () => null;
      remoteTodos = async () => { throw new Error("offline"); };
      const wrapper = await mountPopup();
      expect(navButton(wrapper, TODOS_TITLE).exists()).toBe(false);
    });

    it("asks nothing while the origin Mac names no repository", async () => {
      init = remoteAsk();
      const wrapper = await mountPopup();
      expect(calls("popup_remote_todos_project")).toEqual([]);

      await navButton(wrapper, TODOS_TITLE).trigger("click");
      await flushPromises();
      expect(calls("popup_remote_todos_open")).toEqual([]);
    });

    it("resolves todo refs on a remote popup against local synced todos and opens the panel with the mapped project key", async () => {
      await markdownReady;
      const syncedKey = `icloud:${REPO}`;
      init = remoteAsk(
        {
          interaction: {
            type: "ask",
            request: {
              id: "remote/ask-1",
              isMarkdown: true,
              selectOnly: false,
              single: false,
              outputFormat: "json",
              message: {
                text: "Check [Synced todo](askhuman://todo/td-synced) and [Pending sync](askhuman://todo/td-remote).",
                files: [],
              },
              questions: [{ message: "Any feedback?", predefinedOptions: [] }],
            },
          },
        },
        {
          originRepo: REPO,
          view: {
            refs: [
              { kind: "todo", id: "td-synced", state: "pending" },
              { kind: "todo", id: "td-remote", state: "claimed" },
            ],
          },
        },
      );
      todosProject = async () => syncedKey;
      refStates = async () => [
        { id: "td-synced", state: "pending", project: syncedKey },
        { id: "td-remote", state: "gone", project: "" },
      ];
      refDetail = async (id, project) => ({
        project: project ?? syncedKey,
        pending: { id, text: "Synced todo", createdAtMs: 1, attachments: [], thread: [] },
        done: null,
        threadTextMax: 1000,
      });

      const wrapper = await mountPopup();
      await new Promise((resolve) => setTimeout(resolve, 10));
      await flushPromises();

      const chips = wrapper.findAll("a.md-todo-ref");
      expect(chips).toHaveLength(2);
      const [syncedChip, unsyncedChip] = chips;
      expect(syncedChip.attributes("href")).toBe("askhuman://todo/td-synced");
      expect(syncedChip.attributes("data-todo-unavailable")).toBeUndefined();
      expect(unsyncedChip.attributes("href")).toBeUndefined();
      expect(unsyncedChip.attributes("data-todo-unavailable")).toBe("");
      expect(unsyncedChip.attributes("data-todo-state")).toBe("claimed");

      // Unsynced chip ignores clicks.
      unsyncedChip.element.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 }));
      await flushPromises();
      expect(calls("todos_get_ref")).toEqual([]);

      // Synced chip opens the side panel under the mapped local synced project key (not origin path).
      syncedChip.element.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 }));
      await vi.dynamicImportSettled();
      await flushPromises();
      expect(calls("todos_get_ref")).toEqual([{ id: "td-synced", project: syncedKey }]);
      expect(wrapper.find("[data-testid=todo-ref-elsewhere]").exists()).toBe(false);
    });

    it("renders remote agent-ref chips with pinned fallback, jumps to origin Mac Console, and offers remote @ mentions", async () => {
      await markdownReady;
      init = remoteAsk(
        {
          interaction: {
            type: "ask",
            request: {
              id: "remote/ask-agent",
              isMarkdown: true,
              selectOnly: false,
              single: false,
              outputFormat: "json",
              message: {
                text: "See [Worker](askhuman://agent/codex:0195a1b2-3c4d-7e8f) for details.",
                files: [],
              },
              questions: [{ message: "Any feedback?", predefinedOptions: [] }],
            },
          },
        },
        {
          view: {
            refs: [
              {
                kind: "agent",
                id: "codex:0195a1b2-3c4d-7e8f",
                state: "working",
                resolvedId: "codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
                agentKind: "codex",
                title: "Remote Codex Worker",
              },
            ],
          },
        },
      );
      agentStates = async () => [
        {
          id: "codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
          resolvedId: "codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
          agentKind: "codex",
          title: "Live Remote Codex Title",
          state: "waiting",
          ambiguous: false,
        },
      ];
      agentMentions = async () => [
        {
          kind: "codex",
          sessionId: "0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
          shortId: "0195a1b2-3c4d-7e8f",
          ref: "[Live Remote Codex Title](askhuman://agent/codex:0195a1b2-3c4d-7e8f)",
          title: "Live Remote Codex Title",
          state: "waiting",
          parentSessionId: "ns:sess:42",
          supervisorSessionId: null,
          spawnLabel: null,
          cwd: "/work/app",
          lastActivity: 1000,
        },
      ];

      const wrapper = await mountPopup();
      await new Promise((resolve) => setTimeout(resolve, 10));
      await flushPromises();

      const chip = wrapper.get("a.md-agent-ref");
      expect(chip.text()).toBe("Live Remote Codex Title");
      expect(chip.attributes("data-agent-state")).toBe("waiting");
      expect(calls("agent_ref_states")).toContainEqual({
        ids: ["codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b"],
        hostId: "mac-a",
      });

      chip.element.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 }));
      await flushPromises();
      expect(calls("open_console_target")).toEqual([
        { targetHost: "mac-a", session: "0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b" },
      ]);

      // Typing `@` in the remote popup reply box fetches remote sessions on `mac-a` and inserts link.
      const textarea = wrapper.get<HTMLTextAreaElement>("textarea.textarea");
      textarea.element.focus();
      await textarea.setValue("check @");
      textarea.element.setSelectionRange(7, 7);
      await textarea.trigger("input");
      await flushPromises();

      expect(calls("agent_mention_list")).toContainEqual({ hostId: "mac-a" });
      const option = document.body.querySelector<HTMLElement>("[data-testid='todo-mention'] [role='option']");
      expect(option?.textContent).toContain("Live Remote Codex Title");
      option?.click();
      await flushPromises();
      expect(textarea.element.value).toBe(
        "check [Live Remote Codex Title](askhuman://agent/codex:0195a1b2-3c4d-7e8f) ",
      );
    });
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
