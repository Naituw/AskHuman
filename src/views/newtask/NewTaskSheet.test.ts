import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { ConsoleHost, DesktopV7Event } from "../../lib/desktopV7";
import AgentsView from "../AgentsView.vue";

type SentCommand = {
  op: string;
  targetHost?: string;
  opId?: string;
  generation?: number;
  operation?: Record<string, unknown>;
};

const mocks = vi.hoisted(() => {
  const listeners = new Map<string, Set<(event: { payload: unknown }) => void>>();
  const v7Handlers = new Set<(event: DesktopV7Event) => void>();
  const v7Sent: SentCommand[] = [];
  return {
    listeners,
    v7Handlers,
    v7Sent,
    invoke: vi.fn(),
    emitTauri(name: string, payload: unknown) {
      for (const fn of listeners.get(name) ?? []) fn({ payload });
    },
    emitV7(event: DesktopV7Event) {
      for (const fn of [...v7Handlers]) fn(event);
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
    connectDesktopV7: vi.fn(async () => {
      let ownHandler: ((ev: DesktopV7Event) => void) | null = null;
      return {
        send: vi.fn(async (cmd: SentCommand) => {
          mocks.v7Sent.push(cmd);
        }),
        uploadFiles: vi.fn(async () => []),
        onEvent: (handler: (ev: DesktopV7Event) => void) => {
          ownHandler = handler;
          mocks.v7Handlers.add(handler);
          return () => {
            if (ownHandler) mocks.v7Handlers.delete(ownHandler);
          };
        },
        close: () => {
          if (ownHandler) mocks.v7Handlers.delete(ownHandler);
        },
      };
    }),
  };
});

function sampleHosts(): ConsoleHost[] {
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
      receivePaused: false,
      brokerConnected: true,
      caps: { newTask: true },
      recentProjects: [],
      agents: [
        {
          key: "antigravity:s-remote-old",
          kind: "antigravity",
          kindLabel: "Antigravity",
          sessionId: "s-remote-old",
          title: "Existing Studio Work",
          project: { key: "/remote/photo", name: "PhotoLab" },
          state: "idle",
          startedAt: 1_700_000_000_000,
          lastActivityAt: 1_700_000_010_000,
          activeElapsedSecs: 30,
          turnSteps: 1,
          canInterject: { ok: true },
          followed: false,
        },
      ],
    },
  ];
}

describe("Full-window New Task Sheet & Multi-Stage Launch Progress", () => {
  const wrappers: VueWrapper[] = [];
  const createTestI18n = () =>
    createI18n({ legacy: false, locale: "en", fallbackLocale: "en", messages: { en } });

  let launchResolver: (() => void) | null = null;
  let launchRejecter: ((err: Error) => void) | null = null;
  let localLauncher: boolean;

  beforeEach(() => {
    mocks.listeners.clear();
    mocks.v7Handlers.clear();
    mocks.v7Sent.length = 0;
    mocks.invoke.mockReset();
    launchResolver = null;
    launchRejecter = null;
    localLauncher = true;
    localStorage.clear();
    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "agents_init") {
        return { theme: "dark", lang: "en", newTaskSupported: localLauncher, popupSubmitKey: "cmdEnter" };
      }
      if (cmd === "new_task_init") {
        return { theme: "dark", lang: "en", popupSubmitKey: "cmdEnter", permissionPrompt: "agent-default" };
      }
      if (cmd === "new_task_projects" || cmd === "new_task_projects_refreshed") {
        return [{ path: "/work/app", label: "app", pinned: true, source: "workspace" }];
      }
      if (cmd === "project_key_of") return "/work/app";
      if (cmd === "todos_list" || cmd === "todos_projects") return [];
      if (cmd === "agent_task_readiness") {
        return [
          {
            kind: "antigravity",
            label: "Antigravity",
            command: "agy",
            executable: "/usr/local/bin/agy",
            version: "1.0",
            binaryReady: true,
            lifecycleReady: true,
            integrationReady: true,
            integrationMode: "hooks",
            ready: true,
            launchSupported: true,
            missing: [],
            diagnostics: [],
          },
        ];
      }
      if (cmd === "antigravity_launch_status") {
        return { target: "desktop", preference: "desktop", appInstalled: true, cliReady: true };
      }
      if (cmd === "new_task_options") {
        return {
          listed: true,
          default: { label: "Gemini Neon", efforts: [] },
          models: [{ id: "gemini-neon", label: "Gemini Neon", efforts: [] }],
          speedControl: false,
          maxControl: false,
        };
      }
      if (cmd === "new_task_skills") {
        return { skills: [], deliveryMode: "nativeMulti", truncated: false };
      }
      if (cmd === "new_task_launch") {
        return new Promise<void>((resolve, reject) => {
          launchResolver = resolve;
          launchRejecter = reject;
        });
      }
      if (cmd === "away_cached") return { global: null, sessions: [], escalatedWaiting: false };
      if (cmd === "interject_peek") return { text: "", entries: 0, attachments: [] };
      return null;
    });
  });

  afterEach(() => {
    wrappers.splice(0).forEach((w) => w.unmount());
    vi.useRealTimers();
    localStorage.clear();
  });

  async function mountConsole() {
    const w = mount(AgentsView, { attachTo: document.body, global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();
    mocks.emitTauri("agents-updated", [
      {
        kind: "antigravity",
        sessionId: "s-existing",
        title: "Existing Session",
        cwd: "/work/app",
        startedAt: 100,
        lastActivity: 200,
        state: "working",
      },
    ]);
    mocks.emitV7({ event: "consoleState", hosts: sampleHosts() });
    await flushPromises();
    return w;
  }

  it("guards backdrop scrim clicks when Step 2 has a draft, while allowing empty Step 1/2 scrim clicks and Esc/X", async () => {
    const w = await mountConsole();
    await w.get('[data-testid="new-task-button"]').trigger("click");
    await vi.dynamicImportSettled();
    await flushPromises();

    // Step 1: scrim click closes immediately.
    expect(w.find('[data-testid="nt-sheet"]').exists()).toBe(true);
    await w.get('[data-testid="nt-sheet-scrim"]').trigger("click");
    await flushPromises();
    expect(w.find('[data-testid="nt-sheet"]').exists()).toBe(false);

    // Step 2 (empty): scrim click closes immediately.
    await w.get('[data-testid="new-task-button"]').trigger("click");
    await flushPromises();
    await w.get('[data-project-path="/work/app"]').trigger("click");
    await flushPromises();
    // Sheet header has a single `< Choose a project` back button; no duplicate button inside the body.
    expect(w.findAll('[data-testid="nt-change-project"]')).toHaveLength(1);
    await w.get('[data-testid="nt-sheet-scrim"]').trigger("click");
    await flushPromises();
    expect(w.find('[data-testid="nt-sheet"]').exists()).toBe(false);

    // Step 2 (with draft): scrim click refuses to close; Esc still closes cleanly.
    await w.get('[data-testid="new-task-button"]').trigger("click");
    await flushPromises();
    await w.get('[data-project-path="/work/app"]').trigger("click");
    await flushPromises();
    await w.get("#nt-input").setValue("Do not lose this draft");
    await flushPromises();
    await w.get('[data-testid="nt-sheet-scrim"]').trigger("click");
    await flushPromises();
    expect(w.find('[data-testid="nt-sheet"]').exists()).toBe(true);
    expect(w.get<HTMLTextAreaElement>("#nt-input").element.value).toBe("Do not lose this draft");

    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    await flushPromises();
    expect(w.find('[data-testid="nt-sheet"]').exists()).toBe(false);
  });

  it("shows 2-stage real local launch progress and auto-switches to the newly spawned session after 500ms", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const w = await mountConsole();
    await w.get('[data-testid="new-task-button"]').trigger("click");
    await vi.dynamicImportSettled();
    await flushPromises();
    await w.get('[data-project-path="/work/app"]').trigger("click");
    await flushPromises();
    await w.get("#nt-input").setValue("Refactor launch flow");
    await flushPromises();

    await w.get(".nt-btn-launch").trigger("click");
    await flushPromises();

    // Immediately transitions to Step 3 with 2 local steps (create running, wait waiting).
    expect(w.find('[data-testid="nt-launch-progress"]').exists()).toBe(true);
    expect(w.get('[data-step-id="create"]').attributes("data-step-state")).toBe("running");
    expect(w.get('[data-step-id="create"]').text()).toContain("Creating a session in the Antigravity app");
    expect(w.get('[data-step-id="wait"]').attributes("data-step-state")).toBe("waiting");

    // Backend launch succeeds -> step 1 done, step 2 waiting for session.
    launchResolver?.();
    await flushPromises();
    expect(w.get('[data-step-id="create"]').attributes("data-step-state")).toBe("done");
    expect(w.get('[data-step-id="wait"]').attributes("data-step-state")).toBe("running");

    // New Agent session arrives in agents-updated -> green check + 500ms beat -> closes & selects new session.
    const nowSecs = Math.floor(Date.now() / 1000);
    mocks.emitTauri("agents-updated", [
      {
        kind: "antigravity",
        sessionId: "s-existing",
        title: "Existing Session",
        cwd: "/work/app",
        startedAt: 100,
        lastActivity: 200,
        state: "working",
      },
      {
        kind: "antigravity",
        sessionId: "s-new-local",
        title: "Refactor launch flow",
        cwd: "/work/app",
        startedAt: nowSecs,
        lastActivity: nowSecs,
        state: "working",
      },
    ]);
    await flushPromises();
    expect(w.get('[data-step-id="wait"]').attributes("data-step-state")).toBe("done");
    expect(w.find('[data-testid="nt-progress-ok"]').exists()).toBe(true);
    expect(w.find('[data-testid="nt-sheet"]').exists()).toBe(true);

    await vi.advanceTimersByTimeAsync(500);
    await flushPromises();
    expect(w.find('[data-testid="nt-sheet"]').exists()).toBe(false);
    expect(w.get(".ws-head-title").text()).toBe("Refactor launch flow");
  });

  it("opens the tray picker on a capable peer when the console starts without a local launcher", async () => {
    localLauncher = false;
    const original = window.location.href;
    try {
      history.replaceState(null, "", "?newTask=1");
      const w = await mountConsole();
      await vi.dynamicImportSettled();
      await flushPromises();
      expect(w.get('[data-testid="nt-target-host"] [data-host-id="mac-a"]').attributes("aria-selected")).toBe("true");
      expect(w.get('[data-testid="nt-target-host"] [data-host-id="local"]').attributes("disabled")).toBeDefined();
      expect(mocks.invoke.mock.calls.some(([cmd]) => cmd === "agent_task_readiness")).toBe(false);
    } finally {
      history.replaceState(null, "", original);
    }
  });

  it("uses the local start verdict even when the CLI is installed", async () => {
    const invoke = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "agent_task_readiness") return [{
        kind: "claude", label: "Claude", ready: true, launchSupported: true, startable: false, diagnostics: [],
      }];
      return invoke(cmd);
    });
    const w = await mountConsole();
    await w.get('.dev[data-host-id="local"] .group .plus-btn').trigger("click");
    await vi.dynamicImportSettled();
    await flushPromises();
    expect(w.get(".nt-agent").classes()).toContain("disabled");
  });

  it("streams remote progress and hands off automatically without a local launcher", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    localLauncher = false;
    const w = await mountConsole();
    expect(w.find('[data-testid="new-task-button"]').exists()).toBe(true);
    expect(w.find('.dev[data-host-id="local"] .plus-btn').exists()).toBe(false);

    // Open New Task on remote Studio Mac (mac-a).
    await w.get('.dev[data-host-id="mac-a"] .dev-head .plus-btn').trigger("click");
    await vi.dynamicImportSettled();
    await flushPromises();

    // Answer remote options request.
    const optsReq = mocks.v7Sent.find((c) => c.op === "targetTask" && c.operation?.kind === "options")!;
    expect(optsReq.targetHost).toBe("mac-a");
    mocks.emitV7({
      event: "targetTaskResult",
      hostId: "mac-a",
      opId: optsReq.opId!,
      generation: optsReq.generation!,
      body: {
        reqId: optsReq.operation?.reqId,
        enabled: true,
        permissionMode: "agentDefault",
        workspaces: [{ id: "/remote/photo", label: "PhotoLab", subtitle: "/remote/photo", pinned: true }],
        agents: [{ kind: "antigravity", label: "Antigravity", ready: true, models: [] }],
      },
    });
    await flushPromises();

    await w.get('[data-project-path="/remote/photo"]').trigger("click");
    await flushPromises();
    await w.get("#nt-input").setValue("Profile Metal shaders");
    const hosts = sampleHosts();
    hosts[1].caps = { newTask: false };
    mocks.emitV7({ event: "consoleState", hosts });
    await flushPromises();
    expect(w.get(".nt-btn-launch").attributes("disabled")).toBeDefined();
    mocks.emitV7({ event: "consoleState", hosts: sampleHosts() });
    await flushPromises();
    expect(w.get<HTMLTextAreaElement>("#nt-input").element.value).toBe("Profile Metal shaders");
    await w.get(".nt-btn-launch").trigger("click");
    await flushPromises();

    const createReq = mocks.v7Sent.find((c) => c.op === "targetTask" && c.operation?.kind === "create")!;
    expect(createReq.targetHost).toBe("mac-a");
    expect(mocks.invoke.mock.calls.some(([cmd]) => cmd === "new_task_launch")).toBe(false);

    // Initial remote progress: 3 steps (send running, create waiting, wait waiting).
    expect(w.get('[data-step-id="send"]').attributes("data-step-state")).toBe("running");
    expect(w.get('[data-step-id="send"]').text()).toContain("Studio Mac");
    expect(w.get('[data-step-id="create"]').attributes("data-step-state")).toBe("waiting");
    expect(w.get('[data-step-id="wait"]').attributes("data-step-state")).toBe("waiting");

    // Stage 1: accepted
    mocks.emitV7({
      event: "targetTaskResult",
      hostId: "mac-a",
      opId: createReq.opId!,
      generation: createReq.generation!,
      body: { clientMsgId: "m1", stage: "accepted" },
    });
    await flushPromises();
    expect(w.get('[data-step-id="send"]').attributes("data-step-state")).toBe("done");
    expect(w.get('[data-step-id="create"]').attributes("data-step-state")).toBe("running");

    // Stage 2: launching with launchTarget: "desktop"
    mocks.emitV7({
      event: "targetTaskResult",
      hostId: "mac-a",
      opId: createReq.opId!,
      generation: createReq.generation!,
      body: { clientMsgId: "m1", stage: "launching", launchTarget: "desktop" },
    });
    await flushPromises();
    expect(w.get('[data-step-id="create"]').text()).toContain("Creating a session in the Antigravity app");

    // Stage 3: launched -> waiting for session
    mocks.emitV7({
      event: "targetTaskResult",
      hostId: "mac-a",
      opId: createReq.opId!,
      generation: createReq.generation!,
      body: { clientMsgId: "m1", stage: "launched", launchTarget: "desktop" },
    });
    await flushPromises();
    expect(w.get('[data-step-id="create"]').attributes("data-step-state")).toBe("done");
    expect(w.get('[data-step-id="wait"]').attributes("data-step-state")).toBe("running");

    // Stage 4: watching with agentKey + updated remote host snapshot
    const updatedHosts = sampleHosts();
    updatedHosts[1] = {
      ...updatedHosts[1],
      agents: [
        {
          key: "antigravity:s-remote-new",
          kind: "antigravity",
          kindLabel: "Antigravity",
          sessionId: "s-remote-new",
          title: "Profile Metal shaders",
          project: { key: "/remote/photo", name: "PhotoLab" },
          state: "working",
          startedAt: Date.now(),
          lastActivityAt: Date.now(),
          activeElapsedSecs: 1,
          turnSteps: 1,
          canInterject: { ok: true },
          followed: true,
        },
        ...(Array.isArray(updatedHosts[1].agents) ? updatedHosts[1].agents : []),
      ],
    };
    mocks.emitV7({ event: "consoleState", hosts: updatedHosts });
    mocks.emitV7({
      event: "targetTaskResult",
      hostId: "mac-a",
      opId: createReq.opId!,
      generation: createReq.generation!,
      body: { clientMsgId: "m1", stage: "watching", agentKey: "antigravity:s-remote-new" },
    });
    await flushPromises();
    expect(w.get('[data-step-id="wait"]').attributes("data-step-state")).toBe("done");
    expect(w.find('[data-testid="nt-progress-ok"]').exists()).toBe(true);

    await vi.advanceTimersByTimeAsync(500);
    await flushPromises();
    expect(w.find('[data-testid="nt-sheet"]').exists()).toBe(false);
    expect(w.get(".ws-head-title").text()).toBe("Profile Metal shaders");
  });

  it("shows failed launch state, preserves draft on Edit, and retries cleanly", async () => {
    const w = await mountConsole();
    await w.get('[data-testid="new-task-button"]').trigger("click");
    await vi.dynamicImportSettled();
    await flushPromises();
    await w.get('[data-project-path="/work/app"]').trigger("click");
    await flushPromises();
    await w.get("#nt-input").setValue("Keep draft on failure");
    await flushPromises();

    await w.get(".nt-btn-launch").trigger("click");
    await flushPromises();
    launchRejecter?.(new Error("Antigravity window did not respond"));
    await flushPromises();

    expect(w.get('[data-step-id="create"]').attributes("data-step-state")).toBe("failed");
    expect(w.find('[data-testid="nt-progress-err"]').exists()).toBe(true);
    expect(w.get('[data-testid="nt-progress-err"]').text()).toContain("Antigravity window did not respond");

    // Clicking scrim while in error state with preserved draft stays open.
    await w.get('[data-testid="nt-sheet-scrim"]').trigger("click");
    await flushPromises();
    expect(w.find('[data-testid="nt-sheet"]').exists()).toBe(true);

    // Edit returns to Step 2 with the exact draft preserved.
    await w.get('[data-testid="nt-progress-edit"]').trigger("click");
    await flushPromises();
    expect(w.get<HTMLTextAreaElement>("#nt-input").element.value).toBe("Keep draft on failure");

    // Launch again, fail, and hit Retry directly from Step 3.
    await w.get(".nt-btn-launch").trigger("click");
    await flushPromises();
    launchRejecter?.(new Error("Temporary error"));
    await flushPromises();
    expect(w.find('[data-testid="nt-progress-retry"]').exists()).toBe(true);

    await w.get('[data-testid="nt-progress-retry"]').trigger("click");
    await flushPromises();
    expect(w.get('[data-step-id="create"]').attributes("data-step-state")).toBe("running");
  });

  it("moves focus out of the background composer, marks background inert, and preserves Step-3 tracking across neutral opens", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const w = await mountConsole();

    // Focus the background session interject textarea before opening the Sheet.
    const bgTextarea = w.get<HTMLTextAreaElement>(".ws-main textarea").element;
    bgTextarea.focus();
    expect(document.activeElement).toBe(bgTextarea);

    mocks.emitTauri("agents-goto", { newTask: true, project: "/work/app" });
    await vi.dynamicImportSettled();
    await flushPromises();
    expect(w.get(".ws-main").attributes("inert")).toBeDefined();
    expect(document.activeElement).not.toBe(bgTextarea);
    expect(w.get('[data-testid="nt-sheet"]').element.contains(document.activeElement)).toBe(true);

    // Launch locally, enter Step 3 wait, then fire a neutral agents-goto newTask (e.g. tray click).
    await w.get("#nt-input").setValue("Track across neutral open");
    await flushPromises();
    await w.get(".nt-btn-launch").trigger("click");
    await flushPromises();
    launchResolver?.();
    await flushPromises();
    expect(w.get('[data-step-id="wait"]').attributes("data-step-state")).toBe("running");

    mocks.emitTauri("agents-goto", { newTask: true });
    await flushPromises();

    // Pre-existing session and mismatched-kind session must NOT match; matching new antigravity session DOES match.
    const nowSecs = Math.floor(Date.now() / 1000);
    mocks.emitTauri("agents-updated", [
      {
        kind: "antigravity",
        sessionId: "s-existing",
        title: "Existing Session",
        cwd: "/work/app",
        startedAt: nowSecs,
        lastActivity: nowSecs,
        state: "working",
      },
      {
        kind: "claude",
        sessionId: "s-wrong-kind",
        title: "Other Agent",
        cwd: "/work/app",
        startedAt: nowSecs,
        lastActivity: nowSecs,
        state: "working",
      },
    ]);
    await flushPromises();
    expect(w.get('[data-step-id="wait"]').attributes("data-step-state")).toBe("running");

    mocks.emitTauri("agents-updated", [
      {
        kind: "antigravity",
        sessionId: "s-existing",
        title: "Existing Session",
        cwd: "/work/app",
        startedAt: 100,
        lastActivity: 200,
        state: "working",
      },
      {
        kind: "antigravity",
        sessionId: "s-matched-right",
        title: "Track across neutral open",
        cwd: "/work/app",
        startedAt: nowSecs,
        lastActivity: nowSecs,
        state: "working",
      },
    ]);
    await flushPromises();
    expect(w.get('[data-step-id="wait"]').attributes("data-step-state")).toBe("done");
    await vi.advanceTimersByTimeAsync(500);
    await flushPromises();
    expect(w.get(".ws-head-title").text()).toBe("Track across neutral open");
  });

  it("requires Edit on workspaceExpired and reports unmatched (not failed) if post-launched watch times out", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const w = await mountConsole();

    await w.get('.dev[data-host-id="mac-a"] .dev-head .plus-btn').trigger("click");
    await vi.dynamicImportSettled();
    await flushPromises();
    const optsReq = mocks.v7Sent.find((c) => c.op === "targetTask" && c.operation?.kind === "options")!;
    mocks.emitV7({
      event: "targetTaskResult",
      hostId: "mac-a",
      opId: optsReq.opId!,
      generation: optsReq.generation!,
      body: {
        reqId: optsReq.operation?.reqId,
        enabled: true,
        permissionMode: "agentDefault",
        workspaces: [{ id: "/remote/photo", label: "PhotoLab", subtitle: "/remote/photo", pinned: true }],
        agents: [{ kind: "antigravity", label: "Antigravity", ready: true, models: [] }],
      },
    });
    await flushPromises();

    await w.get('[data-project-path="/remote/photo"]').trigger("click");
    await flushPromises();
    await w.get("#nt-input").setValue("Remote workspace task");
    await flushPromises();
    await w.get(".nt-btn-launch").trigger("click");
    await flushPromises();

    const firstCreate = mocks.v7Sent.find((c) => c.op === "targetTask" && c.operation?.kind === "create")!;
    mocks.emitV7({
      event: "targetTaskResult",
      hostId: "mac-a",
      opId: firstCreate.opId!,
      generation: firstCreate.generation!,
      body: { clientMsgId: "m-exp", stage: "failed", reason: "workspaceExpired" },
    });
    await flushPromises();
    expect(w.find('[data-testid="nt-progress-err"]').exists()).toBe(true);
    // workspaceExpired refreshes the catalog -> disallow blind Retry, require Edit.
    expect(w.find('[data-testid="nt-progress-retry"]').exists()).toBe(false);
    expect(w.find('[data-testid="nt-progress-edit"]').exists()).toBe(true);

    // Reply to the refreshed options and edit -> relaunch -> launched -> 65s timeout => unmatched.
    const optReqs = mocks.v7Sent.filter((c) => c.op === "targetTask" && c.operation?.kind === "options");
    const refreshOpts = optReqs[optReqs.length - 1]!;
    mocks.emitV7({
      event: "targetTaskResult",
      hostId: "mac-a",
      opId: refreshOpts.opId!,
      generation: refreshOpts.generation!,
      body: {
        reqId: refreshOpts.operation?.reqId,
        enabled: true,
        permissionMode: "agentDefault",
        workspaces: [{ id: "/remote/photo", label: "PhotoLab", subtitle: "/remote/photo", pinned: true }],
        agents: [{ kind: "antigravity", label: "Antigravity", ready: true, models: [] }],
      },
    });
    await flushPromises();

    await w.get('[data-testid="nt-progress-edit"]').trigger("click");
    await flushPromises();
    await w.get(".nt-btn-launch").trigger("click");
    await flushPromises();
    const createReqs = mocks.v7Sent.filter((c) => c.op === "targetTask" && c.operation?.kind === "create");
    const secondCreate = createReqs[createReqs.length - 1]!;
    mocks.emitV7({
      event: "targetTaskResult",
      hostId: "mac-a",
      opId: secondCreate.opId!,
      generation: secondCreate.generation!,
      body: { clientMsgId: "m-ok", stage: "launched", launchTarget: "desktop" },
    });
    await flushPromises();
    expect(w.get('[data-step-id="wait"]').attributes("data-step-state")).toBe("running");

    await vi.advanceTimersByTimeAsync(65_000);
    await flushPromises();
    expect(w.find('[data-testid="nt-progress-unmatched"]').exists()).toBe(true);
    expect(w.find('[data-testid="nt-progress-err"]').exists()).toBe(false);
  });
});
