import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { PopupInboxRequest, PopupInit, RemoteOrigin } from "../../lib/types";
import InboxSidebar from "./InboxSidebar.vue";
import { groupPages } from "./requestPageProjection";
import PopupView from "../PopupView.vue";

const mocks = vi.hoisted(() => {
  const listeners = new Map<string, Set<(event: { payload: unknown }) => void>>();
  return {
    listeners,
    invoke: vi.fn(),
    emitEvent(name: string, payload: unknown) {
      for (const fn of listeners.get(name) ?? []) fn({ payload });
    },
    reset() {
      listeners.clear();
      this.invoke.mockReset();
    },
  };
});

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => mocks.invoke(...args),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    let set = mocks.listeners.get(name);
    if (!set) mocks.listeners.set(name, set = new Set());
    set.add(handler);
    return () => { set?.delete(handler); };
  }),
}));

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    setAlwaysOnTop: vi.fn(async () => {}),
    setTitle: vi.fn(async () => {}),
    label: "popup",
  }),
}));

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: vi.fn(async () => () => {}),
  }),
}));

vi.mock("@crabnebula/tauri-plugin-drag", () => ({
  startDrag: vi.fn(async () => {}),
}));

function makeRemoteOrigin(patch: Partial<RemoteOrigin> = {}): RemoteOrigin {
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

function makeRequest(id: string, sequence: number, patch: Partial<PopupInboxRequest> = {}, asyncNote = false): PopupInboxRequest {
  return {
    requestId: id,
    sequence,
    project: "/work/app",
    source: "Claude Code",
    lang: "en",
    createdAtMs: 1700000000000,
    agentKind: "claude",
    agentSessionId: "ns:sess:42",
    agentSessionTitle: "Session",
    interaction: {
      type: "ask",
      request: {
        id,
        isMarkdown: true,
        async: asyncNote,
        replyMode: asyncNote ? "interject" : undefined,
        selectOnly: false,
        single: false,
        outputFormat: "json",
        message: { text: `Body ${id}`, files: [] },
        questions: [{ message: `Question ${id}`, predefinedOptions: [] }],
      },
    },
    ...patch,
  };
}

function createTestI18n() {
  return createI18n({ legacy: false, locale: "en", fallbackLocale: "en", messages: { en } });
}

describe("Mac Multiplex P4 popup inbox and forms", () => {
  const wrappers: VueWrapper[] = [];

  beforeEach(() => {
    mocks.reset();
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      cb(0);
      return 1;
    });
  });

  afterEach(() => {
    wrappers.splice(0).forEach(w => w.unmount());
    vi.unstubAllGlobals();
  });

  it("isolates cross-host sessions with identical project/id/colon-sessionId and sorts originSequence 0 before 1", () => {
    const localAsk = makeRequest("local-1", 10, { project: "/work/app" });
    const macAAsk = makeRequest("remote/a-ask", 11, {
      project: "mac:mac-a:/work/app",
      origin: makeRemoteOrigin({ hostId: "mac-a", hostName: "Studio Mac", originRequestId: "r-1", originSequence: 1 }),
    });
    // Arrives later (higher local sequence 25) but has originSequence 0 (earlier on Origin!)
    const macANote0 = makeRequest("remote/a-note0", 25, {
      project: "mac:mac-a:/work/app",
      origin: makeRemoteOrigin({ hostId: "mac-a", hostName: "Studio Mac", originRequestId: "r-0", originSequence: 0 }),
    }, true);
    const macBAsk = makeRequest("remote/b-ask", 12, {
      project: "mac:mac-b:/work/app",
      origin: makeRemoteOrigin({ hostId: "mac-b", hostName: "Laptop Mac", originRequestId: "r-1", originSequence: 1 }),
    });

    const proj = groupPages(
      [localAsk, macAAsk, macANote0, macBAsk],
      ["/work/app", "mac:mac-a:/work/app", "mac:mac-b:/work/app"],
      null,
      { visited: new Set(), drafts: new Set(), secondary: new Set() },
    );

    expect(proj.projects).toHaveLength(3);
    const macAGroup = proj.projects.find(p => p.hostId === "mac-a")!;
    expect(macAGroup.displayProject).toBe("app");
    expect(macAGroup.hostName).toBe("Studio Mac");
    expect(macAGroup.rows).toHaveLength(1);
    // Note with originSequence 0 is folded BEFORE ask with originSequence 1.
    expect(macAGroup.rows[0].memberIds).toEqual(["remote/a-note0", "remote/a-ask"]);
    expect(macAGroup.rows[0].askId).toBe("remote/a-ask");
    // Mac B and Local never merge with Mac A even with identical agentSessionId "ns:sess:42".
    expect(proj.projects.find(p => p.hostId === "mac-b")!.rows[0].memberIds).toEqual(["remote/b-ask"]);
    expect(proj.projects.find(p => p.hostId === null)!.rows[0].memberIds).toEqual(["local-1"]);
  });

  it("renders Mac filter pills, displayProject, and per-row Mac badges in InboxSidebar", async () => {
    const localAsk = makeRequest("local-1", 1, { project: "/work/app" });
    const macAAsk = makeRequest("remote/a-1", 2, {
      project: "mac:mac-a:/work/app",
      origin: makeRemoteOrigin({ hostId: "mac-a", hostName: "Studio Mac" }),
    });
    const proj = groupPages(
      [localAsk, macAAsk],
      ["/work/app", "mac:mac-a:/work/app"],
      null,
      { visited: new Set(), drafts: new Set(), secondary: new Set() },
    );
    const w = mount(InboxSidebar, {
      props: {
        projects: proj.projects,
        selectedId: "local-1",
        arriving: new Set<string>(),
        flashed: new Set<string>(),
        blocked: false,
        motion: null,
        collapsingGroup: null,
        macFilters: [
          { id: "all", label: "All", count: 2 },
          { id: "local", label: "This Mac", count: 1 },
          { id: "mac-a", label: "Studio Mac", count: 1 },
        ],
        macFilter: "all",
      },
      global: { plugins: [createTestI18n()] },
    });
    wrappers.push(w);

    expect(w.findAll(".inbox-mac-pill")).toHaveLength(3);
    expect(w.find(".inbox-host-badge").text()).toBe("Studio Mac");
    expect(w.find('[data-testid="inbox-row-host"]').text()).toBe("Studio Mac");

    await w.get('[data-mac-filter="mac-a"]').trigger("click");
    expect(w.emitted("filterMac")).toEqual([["mac-a"]]);
  });

  it("lets a project source narrow the workspace and a device menu reveal hidden unread hosts", async () => {
    const local = makeRequest("local", 1, { project: "/work/app" });
    const remote = makeRequest("remote/a", 2, { project: "mac:mac-a:/work/app", origin: makeRemoteOrigin() });
    const { projects } = groupPages([local, remote], [local.project, remote.project], null,
      { visited: new Set(), drafts: new Set(), secondary: new Set() });
    const macFilters = [
      { id: "all", label: "All", count: 2 },
      { id: "local", label: "This Mac", count: 1 },
      { id: "mac-a", label: "Studio Mac", count: 1 },
    ];
    const w = mount(InboxSidebar, {
      props: {
        persistent: true, projects, selectedId: "local", macFilters, macFilter: "all",
        arriving: new Set<string>(), flashed: new Set<string>(), blocked: false, motion: null, collapsingGroup: null,
      },
      global: { plugins: [createTestI18n()] },
    });
    wrappers.push(w);
    expect(w.find(".inbox-mac-filters").exists()).toBe(false);
    expect(w.get(".workspace-wordmark").text()).toContain("AskHuman");
    expect(w.get(".workspace-counts").text()).not.toContain("All");
    expect(w.get(".workspace-counts span").text()).toBe("Asks 2");
    await w.findAll(".device-source")[1].trigger("click");
    expect(w.emitted("filterMac")).toEqual([["mac-a"]]);
    await w.setProps({ macFilter: "mac-a", projects: [projects[1]], filterDots: new Set(["local"]) });
    expect(w.find(".device-source").exists()).toBe(false);
    expect(w.get(".workspace-counts b").text()).toBe("Studio Mac");
    expect(w.get(".workspace-counts b").attributes("title")).toBe("Studio Mac");
    expect(w.get(".workspace-counts span").text()).toBe("Asks 1");
    await w.get(".workspace-counts.unread").trigger("click");
    await flushPromises();
    const menu = document.querySelector<HTMLElement>(".device-menu")!;
    expect(menu.querySelector('[aria-checked="true"]')?.getAttribute("data-mac-filter")).toBe("mac-a");
    expect(menu.querySelector('[data-mac-filter="local"] i')).toBeTruthy();
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await flushPromises();
    expect(document.querySelector(".device-menu")).toBeNull();
    await w.get(".workspace-counts").trigger("click");
    await flushPromises();
    document.querySelector<HTMLButtonElement>('.device-menu [data-mac-filter="all"]')!.click();
    expect(w.emitted("filterMac")).toEqual([["mac-a"], ["all"]]);
    expect(w.emitted("choose")).toBeUndefined();
  });

  it("shows remote target-Mac warning banner for both Permission and Ask-shaped Stop, and handles bodyState loading/failed/retry", async () => {
    const stopInit: PopupInit = {
      interaction: {
        type: "ask",
        request: {
          id: "remote/stop-1",
          isMarkdown: true,
          selectOnly: false,
          single: false,
          outputFormat: "json",
          message: { text: "Stop now?", files: [] },
          questions: [{ message: "Allow finish?", predefinedOptions: [] }],
        },
      },
      theme: "light",
      alwaysOnTop: false,
      sourceName: "Claude Code",
      project: "mac:mac-a:/work/app",
      projectName: "app",
      agentKind: "claude",
      language: "en",
      kind: "stop",
      origin: makeRemoteOrigin({ hostName: "Studio Mac", popupKind: "stop", bodyState: "loading" }),
    };

    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "popup_init") return stopInit;
      if (cmd === "popup_remote_todos_get") return { id: "p", found: true, rev: 1, name: "app", pending: [] };
      return null;
    });

    const w = mount(PopupView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();

    expect(w.find('[data-testid="popup-mac-badge"]').text()).toBe("Studio Mac");
    expect(w.find('[data-testid="remote-action-banner"]').text()).toContain("Studio Mac");
    expect(w.find('[data-testid="remote-body-banner"]').exists()).toBe(true);
    // Submit is disabled while bodyState === "loading".
    expect((w.vm as unknown as { ctx: { canSubmit: { value: boolean } } }).ctx.canSubmit.value).toBe(false);

    // Transition to failed -> Retry button calls popup_remote_retry_body.
    mocks.emitEvent("popup-body-state", { requestId: "remote/stop-1", status: "failed", error: "timeout" });
    await flushPromises();
    expect(w.find(".remote-body-retry").exists()).toBe(true);
    await w.find(".remote-body-retry").trigger("click");
    expect(mocks.invoke).toHaveBeenCalledWith("popup_remote_retry_body", { requestId: "remote/stop-1", generation: 1 });

    // Transition to ready -> submit enabled.
    mocks.emitEvent("popup-body-state", { requestId: "remote/stop-1", status: "ready", error: null });
    await flushPromises();
    expect(w.find('[data-testid="remote-body-banner"]').exists()).toBe(false);
    expect((w.vm as unknown as { ctx: { canSubmit: { value: boolean } } }).ctx.canSubmit.value).toBe(true);
  });

  it("routes remote todos without double-merging text and ends away mode on every Mac from a remote popup", async () => {
    const askInit: PopupInit = {
      interaction: {
        type: "ask",
        request: {
          id: "remote/ask-todo",
          isMarkdown: true,
          selectOnly: false,
          single: false,
          outputFormat: "json",
          escalated: "asked",
          message: {
            text: "Pick next step",
            files: [{ path: "remote:mac-a:a1", name: "report.pdf", size: 1024, isImage: false }],
          },
          questions: [{ message: "Any feedback?", predefinedOptions: [] }],
        },
      },
      theme: "light",
      alwaysOnTop: false,
      sourceName: "Claude Code",
      project: "mac:mac-a:/work/app",
      projectName: "app",
      agentKind: "claude",
      language: "en",
      kind: "ask",
      origin: makeRemoteOrigin({ hostId: "mac-a", hostName: "Studio Mac", popupKind: "ask", bodyState: "ready" }),
    };

    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "popup_init") return askInit;
      if (cmd === "popup_remote_todos_get") {
        return {
          id: "proj-1",
          found: true,
          rev: 1,
          name: "app",
          pending: [{ id: "td-1", text: "Fix flaky test", createdAtMs: 1 }],
        };
      }
      if (cmd === "popup_remote_todo_op") {
        return { clientMsgId: "op1", status: "ok", todoId: "td-2", list: null };
      }
      return null;
    });

    const w = mount(PopupView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();

    // Must fetch remote todos, never local todos_list.
    expect(mocks.invoke).toHaveBeenCalledWith("popup_remote_todos_get", { requestId: "remote/ask-todo" });
    expect(mocks.invoke).not.toHaveBeenCalledWith("todos_list", expect.anything());

    // Attachment chip is not draggable and never exposes local open_path / menu / reveal.
    const chip = w.get(".attachment");
    expect(chip.attributes("draggable")).toBe("false");
    expect(chip.attributes("title")).toBe("report.pdf");
    await chip.trigger("contextmenu");
    expect(mocks.invoke).not.toHaveBeenCalledWith("popup_preview_menu", expect.anything());

    // End away mode is not limited to the Mac the question came from: it ends every Mac that has it on.
    await w.get(".qr-banner-action").trigger("click");
    await flushPromises();
    expect(mocks.invoke).toHaveBeenCalledWith("away_end");
    expect(mocks.invoke).not.toHaveBeenCalledWith("away_end", expect.anything());

    // Pick remote todo and submit -> raw userInput WITHOUT double-merged todo line, plus todoIds.
    const ctx = (w.vm as unknown as {
      ctx: {
        toggleTodo: (id: string) => void;
        inputByQ: { value: string[] };
        submit: () => Promise<unknown>;
      };
    }).ctx;
    ctx.toggleTodo("td-1");
    ctx.inputByQ.value[0] = "Sounds good";
    await ctx.submit();
    await flushPromises();

    const submitCall = mocks.invoke.mock.calls.find(([cmd]) => cmd === "submit_popup");
    expect(submitCall).toBeDefined();
    const submission = (submitCall![1] as { submission: { answers: Array<{ userInput: string; todoIds?: string[] }> } }).submission;
    expect(submission.answers[0].userInput).toBe("Sounds good");
    expect(submission.answers[0].todoIds).toEqual(["td-1"]);
  });

  it("unlocks UI with localized timeout error and offers Dismiss locally on failed remote submission", async () => {
    const askInit: PopupInit = {
      interaction: {
        type: "ask",
        request: {
          id: "remote/ask-timeout",
          isMarkdown: true,
          selectOnly: false,
          single: false,
          outputFormat: "json",
          message: { text: "Deploy to staging?", files: [] },
          questions: [{ message: "Proceed?", predefinedOptions: [] }],
        },
      },
      theme: "light",
      alwaysOnTop: false,
      sourceName: "Claude Code",
      project: "mac:mac-a:/work/app",
      projectName: "app",
      agentKind: "claude",
      language: "en",
      kind: "ask",
      origin: makeRemoteOrigin({ hostId: "mac-a", hostName: "Studio Mac", popupKind: "ask", bodyState: "ready" }),
    };

    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "popup_init") return askInit;
      if (cmd === "popup_remote_todos_get") {
        return { id: "proj-1", found: true, rev: 1, name: "app", pending: [] };
      }
      if (cmd === "submit_popup") {
        throw "timeout";
      }
      return null;
    });

    const w = mount(PopupView, { global: { plugins: [createTestI18n()] } });
    wrappers.push(w);
    await flushPromises();

    const ctx = (w.vm as unknown as {
      ctx: {
        inputByQ: { value: string[] };
        submitting: { value: boolean };
        submit: () => Promise<unknown>;
      };
    }).ctx;
    ctx.inputByQ.value[0] = "Yes";
    await ctx.submit();
    await flushPromises();

    expect(ctx.submitting.value).toBe(false);
    const err = w.get(".popup-submission-error");
    expect(err.text()).toContain("Studio Mac");
    expect(err.text()).toContain("timed out");
    const dismissBtn = w.get(".remote-dismiss-btn");
    expect(dismissBtn.text()).toContain("Dismiss locally");

    await dismissBtn.trigger("click");
    await flushPromises();
    expect(mocks.invoke).toHaveBeenCalledWith("popup_remote_dismiss", { requestId: "remote/ask-timeout" });
  });
});
