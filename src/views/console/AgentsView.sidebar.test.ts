import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { ConsoleHost, DesktopV7Event } from "../../lib/desktopV7";
import { prepareWindow } from "../../SecondaryApp.vue";
import Sidebar from "./Sidebar.vue";
import AgentsView from "../AgentsView.vue";
import NewTaskPane from "./NewTaskPane.vue";

const mocks = vi.hoisted(() => {
  const listeners = new Map<string, Set<(event: { payload: unknown }) => void>>();
  let v7Handler: ((event: DesktopV7Event) => void) | null = null;
  return {
    listeners,
    invoke: vi.fn(),
    emitTauri(name: string, payload: unknown) {
      for (const fn of listeners.get(name) ?? []) fn({ payload });
    },
    emitV7(event: DesktopV7Event) {
      v7Handler?.(event);
    },
    setV7Handler(fn: ((event: DesktopV7Event) => void) | null) {
      v7Handler = fn;
    },
  };
});

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => mocks.invoke(...args),
  Channel: class {},
}));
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
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: vi.fn(async () => () => {}) }),
}));
vi.mock("../../lib/desktopV7", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../lib/desktopV7")>();
  return {
    ...actual,
    connectDesktopV7: vi.fn(async () => ({
      send: vi.fn(async () => {}),
      uploadFiles: vi.fn(async () => []),
      onEvent: (handler: (ev: DesktopV7Event) => void) => {
        mocks.setV7Handler(handler);
        return () => mocks.setV7Handler(null);
      },
      close: () => mocks.setV7Handler(null),
    })),
  };
});

const WIDTH_KEY = "askhuman.console.sidebarWidth";

function sampleHosts(): ConsoleHost[] {
  const agent = (key: string, title: string) => ({
    key,
    kind: "claude",
    kindLabel: "Claude Code",
    sessionId: key.split(":")[1],
    title,
    project: { key: "/work/app", name: "app" },
    state: "working",
    startedAt: 1_700_000_000_000,
    lastActivityAt: 1_700_000_010_000,
    activeElapsedSecs: 120,
    turnSteps: 2,
    canInterject: { ok: true },
    followed: false,
  });
  const host = (hostId: string, hostName: string, online: boolean, agents: ConsoleHost["agents"]): ConsoleHost => ({
    hostId,
    hostName,
    online,
    receivePaused: false,
    brokerConnected: true,
    caps: { newTask: true },
    recentProjects: [],
    agents,
  });
  return [
    host("local", "This Mac", true, []),
    host("mac-a", "Studio Mac", true, [agent("claude:s-a", "Studio work")]),
    host("mac-b", "Laptop Mac", false, [agent("claude:s-b", "Laptop work")]),
  ];
}

describe("the sidebar of the Agent window", () => {
  const wrappers: VueWrapper[] = [];
  const i18n = () => createI18n({ legacy: false, locale: "en", fallbackLocale: "en", messages: { en } });

  beforeEach(() => {
    mocks.listeners.clear();
    mocks.setV7Handler(null);
    mocks.invoke.mockReset();
    localStorage.clear();
    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "agents_init") return { theme: "light", lang: "en", newTaskSupported: true, popupSubmitKey: "cmdEnter" };
      if (cmd === "new_task_init") return { theme: "light", lang: "en", popupSubmitKey: "cmdEnter", permissionPrompt: "ask" };
      if (cmd === "new_task_projects" || cmd === "new_task_projects_refreshed") {
        return [{ path: "/work/app", label: "app", pinned: false, source: "workspace" }];
      }
      if (cmd === "project_key_of") return "/work/app";
      if (cmd === "todos_list" || cmd === "todos_projects") return [];
      if (cmd === "agent_task_readiness") {
        return [{
          kind: "claude", label: "Claude Code", command: "claude", executable: "/usr/bin/claude",
          version: "1.0", binaryReady: true, lifecycleReady: true, integrationReady: true,
          integrationMode: "hooks", ready: true, launchSupported: true, missing: [], diagnostics: [],
        }];
      }
      if (cmd === "new_task_skills") return { skills: [], deliveryMode: "nativeMulti", truncated: false };
      if (cmd === "away_cached") return { global: null, sessions: [], escalatedWaiting: 0 };
      if (cmd === "interject_peek") return { text: "", entries: 0, attachments: [] };
      return null;
    });
  });
  afterEach(() => {
    wrappers.splice(0).forEach((w) => w.unmount());
  });

  async function open(): Promise<VueWrapper> {
    const w = mount(AgentsView, { attachTo: document.body, global: { plugins: [i18n()] } });
    wrappers.push(w);
    await flushPromises();
    mocks.emitTauri("agents-updated", [
      { kind: "claude", sessionId: "s-local", title: "Local work", cwd: "/work/app", startedAt: 1_700_000_000, lastActivity: 1_700_000_020, state: "idle" },
    ]);
    await flushPromises();
    return w;
  }
  /** jsdom has no pointer events; the sidebar reads only the button, the coordinates and the id. */
  const pointer = (type: string, x: number, button = 0) =>
    Object.assign(new MouseEvent(type, { bubbles: true, cancelable: true, clientX: x, button }), { pointerId: 1 });
  const side = (w: VueWrapper) => w.get(".agent-ws").attributes("style");

  it("stops the sidebar clock while hidden and synchronizes immediately on every return", async () => {
    vi.useFakeTimers({ toFake: ["Date", "setInterval", "clearInterval"] });
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    const visibility = (value: boolean) => {
      hidden.mockReturnValue(value);
      document.dispatchEvent(new Event("visibilitychange"));
    };
    try {
      prepareWindow("agents", new URLSearchParams());
      const w = await open();
      const now = () => w.getComponent(Sidebar).props("nowMs");
      for (const cycle of [1, 2]) {
        const frozen = now();
        await vi.advanceTimersByTimeAsync(8000);
        expect(now()).toBe(frozen);
        expect(vi.getTimerCount()).toBe(0);
        expect(document.documentElement.hasAttribute("data-motion-paused")).toBe(true);
        visibility(false);
        await w.vm.$nextTick();
        expect(now()).toBe(Date.now());
        expect(document.documentElement.hasAttribute("data-motion-paused")).toBe(false);
        expect(vi.getTimerCount()).toBe(1);
        await vi.advanceTimersByTimeAsync(1000);
        expect(now()).toBe(Date.now());
        if (cycle === 1) {
          visibility(true);
          await w.vm.$nextTick();
        }
      }
      wrappers.pop()!.unmount();
      visibility(true);
      visibility(false);
      await flushPromises();
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      visibility(false);
      hidden.mockRestore();
      vi.useRealTimers();
    }
  });

  it("nests a worktree child while retaining its directory for recent projects and the root for new tasks", async () => {
    const w = await open();
    const base = { kind: "claude", startedAt: 1, lastActivity: 2 };
    mocks.emitTauri("agents-updated", [
      { ...base, sessionId: "child", title: "Review", cwd: "/work/app", state: "working", parentSessionId: "root", supervisorSessionId: "root" },
      { ...base, sessionId: "root", title: "Plan", cwd: "/work/main", state: "idle" },
    ]);
    await flushPromises();
    expect(w.findAll(".group")).toHaveLength(1);
    expect(w.find(".recent-row").exists()).toBe(false);
    expect(w.findAll(".sess-title").map(el => el.text())).toEqual(["Plan", "Review"]);
    expect(w.get(".child-directory").attributes("title")).toBe("app\n/work/app");
    expect(w.get(".tree-guide.edge").classes()).not.toContain("adopted");
    await w.get(".group .plus-btn").trigger("click");
    await vi.dynamicImportSettled();
    expect(w.findComponent(NewTaskPane).props()).toMatchObject({ project: "/work/main", locked: true });
  });

  it("defaults initial selection to the visible parent when a newer idle child is folded", async () => {
    const w = mount(AgentsView, { attachTo: document.body, global: { plugins: [i18n()] } });
    wrappers.push(w);
    await flushPromises();
    mocks.emitTauri("agents-updated", [
      { kind: "claude", sessionId: "child", title: "Newer idle child", cwd: "/work/app", startedAt: 1, lastActivity: 200, state: "idle", parentSessionId: "root", supervisorSessionId: "root" },
      { kind: "claude", sessionId: "root", title: "Older idle parent", cwd: "/work/app", startedAt: 1, lastActivity: 100, state: "idle" },
    ]);
    await flushPromises();
    expect(w.get(".sess.selected").attributes("data-session-key")).toBe("root");
    expect(w.get(".ws-head-title").text()).toBe("Older idle parent");
  });

  describe("width", () => {
    it("is 264 points, and the edge between it and the page says so to a screen reader", async () => {
      const w = await open();
      expect(side(w)).toContain("--ws-side: 264px");
      const edge = w.get('[data-testid="sidebar-resizer"]');
      expect(edge.attributes()).toMatchObject({ role: "separator", "aria-orientation": "vertical", tabindex: "0", "aria-valuenow": "264", "aria-valuemin": "200" });
      expect(Number(edge.attributes("aria-valuemax"))).toBeGreaterThan(264);
    });

    it("follows the edge while it is dragged, and keeps the width when it is let go", async () => {
      const w = await open();
      const edge = w.get('[data-testid="sidebar-resizer"]').element;
      edge.dispatchEvent(pointer("pointerdown", 264));
      await flushPromises();
      expect(w.get(".agent-ws").classes()).toContain("side-resizing");
      edge.dispatchEvent(pointer("pointermove", 344));
      await flushPromises();
      expect(side(w)).toContain("--ws-side: 344px");
      expect(w.get('[data-testid="sidebar-resizer"]').attributes("aria-valuenow")).toBe("344");
      edge.dispatchEvent(pointer("pointerup", 344));
      await flushPromises();
      expect(w.get(".agent-ws").classes()).not.toContain("side-resizing");
      expect(localStorage.getItem(WIDTH_KEY)).toBe("344");
    });

    it("is moved with the arrow keys on the edge, and a double click on it gives the width back", async () => {
      const w = await open();
      const edge = w.get('[data-testid="sidebar-resizer"]');
      await edge.trigger("keydown", { key: "ArrowRight" });
      expect(side(w)).toContain("--ws-side: 280px");
      await edge.trigger("keydown", { key: "ArrowLeft", shiftKey: true });
      expect(side(w)).toContain("--ws-side: 216px");
      await edge.trigger("dblclick");
      expect(side(w)).toContain("--ws-side: 264px");
      expect(localStorage.getItem(WIDTH_KEY)).toBe("264");
    });

    it("is the width that was kept, when the window opens again", async () => {
      localStorage.setItem(WIDTH_KEY, "330");
      const w = await open();
      expect(side(w)).toContain("--ws-side: 330px");
    });

    it("has no edge while the sidebar is hidden, and has it again when it is shown", async () => {
      const w = await open();
      await w.get('[data-testid="sidebar-toggle"]').trigger("click");
      expect(w.find('[data-testid="sidebar-resizer"]').exists()).toBe(false);
      await w.get('[data-testid="sidebar-reveal"]').trigger("click");
      expect(w.find('[data-testid="sidebar-resizer"]').exists()).toBe(true);
    });
  });

  describe("with more than one Mac", () => {
    async function openMacs(): Promise<VueWrapper> {
      const w = await open();
      mocks.emitV7({ event: "consoleState", hosts: sampleHosts() });
      await flushPromises();
      return w;
    }

    it("groups the projects under the Mac they run on: this one first, the others by name, and each session under its own", async () => {
      const w = await openMacs();
      expect(w.findAll(".dev-name").map((name) => name.text())).toEqual(["This device", "Laptop Mac", "Studio Mac"]);
      const under = (id: string) => w.get(`.dev[data-host-id="${id}"]`).findAll(".sess-title").map((title) => title.text());
      expect(under("local")).toEqual(["Local work"]);
      expect(under("mac-a")).toEqual(["Studio work"]);
      expect(under("mac-b")).toEqual(["Laptop work"]);
      expect(w.find(".host-pill").exists()).toBe(false);
    });

    it("starts a task on a Mac from the plus of its head, which leaves the project to choose", async () => {
      const w = await openMacs();
      await w.get('.dev[data-host-id="mac-a"] .dev-head .plus-btn').trigger("click");
      await vi.dynamicImportSettled();
      // The page of a new task is for that Mac, and is not locked to a project; the plus of a project would lock it.
      expect(w.findComponent(NewTaskPane).props()).toMatchObject({ hostId: "mac-a", project: "", locked: false });
      await w.get('.dev[data-host-id="mac-a"] .group .plus-btn').trigger("click");
      expect(w.findComponent(NewTaskPane).props()).toMatchObject({ hostId: "mac-a", project: "/work/app", locked: true });
    });

    it("offers no task on a Mac that is off", async () => {
      const w = await openMacs();
      expect(w.get('.dev[data-host-id="mac-b"]').find(".dev-head .plus-btn").exists()).toBe(false);
      expect(w.get('.dev[data-host-id="mac-b"] .dev-note').text()).toBe("Offline");
    });
  });
});
