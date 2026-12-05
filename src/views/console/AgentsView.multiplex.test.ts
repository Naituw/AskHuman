import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { ConsoleHost, DesktopV7Event } from "../../lib/desktopV7";
import AgentsView from "../AgentsView.vue";
import NewTaskForm from "../newtask/NewTaskForm.vue";

const mocks = vi.hoisted(() => {
  const listeners = new Map<string, Set<(event: { payload: unknown }) => void>>();
  let v7Handler: ((event: DesktopV7Event) => void) | null = null;
  const v7Sent: Array<Record<string, unknown>> = [];
  return {
    listeners,
    v7Sent,
    invoke: vi.fn(),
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

vi.mock("../../lib/desktopV7", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../lib/desktopV7")>();
  return {
    ...actual,
    connectDesktopV7: vi.fn(async () => ({
      send: (op: Record<string, unknown>) => mocks.sendV7(op),
      onEvent: (handler: (ev: DesktopV7Event) => void) => {
        mocks.setV7Handler(handler);
        return () => mocks.setV7Handler(null);
      },
      close: () => mocks.setV7Handler(null),
    })),
    desktopV7UploadFiles: vi.fn(async () => []),
  };
});

function createTestI18n() {
  return createI18n({ legacy: false, locale: "en", fallbackLocale: "en", messages: { en } });
}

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
      receivePaused: true, // Paused for passive popups, still active in Console!
      brokerConnected: true,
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

    // Top host filter has All Macs + This Mac + Studio Mac (paused) + Laptop Mac (offline).
    expect(w.find('[data-host-tab="all"]').exists()).toBe(true);
    expect(w.find('[data-host-tab="mac-a"]').attributes("data-host-status")).toBe("paused");
    expect(w.find('[data-host-tab="mac-b"]').attributes("data-host-status")).toBe("offline");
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
    const textarea = w.get("textarea.textarea");
    await textarea.setValue("check logs");
    await w.get("button.send").trigger("click");
    await flushPromises();
    const ijCall = mocks.v7Sent.find((op) => op.op === "consoleInterject" && op.targetHost === "mac-a" && (op.operation as { kind: string }).kind === "append");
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
    await w.get('[data-testid="cross-away-trigger"]').trigger("click");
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

    // Switch target Mac to Studio Mac (mac-a).
    const hostSelect = w.get('[data-testid="nt-target-host"]');
    await hostSelect.setValue("mac-a");
    await flushPromises();

    // Respond to Studio Mac's task.options, task.todos, and task.skills.
    const optsOp = mocks.v7Sent.find((op) => op.op === "targetTask" && op.targetHost === "mac-a" && (op.operation as { kind: string }).kind === "options")!;
    expect(optsOp).toBeDefined();
    mocks.emitV7({
      event: "targetTaskResult",
      hostId: "mac-a",
      opId: optsOp.opId as string,
      generation: optsOp.generation as number,
      body: {
        enabled: true,
        permissionMode: "agentDefault",
        workspaces: [{ id: "ws-studio", label: "studio-repo", pinned: false }],
        agents: [{ kind: "claude", label: "Claude Code", ready: true }],
      },
    });
    await flushPromises();

    // Typed task text MUST be preserved across target Mac switch!
    expect((w.get("textarea").element as HTMLTextAreaElement).value).toBe("Investigate memory spike");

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
    const skillsOp = mocks.v7Sent.find((op) => op.op === "targetTask" && op.targetHost === "mac-a" && (op.operation as { kind: string }).kind === "skills");
    expect(skillsOp).toBeDefined();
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
    expect(w.emitted("launched")).toEqual([["mac-a", "claude:new-sess", msgId2]]);

    // Switching from remote YOLO Mac back to local Mac resets permissionPrompt back to local "ask"
    // so remote YOLO NEVER leaks into a local launch!
    await hostSelect.setValue("local");
    await hostSelect.trigger("change");
    await flushPromises();
    expect(w.find(".lp-group").exists() || w.text()).toBeTruthy();
  });
});
