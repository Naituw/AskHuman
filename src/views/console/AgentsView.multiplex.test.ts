import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { ConsoleHost, DesktopV7Client, DesktopV7Event, RemoteAgentView } from "../../lib/desktopV7";
import AgentsView from "../AgentsView.vue";
import InteractSlot from "./InteractSlot.vue";
import { connectDesktopV7 } from "../../lib/desktopV7";
import { listen } from "@tauri-apps/api/event";
import InterjectView from "../InterjectView.vue";
import { prepareWindow } from "../../SecondaryApp.vue";
import { i18n } from "../../i18n";
import SidebarHead from "./SidebarHead.vue";
import NewTaskForm from "../newtask/NewTaskForm.vue";

const mocks = vi.hoisted(() => {
  const listeners = new Map<string, Set<(event: { payload: unknown }) => void>>();
  let v7Handler: ((event: DesktopV7Event) => void) | null = null;
  const v7Sent: Array<Record<string, unknown>> = [];
  return {
    listeners,
    v7Sent,
    invoke: vi.fn(),
    uploadFiles: vi.fn<DesktopV7Client["uploadFiles"]>(),
    fileToDataUrl: vi.fn(),
    sendV7: vi.fn(async (op: Record<string, unknown>) => {
      v7Sent.push(op);
    }),
    emitTauri(name: string, payload: unknown) {
      for (const fn of listeners.get(name) ?? []) fn({ payload });
    },
    emitV7(event: DesktopV7Event) {
      v7Handler?.(event);
    },
    setV7Handler(fn: ((event: DesktopV7Event) => void) | null) {
      v7Handler = fn;
    },
    reset() {
      listeners.clear();
      v7Sent.length = 0;
      v7Handler = null;
      this.invoke.mockReset();
      this.uploadFiles.mockReset().mockResolvedValue([]);
      this.fileToDataUrl.mockReset();
      this.sendV7.mockClear();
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
    if (!set) mocks.listeners.set(name, set = new Set());
    set.add(handler);
    return () => { set?.delete(handler); };
  }),
}));

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: vi.fn(async () => () => {}),
  }),
}));

vi.mock("../../lib/theme", async (importOriginal) => ({
  ...await importOriginal<typeof import("../../lib/theme")>(),
  fileToDataUrl: mocks.fileToDataUrl,
}));

vi.mock("../../lib/desktopV7", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../lib/desktopV7")>();
  return {
    ...actual,
    connectDesktopV7: vi.fn(async () => ({
      send: (op: Record<string, unknown>) => mocks.sendV7(op),
      uploadFiles: mocks.uploadFiles,
      onEvent: (handler: (ev: DesktopV7Event) => void) => {
        mocks.setV7Handler(handler);
        return () => mocks.setV7Handler(null);
      },
      close: () => mocks.setV7Handler(null),
    })),
  };
});

function createTestI18n() {
  return createI18n({ legacy: false, locale: "en", fallbackLocale: "en", messages: { en } });
}

/** The scope of away and mute across Macs is an item of the filter menu, which is drawn in the body. */
async function openAwayScope(w: VueWrapper): Promise<void> {
  await w.get('[data-testid="console-filter"]').trigger("click");
  await flushPromises();
  document.body.querySelector<HTMLButtonElement>('[data-testid="cross-away-trigger"]')!.click();
  await flushPromises();
}

function sampleHosts(studioAgent: Partial<RemoteAgentView> = {}): ConsoleHost[] {
  return [
    {
      hostId: "local",
      hostName: "This Mac",
      online: true,
      receivePaused: false,
      brokerConnected: true,
      recentProjects: [],
      agents: [],
    },
    {
      hostId: "mac-a",
      hostName: "Studio Mac",
      online: true,
      receivePaused: true, // Paused for passive popups, still active in Console!
      brokerConnected: true,
      caps: { newTask: true },
      recentProjects: [],
      agents: [
        {
          key: "claude:s-same",
          kind: "claude",
          kindLabel: "Claude Code",
          sessionId: "s-same",
          title: "Studio work",
          project: { key: "/work/app", name: "app" },
          state: "working",
          startedAt: 1_700_000_000_000,
          lastActivityAt: 1_700_000_010_000,
          activeElapsedSecs: 120,
          turnSteps: 2,
          canInterject: { ok: true },
          followed: false,
          ...studioAgent,
        },
      ],
    },
    {
      hostId: "mac-b",
      hostName: "Laptop Mac",
      online: false,
      receivePaused: false,
      brokerConnected: true,
      recentProjects: [],
      agents: [
        {
          key: "codex:s-same",
          kind: "codex",
          kindLabel: "Codex",
          sessionId: "s-same",
          title: "Laptop work",
          project: { key: "/work/app", name: "app" },
          state: "working",
          startedAt: 1_700_000_000_000,
          lastActivityAt: 1_700_000_005_000,
          activeElapsedSecs: 60,
          turnSteps: 1,
          canInterject: { ok: true },
          followed: false,
        },
      ],
    },
  ];
}

describe("Mac Multiplex P5 Agents Console and Multi-Mac New Task", () => {
  const wrappers: VueWrapper[] = [];

  beforeEach(() => {
    mocks.reset();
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
      if (cmd === "new_task_skills") {
        return { skills: [{ name: "local-skill", scope: "project" }], deliveryMode: "nativeMulti", truncated: false };
      }
      if (cmd === "away_cached") return { global: null, sessions: [], escalatedWaiting: 0 };
      if (cmd === "interject_peek") return { text: "", entries: 0, attachments: [] };
      return null;
    });
  });

  afterEach(() => {
    wrappers.splice(0).forEach((w) => w.unmount());
  });

  it("matches Windows workspace, session and todo paths without splitting the project", async () => {
    const path = "F:\\工作区\\my app";
    const key = "\\\\?\\" + path;
    const invoke = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "new_task_projects" || cmd === "new_task_projects_refreshed") {
        return [key, path].map((path) => ({ path, label: "my app", pinned: false, source: "workspace" }));
      }
      if (cmd === "todos_projects") return [{ key, count: 2 }];
      return invoke(cmd);
    });
    const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();
    mocks.emitTauri("agents-updated", []);
    await flushPromises();
    expect(w.findAll(".recent-name").map((name) => name.text())).toEqual(["my app"]);
    const session = { kind: "codex", sessionId: "plain", cwd: path, startedAt: 1, lastActivity: 2, state: "idle" };
    mocks.emitTauri("agents-updated", [session]);
    await flushPromises();
    expect(w.find(".recent-name").exists()).toBe(false);
    expect(w.get(".badge-todo").text()).toContain("2");

    mocks.emitTauri("agents-updated", [{ ...session, sessionId: "extended", cwd: key }, session]);
    await flushPromises();
    expect(w.findAll(".group")).toHaveLength(1);
    expect(w.findAll(".sess")).toHaveLength(2);
    expect(w.findAll(".badge-todo")).toHaveLength(1);
    await w.findAll(".sess")[0].trigger("click");
    await flushPromises();
    expect(w.get(".ws-head-meta .ws-meta-where").text()).toBe(path);

    mocks.emitTauri("agents-updated", [
      { ...session, cwd: path + "\\src" },
      { ...session, sessionId: "neighbor", cwd: path + " copy" },
    ]);
    await flushPromises();
    expect(w.findAll(".badge-todo")).toHaveLength(1);
    expect(w.get(".badge-todo").element.closest(".group")?.textContent).toContain("src");
  });

  it.each([
    ["\\\\?\\F:\\工作区\\my app", "F:\\工作区\\my app", "my app"],
    ["D:\\work\\repo\\", "D:\\work\\repo\\", "repo"],
    ["\\\\server\\share\\src", "\\\\server\\share\\src", "src"],
    ["/work/app", "/work/app", "app"],
  ])("shows the folder name but launches with the original project path %s", async (cwd, displayPath, name) => {
    const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();
    mocks.emitTauri("agents-updated", [{
      kind: "claude", sessionId: "local-session", title: "Local work", cwd,
      startedAt: 1_700_000_000, lastActivity: 1_700_000_020, state: "idle",
    }]);
    await flushPromises();
    const group = w.get(".group");
    expect(group.get(".proj-name").text()).toBe(name);
    const detailHeader = w.get(".ws-head").element;
    await group.get(".plus-btn").trigger("click");
    await vi.dynamicImportSettled();
    await flushPromises();
    // Full-window Sheet keeps the underlying detail header intact while showing the locked target in the Sheet.
    expect(w.get(".ws-head").element).toBe(detailHeader);
    expect(w.find('[data-testid="new-task-close"]').exists()).toBe(true);
    expect(w.get(".nt-locked-project").element.firstChild?.textContent?.trim()).toBe(name);
    expect(w.get(".nt-locked-path").text()).toBe(displayPath);
    await w.get(".nt-agent").trigger("click");
    await w.get('[data-testid="nt-perm-pill"]').trigger("click");
    await w.get('[data-permission="agent-default"]').trigger("click");
    await w.get("#nt-input").setValue("Check the project");
    await flushPromises();
    await w.get(".nt-btn-launch").trigger("click");
    expect(mocks.invoke).toHaveBeenCalledWith("new_task_launch", expect.objectContaining({ workspace: cwd }));
  });

  it("keeps a failed local draft across switches and clears only the sending session after a successful retry", async () => {
    const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();
    const session = { kind: "claude", state: "working", startedAt: 1, cwd: "/work/app" };
    mocks.emitTauri("agents-updated", [
      { ...session, sessionId: "first", lastActivity: 3 },
      { ...session, sessionId: "second", lastActivity: 2 },
    ]);
    await flushPromises();
    const select = async (session: string) => {
      mocks.emitTauri("agents-goto", { session });
      await flushPromises();
    };
    const peeks = () => mocks.invoke.mock.calls.filter(([cmd]) => cmd === "interject_peek");
    const initialPeeks = peeks().length;
    const invoke = mocks.invoke.getMockImplementation()!;
    const append = vi.fn().mockRejectedValueOnce("IPC write failed");
    mocks.invoke.mockImplementation((cmd: string) => cmd === "interject_append" ? append() : invoke(cmd));
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      await w.get("textarea").setValue("check logs");
      await w.get("button.send").trigger("click");
      await flushPromises();
      expect(mocks.invoke).toHaveBeenCalledWith("interject_append", {
        sessionId: "first", text: "check logs", filePaths: [], pastedImages: [], operationId: expect.any(String),
      });
      expect(w.get('.interact [role="alert"]').text()).toBe("IPC write failed");
      await vi.advanceTimersByTimeAsync(200);
      expect(peeks()).toHaveLength(initialPeeks);

      await select("second");
      await w.get("textarea").setValue("other draft");
      await select("first");
      expect(w.get("textarea").element.value).toBe("check logs");
      expect(w.get("textarea").element.readOnly).toBe(true);
      let finish!: () => void;
      append.mockReturnValueOnce(new Promise((resolve) => { finish = () => resolve({ status: "accepted" }); }));
      await w.get("button.send").trigger("click");
      expect(w.get("textarea").element.readOnly).toBe(true);
      expect(calls("interject_append")[1]).toEqual(calls("interject_append")[0]);
      await select("second");
      expect(w.get("textarea").element.readOnly).toBe(false);
      const beforeSuccess = peeks().length;
      finish();
      await flushPromises();
      await vi.advanceTimersByTimeAsync(200);
      expect(peeks()).toHaveLength(beforeSuccess + 1);
      expect(w.get("textarea").element.value).toBe("other draft");
      await select("first");
      expect(w.get("textarea").element.value).toBe("");
      await select("second");
      expect(w.get("textarea").element.value).toBe("other draft");
      append.mockResolvedValueOnce({
        status: "accepted", delivery: { status: "nativeQueued", tier: "rexTerminal", transport: "rexTerminal" },
      });
      await w.get("button.send").trigger("click");
      await flushPromises();
      expect(w.get('.interact [role="status"]').text()).toBe("Sent via terminal.");
      expect(w.find(".ij-pending").exists()).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("catches rejected focus, force-idle and revoke commands", async () => {
    const invoke = mocks.invoke.getMockImplementation()!;
    const commands = ["focus_request", "agent_force_idle", "interject_clear"];
    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (commands.includes(cmd)) return Promise.reject(cmd);
      if (cmd === "interject_peek") return { text: "queued", entries: 1, attachments: [] };
      return invoke(cmd);
    });
    const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();
    mocks.emitTauri("agents-updated", [{
      kind: "claude", sessionId: "local", startedAt: 1, lastActivity: 2,
      state: "working", waitingRequestId: "question", pendingInterject: true,
    }]);
    await flushPromises();
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      await w.get(".ws-wait button").trigger("click");
      await w.get('[data-testid="console-more"]').trigger("click");
      document.body.querySelector<HTMLButtonElement>('[data-testid="console-mark-idle"]')!.click();
      await flushPromises();
      await w.get(".idle-confirm .primary").trigger("click");
      await w.get(".pending-revoke").trigger("click");
      await flushPromises();
      for (const cmd of commands) {
        expect(warn).toHaveBeenCalledWith(expect.any(String), cmd);
      }
    } finally {
      vi.useRealTimers();
      warn.mockRestore();
    }
  });

  const localSession = {
    kind: "claude", sessionId: "s-same", title: "Local work", cwd: "/work/app", startedAt: 1, lastActivity: 2, state: "working",
  };
  const calls = (command: string) => mocks.invoke.mock.calls.filter(([name]) => name === command);

  it("keeps the loading state through early v7 snapshots, then shows the first local session", async () => {
    const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    const checkLoading = () => {
      expect(w.find(".ws-main .ws-spinner").exists()).toBe(true);
      expect(w.find(".ws-sidebar .ws-spinner").exists()).toBe(true);
      expect(w.text()).not.toMatch(/No Agents|No sessions|Disconnected/i);
      expect(w.find('[data-testid="remote-host-offline-banner"]').exists()).toBe(false);
    };
    checkLoading();
    await flushPromises();
    checkLoading();
    mocks.emitV7({ event: "consoleState", hosts: [] });
    await flushPromises();
    checkLoading();
    mocks.emitV7({ event: "consoleState", hosts: sampleHosts().map(host => ({ ...host, brokerConnected: false })) });
    await flushPromises();
    checkLoading();
    mocks.emitTauri("agents-updated", [{ ...localSession, lastActivity: 1_700_000_020 }]);
    await flushPromises();
    expect(w.get(".ws-head-title").text()).toBe("Local work");
  });

  it("waits for the host list after an empty local snapshot without flashing an empty page", async () => {
    const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();
    mocks.emitTauri("agents-updated", []);
    await flushPromises();
    expect(w.find(".ws-main .ws-spinner").exists()).toBe(true);
    expect(w.text()).not.toMatch(/No Agents|No sessions|Disconnected/i);
    mocks.emitV7({ event: "consoleState", hosts: sampleHosts() });
    await flushPromises();
    expect(w.get(".ws-head-title").text()).toBe("Laptop work");
  });

  it("keeps a requested remote session in loading until the initial local snapshot", async () => {
    const previous = window.location.href;
    try {
      history.replaceState(null, "", "?targetHost=mac-a&session=s-same");
      const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
      wrappers.push(w);
      await flushPromises();
      const hosts = sampleHosts();
      hosts[1].online = hosts[1].brokerConnected = false;
      mocks.emitV7({ event: "consoleState", hosts });
      await flushPromises();
      expect(w.find(".ws-main .ws-spinner").exists()).toBe(true);
      expect(w.text()).not.toMatch(/No Agents|No sessions|Disconnected/i);
      expect(w.find('[data-testid="remote-host-offline-banner"]').exists()).toBe(false);
      mocks.emitV7({ event: "consoleState", hosts: sampleHosts() });
      mocks.emitTauri("agents-updated", []);
      await flushPromises();
      expect(w.get(".ws-head-title").text()).toBe("Studio work");
      expect(w.getComponent(SidebarHead).props("hostFilter")).toBe("all");
      expect(w.find('[data-testid="remote-host-offline-banner"]').exists()).toBe(false);
    } finally {
      history.replaceState(null, "", previous);
    }
  });

  it.each(["disabled", "subscribe failed"])("finishes an empty startup with v7 %s", async failure => {
    if (failure === "disabled") vi.mocked(connectDesktopV7).mockResolvedValueOnce(null);
    else mocks.sendV7.mockRejectedValueOnce(new Error("subscription failed"));
    const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();
    mocks.emitTauri("agents-updated", []);
    await flushPromises();
    expect(w.find(".ws-main .ws-spinner").exists()).toBe(false);
    expect(w.text()).toContain("No Agents tracked yet");
  });

  it("subscribes, loads sidebar extras and handles keys before init and v7 complete", async () => {
    const invoke = mocks.invoke.getMockImplementation()!;
    let finishInit!: (value: unknown) => void;
    let finishV7!: (value: DesktopV7Client | null) => void;
    mocks.invoke.mockImplementation((cmd: string) => cmd === "agents_init"
      ? new Promise(resolve => { finishInit = resolve; }) : invoke(cmd));
    vi.mocked(connectDesktopV7).mockReturnValueOnce(new Promise(resolve => { finishV7 = resolve; }));
    const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();
    for (const name of ["agents_start_subscription", "new_task_projects", "todos_projects"]) {
      expect(calls(name)).toHaveLength(1);
    }
    mocks.emitTauri("agents-updated", [localSession, { ...localSession, sessionId: "second", title: "Second", lastActivity: 1 }]);
    await flushPromises();
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown" }));
    await flushPromises();
    expect(w.get(".ws-head-title").text()).toBe("Second");
    finishInit(await invoke("agents_init"));
    finishV7(null);
    await flushPromises();
  });

  it("cleans up early and late listener registrations when another registration rejects", async () => {
    const registration = vi.mocked(listen);
    const original = registration.getMockImplementation()!;
    let finish!: (off: () => void) => void;
    const off = vi.fn();
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      registration.mockImplementation((name, handler) => {
        if (name === "agent-detail") return new Promise(resolve => { finish = resolve; });
        if (name === "away-updated") return Promise.reject(new Error("unavailable"));
        return original(name, handler);
      });
      const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
      await flushPromises();
      expect(mocks.listeners.get("agents-updated")?.size).toBe(1);
      w.unmount();
      finish(off);
      await flushPromises();
      expect(off).toHaveBeenCalledOnce();
      expect([...mocks.listeners.values()].every(handlers => !handlers.size)).toBe(true);
      expect(calls("agents_start_subscription")).toHaveLength(0);
    } finally {
      registration.mockImplementation(original);
      warn.mockRestore();
    }
  });

  it("refreshes the preview when another message joins a pending queue", async () => {
    const invoke = mocks.invoke.getMockImplementation()!;
    const messages = ["first"];
    mocks.invoke.mockImplementation(async (cmd: string) => cmd === "interject_peek"
      ? { text: messages.join(" "), entries: messages.length, attachments: [] }
      : invoke(cmd));
    const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();
    const session = { ...localSession, pendingInterject: true };
    mocks.emitTauri("agents-updated", [{ ...session, pendingInterjectCount: 1 }]);
    await flushPromises();
    expect(w.get(".pending-text").text()).toBe("first");

    mocks.invoke.mockClear();
    messages.push("second");
    mocks.emitTauri("agents-updated", [{ ...session, pendingInterjectCount: 2 }]);
    await flushPromises();
    expect(calls("interject_peek")).toHaveLength(1);
    expect(w.get(".pending-text").text()).toBe("first second");
  });

  it("refreshes a replacement at count one and discards a late peek when the queue drains", async () => {
    const invoke = mocks.invoke.getMockImplementation()!;
    let finish!: () => void;
    const peek = vi.fn()
      .mockResolvedValueOnce({ text: "first", entries: 1, attachments: [] })
      .mockResolvedValueOnce({ text: "replacement", entries: 1, attachments: [{}] })
      .mockReturnValueOnce(new Promise(resolve => {
        finish = () => resolve({ text: "late", entries: 1, attachments: [{}] });
      }));
    mocks.invoke.mockImplementation((cmd: string) => cmd === "interject_peek" ? peek() : invoke(cmd));
    const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();
    const snapshot = async (revision: number, count = 1) => {
      mocks.emitTauri("agents-updated", [{
        ...localSession, pendingInterject: count > 0, pendingInterjectCount: count, pendingInterjectRevision: revision,
      }]);
      await flushPromises();
    };
    await snapshot(1);
    expect(w.get(".pending-text").text()).toBe("first");
    await snapshot(2);
    expect(w.get(".pending-text").text()).toBe("replacement");
    expect(w.get(".pending-attachments").text()).toContain("1");
    await snapshot(3);
    await snapshot(4, 0);
    expect(peek).toHaveBeenCalledTimes(3);
    expect(w.getComponent(InteractSlot).props()).toMatchObject({
      pendingText: "", pendingCount: 0, pendingAttachmentCount: 0,
    });
    finish();
    await flushPromises();
    expect(w.find(".ij-pending").exists()).toBe(false);
  });

  it("waits for the local peek before showing a hook receipt and refreshes immediately after revoke", async () => {
    const invoke = mocks.invoke.getMockImplementation()!;
    let finish!: () => void;
    const peek = vi.fn()
      .mockReturnValueOnce(new Promise(resolve => {
        finish = () => resolve({ text: "continue", entries: 1, attachments: [] });
      }))
      .mockResolvedValueOnce({ text: "", entries: 0, attachments: [] });
    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "interject_peek") return peek();
      if (cmd === "interject_append") {
        return { status: "accepted", delivery: { status: "hookQueued", tier: "losslessHook", pending: 1 } };
      }
      return invoke(cmd);
    });
    const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();
    mocks.emitTauri("agents-updated", [localSession]);
    await flushPromises();
    await w.get("textarea").setValue("continue");
    await w.get("button.send").trigger("click");
    await flushPromises();
    expect(peek).toHaveBeenCalledTimes(1);
    expect(w.get("textarea").element.value).toBe("continue");
    finish();
    await flushPromises();
    expect(w.get('.interact [role="status"]').text()).toBe("Queued for the next hook.");
    await w.get(".ij-pending .pending-revoke").trigger("click");
    await flushPromises();
    expect(calls("interject_clear")).toHaveLength(1);
    expect(peek).toHaveBeenCalledTimes(2);
    expect(w.find(".ij-pending").exists()).toBe(false);
  });

  it("keeps unchanged records stable and issues one peek even when switching changes pending state", async () => {
    const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();
    const first = { ...localSession, currentTool: { name: "read", at: 2 } };
    const second = { ...localSession, sessionId: "b", title: "Other", pendingInterject: true, startedAt: 2, lastActivity: 1 };
    mocks.emitTauri("agents-updated", [first, second]);
    await flushPromises();
    const record = () => w.getComponent(InteractSlot).props("record");
    const original = record();
    mocks.invoke.mockClear();
    for (let i = 0; i < 5; i++) {
      mocks.emitTauri("agents-updated", structuredClone([first, second]));
      await flushPromises();
    }
    expect(record()).toBe(original);
    mocks.emitTauri("agents-updated", [{ ...second, lastActivity: 3 }, structuredClone(first)]);
    await flushPromises();
    expect(record()).toBe(original);
    expect(calls("session_title_timeline")).toHaveLength(0);
    expect(calls("interject_peek")).toHaveLength(0);
    mocks.emitTauri("agents-goto", { session: "b" });
    await flushPromises();
    expect(calls("interject_peek")).toEqual([["interject_peek", { sessionId: "b" }]]);
    expect(calls("session_title_timeline")).toHaveLength(1);
    mocks.emitTauri("agents-updated", [first, { ...second, title: "Renamed" }]);
    await flushPromises();
    expect(record().title).toBe("Renamed");
    expect(calls("session_title_timeline")).toHaveLength(2);
    for (const event of ["history-updated", "history-titles-updated"]) {
      mocks.invoke.mockClear();
      mocks.emitTauri(event, null);
      await flushPromises();
      expect(calls("session_title_timeline")).toHaveLength(1);
      expect(calls("interject_peek")).toHaveLength(0);
    }
    mocks.emitTauri("agents-updated", [first, { ...second, pendingInterject: false }]);
    await flushPromises();
    expect(calls("interject_peek")).toHaveLength(0);
  });

  it("keeps the composer and header in place while a lazy transcript loads and recovers on retry", async () => {
    const invoke = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation((cmd: string) => cmd === "console_transcript"
      ? Promise.resolve({ events: [{ type: "user", text: "Fetched" }], start: 0, total: 1, truncatedHead: false })
      : invoke(cmd));
    const load = vi.fn(() => { throw new Error("unavailable transcript chunk"); });
    vi.doMock("./TranscriptPane.vue", load);
    try {
      const w = mount(AgentsView, {
        global: { plugins: [createTestI18n()], config: { errorHandler: vi.fn() } },
      });
      wrappers.push(w);
      await flushPromises();
      mocks.emitTauri("agents-updated", [localSession]);
      await flushPromises();
      expect(load).not.toHaveBeenCalled();
      const header = w.get(".ws-head").element;
      const composer = w.get("textarea").element;
      await w.get('[data-testid="console-transcript-toggle"]').trigger("click");
      expect(w.find(".ws-main .ws-place .ws-spinner").exists()).toBe(true);
      await vi.dynamicImportSettled();
      expect(load).toHaveBeenCalledOnce();
      expect(w.get(".ws-head").element).toBe(header);
      expect(w.get("textarea").element).toBe(composer);
      vi.doUnmock("./TranscriptPane.vue");
      await w.get(".ws-place .ws-btn").trigger("click");
      await vi.dynamicImportSettled();
      expect(w.get(".tx-user-text").text()).toBe("Fetched");
      expect(w.get("textarea").element).toBe(composer);
    } finally {
      vi.doUnmock("./TranscriptPane.vue");
    }
  });

  it("does not treat retained write steps as fresh edits when the detail window advances", async () => {
    const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();
    mocks.emitTauri("agents-updated", [localSession]);
    await flushPromises();
    const now = vi.spyOn(Date, "now").mockReturnValue(5000);
    try {
      const write = { kind: "write", object: "file.ts", state: "done" };
      const read = { kind: "read", object: "other.ts", state: "done" };
      const send = async (steps: typeof write[], stepsOmitted: number) => {
        mocks.emitTauri("agent-detail", { sessionId: localSession.sessionId, steps, stepsOmitted, at: Date.now(), todos: [] });
        await flushPromises();
      };
      mocks.invoke.mockClear();
      await send([read, write], 0);
      expect(calls("console_diff_stat")).toHaveLength(1);
      now.mockReturnValue(9000);
      await send([read, write, read], 0);
      await send([write, read, read], 1);
      expect(calls("console_diff_stat")).toHaveLength(1);
      await send([read, read, write], 2);
      expect(calls("console_diff_stat")).toHaveLength(2);
    } finally {
      now.mockRestore();
    }
  });

  it.each([localSession.cwd, "/work/other"])("keeps a trailing Git refresh only within the same project when switching to %s", async cwd => {
    const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();
    mocks.emitTauri("agents-updated", [localSession, { ...localSession, cwd, sessionId: "second", lastActivity: 1 }]);
    await flushPromises();
    const send = async (revision: string) => {
      mocks.emitTauri("agent-detail", {
        sessionId: localSession.sessionId, seq: 1, at: 100, todos: [], stepsOmitted: 0,
        latestText: { id: "message", kind: "assistant", revision, truncated: false, text: "Editing" },
        steps: [{ kind: "write", object: "file.ts", state: "done" }],
      });
      await flushPromises();
    };
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    try {
      mocks.invoke.mockClear();
      await send("one");
      await vi.advanceTimersByTimeAsync(500);
      await send("two");
      await send("three");
      await vi.advanceTimersByTimeAsync(1499);
      expect(calls("console_diff_stat")).toHaveLength(1);
      await vi.advanceTimersByTimeAsync(1);
      expect(calls("console_diff_stat")).toHaveLength(2);
      await send("three");
      await vi.advanceTimersByTimeAsync(2000);
      expect(calls("console_diff_stat")).toHaveLength(2);
      await send("four");
      await send("five");
      mocks.emitTauri("agents-goto", { session: "second" });
      await flushPromises();
      expect(calls("console_diff_stat")).toHaveLength(cwd === localSession.cwd ? 3 : 4);
      await vi.advanceTimersByTimeAsync(2000);
      expect(calls("console_diff_stat")).toHaveLength(4);
      expect(calls("console_diff_stat")[3]).toEqual(["console_diff_stat", { project: cwd }]);
    } finally {
      vi.useRealTimers();
    }
  });

  it.each([true, false])("keeps a New Task draft through a host jump and snapshot (prior selection: %s)", async selected => {
    const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();
    mocks.emitTauri("agents-updated", selected ? [localSession] : []);
    if (selected) mocks.emitV7({ event: "consoleState", hosts: sampleHosts() });
    await flushPromises();
    await w.get('[data-testid="new-task-button"]').trigger("click");
    await vi.dynamicImportSettled();
    await flushPromises();
    await w.get('[data-project-path="/work/app"]').trigger("click");
    await flushPromises();
    await w.get("#nt-input").setValue("Keep this draft");
    await w.get('[data-testid="sidebar-toggle"]').trigger("click");
    const targetHost = selected ? "mac-a" : "local";
    mocks.emitTauri("agents-goto", { targetHost });
    mocks.emitTauri("agents-updated", [localSession]);
    await flushPromises();
    expect(w.find('[data-testid="sidebar-reveal"]').exists()).toBe(false);
    expect(w.getComponent(SidebarHead).props("hostFilter")).toBe("all");
    expect(w.get<HTMLTextAreaElement>("#nt-input").element.value).toBe("Keep this draft");
    await w.get('[data-testid="new-task-close"]').trigger("click");
    if (selected) expect(w.get(".ws-head-title").text()).toBe("Local work");
  });

  it("selects only a visible session on the target Mac under the idle filter", async () => {
    const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();
    mocks.emitV7({ event: "consoleState", hosts: sampleHosts() });
    mocks.emitTauri("agents-updated", [
      localSession,
      { ...localSession, sessionId: "idle", title: "Idle work", state: "idle", parentSessionId: localSession.sessionId, supervisorSessionId: localSession.sessionId },
    ]);
    await w.get('[data-testid="console-filter"]').trigger("click");
    document.querySelector<HTMLButtonElement>('[data-filter="idle"]')!.click();
    mocks.emitTauri("agents-goto", { targetHost: "local" });
    await flushPromises();
    expect(w.getComponent(SidebarHead).props("hostFilter")).toBe("all");
    expect(w.get(".sess.selected").text()).toContain("Idle work");
    expect(w.get(".ws-head-title").text()).toBe("Idle work");
  });

  it("reveals the sidebar and selects within the host for host-only agents-goto", async () => {
    const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();
    mocks.emitTauri("agents-updated", [localSession]);
    mocks.emitV7({ event: "consoleState", hosts: sampleHosts() });
    mocks.emitTauri("agents-goto", { targetHost: "local", session: "s-same" });
    await flushPromises();
    expect(w.getComponent(SidebarHead).props("hostFilter")).toBe("all");
    expect(w.findAll(".sess")).toHaveLength(3);

    await w.get('[data-testid="sidebar-toggle"]').trigger("click");
    expect(w.find('[data-testid="sidebar-reveal"]').exists()).toBe(true);
    mocks.emitTauri("agents-goto", { targetHost: "mac-a" });
    await flushPromises();
    expect(w.find('[data-testid="sidebar-reveal"]').exists()).toBe(false);
    expect(w.getComponent(SidebarHead).props("hostFilter")).toBe("all");
    expect(w.findAll(".sess")).toHaveLength(3);
    expect(w.get(".sess.selected.located").text()).toContain("Studio work");
    expect(w.get(".ws-head-title").text()).toBe("Studio work");

    mocks.emitTauri("agents-goto", { targetHost: "local" });
    await flushPromises();
    expect(w.getComponent(SidebarHead).props("hostFilter")).toBe("all");
    expect(w.findAll(".sess")).toHaveLength(3);
    expect(w.get(".sess.selected").text()).toContain("Local work");
    expect(w.get(".ws-head-title").text()).toBe("Local work");

    const hosts = sampleHosts();
    hosts[1].agents = [];
    mocks.emitV7({ event: "consoleState", hosts });
    mocks.emitTauri("agents-goto", { targetHost: "mac-a" });
    await flushPromises();
    expect(w.getComponent(SidebarHead).props("hostFilter")).toBe("all");
    expect(w.find(".ws-head-title").exists()).toBe(false);
    expect(w.findAll(".sess")).toHaveLength(2);

    // Subsequent refreshes while mac-a stays empty must not fall back to another device.
    mocks.emitTauri("agents-updated", [localSession]);
    mocks.emitV7({ event: "consoleState", hosts });
    await flushPromises();
    expect(w.find(".ws-head-title").exists()).toBe(false);

    // Once a session appears on mac-a, the pending host jump selects and locates it.
    mocks.emitV7({ event: "consoleState", hosts: sampleHosts() });
    await flushPromises();
    expect(w.get(".ws-head-title").text()).toBe("Studio work");
    expect(w.get(".sess.selected.located").text()).toContain("Studio work");
  });

  it("does not fall back to remote sessions when opening an empty local host target", async () => {
    const previous = window.location.href;
    try {
      history.replaceState(null, "", "?targetHost=local");
      const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
      wrappers.push(w);
      await flushPromises();
      mocks.emitTauri("agents-updated", []);
      mocks.emitV7({ event: "consoleState", hosts: sampleHosts() });
      await flushPromises();
      expect(w.getComponent(SidebarHead).props("hostFilter")).toBe("all");
      expect(w.find(".ws-head-title").exists()).toBe(false);
      expect(w.findAll(".sess")).toHaveLength(2);
    } finally {
      history.replaceState(null, "", previous);
    }
  });

  it.each(["disabled", "subscribe failed"] as const)(
    "clears a prior local selection when v7 %s during a pending remote host-only jump",
    async (failure) => {
      let finishV7!: (value: DesktopV7Client | null) => void;
      let rejectSubscribe!: (reason: Error) => void;
      if (failure === "disabled") {
        vi.mocked(connectDesktopV7).mockReturnValueOnce(new Promise(resolve => { finishV7 = resolve; }));
      } else {
        mocks.sendV7.mockImplementationOnce(() => new Promise((_, reject) => { rejectSubscribe = reject; }));
      }
      const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
      wrappers.push(w);
      await flushPromises();
      mocks.emitTauri("agents-updated", [localSession]);
      await flushPromises();
      expect(w.get(".ws-head-title").text()).toBe("Local work");

      // Trigger a remote host-only jump before hosts settle; loading spinner appears.
      mocks.emitTauri("agents-goto", { targetHost: "mac-a" });
      await flushPromises();
      expect(w.find(".ws-main .ws-spinner").exists()).toBe(true);

      // v7 fails or schedules reconnect -> hosts settle, clearing the stale local selection.
      if (failure === "disabled") finishV7(null);
      else rejectSubscribe(new Error("subscription failed"));
      await flushPromises();
      expect(w.find(".ws-main .ws-spinner").exists()).toBe(false);
      expect(w.getComponent(SidebarHead).props("hostFilter")).toBe("all");
      expect(w.find(".ws-head-title").exists()).toBe(false);
    },
  );

  it.each([
    ["?targetHost=local", "local", "Local work"],
    ["?targetHost=local&session=s-same", "local", "Local work"],
    ["?targetHost=mac-a", "mac-a", "Studio work"],
    ["?targetHost=mac-a&session=s-same", "mac-a", "Studio work"],
  ])(
    "waits for the targeted snapshot on opening %s", async (search, target, title) => {
      const previous = window.location.href;
      try {
        history.replaceState(null, "", search);
        const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
        wrappers.push(w);
        await flushPromises();
        expect(w.getComponent(SidebarHead).props("hostFilter")).toBe("all");
        const local = () => mocks.emitTauri("agents-updated", [localSession]);
        const remote = () => mocks.emitV7({ event: "consoleState", hosts: sampleHosts() });
        const [first, second] = target === "mac-a" ? [local, remote] : [remote, local];
        first();
        await flushPromises();
        expect(w.find(".ws-head-title").exists()).toBe(false);
        expect(w.find(".ws-main .ws-spinner").exists()).toBe(true);
        second();
        await flushPromises();
        expect(w.get(".ws-head-title").text()).toBe(title);
        expect(w.getComponent(SidebarHead).props("hostFilter")).toBe("all");
        expect(w.findAll(".sess")).toHaveLength(3);
      } finally {
        history.replaceState(null, "", previous);
      }
    },
  );

  it("renders All Macs view, isolates identical sessionIds, keeps paused Mac active, keeps offline Mac read-only, gates Watch generations, and reports mixed cross-Mac Away", async () => {
    const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();

    // Local session with the exact same sessionId "s-same" and cwd "/work/app".
    mocks.emitTauri("agents-updated", [{
      kind: "claude",
      sessionId: "s-same",
      title: "Local work",
      cwd: "/work/app",
      startedAt: 1_700_000_000,
      lastActivity: 1_700_000_020,
      state: "working",
    }]);
    mocks.emitV7({ event: "consoleState", hosts: sampleHosts() });
    await flushPromises();

    // The filter menu has the states, then All Macs + This Mac + Studio Mac (paused) + Laptop Mac (offline); it is drawn in the body.
    await w.get('[data-testid="console-filter"]').trigger("click");
    await flushPromises();
    const macTab = (id: string) => document.body.querySelector<HTMLElement>(`[data-host-tab="${id}"]`);
    expect(macTab("all")).not.toBeNull();
    expect(macTab("mac-a")!.getAttribute("data-host-status")).toBe("paused");
    expect(macTab("mac-b")!.getAttribute("data-host-status")).toBe("offline");
    document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    await flushPromises();
    expect(macTab("all")).toBeNull();
    // All 3 sessions with identical sessionId "s-same" render as 3 distinct rows!
    const rows = w.findAll(".sess");
    expect(rows).toHaveLength(3);

    // Click Studio Mac (paused but online) session -> sends consoleFocus with generation.
    const studioRow = rows.find((r) => r.text().includes("Studio work"))!;
    await studioRow.trigger("click");
    await flushPromises();

    expect(w.find('[data-testid="console-detail-mac"]').text()).toBe("Studio Mac");
    // DiffBar must NOT be mounted for remote Mac sessions.
    expect(w.findComponent({ name: "DiffBar" }).exists()).toBe(false);
    const focusCall = mocks.v7Sent.find((op) => op.op === "consoleFocus" && op.targetHost === "mac-a" && op.agentKey === "claude:s-same");
    expect(focusCall).toBeDefined();
    const gen1 = focusCall!.generation as number;

    // Stale generation frame is ignored; matching generation frame renders.
    mocks.emitV7({
      event: "consoleDetail",
      hostId: "mac-a",
      agentKey: "claude:s-same",
      generation: gen1 + 99,
      closed: false,
      frame: { sessionId: "s-same", summary: "STALE FRAME", steps: [] },
    });
    await flushPromises();
    expect(w.text()).not.toContain("STALE FRAME");

    // Remote interject waits for ACK before clearing draft!
    const textarea = w.get("textarea.composer-input");
    await textarea.setValue("check logs");
    await w.get("button.send").trigger("click");
    await flushPromises();
    const ijCall = mocks.v7Sent.find((op) => op.op === "consoleInterject" && op.targetHost === "mac-a" && (op.operation as { kind: string }).kind === "send");
    expect(ijCall).toBeDefined();
    // Before ACK, draft is STILL preserved!
    expect((textarea.element as HTMLTextAreaElement).value).toBe("check logs");
    mocks.emitV7({
      event: "interjectResult",
      hostId: "mac-a",
      opId: ijCall!.opId as string,
      body: { status: "queued" },
    });
    await flushPromises();
    expect((textarea.element as HTMLTextAreaElement).value).toBe("");

    // Click Laptop Mac (offline) session -> read-only banner shown, Send disabled.
    const laptopRow = w.findAll(".sess").find((r) => r.text().includes("Laptop work"))!;
    await laptopRow.trigger("click");
    await flushPromises();
    expect(w.find('[data-testid="remote-host-offline-banner"]').exists()).toBe(true);
    expect(w.find('[data-testid="remote-offline-hint"]').exists()).toBe(true);
    expect((w.get("button.send").element as HTMLButtonElement).disabled).toBe(true);

    // Cross-Mac Away reports mixed online/offline status explicitly.
    await openAwayScope(w);
    await w.get('[data-testid="cross-away-scope"]').setValue("allOnline");
    await w.get('[data-away-action="mute"]').trigger("click");
    const awayCall = mocks.v7Sent.find((op) => op.op === "targetAway");
    expect(awayCall).toBeDefined();
    mocks.emitV7({
      event: "targetAwayResult",
      opId: awayCall!.opId as string,
      resultsByHost: {
        local: { status: "applied", state: { global: null, sessions: [], escalatedWaiting: 0 } },
        "mac-a": { status: "applied", state: {} },
        "mac-b": { status: "offline" },
      },
    });
    await flushPromises();
    const note = w.get('[data-testid="cross-away-note"]').text();
    expect(note).toContain("Studio Mac");
    expect(note).toContain("Laptop Mac");
  });

  it("reopens live watch for a selected remote session after it revives from ended", async () => {
    const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();
    mocks.emitTauri("agents-updated", []);
    mocks.emitV7({
      event: "consoleState",
      hosts: sampleHosts({ state: "ended", canInterject: { ok: true } }),
    });
    await flushPromises();

    const studioRow = w.findAll(".sess").find((r) => r.text().includes("Studio work"))!;
    await studioRow.trigger("click");
    await flushPromises();
    const focusCalls = () => mocks.v7Sent.filter(
      (op) => op.op === "consoleFocus" && op.targetHost === "mac-a" && op.agentKey === "claude:s-same",
    );
    const beforeRevive = focusCalls().length;
    expect(beforeRevive).toBeGreaterThanOrEqual(1);
    const gen1 = focusCalls()[beforeRevive - 1].generation as number;

    // Gateway closes live watch while the remote session is ended.
    mocks.emitV7({
      event: "consoleDetail",
      hostId: "mac-a",
      agentKey: "claude:s-same",
      generation: gen1,
      closed: true,
      frame: {},
    });
    // Staying ended must not churn consoleFocus.
    mocks.emitV7({
      event: "consoleState",
      hosts: sampleHosts({ state: "ended", canInterject: { ok: true } }),
    });
    await flushPromises();
    expect(focusCalls()).toHaveLength(beforeRevive);

    // Waking the ended session transitions it to working and must automatically reopen live watch.
    mocks.emitV7({
      event: "consoleState",
      hosts: sampleHosts({ state: "working", canInterject: { ok: true } }),
    });
    await flushPromises();
    expect(focusCalls()).toHaveLength(beforeRevive + 1);
    const gen2 = focusCalls()[beforeRevive].generation as number;
    expect(gen2).toBeGreaterThan(gen1);

    mocks.emitV7({
      event: "consoleDetail",
      hostId: "mac-a",
      agentKey: "claude:s-same",
      generation: gen2,
      closed: false,
      frame: { sessionId: "s-same", text: "RESUMED LIVE", steps: [], stepsOmitted: 0, todos: [] },
    });
    await flushPromises();
    expect(w.text()).toContain("RESUMED LIVE");
  });

  describe("remote messages with attachments", () => {
    const image = { filename: "note.png", mediaType: "image/png", data: "data:image/png;base64,AA==" };

    async function paste(w: VueWrapper, data = image.data) {
      mocks.fileToDataUrl.mockResolvedValueOnce(data);
      const file = new File(["image"], image.filename, { type: image.mediaType });
      await w.get("textarea").trigger("paste", {
        clipboardData: { items: [{ kind: "file", type: file.type, getAsFile: () => file }] },
      });
      await flushPromises();
    }

    async function consoleComposer(kind = "codex", state = "idle") {
      const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
      wrappers.push(w);
      await flushPromises();
      mocks.emitTauri("agents-updated", []);
      const hosts = sampleHosts({ key: `${kind}:s-same`, kind, kindLabel: kind, state, canInterject: { ok: true } });
      mocks.emitV7({ event: "consoleState", hosts });
      mocks.emitTauri("agents-goto", { session: "s-same", targetHost: "mac-a" });
      await flushPromises();
      return w;
    }

    async function interjectComposer() {
      const url = window.location.href;
      window.history.replaceState(null, "", "?targetHost=mac-a&session=s-same&kind=codex");
      const w = mount(InterjectView, { global: { plugins: [createTestI18n()] } });
      window.history.replaceState(null, "", url);
      wrappers.push(w);
      await flushPromises();
      const query = mocks.v7Sent.find((op) => op.op === "consoleInterject")!;
      expect(query.operation).toEqual({ kind: "query", editable: true });
      mocks.emitV7({ event: "interjectResult", hostId: "mac-a", opId: query.opId as string, body: { pending: 0 } });
      await flushPromises();
      return w;
    }

    async function send(w: VueWrapper, selector = "button.send") {
      const before = mocks.v7Sent.length;
      await w.get(selector).trigger("click");
      await flushPromises();
      const op = mocks.v7Sent.slice(before).find((op) => op.op === "consoleInterject");
      expect(op).toMatchObject({ targetHost: "mac-a", opId: expect.any(String), operation: { kind: "send" } });
      return op as { opId: string; agentKey: string; operation: unknown };
    }

    beforeEach(() => {
      mocks.uploadFiles.mockResolvedValueOnce(["upload-1"]).mockResolvedValueOnce(["upload-2"]);
    });

    for (const kind of ["antigravity", "codex", "cursor"]) {
      it.each(["idle", "ended"])(`sends an attachment to a remote %s ${kind} session`, async (state) => {
        const w = await consoleComposer(kind, state);
        await w.get("textarea").setValue("check logs");
        await paste(w);
        const op = await send(w);
        const agentKey = `${kind}:s-same`;
        expect(mocks.uploadFiles).toHaveBeenCalledWith("mac-a", { agentKey }, [], [image]);
        expect(op.agentKey).toBe(agentKey);
        expect(op.operation).toEqual({ kind: "send", text: "check logs", files: ["upload-1"] });
        mocks.emitV7({ event: "interjectResult", hostId: "mac-a", opId: op.opId, body: { status: "delivered" } });
        await flushPromises();
        expect(w.get("textarea").element.value).toBe("");
        expect(w.find(".thumb").exists()).toBe(false);
      });
    }

    it("keeps the composer editable if the upload fails before dispatch", async () => {
      const w = await consoleComposer();
      await paste(w);
      mocks.uploadFiles.mockReset().mockRejectedValueOnce(new Error("Upload failed"));
      await w.get("button.send").trigger("click");
      await flushPromises();
      expect(w.get('[role="alert"]').text()).toContain("Upload failed");
      expect(w.get("textarea").element.readOnly).toBe(false);
      expect(w.get("button.send").attributes("disabled")).toBeUndefined();
      expect(w.find(".thumb").exists()).toBe(true);
    });

    it.each(["Agents", "Interject"])("reuses the same upload and operation after the %s acknowledgement timer expires", async (view) => {
      const w = view === "Agents" ? await consoleComposer() : await interjectComposer();
      const button = view === "Agents" ? "button.send" : ".ij-footer .btn-primary";
      await paste(w);
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      try {
        const first = await send(w, button);
        await vi.advanceTimersByTimeAsync(15_000);
        expect(w.get('[role="alert"]').text()).toContain("timed out");
        expect(await send(w, button)).toEqual(first);
        expect(mocks.uploadFiles).toHaveBeenCalledTimes(1);
        if (view === "Agents") {
          await reply(first.opId, { status: "delivered", pending: 0 });
          expect(w.get("textarea").element.readOnly).toBe(false);
          expect(w.find(".composer-stack .pending-revoke").exists()).toBe(false);
        }
      } finally {
        vi.useRealTimers();
      }
    });

    it.each(["Agents", "Interject"])("reuses the operation after a daemon timeout in %s until the pasted image changes", async (view) => {
      const w = view === "Agents" ? await consoleComposer() : await interjectComposer();
      const button = view === "Agents" ? "button.send" : ".ij-footer .btn-primary";
      await w.get("textarea").setValue("check logs");
      await paste(w);
      const first = await send(w, button);
      const timeout = { event: "operationError", hostId: "mac-a", opId: first.opId, error: "timeout" } as const;
      mocks.emitV7(timeout);
      await flushPromises();
      expect(await send(w, button)).toEqual(first);
      expect(mocks.uploadFiles).toHaveBeenCalledTimes(1);
      mocks.emitV7(timeout);
      await flushPromises();
      await w.get(".thumb .remove").trigger("click");
      const replacement = { ...image, data: "data:image/png;base64,AQ==" };
      await paste(w, replacement.data);
      const next = await send(w, button);
      expect(mocks.uploadFiles).toHaveBeenNthCalledWith(2, "mac-a", { agentKey: first.agentKey }, [], [replacement]);
      expect(next.opId).not.toBe(first.opId);
      expect(next.operation).toEqual({ kind: "send", text: "check logs", files: ["upload-2"] });
    });

    it("keeps a timed-out console operation ID across a subsequent offline admission error", async () => {
      const w = await consoleComposer();
      await w.get("textarea").setValue("check logs");
      await paste(w);
      const first = await send(w);
      mocks.emitV7({ event: "operationError", hostId: "mac-a", opId: first.opId, error: "timeout" });
      await flushPromises();
      const second = await send(w);
      expect(second.opId).toBe(first.opId);
      mocks.emitV7({ event: "operationError", hostId: "mac-a", opId: first.opId, error: "host offline" });
      await flushPromises();
      const third = await send(w);
      expect(third.opId).toBe(first.opId);
      expect(mocks.uploadFiles).toHaveBeenCalledTimes(1);
    });

    function interjectOps(kind: string) {
      return mocks.v7Sent.filter(op => op.op === "consoleInterject" && (op.operation as { kind: string }).kind === kind);
    }

    async function reply(opId: string, body: Record<string, unknown>) {
      mocks.emitV7({ event: "interjectResult", hostId: "mac-a", opId, body });
      await flushPromises();
    }

    async function queuedConsole() {
      const w = await consoleComposer("claude", "working");
      mocks.emitV7({ event: "consoleState", hosts: sampleHosts({ pendingInterject: 1 }) });
      await flushPromises();
      const queries = interjectOps("query");
      expect(queries).toHaveLength(1);
      await reply(queries[0].opId as string, { pending: 1, text: "queued earlier", items: [{ attachments: 2 }] });
      expect(w.get(".ij-pending .pending-revoke").attributes("disabled")).toBeUndefined();
      return w;
    }

    it("uses the matching clear reply for the remote preview without a delayed query", async () => {
      const w = await queuedConsole();
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      try {
        await w.get(".ij-pending .pending-revoke").trigger("click");
        const clear = interjectOps("clear")[0];
        expect(clear).toMatchObject({ targetHost: "mac-a", agentKey: "claude:s-same" });
        await reply("unrelated", { pending: 0 });
        await vi.advanceTimersByTimeAsync(200);
        expect(w.get(".pending-text").text()).toBe("queued earlier");
        expect(w.get(".pending-attachments").text()).toContain("2");
        expect(interjectOps("query")).toHaveLength(1);
        await reply(clear.opId as string, { pending: 1, text: "new arrival" });
        expect(w.get(".pending-text").text()).toBe("new arrival");
        expect(w.find(".pending-attachments").exists()).toBe(false);
        await w.get(".ij-pending .pending-revoke").trigger("click");
        await reply(interjectOps("clear")[1].opId as string, { pending: 0 });
        expect(w.find(".ij-pending").exists()).toBe(false);
        await vi.advanceTimersByTimeAsync(200);
        expect(interjectOps("query")).toHaveLength(1);
      } finally {
        vi.useRealTimers();
      }
    });

    it("ignores the remote clear reply after selection changes", async () => {
      const w = await queuedConsole();
      await w.get(".ij-pending .pending-revoke").trigger("click");
      const clear = interjectOps("clear")[0];
      mocks.emitTauri("agents-updated", [localSession]);
      mocks.emitTauri("agents-goto", { session: localSession.sessionId });
      await flushPromises();
      expect(w.get(".ws-head-title").text()).toBe("Local work");
      await reply(clear.opId as string, { pending: 1, text: "remote only" });
      expect(w.find(".ij-pending").exists()).toBe(false);
    });

    it("keeps the preview after a clear times out and ignores its late reply", async () => {
      const w = await queuedConsole();
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      try {
        await w.get(".ij-pending .pending-revoke").trigger("click");
        await vi.advanceTimersByTimeAsync(10_000);
        await reply(interjectOps("clear")[0].opId as string, { pending: 0 });
        expect(w.get(".pending-text").text()).toBe("queued earlier");
        expect(interjectOps("query")).toHaveLength(1);
      } finally {
        vi.useRealTimers();
      }
    });

    it("refreshes on a queued send and clears immediately on a zero acknowledgement despite an older query", async () => {
      const w = await queuedConsole();
      await w.get("textarea").setValue("first");
      await reply((await send(w)).opId, { status: "queued", pending: 2 });
      expect(interjectOps("query")).toHaveLength(2);
      await w.get("textarea").setValue("second");
      await reply((await send(w)).opId, { status: "delivered", pending: 0 });
      expect(w.find(".ij-pending").exists()).toBe(false);
      expect(interjectOps("query")).toHaveLength(2);
      await reply(interjectOps("query")[1].opId as string, { pending: 2, text: "stale" });
      expect(w.find(".ij-pending").exists()).toBe(false);
    });

    it("locks the draft on acknowledgement timeout and releases Revoke after review", async () => {
      const w = await queuedConsole();
      const input = w.get("textarea");
      await input.setValue("check logs");
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      try {
        const first = await send(w);
        await vi.advanceTimersByTimeAsync(15_000);
        expect(w.get('[role="alert"]').text()).toContain("Interject acknowledgement timed out");
        expect(input.element.readOnly).toBe(true);
        expect(w.get(".ij-pending .pending-revoke").attributes("disabled")).toBeDefined();
        const review = w.get(".composer-stack .pending-revoke");
        expect(review.text()).toBe(en.desktop.checked);
        await review.trigger("click");
        expect(input.element.readOnly).toBe(false);
        expect(input.element.value).toBe("check logs");
        expect(w.get(".ij-pending .pending-revoke").attributes("disabled")).toBeUndefined();
        const next = await send(w);
        expect(next.opId).not.toBe(first.opId);
        await reply(next.opId, { status: "delivered", pending: 0 });
      } finally {
        vi.useRealTimers();
      }
    });

    it("keeps review and idempotent retry available if retrying a timed-out send hits an offline error", async () => {
      const w = await queuedConsole();
      const input = w.get("textarea");
      await input.setValue("check logs");
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      try {
        const first = await send(w);
        await vi.advanceTimersByTimeAsync(15_000);
        const retry = await send(w);
        expect(retry.opId).toBe(first.opId);
        mocks.emitV7({ event: "operationError", hostId: "mac-a", opId: first.opId, error: "host offline" });
        await flushPromises();
        expect(input.element.readOnly).toBe(true);
        expect(w.find(".composer-stack .pending-revoke").exists()).toBe(true);
        expect(w.get(".ij-pending .pending-revoke").attributes("disabled")).toBeDefined();
        const third = await send(w);
        expect(third.opId).toBe(first.opId);
        await reply(third.opId, { status: "delivered", pending: 0 });
        expect(input.element.readOnly).toBe(false);
        expect(w.find(".composer-stack .pending-revoke").exists()).toBe(false);
      } finally {
        vi.useRealTimers();
      }
    });

    it.each([false, true])("keeps a rejected IPC send under review only on retry (cached=%s)", async cached => {
      const w = await queuedConsole();
      await w.get("textarea").setValue("check logs");
      if (cached) {
        const first = await send(w);
        mocks.emitV7({ event: "operationError", hostId: "mac-a", opId: first.opId, error: "timeout" });
        await flushPromises();
      }
      mocks.sendV7.mockRejectedValueOnce(new Error("IPC write failed"));
      await w.get("button.send").trigger("click");
      await flushPromises();
      expect(w.get('[role="alert"]').text()).toContain("IPC write failed");
      expect(w.get("textarea").element.readOnly).toBe(cached);
      expect(w.find(".composer-stack .pending-revoke").exists()).toBe(cached);
      const revoke = w.get(".ij-pending .pending-revoke");
      expect((revoke.element as HTMLButtonElement).disabled).toBe(cached);
      if (cached) {
        await w.get(".composer-stack .pending-revoke").trigger("click");
        expect(revoke.attributes("disabled")).toBeUndefined();
      }
    });

    it("blocks pending queue withdrawal while a timed-out remote send retains its operation ID", async () => {
      const w = await queuedConsole();
      await w.get("textarea").setValue("check logs");
      const first = await send(w);
      mocks.emitV7({ event: "operationError", hostId: "mac-a", opId: first.opId, error: "timeout" });
      await flushPromises();
      expect(w.get(".ij-pending .pending-revoke").attributes("disabled")).toBeDefined();

      const beforeClick = mocks.v7Sent.length;
      await w.get(".ij-pending .pending-revoke").trigger("click");
      await flushPromises();
      expect(
        mocks.v7Sent
          .slice(beforeClick)
          .some((op) => op.op === "consoleInterject" && (op.operation as { kind: string }).kind === "clear"),
      ).toBe(false);

      const retried = await send(w);
      expect(retried.opId).toBe(first.opId);
      mocks.emitV7({ event: "interjectResult", hostId: "mac-a", opId: retried.opId, body: { status: "queued" } });
      await flushPromises();
      expect(w.get(".ij-pending .pending-revoke").attributes("disabled")).toBeUndefined();
    });

    it.each(["local", "remote"])("restores %s terminalLeftover review when returning to the session", async (source) => {
      const w = await consoleComposer();
      mocks.emitTauri("agents-updated", [
        { kind: "claude", sessionId: "first", state: "working", startedAt: 1, lastActivity: 2, cwd: "/work/app" },
      ]);
      const select = async (local: boolean) => {
        mocks.emitTauri("agents-goto", local ? { session: "first" } : { session: "s-same", targetHost: "mac-a" });
        await flushPromises();
      };
      const local = source === "local";
      await select(local);
      await w.get("textarea").setValue("keep this");
      if (local) {
        const invoke = mocks.invoke.getMockImplementation()!;
        mocks.invoke.mockImplementation(async (cmd: string) => cmd === "interject_append"
          ? { status: "unknown", reason: "terminalLeftover", message: "Check terminal" } : invoke(cmd));
        await w.get("button.send").trigger("click");
      } else {
        await paste(w);
        const { opId } = await send(w);
        mocks.emitV7({ event: "interjectResult", hostId: "mac-a", opId, body: { status: "unknown", reason: "terminalLeftover" } });
      }
      await flushPromises();
      const alert = w.get('.interact [role="alert"]').text();
      expect(alert).toContain(local ? "Check terminal" : "terminalLeftover");
      await select(!local);
      expect(w.get("textarea").element.readOnly).toBe(false);
      expect(w.get("textarea").element.value).toBe("");
      await select(local);
      expect(w.get("textarea").element.value).toBe("keep this");
      expect(w.get("textarea").element.readOnly).toBe(true);
      expect(w.get("button.send").attributes("disabled")).toBeDefined();
      expect(w.get('.interact [role="alert"]').text()).toBe(alert);
      if (!local) expect(w.find(".thumb").exists()).toBe(true);
      await w.get(".composer-stack .pending-revoke").trigger("click");
      expect(w.get("button.send").attributes("disabled")).toBeUndefined();
    });

    it.each(["controlUnknown", "desktopUnknown", "interrupted", "conflict", "terminalLeftover"])(
      "retains the %s operation ID until review",
      async (reason) => {
        const w = await consoleComposer();
        await paste(w);
        const first = await send(w);
        const target = { hostId: "mac-a", opId: first.opId };
        mocks.emitV7({ ...target, event: "interjectResult", body: { status: "rejected", reason } });
        await flushPromises();
        expect(w.get("button.send").attributes("disabled")).toBeDefined();
        // Exercise the parent callback independently of the locked composer.
        const retry = w.getComponent(InteractSlot).props("remoteSend")!("", [], [image]);
        await flushPromises();
        expect(mocks.v7Sent[mocks.v7Sent.length - 1]).toEqual(first);
        mocks.emitV7({ ...target, event: "operationError", error: reason });
        expect(await retry).toMatchObject({ unresolved: true });
        await w.get(".composer-stack .pending-revoke").trigger("click");
        const next = await send(w);
        expect(next.opId).not.toBe(first.opId);
        expect(next.operation).toEqual({ kind: "send", text: "", files: ["upload-2"] });
        expect(mocks.uploadFiles).toHaveBeenCalledTimes(2);
      },
    );
  });

  it("shows a local Interject submission error and leaves the draft editable", async () => {
    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "interject_init") return { theme: "light", lang: "en", text: "", entries: 0, attachments: [] };
      if (cmd === "interject_append") return { status: "rejected", message: "Missing attachment" };
    });
    const w = mount(InterjectView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();
    await w.get("textarea").setValue("check logs");
    await w.get(".ij-footer .btn-primary").trigger("click");
    await flushPromises();
    expect(w.get('[role="alert"]').text()).toBe("Missing attachment");
    expect(w.get("textarea").element.disabled).toBe(false);
    expect(w.get("textarea").element.value).toBe("check logs");

    await w.get(".ij-footer .btn:not(.btn-primary)").trigger("click");
    await flushPromises();
    expect(calls("interject_cancel")).toHaveLength(1);
    expect(calls("interject_append")).toHaveLength(1);
    expect(calls("interject_submit")).toHaveLength(0);
    expect(calls("interject_clear")).toHaveLength(0);
  });

  it("preserves startup live settings across remote Interject mount and query completion", async () => {
    const url = window.location.href;
    const queryStr = "?view=interject&targetHost=mac-a&session=s-same&kind=codex&theme=dark";
    document.documentElement.classList.remove("theme-light", "theme-dark");
    prepareWindow("interject", new URLSearchParams(queryStr));
    expect(document.documentElement.classList.contains("theme-dark")).toBe(true);

    // A live theme switch arriving before InterjectView finishes loading must not be overwritten on mount.
    mocks.emitTauri("settings-updated", { theme: "light" });
    expect(document.documentElement.classList.contains("theme-light")).toBe(true);

    window.history.replaceState(null, "", queryStr);
    const w = mount(InterjectView, { global: { plugins: [createTestI18n()] } });
    window.history.replaceState(null, "", url);
    wrappers.push(w);
    await flushPromises();
    expect(document.documentElement.classList.contains("theme-light")).toBe(true);
    expect(document.documentElement.classList.contains("theme-dark")).toBe(false);

    const query = mocks.v7Sent.find((op) => op.op === "consoleInterject")!;
    mocks.emitV7({ event: "interjectResult", hostId: "mac-a", opId: query.opId as string, body: { pending: 0 } });
    await flushPromises();
    expect(document.documentElement.classList.contains("theme-light")).toBe(true);
    expect(document.documentElement.classList.contains("theme-dark")).toBe(false);
    document.documentElement.classList.remove("theme-light", "theme-dark");
  });

  it("does not let a late local interject_init overwrite live theme or language updates", async () => {
    let resolveInit!: (value: { theme: "dark"; lang: "zh"; text: string; entries: number; attachments: [] }) => void;
    const initPromise = new Promise<{ theme: "dark"; lang: "zh"; text: string; entries: number; attachments: [] }>((resolve) => {
      resolveInit = resolve;
    });
    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "interject_init") return initPromise;
    });

    document.documentElement.classList.remove("theme-light", "theme-dark");
    prepareWindow("interject", new URLSearchParams("view=interject&session=s-local&theme=dark"));
    const w = mount(InterjectView, { global: { plugins: [i18n] } });
    wrappers.push(w);
    await flushPromises();

    mocks.emitTauri("settings-updated", { theme: "light", language: "en" });
    await flushPromises();
    expect(document.documentElement.classList.contains("theme-light")).toBe(true);
    expect(i18n.global.locale.value).toBe("en");
    expect(document.documentElement.lang).toBe("en");

    resolveInit({ theme: "dark", lang: "zh", text: "draft", entries: 1, attachments: [] });
    await flushPromises();
    expect(document.documentElement.classList.contains("theme-light")).toBe(true);
    expect(document.documentElement.classList.contains("theme-dark")).toBe(false);
    expect(i18n.global.locale.value).toBe("en");
    expect(document.documentElement.lang).toBe("en");
    expect(w.get("textarea").element.value).toBe("draft");
    document.documentElement.classList.remove("theme-light", "theme-dark");
  });

  describe("away banner for other Macs", () => {
    const awayFor = (minutes: number) => ({
      rev: 1,
      global: { sinceMs: Date.now() - minutes * 60_000 - 5_000, replies: 0 },
      sessions: [],
      escalatedWaiting: 0,
    });

    async function openWithAwayMacs() {
      const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
      wrappers.push(w);
      await flushPromises();
      mocks.emitTauri("agents-updated", [{
        kind: "claude",
        sessionId: "s-local",
        title: "Local work",
        cwd: "/work/app",
        startedAt: 1_700_000_000,
        lastActivity: 1_700_000_020,
        state: "working",
      }]);
      const hosts = sampleHosts();
      hosts[1].away = awayFor(90); // Studio Mac, online
      hosts[2].away = awayFor(30); // Laptop Mac, offline
      mocks.emitV7({ event: "consoleState", hosts });
      await flushPromises();
      return { w, hosts };
    }

    it("stays up for Macs that are away while this one is not, and ends them with one click", async () => {
      const { w, hosts } = await openWithAwayMacs();
      expect(w.get('[data-testid="away-banner-title"]').text()).toBe("Other devices are in away mode");
      expect(w.get('[data-testid="away-banner-desc"]').text()).toBe(
        "Studio Mac · for 1 h 30 min / Laptop Mac · offline, still in away mode",
      );
      // The offline Mac cannot be reached, so the button names only the Mac it can end.
      expect(w.get('[data-testid="away-banner-end"]').text()).toBe("End away mode (Studio Mac)");

      await w.get('[data-testid="away-banner-end"]').trigger("click");
      const call = mocks.v7Sent.find((op) => op.op === "targetAway")!;
      expect(call.scope).toEqual({ kind: "allAway" });
      expect(call.operation).toEqual({ op: "end" });

      mocks.emitV7({
        event: "targetAwayResult",
        opId: call.opId as string,
        resultsByHost: {
          local: { status: "applied", state: { global: null, sessions: [], escalatedWaiting: 0 } },
          "mac-a": { status: "applied", state: {} },
          "mac-b": { status: "offline" },
        },
      });
      // The Mac that ended tells so; the offline one keeps its switch and its marker.
      hosts[1].away = { rev: 2, sessions: [], escalatedWaiting: 0 };
      mocks.emitV7({ event: "consoleState", hosts });
      await flushPromises();
      expect(w.get('[data-testid="away-banner-desc"]').text()).toBe("Laptop Mac · offline, still in away mode");
      expect(w.find('[data-testid="away-banner-end"]').exists()).toBe(false);
      // Ending everywhere does not repeat in a note what the banner already says.
      expect(w.find('[data-testid="cross-away-note"]').exists()).toBe(false);
    });

    it("ends this Mac together with the other Macs, and says when one did not apply it", async () => {
      const { w } = await openWithAwayMacs();
      mocks.emitTauri("away-updated", {
        global: { sinceMs: Date.now() - 5 * 60_000 - 5_000, replies: 2, note: null },
        sessions: [],
        escalatedWaiting: 0,
      });
      await flushPromises();
      expect(w.get('[data-testid="away-banner-title"]').text()).toBe("Away mode is on");
      expect(w.get('[data-testid="away-banner-end"]').text()).toBe("End away mode (This device + Studio Mac)");

      await w.get('[data-testid="away-banner-end"]').trigger("click");
      const call = mocks.v7Sent.find((op) => op.op === "targetAway")!;
      expect(call.scope).toEqual({ kind: "allAway" });
      mocks.emitV7({
        event: "targetAwayResult",
        opId: call.opId as string,
        resultsByHost: {
          local: { status: "applied", state: { global: null, sessions: [], escalatedWaiting: 0 } },
          "mac-a": { status: "failed", state: "Origin did not acknowledge the change" },
          "mac-b": { status: "offline" },
        },
      });
      await flushPromises();
      const banner = w.get('[data-testid="away-banner"]').text();
      expect(banner).toContain("Applied: This device");
      expect(banner).toContain("Failed: Studio Mac (Origin did not acknowledge the change)");
      expect(banner).toContain("Offline, still in away mode: Laptop Mac");
    });

    it("keeps local resume separate from ending a peer's away mode", async () => {
      const { w } = await openWithAwayMacs();
      mocks.emitTauri("away-updated", {
        global: { sinceMs: Date.now(), muteAll: true, replies: 2 },
        sessions: [{ sessionKey: "sid:opt", mode: "mute" }],
        escalatedWaiting: 0,
      });
      await flushPromises();
      expect(w.get('[data-testid="away-banner-title"]').text()).toContain("paused");
      expect(w.find('[data-testid="away-banner-record"]').exists()).toBe(false);
      expect(w.get('[data-testid="away-banner-end"]').text()).toBe("End away mode (Studio Mac)");
      await w.get('[data-testid="away-banner-resume"]').trigger("click");
      const call = mocks.v7Sent.find((op) => op.op === "targetAway")!;
      expect(call.scope).toEqual({ kind: "local" });
      expect(call.operation).toEqual({ op: "setGlobal", mode: "off", note: null });
    });

    it("pauses this computer without a scope picker or an active session", async () => {
      const w = mount(AgentsView, { global: { plugins: [createTestI18n()] } });
      wrappers.push(w);
      await flushPromises();
      mocks.emitTauri("agents-updated", []);
      mocks.emitV7({ event: "consoleState", hosts: sampleHosts().slice(0, 1) });
      await openAwayScope(w);
      expect(w.find('[data-testid="cross-away-scope"]').exists()).toBe(false);
      await w.get('[data-away-action="mute"]').trigger("click");
      expect(mocks.v7Sent).toContainEqual(expect.objectContaining({
        op: "targetAway", scope: { kind: "local" }, operation: { op: "setGlobal", mode: "mute", note: null },
      }));
    });

    it.each(["mac-a", "allOnline"])("drops a stale %s confirmation when the last peer disappears", async (scope) => {
      const { w, hosts } = await openWithAwayMacs();
      await openAwayScope(w);
      await w.get('[data-testid="cross-away-scope"]').setValue(scope);
      await w.get('[data-away-action="mute"]').trigger("click");
      expect(w.find('[data-testid="mode-confirm"]').exists()).toBe(true);
      mocks.emitV7({ event: "consoleState", hosts: hosts.slice(0, 1) });
      mocks.emitTauri("away-updated", { global: { sinceMs: Date.now(), replies: 0 }, sessions: [], escalatedWaiting: 0 });
      await flushPromises();
      expect(w.find('[data-testid="mode-confirm"]').exists()).toBe(false);
      expect(w.find('[data-testid="cross-away-scope"]').exists()).toBe(false);
      await w.get('[data-away-action="mute"]').trigger("click");
      await w.get('[data-testid="mode-confirm"]').trigger("click");
      expect(mocks.v7Sent.find(op => op.op === "targetAway")?.scope).toEqual({ kind: "local" });
    });

    it("keeps newer local changes while waiting for other computers and releases the menu", async () => {
      const { w } = await openWithAwayMacs();
      await openAwayScope(w);
      await w.get('[data-testid="cross-away-scope"]').setValue("allOnline");
      await w.get('[data-away-action="off"]').trigger("click");
      const opId = mocks.v7Sent.find(op => op.op === "targetAway")!.opId as string;
      mocks.emitTauri("away-updated", { global: { sinceMs: Date.now(), muteAll: true, replies: 0 }, sessions: [], escalatedWaiting: 0 });
      mocks.invoke.mockResolvedValue({ global: { sinceMs: Date.now(), muteAll: true, replies: 0 }, sessions: [], escalatedWaiting: 0 });
      await w.get('[data-testid="console-more"]').trigger("click");
      await flushPromises();
      document.body.querySelector<HTMLButtonElement>('[data-setting="mute"]')!.click();
      await flushPromises();
      mocks.emitV7({ event: "targetAwayResult", opId, resultsByHost: {
        local: { status: "applied", state: { global: null, sessions: [], escalatedWaiting: 0 } },
      } });
      await flushPromises();
      expect(w.find('[data-testid="away-banner-resume"]').exists()).toBe(true);
      await openAwayScope(w);
      expect(w.get<HTMLButtonElement>('[data-away-action="mute"]').element.disabled).toBe(false);
    });

    it("resets a selected peer that goes offline", async () => {
      const { w, hosts } = await openWithAwayMacs();
      await openAwayScope(w);
      await w.get('[data-testid="cross-away-scope"]').setValue("mac-a");
      mocks.emitV7({ event: "consoleState", hosts: hosts.map(h => ({ ...h, online: h.hostId === "local" })) });
      await flushPromises();
      expect(w.get<HTMLSelectElement>('[data-testid="cross-away-scope"]').element.value).toBe("local");
    });

    it("asks before replacing a pause with automatic replies", async () => {
      const { w } = await openWithAwayMacs();
      mocks.emitTauri("away-updated", {
        global: { sinceMs: Date.now(), muteAll: true, replies: 0 },
        sessions: [],
        escalatedWaiting: 0,
      });
      await flushPromises();
      await openAwayScope(w);
      await w.get('[data-away-action="away"]').trigger("click");
      expect(mocks.v7Sent.some((op) => op.op === "targetAway")).toBe(false);
      await w.get('[data-testid="mode-confirm"]').trigger("click");
      const call = mocks.v7Sent.find((op) => op.op === "targetAway")!;
      expect(call.scope).toEqual({ kind: "local" });
      expect(call.operation).toEqual({ op: "setGlobal", mode: "away", note: null });
    });

    it("the scope menu still picks a single Mac", async () => {
      const { w } = await openWithAwayMacs();
      await openAwayScope(w);
      await w.get('[data-testid="cross-away-scope"]').setValue("mac-a");
      await w.get('[data-away-action="off"]').trigger("click");
      const call = mocks.v7Sent.find((op) => op.op === "targetAway")!;
      expect(call.scope).toEqual({ kind: "host", id: "mac-a" });
      expect(call.operation).toEqual({ op: "setGlobal", mode: "off", note: null });
    });
  });

  it("preserves typed task text across target Mac switches, isolates remote Skills catalogs, and reuses clientMsgId on retry", async () => {
    const hosts = sampleHosts();
    const w = mount(NewTaskForm, {
      props: { hosts },
      global: { plugins: [createTestI18n()] },
    });
    wrappers.push(w);
    await flushPromises();

    // Type task text on Local first.
    const textarea = w.get("textarea");
    await textarea.setValue("Investigate memory spike");

    // Switch target Mac to Studio Mac (mac-a) via ProjectPalette.
    await w.get('[data-testid="nt-change-project"]').trigger("click");
    await w.get('[data-testid="nt-target-host"] [data-host-id="mac-a"]').trigger("click");
    await flushPromises();

    // Respond to Studio Mac's task.options (browsing another Mac MUST NOT send a skills RPC with local path!).
    const optsOp = mocks.v7Sent.find((op) => op.op === "targetTask" && op.targetHost === "mac-a" && (op.operation as { kind: string }).kind === "options")!;
    expect(optsOp).toBeDefined();
    expect(
      mocks.v7Sent.filter((op) => op.op === "targetTask" && op.targetHost === "mac-a" && (op.operation as { kind: string }).kind === "skills"),
    ).toHaveLength(0);
    mocks.emitV7({
      event: "targetTaskResult",
      hostId: "mac-a",
      opId: optsOp.opId as string,
      generation: optsOp.generation as number,
      body: {
        enabled: true,
        permissionMode: "agentDefault",
        workspaces: [{ id: "ws-studio", label: "studio-repo", path: "/Users/me/studio-repo", pinned: false }],
        agents: [{ kind: "claude", label: "Claude Code", ready: true }],
      },
    });
    await flushPromises();
    await w.get('[data-project-path="ws-studio"]').trigger("click");
    await flushPromises();

    // Typed task text MUST be preserved across target Mac switch!
    expect((w.get("textarea").element as HTMLTextAreaElement).value).toBe("Investigate memory spike");
    expect(w.get('[data-testid="nt-project-path"]').text()).toBe("/Users/me/studio-repo");

    const todosOp = mocks.v7Sent.find((op) => op.op === "targetTask" && op.targetHost === "mac-a" && (op.operation as { kind: string }).kind === "todos");
    if (todosOp) {
      mocks.emitV7({
        event: "targetTaskResult",
        hostId: "mac-a",
        opId: todosOp.opId as string,
        generation: todosOp.generation as number,
        body: { workspaceId: "ws-studio", todos: [], overflow: 0 },
      });
    }
    const skillsOps = mocks.v7Sent.filter((op) => op.op === "targetTask" && op.targetHost === "mac-a" && (op.operation as { kind: string }).kind === "skills");
    expect(skillsOps).toHaveLength(1);
    expect((skillsOps[0].operation as { body: { workspaceId: string } }).body.workspaceId).toBe("ws-studio");
    const skillsOp = skillsOps[0];
    mocks.emitV7({
      event: "targetTaskResult",
      hostId: "mac-a",
      opId: skillsOp!.opId as string,
      generation: skillsOp!.generation as number,
      body: {
        reqId: "r",
        workspaceId: "ws-studio",
        agentKind: "claude",
        status: "ok",
        deliveryMode: "nativeMulti",
        skills: [{ name: "studio-only-skill", scope: "project" }],
      },
    });
    await flushPromises();

    // Launch -> first attempt errors (ambiguous transport error) -> retry MUST reuse exact clientMsgId!
    await w.get("button.nt-btn-launch").trigger("click");
    await flushPromises();
    const create1 = mocks.v7Sent.find((op) => op.op === "targetTask" && (op.operation as { kind: string }).kind === "create")!;
    const msgId1 = ((create1.operation as { body: { clientMsgId: string } }).body).clientMsgId;
    mocks.emitV7({ event: "operationError", hostId: "mac-a", opId: create1.opId as string, error: "timeout" });
    await flushPromises();

    await w.get("button.nt-btn-launch").trigger("click");
    await flushPromises();
    const creates = mocks.v7Sent.filter((op) => op.op === "targetTask" && (op.operation as { kind: string }).kind === "create");
    expect(creates).toHaveLength(2);
    const msgId2 = ((creates[1].operation as { body: { clientMsgId: string } }).body).clientMsgId;
    expect(msgId2).toBe(msgId1);

    // Succeed on second attempt -> emits launched("mac-a", "claude:new-sess", msgId2)!
    mocks.emitV7({
      event: "targetTaskResult",
      hostId: "mac-a",
      opId: creates[1].opId as string,
      generation: creates[1].generation as number,
      body: { clientMsgId: msgId2, stage: "launched", agentKey: "claude:new-sess" },
    });
    await flushPromises();
    expect(w.emitted("launched")).toEqual([["mac-a", "claude:new-sess", msgId2, "/Users/me/studio-repo"]]);

    // Switching from remote Mac back to local Mac resets permissionPrompt back to local "ask"
    // so remote permission settings NEVER leak into a local launch!
    await w.get('[data-testid="nt-change-project"]').trigger("click");
    await w.get('[data-testid="nt-target-host"] [data-host-id="local"]').trigger("click");
    await flushPromises();
    await w.get('[data-project-path="/work/app"]').trigger("click");
    await flushPromises();
    expect(w.get('[data-testid="nt-perm-pill"]').classes()).toContain("needs-choice");
  });

  describe("a create on another Mac whose answer does not come", () => {
    /** The newest request of `kind` that was sent to Studio Mac, answered with `body`. */
    function answer(kind: string, body: Record<string, unknown>): void {
      const op = mocks.v7Sent
        .filter((o) => o.op === "targetTask" && o.targetHost === "mac-a" && (o.operation as { kind: string }).kind === kind)
        .pop();
      if (!op) return;
      mocks.emitV7({
        event: "targetTaskResult",
        hostId: "mac-a",
        opId: op.opId as string,
        generation: op.generation as number,
        body,
      });
    }

    function creates(): Array<{ opId: string; generation: number; clientMsgId: string }> {
      return mocks.v7Sent
        .filter((o) => o.op === "targetTask" && (o.operation as { kind: string }).kind === "create")
        .map((o) => ({
          opId: o.opId as string,
          generation: o.generation as number,
          clientMsgId: (o.operation as { body: { clientMsgId: string } }).body.clientMsgId,
        }));
    }

    /** A form aimed at Studio Mac, with the options that Mac answered, ready to launch `text`. */
    async function remoteForm(text: string): Promise<VueWrapper> {
      const w = mount(NewTaskForm, {
        props: { hosts: sampleHosts() },
        global: { plugins: [createTestI18n()] },
      });
      wrappers.push(w);
      await flushPromises();
      await w.get("textarea").setValue(text);
      await w.get('[data-testid="nt-change-project"]').trigger("click");
      await w.get('[data-testid="nt-target-host"] [data-host-id="mac-a"]').trigger("click");
      await flushPromises();
      answer("options", {
        enabled: true,
        permissionMode: "agentDefault",
        workspaces: [{ id: "ws-studio", label: "studio-repo", pinned: false }],
        agents: [{ kind: "claude", label: "Claude Code", ready: true }],
      });
      await flushPromises();
      await w.get('[data-project-path="ws-studio"]').trigger("click");
      await flushPromises();
      answer("todos", { workspaceId: "ws-studio", todos: [], overflow: 0 });
      answer("skills", { reqId: "r", workspaceId: "ws-studio", agentKind: "claude", status: "ok", deliveryMode: "nativeMulti", skills: [] });
      await flushPromises();
      return w;
    }

    async function launch(w: VueWrapper): Promise<void> {
      await w.get("button.nt-btn-launch").trigger("click");
      await flushPromises();
    }

    function timeout(opId: string): void {
      mocks.emitV7({ event: "operationError", hostId: "mac-a", opId, error: "timeout" });
    }

    const unknownNotice = (w: VueWrapper) => w.find('[data-testid="nt-launch-unknown"]');

    it("is not called a failure when the daemon reports that it timed out", async () => {
      const w = await remoteForm("Investigate memory spike");
      await launch(w);
      timeout(creates()[0].opId);
      await flushPromises();

      expect(unknownNotice(w).exists()).toBe(true);
      expect(unknownNotice(w).text()).toContain("The target device did not reply. It might already be starting the task.");
      expect(w.find(".nt-error").exists()).toBe(false);
      expect(w.get("button.nt-btn-launch").attributes("disabled")).toBeUndefined();
    });

    it("is not called a failure when the form's own wait runs out either", async () => {
      const w = await remoteForm("Investigate memory spike");
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      try {
        await launch(w);
        expect(unknownNotice(w).exists()).toBe(false);
        vi.advanceTimersByTime(30_000);
      } finally {
        vi.useRealTimers();
      }
      await flushPromises();

      expect(unknownNotice(w).exists()).toBe(true);
      expect(w.find(".nt-error").exists()).toBe(false);
    });

    it("is a failure when the other Mac or the daemon refuses it", async () => {
      const w = await remoteForm("Investigate memory spike");
      await launch(w);
      mocks.emitV7({ event: "operationError", hostId: "mac-a", opId: creates()[0].opId, error: "Origin is offline" });
      await flushPromises();
      expect(w.get(".nt-error").text()).toContain("Failed to launch:");
      expect(w.get(".nt-error").text()).toContain("Origin is offline");
      expect(unknownNotice(w).exists()).toBe(false);

      await launch(w);
      answer("create", { clientMsgId: creates()[1].clientMsgId, stage: "failed", reason: "agentNotReady" });
      await flushPromises();
      expect(w.get(".nt-error").text()).toContain("agentNotReady");
      expect(unknownNotice(w).exists()).toBe(false);
    });

    it("keeps its request id for the same ask and takes a new one for another ask", async () => {
      const w = await remoteForm("Investigate memory spike");
      await launch(w);
      timeout(creates()[0].opId);
      await flushPromises();

      // The same ask again is the retry of the same create: the other Mac answers it from its journal.
      await launch(w);
      expect(creates()).toHaveLength(2);
      expect(creates()[1].clientMsgId).toBe(creates()[0].clientMsgId);
      expect(unknownNotice(w).exists()).toBe(false);
      timeout(creates()[1].opId);
      await flushPromises();
      expect(unknownNotice(w).exists()).toBe(true);

      // Another ask is another task, and the id of the first one would only conflict with it.
      await w.get("textarea").setValue("Investigate memory spike, but only the cache");
      await launch(w);
      expect(creates()).toHaveLength(3);
      expect(creates()[2].clientMsgId).not.toBe(creates()[0].clientMsgId);
      timeout(creates()[2].opId);
      await flushPromises();

      // ... which is then kept for that ask in turn.
      await launch(w);
      expect(creates()[3].clientMsgId).toBe(creates()[2].clientMsgId);
    });

    it("is settled by the answer to a retry", async () => {
      const w = await remoteForm("Investigate memory spike");
      await launch(w);
      timeout(creates()[0].opId);
      await flushPromises();
      expect(unknownNotice(w).exists()).toBe(true);

      await launch(w);
      const retry = creates()[1];
      mocks.emitV7({
        event: "targetTaskResult",
        hostId: "mac-a",
        opId: retry.opId,
        generation: retry.generation,
        body: { clientMsgId: retry.clientMsgId, stage: "launched", agentKey: "claude:new-sess" },
      });
      await flushPromises();

      expect(unknownNotice(w).exists()).toBe(false);
      expect(w.emitted("launched")).toEqual([["mac-a", "claude:new-sess", retry.clientMsgId, "ws-studio"]]);
    });

    it("preserves unanswered remote retry identity and draft when browsing another Mac and cancelling", async () => {
      const w = await remoteForm("Keep retry intact");
      await launch(w);
      timeout(creates()[0].opId);
      await flushPromises();
      expect(unknownNotice(w).exists()).toBe(true);

      // Browse local Mac in ProjectPalette and cancel: committed remote state & retry receipt stay untouched.
      await w.get('[data-testid="nt-change-project"]').trigger("click");
      await w.get('[data-testid="nt-target-host"] [data-host-id="local"]').trigger("click");
      await flushPromises();
      await w.get('[data-testid="nt-palette-cancel"]').trigger("click");
      await flushPromises();

      expect(w.get<HTMLTextAreaElement>("textarea").element.value).toBe("Keep retry intact");
      expect(unknownNotice(w).exists()).toBe(true);
      await launch(w);
      expect(creates()).toHaveLength(2);
      expect(creates()[1].clientMsgId).toBe(creates()[0].clientMsgId);
    });

    it("requires explicit workspace pick on the locked Mac when a locked remote path is missing", async () => {
      const w = mount(NewTaskForm, {
        props: { hosts: sampleHosts(), initialHost: "mac-a", lockProject: "/work/missing-repo" },
        global: { plugins: [createTestI18n()] },
      });
      wrappers.push(w);
      await flushPromises();
      answer("options", {
        enabled: true,
        permissionMode: "agentDefault",
        workspaces: [
          { id: "ws-other-1", label: "other-1", path: "/Users/me/other-1", pinned: false },
          { id: "ws-other-2", label: "other-2", path: "/Users/me/other-2", pinned: false },
        ],
        agents: [{ kind: "claude", label: "Claude Code", ready: true }],
      });
      await flushPromises();

      // Palette opens automatically, stays locked to mac-a (no host bar), and does NOT auto-select ws-other-1.
      expect(w.find('[data-testid="nt-project-palette"]').exists()).toBe(true);
      expect(w.find('[data-testid="nt-target-host"]').exists()).toBe(false);
      expect(w.get('[data-testid="nt-project-name"]').text()).toBe("No project selected");
      expect(w.get("button.nt-btn-launch").attributes("disabled")).toBeDefined();

      // Picking an explicit valid workspace unlocks launch for that workspace.
      await w.get('[data-project-path="ws-other-2"]').trigger("click");
      await flushPromises();
      expect(w.find('[data-testid="nt-project-palette"]').exists()).toBe(false);
      expect(w.get('[data-testid="nt-project-path"]').text()).toBe("/Users/me/other-2");
      expect(w.emitted("targetMeta")).toEqual([[{ label: "other-2", path: "/Users/me/other-2" }]]);
    });

    it("refreshes expired remote catalogs in place, coalesces concurrent options fetches, and surfaces remote blocked reasons", async () => {
      // 1. Coalesce rapid A -> Local -> A palette browsing into a single in-flight options RPC.
      const w = mount(NewTaskForm, {
        props: { hosts: sampleHosts() },
        global: { plugins: [createTestI18n()] },
      });
      wrappers.push(w);
      await flushPromises();
      await w.get('[data-testid="nt-change-project"]').trigger("click");
      await w.get('[data-testid="nt-target-host"] [data-host-id="mac-a"]').trigger("click");
      await w.get('[data-testid="nt-target-host"] [data-host-id="local"]').trigger("click");
      await w.get('[data-testid="nt-target-host"] [data-host-id="mac-a"]').trigger("click");
      await flushPromises();
      const optsOps = () => mocks.v7Sent.filter((o) => o.op === "targetTask" && o.targetHost === "mac-a" && (o.operation as { kind: string }).kind === "options");
      expect(optsOps()).toHaveLength(1);

      // 2. Remote enabled:false blocked reason surfaces clearly instead of local "No workspace is available".
      answer("options", {
        enabled: false,
        blocked: "noAgent",
        permissionMode: "ask",
        workspaces: [],
        agents: [],
      });
      await flushPromises();
      expect(w.get(".ntc-palette-state .nt-error").text()).toContain("No launchable Agent is ready on Studio Mac");
      w.unmount();

      // 3. workspaceExpired on launch refreshes remote options in place while preserving draft & resolving new workspace ID.
      const w2 = await remoteForm("Recover expired workspace");
      const beforeOpts = optsOps().length;
      await launch(w2);
      answer("create", { clientMsgId: creates()[0].clientMsgId, stage: "failed", reason: "workspaceExpired" });
      await flushPromises();
      expect(optsOps()).toHaveLength(beforeOpts + 1);
      answer("options", {
        enabled: true,
        permissionMode: "agentDefault",
        workspaces: [{ id: "ws-studio-fresh", label: "studio-repo", path: "ws-studio", pinned: false }],
        agents: [{ kind: "claude", label: "Claude Code", ready: true }],
      });
      await flushPromises();
      expect(w2.get<HTMLTextAreaElement>("textarea").element.value).toBe("Recover expired workspace");
      await launch(w2);
      const latestCreate = mocks.v7Sent
        .filter((o) => o.op === "targetTask" && (o.operation as { kind: string }).kind === "create")
        .pop()!;
      expect((latestCreate.operation as { body: { workspaceId: string } }).body.workspaceId).toBe("ws-studio-fresh");
    });

    it("preserves model selection and unanswered retry identity across same-host remote refreshes and surfaces blocked errors on explicit opens", async () => {
      // 1. Explicit remote open with enabled:false shows remote blocked message instead of local workspace hint.
      const blockedW = mount(NewTaskForm, {
        props: { hosts: sampleHosts(), initialHost: "mac-a", initialProject: "/Users/me/studio-repo" },
        global: { plugins: [createTestI18n()] },
      });
      wrappers.push(blockedW);
      await flushPromises();
      answer("options", {
        enabled: false,
        blocked: "noAgent",
        permissionMode: "ask",
        workspaces: [],
        agents: [],
      });
      await flushPromises();
      expect(blockedW.get('[data-testid="nt-remote-error-empty"] .nt-error').text()).toContain("No launchable Agent is ready on Studio Mac");
      expect(blockedW.find(".nt-empty-hint").exists()).toBe(false);
      blockedW.unmount();

      // 2. Refresh preserves chosen model and timed-out create's clientMsgId; cancelling workspace recovery keeps draft.
      const w = mount(NewTaskForm, {
        props: { hosts: sampleHosts(), initialHost: "mac-a" },
        global: { plugins: [createTestI18n()] },
      });
      wrappers.push(w);
      await flushPromises();
      const optsWithModels = (wsId: string) => ({
        enabled: true,
        permissionMode: "agentDefault",
        workspaces: [{ id: wsId, label: "studio-repo", path: "/Users/me/studio-repo", pinned: false }],
        agents: [{
          kind: "claude",
          label: "Claude Code",
          ready: true,
          models: [
            { id: "m-fast", label: "Model Fast", efforts: [] },
            { id: "m-pro", label: "Model Pro", efforts: [] },
          ],
          defaultModel: { label: "Model Fast", efforts: [] },
        }],
      });
      answer("options", optsWithModels("ws-1"));
      await flushPromises();
      answer("todos", { workspaceId: "ws-1", todos: [], overflow: 0 });
      answer("skills", { reqId: "r", workspaceId: "ws-1", agentKind: "claude", status: "ok", deliveryMode: "nativeMulti", skills: [] });
      await flushPromises();
      await w.get("textarea").setValue("Keep model and retry");
      await w.get('[data-testid="nt-model-pill"]').trigger("click");
      await w.get('[data-testid="nt-model-list"] [data-model-id="m-pro"]').trigger("click");
      await launch(w);
      timeout(creates()[0].opId);
      await flushPromises();

      // Refresh options on the same host with identical workspace ID: model & retry ID must stay intact!
      await w.get('[data-testid="nt-model-pill"]').trigger("click");
      await w.get(".nt-refresh-options").trigger("click");
      await flushPromises();
      answer("options", optsWithModels("ws-1"));
      await flushPromises();
      expect(w.get('[data-testid="nt-model-list"] .selected').attributes("data-model-id")).toBe("m-pro");
      await launch(w);
      expect(creates()).toHaveLength(2);
      expect(creates()[1].clientMsgId).toBe(creates()[0].clientMsgId);
      expect((mocks.v7Sent.filter((o) => o.op === "targetTask" && (o.operation as { kind: string }).kind === "create")[1].operation as { body: { model: string } }).body.model).toBe("m-pro");
      timeout(creates()[1].opId);
      await flushPromises();

      // Refresh where workspace vanishes opens recovery palette; cancelling MUST NOT emit cancel or discard draft.
      await w.get('[data-testid="nt-model-pill"]').trigger("click");
      await w.get(".nt-refresh-options").trigger("click");
      await flushPromises();
      answer("options", {
        ...optsWithModels("ws-different"),
        workspaces: [{ id: "ws-different", label: "other", path: "/Users/me/other", pinned: false }],
      });
      await flushPromises();
      expect(w.find('[data-testid="nt-project-palette"]').exists()).toBe(true);
      await w.get('[data-testid="nt-palette-cancel"]').trigger("click");
      await flushPromises();
      expect(w.emitted("cancel")).toBeUndefined();
      expect(w.get<HTMLTextAreaElement>("textarea").element.value).toBe("Keep model and retry");
    });
  });
});
