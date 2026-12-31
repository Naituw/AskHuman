import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { ConsoleHost, DesktopV7Event } from "../../lib/desktopV7";
import AgentsView from "../AgentsView.vue";
import SidebarHead from "./SidebarHead.vue";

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


function sampleHosts(extraStudio: Array<[string, string]> = []): ConsoleHost[] {
  const agent = (key: string, title: string) => ({
    key,
    kind: "claude",
    kindLabel: "Claude Code",
    sessionId: key.split(":")[1],
    title,
    project: { key: "/work/app", name: "app" },
    state: "idle",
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
    recentProjects: [],
    agents,
  });
  return [
    host("local", "This Mac", true, []),
    host("mac-a", "Studio Mac", true, [
      agent("claude:s-a", "Studio work"),
      ...extraStudio.map(([key, title]) => agent(key, title)),
    ]),
  ];
}

describe("Agents Console session location", () => {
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
    vi.useRealTimers();
    vi.unstubAllGlobals();
    localStorage.clear();
  });

  const target = { targetHost: "local", session: "s-local" };
  async function open() {
    const w = mount(AgentsView, { attachTo: document.body, global: { plugins: [i18n()] } });
    wrappers.push(w);
    await flushPromises();
    mocks.emitTauri("agents-updated", [
      { kind: "claude", sessionId: target.session, title: "Local work", cwd: "/work/app", startedAt: 1, lastActivity: 2, state: "working" },
    ]);
    mocks.emitV7({ event: "consoleState", hosts: sampleHosts() });
    await flushPromises();
    return w;
  }

  const storage = "askhuman.console.collapsed";
  const remoteTarget = { targetHost: "mac-a", session: "s-a" };

  async function chooseHost(w: VueWrapper, host: string) {
    await w.get('[data-testid="console-filter"]').trigger("click");
    document.querySelector<HTMLButtonElement>(`[data-host-tab="${host}"]`)!.click();
    await flushPromises();
    expect(w.getComponent(SidebarHead).props("hostFilter")).toBe(host);
  }

  function expectBothSessions(w: VueWrapper) {
    expect(w.getComponent(SidebarHead).props("hostFilter")).toBe("all");
    expect(w.get('[data-session-key="s-local"]').isVisible()).toBe(true);
    expect(w.get('[data-session-key="mac-a::s-a"]').isVisible()).toBe(true);
  }

  async function openDraft(host = "all") {
    const w = await open();
    if (host !== "all") await chooseHost(w, host);
    if (host === "mac-a") {
      mocks.emitTauri("agents-goto", { newTask: true });
    } else {
      await w.get('[data-testid="new-task-button"]').trigger("click");
    }
    await vi.dynamicImportSettled();
    await flushPromises();
    await w.get('[data-project-path="/work/app"]').trigger("click");
    await flushPromises();
    await w.get("#nt-input").setValue("Keep this draft");
    return w;
  }

  it("returns from New Task to the targeted detail even for the previous selection", async () => {
    const w = await openDraft();
    mocks.emitTauri("agents-goto", target);
    await flushPromises();
    expect(w.find("#nt-input").exists()).toBe(false);
    expect(w.get(".ws-head-title").text()).toBe("Local work");
    expect(w.get(".sess.selected").text()).toContain("Local work");
  });

  it("clears the idle filter to show a working session", async () => {
    const w = await open();
    await w.get('[data-testid="console-filter"]').trigger("click");
    document.querySelector<HTMLButtonElement>('[data-filter="idle"]')!.click();
    await flushPromises();
    expect(w.find('[data-session-key="s-local"]').exists()).toBe(false);
    mocks.emitTauri("agents-goto", { session: target.session });
    await flushPromises();
    expect(w.getComponent(SidebarHead).props("filter")).toBe("all");
    expect(w.get(".sess.selected").text()).toContain("Local work");
  });

  it("returns to all Macs when targeting local from a remote Mac", async () => {
    const w = await open();
    expectBothSessions(w);
    await chooseHost(w, "mac-a");
    expect(w.findAll(".sess-title").map(row => row.text())).toEqual(["Studio work"]);
    mocks.emitTauri("agents-goto", target);
    await flushPromises();
    expectBothSessions(w);
    expect(w.get(".sess.selected.located").text()).toContain("Local work");
  });

  it("returns to all Macs when targeting a remote session from local", async () => {
    const w = await open();
    await chooseHost(w, "local");
    mocks.emitTauri("agents-goto", remoteTarget);
    await flushPromises();
    expectBothSessions(w);
    expect(w.get(".sess.selected.located").text()).toContain("Studio work");
  });

  it("keeps a manual Mac filter when locating a session on that Mac", async () => {
    const w = await open();
    await chooseHost(w, "mac-a");
    mocks.emitTauri("agents-goto", remoteTarget);
    await flushPromises();
    expect(w.getComponent(SidebarHead).props("hostFilter")).toBe("mac-a");
    expect(w.get(".sess.selected.located").text()).toContain("Studio work");
    expect(w.find('[data-session-key="s-local"]').exists()).toBe(false);
  });

  it("resets the manual Mac filter when the chosen Mac disappears", async () => {
    const w = await open();
    await chooseHost(w, "mac-a");
    expect(w.findAll(".sess-title").map(row => row.text())).toEqual(["Studio work"]);
    mocks.emitV7({ event: "consoleState", hosts: sampleHosts().filter(host => host.hostId === "local") });
    await flushPromises();
    expect(w.getComponent(SidebarHead).props("hostFilter")).toBe("all");
    expect(w.findAll(".sess-title").map(row => row.text())).toEqual(["Local work"]);
  });

  it("unfolds the target Mac and project and persists only those changes", async () => {
    localStorage.setItem(storage, JSON.stringify(["host:mac-a", "mac-a::/work/app", "/work/other"]));
    const w = await open();
    expect(w.find('[data-session-key="mac-a::s-a"]').exists()).toBe(false);
    mocks.emitTauri("agents-goto", remoteTarget);
    await flushPromises();
    expectBothSessions(w);
    expect(w.get(".sess.selected.located").text()).toContain("Studio work");
    expect(JSON.parse(localStorage.getItem(storage)!)).toEqual(["/work/other"]);
  });

  it.each([false, true])("centers and restarts the highlight with reduced motion %s", async reduced => {
    const w = await open();
    vi.stubGlobal("matchMedia", () => ({ matches: reduced }));
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const row = w.get<HTMLElement>('[data-session-key="s-local"]');
    const scroll = vi.fn();
    row.element.scrollIntoView = scroll;
    mocks.emitTauri("agents-goto", target);
    await flushPromises();
    expect(scroll).toHaveBeenCalledWith({ block: "center", behavior: reduced ? "auto" : "smooth" });
    expect(row.classes()).toContain("located");
    await vi.advanceTimersByTimeAsync(600);
    mocks.emitTauri("agents-goto", target);
    await flushPromises();
    expect(scroll).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(1199);
    expect(row.classes()).toContain("located");
    await vi.advanceTimersByTimeAsync(1);
    expect(row.classes()).not.toContain("located");
  });

  it("locates an initial URL target after its remote snapshot arrives", async () => {
    const previous = window.location.href;
    try {
      history.replaceState(null, "", "?targetHost=mac-a&session=s-a");
      const w = await open();
      expectBothSessions(w);
      expect(w.get(".sess.selected.located").text()).toContain("Studio work");
    } finally {
      history.replaceState(null, "", previous);
    }
  });

  function expectOnlyStudioUnfolded(w: VueWrapper) {
    expect(w.getComponent(SidebarHead).props("hostFilter")).toBe("all");
    expect(w.get('[data-host-id="local"] .dev-toggle').attributes("aria-expanded")).toBe("false");
    expect(w.get('[data-host-id="mac-a"] .dev-toggle').attributes("aria-expanded")).toBe("true");
    expect(JSON.parse(localStorage.getItem(storage)!)).toEqual(["host:local"]);
  }

  it.each(["all", "local"])("keeps a New Task draft on a host-only jump from %s", async host => {
    localStorage.setItem(storage, JSON.stringify(["host:mac-a", "host:local"]));
    const w = await openDraft(host);
    expect(w.getComponent(SidebarHead).props("hostFilter")).toBe(host);
    mocks.emitTauri("agents-goto", { targetHost: "mac-a" });
    await flushPromises();
    expectOnlyStudioUnfolded(w);
    expect(w.get<HTMLTextAreaElement>("#nt-input").element.value).toBe("Keep this draft");
    expect(w.find(".located").exists()).toBe(false);
  });

  it("reveals the sidebar and locates the first session on a host-only jump in detail mode", async () => {
    localStorage.setItem(storage, JSON.stringify(["host:mac-a", "host:local"]));
    const w = await open();
    await chooseHost(w, "local");
    await w.get('[data-testid="sidebar-toggle"]').trigger("click");
    expect(w.classes()).toContain("side-hidden");
    mocks.emitTauri("agents-goto", { targetHost: "mac-a" });
    await flushPromises();
    expect(w.classes()).not.toContain("side-hidden");
    expectOnlyStudioUnfolded(w);
    expect(w.get(".sess.selected.located").text()).toContain("Studio work");
    expect(w.get(".ws-head-title").text()).toBe("Studio work");
  });

  it.each([false, true])("resets a manual Mac filter on neutral reopen with draft %s", async draft => {
    const w = draft ? await openDraft("mac-a") : await open();
    if (!draft) await chooseHost(w, "mac-a");
    expect(w.getComponent(SidebarHead).props("hostFilter")).toBe("mac-a");
    mocks.emitTauri("agents-goto", {});
    await flushPromises();
    expectBothSessions(w);
    if (draft) expect(w.get<HTMLTextAreaElement>("#nt-input").element.value).toBe("Keep this draft");
  });

  it.each(["select", "hostFilter"] as const)(
    "cancels a pending jump when the user manually triggers %s",
    async (action) => {
      const w = await open();
      mocks.emitTauri("agents-goto", { targetHost: "mac-a", session: "s-late" });
      await flushPromises();
      if (action === "select") {
        await w.get('[data-session-key="s-local"]').trigger("click");
      } else {
        await chooseHost(w, "local");
      }
      mocks.emitV7({ event: "consoleState", hosts: sampleHosts([["claude:s-late", "Late studio work"]]) });
      await flushPromises();
      expect(w.getComponent(SidebarHead).props("hostFilter")).toBe(action === "hostFilter" ? "local" : "all");
      expect(w.get(".ws-head-title").text()).toBe("Local work");
    },
  );

  it("does not replay an expired locate request when Sidebar mounts after a newer pending jump", async () => {
    localStorage.setItem(storage, JSON.stringify(["host:mac-a", "mac-a::/work/app"]));
    const previous = window.location.href;
    try {
      history.replaceState(null, "", "?targetHost=mac-a&session=s-a");
      const w = mount(AgentsView, { attachTo: document.body, global: { plugins: [i18n()] } });
      wrappers.push(w);
      await flushPromises();
      // Remote snapshot resolves s-a while loaded is still false (Sidebar not yet mounted).
      mocks.emitV7({ event: "consoleState", hosts: sampleHosts() });
      await flushPromises();
      // A newer pending jump supersedes s-a before the initial local snapshot mounts Sidebar.
      mocks.emitTauri("agents-goto", { targetHost: "mac-a", session: "s-late" });
      mocks.emitTauri("agents-updated", [
        { kind: "claude", sessionId: target.session, title: "Local work", cwd: "/work/app", startedAt: 1, lastActivity: 2, state: "working" },
      ]);
      await flushPromises();
      expect(w.find(".located").exists()).toBe(false);
      expect(JSON.parse(localStorage.getItem(storage)!)).toEqual(["host:mac-a", "mac-a::/work/app"]);
    } finally {
      history.replaceState(null, "", previous);
    }
  });

  it("clears a persisted host:local collapse even when local arrives before remote hosts", async () => {
    localStorage.setItem(storage, JSON.stringify(["host:local"]));
    const previous = window.location.href;
    try {
      history.replaceState(null, "", "?targetHost=local&session=s-local");
      const w = mount(AgentsView, { attachTo: document.body, global: { plugins: [i18n()] } });
      wrappers.push(w);
      await flushPromises();
      mocks.emitTauri("agents-updated", [
        { kind: "claude", sessionId: target.session, title: "Local work", cwd: "/work/app", startedAt: 1, lastActivity: 2, state: "working" },
      ]);
      await flushPromises();
      mocks.emitV7({ event: "consoleState", hosts: sampleHosts() });
      await flushPromises();
      expect(w.get('[data-session-key="s-local"]').isVisible()).toBe(true);
      expect(JSON.parse(localStorage.getItem(storage)!)).toEqual([]);
    } finally {
      history.replaceState(null, "", previous);
    }
  });

  it("keeps active sessions and project groups stable across lastActivity spikes and waiting transitions", async () => {
    const w = mount(AgentsView, { global: { plugins: [i18n()] } });
    wrappers.push(w);
    await flushPromises();
    const initial = [
      { kind: "claude", sessionId: "z1", title: "Zeta one", cwd: "/work/zeta", startedAt: 100, lastActivity: 200, state: "working" },
      { kind: "claude", sessionId: "a1", title: "Alpha early", cwd: "/work/alpha", startedAt: 110, lastActivity: 200, state: "working" },
      { kind: "codex", sessionId: "a2", title: "Alpha late", cwd: "/work/alpha", startedAt: 220, lastActivity: 500, state: "working" },
      { kind: "claude", sessionId: "b1", title: "Beta idle", cwd: "/work/beta", startedAt: 50, lastActivity: 9999, state: "idle" },
    ];
    mocks.emitTauri("agents-updated", initial);
    await flushPromises();
    const groupLabels = () => w.findAll(".group:not(.recent) .proj-name").map(el => el.text());
    const rowTitles = () => w.findAll(".sess-title").map(el => el.text());
    expect(groupLabels()).toEqual(["alpha", "zeta", "beta"]);
    expect(rowTitles()).toEqual(["Alpha early", "Alpha late", "Zeta one", "Beta idle"]);

    // Spike lastActivity on Zeta and Alpha late, and flip Alpha early to waitingHuman: order must stay identical.
    mocks.emitTauri("agents-updated", [
      { ...initial[0], lastActivity: 99999 },
      { ...initial[1], lastActivity: 210, waitingRequestId: "req-1" },
      { ...initial[2], lastActivity: 88888 },
      initial[3],
    ]);
    await flushPromises();
    expect(groupLabels()).toEqual(["alpha", "zeta", "beta"]);
    expect(rowTitles()).toEqual(["Alpha early", "Alpha late", "Zeta one", "Beta idle"]);
  });

  it("opens ProjectPalette inside the full-window Sheet on neutral agents-goto newTask without a blurred composer behind, preserves draft, and returns on Esc", async () => {
    const w = await open();
    mocks.emitTauri("agents-goto", { newTask: true });
    await vi.dynamicImportSettled();
    await flushPromises();
    expect(w.find('[data-testid="nt-sheet"]').exists()).toBe(true);
    expect(w.find('[data-testid="nt-project-palette"]').exists()).toBe(true);
    // Step 1 renders directly in the Sheet without a blurred empty composer underneath.
    expect(w.find("#nt-input").exists()).toBe(false);
    // Live Agent detail remains mounted behind the full-window Sheet scrim.
    expect(w.get(".ws-head-title").text()).toBe("Local work");

    // Unified Sheet header exposes a single close button (no duplicate Cancel button inside Step 1).
    expect(w.find('[data-testid="new-task-close"]').exists()).toBe(true);
    expect(w.find('[data-testid="nt-palette-cancel"]').exists()).toBe(false);
    await w.get('[data-testid="new-task-close"]').trigger("click");
    await flushPromises();
    expect(w.find('[data-testid="nt-sheet"]').exists()).toBe(false);
    expect(w.get(".ws-head-title").text()).toBe("Local work");

    // Re-open neutrally, pick a project, type a draft, then fire another neutral newTask goto: draft stays intact!
    mocks.emitTauri("agents-goto", { newTask: true });
    await flushPromises();
    await w.get('[data-project-path="/work/app"]').trigger("click");
    await flushPromises();
    expect(w.find('[data-testid="nt-project-palette"]').exists()).toBe(false);
    expect(w.find('[data-testid="new-task-close"]').exists()).toBe(true);
    await w.get("#nt-input").setValue("My unsent task");

    mocks.emitTauri("agents-goto", { newTask: true });
    await flushPromises();
    expect(w.find('[data-testid="nt-project-palette"]').exists()).toBe(false);
    expect(w.get<HTMLTextAreaElement>("#nt-input").element.value).toBe("My unsent task");

    // Neutral external open even with a different targetHost must preserve the active draft.
    mocks.emitTauri("agents-goto", { newTask: true, targetHost: "mac-a" });
    await flushPromises();
    expect(w.find('[data-testid="nt-project-palette"]').exists()).toBe(false);
    expect(w.get<HTMLTextAreaElement>("#nt-input").element.value).toBe("My unsent task");

    // ArrowDown on a focused button inside New Task must NOT switch back to detail sessions.
    const changeBtn = w.get<HTMLButtonElement>('[data-testid="nt-change-project"]').element;
    changeBtn.focus();
    changeBtn.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
    await flushPromises();
    expect(w.get<HTMLTextAreaElement>("#nt-input").element.value).toBe("My unsent task");

    // Opening Change project (Step 1) and pressing Esc returns to Step 2 preserving project and draft.
    await w.get('[data-testid="nt-change-project"]').trigger("click");
    expect(w.find('[data-testid="nt-project-palette"]').exists()).toBe(true);
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    await flushPromises();
    expect(w.find('[data-testid="nt-project-palette"]').exists()).toBe(false);
    expect(w.get('[data-testid="nt-project-path"]').text()).toBe("/work/app");
    expect(w.get<HTMLTextAreaElement>("#nt-input").element.value).toBe("My unsent task");
  });

  it("cancels delayed launch auto-selection when opening a newer New Task and refreshes todo badges on todos-updated", async () => {
    let todoBadgeCount = 1;
    const baseInvoke = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "new_task_init") return { theme: "light", lang: "en", popupSubmitKey: "cmdEnter", permissionPrompt: "agent-default" };
      if (cmd === "new_task_launch") return undefined;
      if (cmd === "todos_projects") return [{ key: "/work/app", count: todoBadgeCount }];
      return baseInvoke(cmd);
    });
    const w = await open();
    // Launch first task -> sets pendingLaunch.
    mocks.emitTauri("agents-goto", { newTask: true, project: "/work/app" });
    await vi.dynamicImportSettled();
    await flushPromises();
    await w.get("#nt-input").setValue("First task");
    await w.get(".nt-btn-launch").trigger("click");
    await flushPromises();

    // Immediately open a second New Task before the first launched session appears in agents-updated.
    mocks.emitTauri("agents-goto", { newTask: true, project: "/work/app" });
    await flushPromises();
    await w.get("#nt-input").setValue("Second draft");

    // Now the first launched session arrives in agents-updated: must NOT steal focus from the second draft!
    const nowSecs = Math.floor(Date.now() / 1000);
    mocks.emitTauri("agents-updated", [
      { kind: "claude", sessionId: target.session, title: "Local work", cwd: "/work/app", startedAt: 1, lastActivity: 2, state: "working" },
      { kind: "claude", sessionId: "s-newly-launched", title: "First task", cwd: "/work/app", startedAt: nowSecs, lastActivity: nowSecs, state: "working" },
    ]);
    await flushPromises();
    expect(w.get<HTMLTextAreaElement>("#nt-input").element.value).toBe("Second draft");

    // todos-updated refreshes todoCounts displayed in ProjectPalette.
    todoBadgeCount = 5;
    mocks.emitTauri("todos-updated", null);
    await flushPromises();
    await w.get('[data-testid="nt-change-project"]').trigger("click");
    await flushPromises();
    expect(w.get('[data-project-path="/work/app"] .ntc-todo-count').text()).toBe("5");
  });

  it("opens directly into Compose without ProjectPalette when launched from a todo with project and todo", async () => {
    const baseInvoke = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "todos_list") {
        return [{ id: "todo-42", text: "Ship unified new task", createdAtMs: 1 }];
      }
      return baseInvoke(cmd);
    });
    const previous = window.location.href;
    try {
      history.replaceState(null, "", "?newTask=1&project=%2Fwork%2Fapp&todo=todo-42");
      const w = await open();
      await vi.dynamicImportSettled();
      await flushPromises();
      expect(w.find('[data-testid="nt-project-palette"]').exists()).toBe(false);
      expect(w.get('[data-testid="nt-project-path"]').text()).toBe("/work/app");
      expect(w.get('[data-testid="nt-ctx-todo"]').text()).toContain("Ship unified new task");
      expect(w.find('[data-testid="nt-change-project"]').exists()).toBe(true);
    } finally {
      history.replaceState(null, "", previous);
    }
  });

  it("clears a pending session jump on neutral New Task open and preserves explicit paths with trailing space", async () => {
    const w = await open();
    mocks.emitTauri("agents-goto", { newTask: true, project: "/work/app " });
    await vi.dynamicImportSettled();
    await flushPromises();
    expect(w.get('[data-testid="nt-project-path"]').attributes("title")).toBe("/work/app ");
    expect(mocks.invoke).toHaveBeenCalledWith("project_key_of", { dir: "/work/app " });
    await w.get("#nt-input").setValue("Keep through pending goto");

    // A session-targeted goto arrives for a session not yet in snapshot, then a neutral New Task open arrives.
    mocks.emitTauri("agents-goto", { targetHost: "local", session: "s-late" });
    mocks.emitTauri("agents-goto", { newTask: true });
    await flushPromises();

    // When s-late finally arrives, the cleared pendingSelect must NOT destroy the preserved draft.
    mocks.emitTauri("agents-updated", [
      { kind: "claude", sessionId: target.session, title: "Local work", cwd: "/work/app", startedAt: 1, lastActivity: 2, state: "working" },
      { kind: "claude", sessionId: "s-late", title: "Late session", cwd: "/work/app", startedAt: 3, lastActivity: 4, state: "working" },
    ]);
    await flushPromises();
    expect(w.get<HTMLTextAreaElement>("#nt-input").element.value).toBe("Keep through pending goto");
  });
});
