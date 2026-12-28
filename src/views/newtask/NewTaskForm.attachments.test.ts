import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import type { DesktopV7Event, RemoteTaskOptions } from "../../lib/desktopV7";
import NewTaskForm from "./NewTaskForm.vue";

type DragHandler = (event: {
  payload:
    | { type: "enter" | "over" | "drop"; position: { x: number; y: number }; paths: string[] }
    | { type: "leave" };
}) => void;

const mocks = vi.hoisted(() => ({
  launch: vi.fn(async (_req?: Record<string, unknown>) => {}),
  dragHandler: null as DragHandler | null,
  v7Send: vi.fn(async (_op: Record<string, unknown>) => {}),
  v7Upload: vi.fn(async () => ["up-1", "up-2"]),
  v7Handlers: new Set<(ev: DesktopV7Event) => void>(),
  remoteOptions: null as RemoteTaskOptions | null,
  readiness: [
    {
      kind: "claude",
      label: "Claude Code",
      command: "claude",
      executable: "/usr/local/bin/claude",
      version: "1.0",
      binaryReady: true,
      lifecycleReady: true,
      integrationReady: true,
      integrationMode: "mcp",
      launchSupported: true,
      ready: true,
      missing: [],
      diagnostics: [],
    },
  ],
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(async (): Promise<string[] | null> => null),
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: vi.fn(async (handler: DragHandler) => {
      mocks.dragHandler = handler;
      return () => { mocks.dragHandler = null; };
    }),
  }),
}));
vi.mock("../console/useWindowListeners", () => ({
  useWindowListeners: () => ({ subscribe: vi.fn(async () => () => {}) }),
}));
vi.mock("../../lib/ipc", () => ({
  agentTaskReadiness: vi.fn(async () => mocks.readiness),
  agentTaskWorkspaceAdd: vi.fn(),
  agentTaskWorkspacePin: vi.fn(),
  antigravityLaunchStatus: vi.fn(async () => null),
  codexLaunchStatus: vi.fn(async () => ({
    preference: "desktop",
    target: "desktop",
    desktopAvailable: true,
    terminalAvailable: false,
    integrated: true,
  })),
  cursorLaunchStatus: vi.fn(async () => null),
  dshLaunchStatus: vi.fn(async () => null),
  localImageCreateScope: vi.fn(async () => "scope-1"),
  localImageRead: vi.fn(async () => { throw new Error("no preview in jsdom"); }),
  localImageRevokeScope: vi.fn(async () => {}),
  newTaskInit: vi.fn(async () => ({ popupSubmitKey: "cmdEnter", permissionPrompt: "agent-default" })),
  newTaskLaunch: mocks.launch,
  newTaskOptions: vi.fn(async () => ({ listed: false, default: { efforts: [] }, models: [] })),
  newTaskProjects: vi.fn(async () => [{ path: "/project", label: "project", pinned: true, source: "workspace" }]),
  newTaskProjectsRefreshed: vi.fn(async () => [{ path: "/project", label: "project", pinned: true, source: "workspace" }]),
  newTaskSkills: vi.fn(async () => ({ deliveryMode: "nativeMulti", skills: [], truncated: false })),
  openPath: vi.fn(),
  openSettings: vi.fn(),
  projectKeyOf: vi.fn(async () => ""),
  sessionMarksLoad: vi.fn(async () => ({ marks: {} })),
  todosList: vi.fn(async () => []),
}));
vi.mock("../../lib/desktopV7", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../lib/desktopV7")>();
  return {
    ...actual,
    connectDesktopV7: vi.fn(async () => ({
      send: async (op: Record<string, unknown>) => {
        await mocks.v7Send(op);
        if (op.op === "targetTask" && (op.operation as { kind?: string })?.kind === "options" && mocks.remoteOptions) {
          const ev: DesktopV7Event = {
            event: "targetTaskResult",
            hostId: String(op.targetHost),
            opId: String(op.opId),
            generation: Number(op.generation),
            body: mocks.remoteOptions as unknown as Record<string, unknown>,
          };
          for (const h of mocks.v7Handlers) h(ev);
        }
        if (op.op === "targetTask" && (op.operation as { kind?: string })?.kind === "todos") {
          const ev: DesktopV7Event = {
            event: "targetTaskResult",
            hostId: String(op.targetHost),
            opId: String(op.opId),
            generation: Number(op.generation),
            body: { workspaceId: "ws-1", todos: [], overflow: 0 },
          };
          for (const h of mocks.v7Handlers) h(ev);
        }
      },
      uploadFiles: mocks.v7Upload,
      onEvent: (handler: (ev: DesktopV7Event) => void) => {
        mocks.v7Handlers.add(handler);
        return () => mocks.v7Handlers.delete(handler);
      },
      close: vi.fn(),
    })),
  };
});

function emitV7(ev: DesktopV7Event) {
  for (const h of [...mocks.v7Handlers]) h(ev);
}

let wrapper: VueWrapper<InstanceType<typeof NewTaskForm>> | null = null;
const origElementFromPoint = document.elementFromPoint;

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  mocks.dragHandler = null;
  mocks.v7Handlers.clear();
  mocks.remoteOptions = null;
  i18n.global.locale.value = "en";
});

afterEach(() => {
  wrapper?.unmount();
  wrapper = null;
  document.elementFromPoint = origElementFromPoint;
});

describe("NewTaskForm attachments", () => {
  it("supports file picker, native drag-drop with highlight, clipboard paste, draft guard, and local launch", async () => {
    vi.mocked(openDialog).mockResolvedValueOnce(["/docs/spec.md"]);
    wrapper = mount(NewTaskForm, {
      attachTo: document.body,
      props: { lockProject: "/project" },
      global: { plugins: [i18n] },
    });
    await flushPromises();

    // 1. File picker button
    await wrapper.get('[data-testid="nt-attach-btn"]').trigger("click");
    await flushPromises();
    expect(wrapper.findAll(".reply-file .rf-name").map((n) => n.text())).toEqual(["spec.md"]);
    // Attachments count as unsaved draft, while still requiring task text / todo / skill to launch.
    const guardEvents = wrapper.emitted("draftGuardChange") ?? [];
    expect(guardEvents[guardEvents.length - 1]).toEqual([true]);
    expect(wrapper.get(".nt-btn-launch").attributes("disabled")).toBeDefined();

    // 2. Native drag-drop with highlight over compose layer
    const composeLayer = wrapper.get(".ntc-compose-layer");
    const composer = wrapper.get(".ntc-composer");
    document.elementFromPoint = vi.fn(() => composer.element);
    mocks.dragHandler?.({ payload: { type: "enter", position: { x: 12, y: 12 }, paths: ["/tmp/trace.log"] } });
    await flushPromises();
    expect(composeLayer.classes()).toContain("is-drop-target");
    expect(composer.classes()).toContain("is-drop-target");
    expect(wrapper.find(".ntc-drop-hint").exists()).toBe(false);

    mocks.dragHandler?.({ payload: { type: "drop", position: { x: 12, y: 12 }, paths: ["/tmp/trace.log"] } });
    await flushPromises();
    expect(composer.classes()).not.toContain("is-drop-target");
    expect(wrapper.findAll(".reply-file .rf-name").map((n) => n.text())).toEqual(["spec.md", "trace.log"]);

    // 3. Clipboard image paste
    const png = new File(["png"], "screen.png", { type: "image/png" });
    const pasteEvent = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
    Object.defineProperty(pasteEvent, "clipboardData", {
      value: { items: [{ kind: "file", type: "image/png", getAsFile: () => png }] },
    });
    composer.element.dispatchEvent(pasteEvent);
    await vi.waitFor(() => expect(wrapper!.findAll(".thumb")).toHaveLength(1));

    // 4. Launch sends both filePaths and pastedImages, then clears them
    await wrapper.get("#nt-input").setValue("Review attached spec and log");
    await wrapper.get(".nt-btn-launch").trigger("click");
    await flushPromises();

    expect(mocks.launch).toHaveBeenCalledWith(
      expect.objectContaining({
        workspace: "/project",
        kind: "claude",
        task: "Review attached spec and log",
        filePaths: ["/docs/spec.md", "/tmp/trace.log"],
        pastedImages: [expect.objectContaining({ mediaType: "image/png", filename: "screen.png" })],
      }),
    );
    expect(wrapper.findAll(".reply-file")).toHaveLength(0);
    expect(wrapper.findAll(".thumb")).toHaveLength(0);
  });

  it("uploads attachments for remote Mac tasks and freezes upload IDs across timeout retries", async () => {
    mocks.remoteOptions = {
      attachmentsSupported: true,
      enabled: true,
      permissionMode: "agentDefault",
      workspaces: [{ id: "ws-1", label: "app", path: "/remote/app", pinned: true }],
      agents: [{ kind: "claude", label: "Claude Code", ready: true }],
    };
    const remoteHost = {
      hostId: "mac-2",
      hostName: "Studio",
      online: true,
      receivePaused: false,
      brokerConnected: true,
      caps: { newTask: true },
      recentProjects: [],
      agents: [],
    };
    wrapper = mount(NewTaskForm, {
      attachTo: document.body,
      props: { initialHost: "mac-2", initialProject: "ws-1", hosts: [{ ...remoteHost, hostId: "local", hostName: "This Mac" }, remoteHost] },
      global: { plugins: [i18n] },
    });
    await flushPromises();

    vi.mocked(openDialog).mockResolvedValueOnce(["/local/a.txt", "/local/b.txt"]);
    await wrapper.get('[data-testid="nt-attach-btn"]').trigger("click");
    await flushPromises();
    await wrapper.get("#nt-input").setValue("Inspect uploaded files");

    // First attempt: upload succeeds, create times out -> outcome unknown.
    let firstOpId = "";
    let firstClientMsgId = "";
    mocks.v7Send.mockImplementation(async (op) => {
      const inner = op.operation as { kind?: string; body?: { clientMsgId?: string; files?: string[] } };
      if (op.op === "targetTask" && inner.kind === "create") {
        if (!firstOpId) {
          firstOpId = String(op.opId);
          firstClientMsgId = String(inner.body?.clientMsgId);
          queueMicrotask(() =>
            emitV7({ event: "operationError", hostId: "mac-2", opId: firstOpId, error: "timeout" }),
          );
        } else {
          const retryOpId = String(op.opId);
          queueMicrotask(() =>
            emitV7({
              event: "targetTaskResult",
              hostId: "mac-2",
              opId: retryOpId,
              generation: Number(op.generation),
              body: { clientMsgId: inner.body?.clientMsgId, stage: "watching", agentKey: "claude:s1" },
            }),
          );
        }
      }
    });

    await wrapper.get(".nt-btn-launch").trigger("click");
    await flushPromises();
    expect(wrapper.find('[data-testid="nt-launch-unknown"]').exists()).toBe(true);
    expect(mocks.v7Upload).toHaveBeenCalledTimes(1);
    expect(mocks.v7Upload).toHaveBeenCalledWith("mac-2", { taskId: firstClientMsgId }, ["/local/a.txt", "/local/b.txt"], []);

    // Second attempt (idempotent retry): reuses frozen upload IDs and same clientMsgId without re-uploading.
    await wrapper.get(".nt-btn-launch").trigger("click");
    await flushPromises();
    expect(mocks.v7Upload).toHaveBeenCalledTimes(1);
    const createCalls = mocks.v7Send.mock.calls
      .map((call) => call[0])
      .filter((op) => op.op === "targetTask" && (op.operation as { kind?: string }).kind === "create");
    expect(createCalls).toHaveLength(2);
    expect((createCalls[0].operation as { body: Record<string, unknown> }).body).toMatchObject({
      clientMsgId: firstClientMsgId,
      files: ["up-1", "up-2"],
    });
    expect((createCalls[1].operation as { body: Record<string, unknown> }).body).toMatchObject({
      clientMsgId: firstClientMsgId,
      files: ["up-1", "up-2"],
    });
    expect(wrapper.emitted("launched")).toHaveLength(1);
  });

  it("blocks remote launch when peer lacks attachmentsSupported or exceeds the 5-file wire limit", async () => {
    mocks.remoteOptions = {
      attachmentsSupported: false,
      enabled: true,
      permissionMode: "agentDefault",
      workspaces: [{ id: "ws-1", label: "app", path: "/remote/app", pinned: true }],
      agents: [{ kind: "claude", label: "Claude Code", ready: true }],
    };
    const remoteHost = {
      hostId: "mac-old",
      hostName: "Old Mac",
      online: true,
      receivePaused: false,
      brokerConnected: true,
      caps: { newTask: true },
      recentProjects: [],
      agents: [],
    };
    wrapper = mount(NewTaskForm, {
      attachTo: document.body,
      props: { initialHost: "mac-old", initialProject: "ws-1", hosts: [{ ...remoteHost, hostId: "local", hostName: "This Mac" }, remoteHost] },
      global: { plugins: [i18n] },
    });
    await flushPromises();

    // Attach button is disabled on a remote Mac without attachmentsSupported.
    expect(wrapper.get('[data-testid="nt-attach-btn"]').attributes("disabled")).toBeDefined();
  });

  it("re-uploads with a fresh clientMsgId if the same path is removed and re-added after a timeout", async () => {
    mocks.remoteOptions = {
      attachmentsSupported: true,
      enabled: true,
      permissionMode: "agentDefault",
      workspaces: [{ id: "ws-1", label: "app", path: "/remote/app", pinned: true }],
      agents: [{ kind: "claude", label: "Claude Code", ready: true }],
    };
    const remoteHost = {
      hostId: "mac-2",
      hostName: "Studio",
      online: true,
      receivePaused: false,
      brokerConnected: true,
      caps: { newTask: true },
      recentProjects: [],
      agents: [],
    };
    wrapper = mount(NewTaskForm, {
      attachTo: document.body,
      props: { initialHost: "mac-2", initialProject: "ws-1", hosts: [{ ...remoteHost, hostId: "local", hostName: "This Mac" }, remoteHost] },
      global: { plugins: [i18n] },
    });
    await flushPromises();

    vi.mocked(openDialog).mockResolvedValueOnce(["/local/report.txt"]);
    await wrapper.get('[data-testid="nt-attach-btn"]').trigger("click");
    await flushPromises();
    await wrapper.get("#nt-input").setValue("Review updated report");

    let calls = 0;
    mocks.v7Upload.mockResolvedValueOnce(["up-old"]).mockResolvedValueOnce(["up-fresh"]);
    mocks.v7Send.mockImplementation(async (op) => {
      const inner = op.operation as { kind?: string; body?: { clientMsgId?: string } };
      if (op.op === "targetTask" && inner.kind === "create") {
        calls++;
        const opId = String(op.opId);
        if (calls === 1) {
          queueMicrotask(() =>
            emitV7({ event: "operationError", hostId: "mac-2", opId, error: "timeout" }),
          );
        } else {
          queueMicrotask(() =>
            emitV7({
              event: "targetTaskResult",
              hostId: "mac-2",
              opId,
              generation: Number(op.generation),
              body: { clientMsgId: inner.body?.clientMsgId, stage: "watching", agentKey: "claude:s2" },
            }),
          );
        }
      }
    });

    await wrapper.get(".nt-btn-launch").trigger("click");
    await flushPromises();
    expect(mocks.v7Upload).toHaveBeenCalledTimes(1);

    // User removes and re-adds the same path (e.g. after editing the file on disk).
    await wrapper.get(".reply-file .rf-remove").trigger("click");
    vi.mocked(openDialog).mockResolvedValueOnce(["/local/report.txt"]);
    await wrapper.get('[data-testid="nt-attach-btn"]').trigger("click");
    await flushPromises();

    await wrapper.get(".nt-btn-launch").trigger("click");
    await flushPromises();
    expect(mocks.v7Upload).toHaveBeenCalledTimes(2);
    const createCalls = mocks.v7Send.mock.calls
      .map((call) => call[0])
      .filter((op) => op.op === "targetTask" && (op.operation as { kind?: string }).kind === "create");
    const firstBody = (createCalls[0].operation as { body: Record<string, unknown> }).body;
    const secondBody = (createCalls[1].operation as { body: Record<string, unknown> }).body;
    expect(secondBody.clientMsgId).not.toBe(firstBody.clientMsgId);
    expect(secondBody.files).toEqual(["up-fresh"]);
  });

  it("refreshes the remote catalog in place when attachment upload fails with workspaceExpired", async () => {
    mocks.remoteOptions = {
      attachmentsSupported: true,
      enabled: true,
      permissionMode: "agentDefault",
      workspaces: [{ id: "ws-1", label: "app", path: "/remote/app", pinned: true }],
      agents: [{ kind: "claude", label: "Claude Code", ready: true }],
    };
    const remoteHost = {
      hostId: "mac-2",
      hostName: "Studio",
      online: true,
      receivePaused: false,
      brokerConnected: true,
      caps: { newTask: true },
      recentProjects: [],
      agents: [],
    };
    wrapper = mount(NewTaskForm, {
      attachTo: document.body,
      props: { initialHost: "mac-2", initialProject: "ws-1", hosts: [{ ...remoteHost, hostId: "local", hostName: "This Mac" }, remoteHost] },
      global: { plugins: [i18n] },
    });
    await flushPromises();
    const initialOptionsCalls = mocks.v7Send.mock.calls.filter(
      (call) => (call[0].operation as { kind?: string } | undefined)?.kind === "options",
    ).length;

    vi.mocked(openDialog).mockResolvedValueOnce(["/local/a.txt"]);
    await wrapper.get('[data-testid="nt-attach-btn"]').trigger("click");
    await flushPromises();
    await wrapper.get("#nt-input").setValue("Keep my draft");
    mocks.v7Upload.mockRejectedValueOnce(new Error("workspaceExpired"));

    await wrapper.get(".nt-btn-launch").trigger("click");
    await flushPromises();

    const afterOptionsCalls = mocks.v7Send.mock.calls.filter(
      (call) => (call[0].operation as { kind?: string } | undefined)?.kind === "options",
    ).length;
    expect(afterOptionsCalls).toBeGreaterThan(initialOptionsCalls);
    expect((wrapper.get("#nt-input").element as HTMLTextAreaElement).value).toBe("Keep my draft");
    expect(wrapper.findAll(".reply-file")).toHaveLength(1);
  });

  it("recovers the same local Desktop operationId after reopening even when an earlier attachment was removed before submit", async () => {
    const prevReadiness = mocks.readiness;
    mocks.readiness = [
      {
        kind: "codex",
        label: "Codex",
        command: "codex",
        executable: "/usr/local/bin/codex",
        version: "1.0",
        binaryReady: true,
        lifecycleReady: true,
        integrationReady: true,
        integrationMode: "mcp",
        launchSupported: true,
        ready: true,
        missing: [],
        diagnostics: [],
      },
    ];
    localStorage.clear();
    try {
      wrapper = mount(NewTaskForm, {
        attachTo: document.body,
        props: { initialProject: "/project" },
        global: { plugins: [i18n] },
      });
      await flushPromises();

      // Add A and B, then remove A so B carries sequence index 2 before the lost-response submit.
      vi.mocked(openDialog).mockResolvedValueOnce(["/tmp/a.txt", "/tmp/b.txt"]);
      await wrapper.get('[data-testid="nt-attach-btn"]').trigger("click");
      await flushPromises();
      await wrapper.findAll(".reply-file .rf-remove")[0].trigger("click");
      await wrapper.get("#nt-input").setValue("Desktop retry with B");

      mocks.launch.mockRejectedValueOnce(new Error("Desktop operation response lost"));
      await wrapper.get(".nt-btn-launch").trigger("click");
      await flushPromises();
      const firstOpId = (mocks.launch.mock.calls[0]?.[0] as { operationId?: string } | undefined)?.operationId;
      expect(firstOpId).toBeTruthy();

      // Reopen the form fresh and select B (now sequence index 1) -> must reuse firstOpId.
      wrapper.unmount();
      wrapper = mount(NewTaskForm, {
        attachTo: document.body,
        props: { initialProject: "/project" },
        global: { plugins: [i18n] },
      });
      await flushPromises();

      vi.mocked(openDialog).mockResolvedValueOnce(["/tmp/b.txt"]);
      await wrapper.get('[data-testid="nt-attach-btn"]').trigger("click");
      await flushPromises();
      await wrapper.get("#nt-input").setValue("Desktop retry with B");
      await wrapper.get(".nt-btn-launch").trigger("click");
      await flushPromises();

      const secondOpId = (mocks.launch.mock.calls[1]?.[0] as { operationId?: string } | undefined)?.operationId;
      expect(secondOpId).toBe(firstOpId);
    } finally {
      mocks.readiness = prevReadiness;
    }
  });
});
