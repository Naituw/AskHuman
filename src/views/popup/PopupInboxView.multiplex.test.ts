import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { IosOp, PopupInboxRequest, PopupInit, RemoteOrigin } from "../../lib/types";
import InboxSidebar from "./InboxSidebar.vue";
import { groupPages } from "./requestPageProjection";
import PopupInboxView from "../PopupInboxView.vue";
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

  it("uses the generic computer icon for inbox filters and badges without a reported model", async () => {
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
          { id: "all", label: "All computers", count: 2 },
          { id: "local", label: "This computer", count: 1 },
          { id: "mac-a", label: "Studio Mac", count: 1 },
        ],
        macFilter: "all",
      },
      global: { plugins: [createTestI18n()] },
    });
    wrappers.push(w);

    expect(w.findAll(".inbox-mac-pill")).toHaveLength(3);
    expect(w.get(".inbox-mac-filters").attributes("aria-label")).toBe("Filter by computer");
    expect(w.get('[data-mac-filter="local"] .device-icon').attributes("data-device-icon")).toBe("pc");
    expect(w.find(".inbox-host-badge").text()).toBe("Studio Mac");
    expect(w.get(".inbox-host-badge .device-icon").attributes("data-device-icon")).toBe("pc");
    expect(w.find('[data-testid="inbox-row-host"]').text()).toBe("Studio Mac");

    await w.get('[data-mac-filter="mac-a"]').trigger("click");
    expect(w.emitted("filterMac")).toEqual([["mac-a"]]);
  });

  const deviceMenu = () => document.querySelector<HTMLElement>(".device-group-menu");
  const item = (action: string) => deviceMenu()!.querySelector<HTMLButtonElement>(`[data-device-action="${action}"]`);
  const actions = () => [...deviceMenu()!.querySelectorAll<HTMLElement>('[role="menuitem"]')].map(button => button.dataset.deviceAction);
  function workspaceSidebar(remoteOnly = false) {
    const local = makeRequest("local", 1, { project: "/work/app" });
    const remote = makeRequest("remote/a", 2, { project: "mac:mac-a:/work/app", origin: makeRemoteOrigin({ hostIcon: "mac-studio" }) });
    const requests = remoteOnly ? [remote] : [local, remote];
    const { projects } = groupPages(requests, requests.map(r => r.project), null,
      { visited: new Set(), drafts: new Set(), secondary: new Set() });
    const macFilters = [
      { id: "all", label: "All computers", count: requests.length },
      ...(remoteOnly ? [] : [{ id: "local", label: "This computer", count: 1 }]),
      { id: "mac-a", label: "Studio Mac", count: 1 },
    ];
    const w = mount(InboxSidebar, {
      attachTo: document.body,
      props: {
        persistent: true, projects, selectedId: requests[0].requestId, macFilters, macFilter: "all",
        arriving: new Set<string>(), flashed: new Set<string>(), blocked: false, motion: null, collapsingGroup: null,
      },
      global: { plugins: [createTestI18n()] },
    });
    wrappers.push(w);
    return { w, projects, macFilters };
  }

  it("lets a project source narrow the workspace and a device menu reveal hidden unread hosts", async () => {
    const { w, projects } = workspaceSidebar();
    expect(w.find(".inbox-mac-filters").exists()).toBe(false);
    expect(w.get(".workspace-counts").text()).not.toContain("All");
    expect(w.get(".workspace-counts span").text()).toBe("Asks 2");
    await w.findAll(".device-source")[1].trigger("click");
    expect(deviceMenu()).not.toBeNull();
    expect(w.emitted("filterMac")).toBeUndefined();
    expect(actions()).toEqual(["filter", "agents", "settings"]);
    item("filter")!.click();
    await flushPromises();
    expect(deviceMenu()).toBeNull();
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

  it("offers device actions without a filter when only one remote Mac has requests", async () => {
    const { w } = workspaceSidebar(true);
    await w.setProps({ macReceivePaused: { "mac-a": false } });
    const trigger = w.get("button.device-source");
    expect(trigger.text()).toBe("Studio Mac");
    expect(trigger.attributes("title")).toBe("Studio Mac options");
    expect(trigger.attributes("aria-haspopup")).toBe("menu");
    await trigger.trigger("click");
    await flushPromises();
    expect(w.emitted("deviceMenuOpen")).toEqual([["mac-a"]]);
    expect(deviceMenu()!.querySelector(".device-group-menu-title")?.textContent).toBe("Studio Mac");
    expect(deviceMenu()!.querySelector('[data-device-icon="mac-studio"]')).not.toBeNull();
    expect(deviceMenu()!.querySelector('[role="separator"]')).toBeNull();
    expect(actions()).toEqual(["agents", "toggleReceivePaused", "settings"]);
    expect(document.activeElement).toBe(item("agents"));
    item("agents")!.click();
    await flushPromises();
    expect(deviceMenu()).toBeNull();
    expect(w.emitted("deviceAction")).toEqual([["agents", "mac-a", "Studio Mac"]]);
    expect(w.emitted("filterMac")).toBeUndefined();
  });

  it("shows source counts, toggles remote reception, and returns focus on Escape", async () => {
    const { w, macFilters } = workspaceSidebar();
    await w.setProps({
      macFilters: macFilters.map(m => ({ ...m, count: m.id === "all" ? 4 : m.id === "local" ? 1 : 3 })),
      macReceivePaused: { local: true, "mac-a": false },
    });
    const [local, remote] = w.findAll(".device-source");
    expect(local.text()).toBe("This computer");
    await local.trigger("click");
    await flushPromises();
    expect(local.attributes("aria-expanded")).toBe("true");
    expect(remote.attributes("aria-expanded")).toBe("false");
    expect(actions()).toEqual(["filter", "agents", "settings"]);
    expect(item("filter")!.querySelector("small")?.textContent).toBe("1");
    expect(document.activeElement).toBe(item("filter"));
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await flushPromises();
    expect(deviceMenu()).toBeNull();
    expect(document.activeElement).toBe(local.element);
    expect(local.attributes("aria-expanded")).toBe("false");

    await remote.trigger("click");
    await remote.trigger("pointerdown");
    await remote.trigger("click");
    expect(deviceMenu()).toBeNull();
    expect(w.emitted("deviceMenuOpen")).toEqual([["local"], ["mac-a"]]);
    await remote.trigger("click");
    expect(actions()).toEqual(["filter", "agents", "toggleReceivePaused", "settings"]);
    expect(item("filter")!.querySelector("span")?.textContent).toBe("Show requests from Studio Mac only");
    expect(item("filter")!.querySelector("small")?.textContent).toBe("3");
    expect(item("toggleReceivePaused")!.textContent).toBe("Pause requests from this computer");
    item("toggleReceivePaused")!.click();
    await flushPromises();
    expect(deviceMenu()).toBeNull();
    await remote.trigger("click");
    await w.setProps({ macReceivePaused: { "mac-a": true } });
    expect(item("toggleReceivePaused")!.textContent).toBe("Resume requests from this computer");
    item("toggleReceivePaused")!.click();
    expect(w.emitted("deviceAction")).toEqual([["pause", "mac-a", "Studio Mac"], ["resume", "mac-a", "Studio Mac"]]);
    expect(w.emitted("filterMac")).toBeUndefined();
  });

  it("follows the device button and restores focus when the preceding project disappears", async () => {
    const { w, projects, macFilters } = workspaceSidebar();
    const remote = w.findAll(".device-source")[1];
    vi.spyOn(remote.element, "getBoundingClientRect").mockImplementation(() =>
      remote.element.closest(".inbox-group")!.previousElementSibling
        ? new DOMRect(240, 300, 80, 20) : new DOMRect(220, 100, 80, 20));
    await remote.trigger("click");
    await flushPromises();
    const menu = deviceMenu()!;
    vi.spyOn(menu, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 200, 150));
    expect(document.activeElement).toBe(item("filter"));
    await w.setProps({ projects: [projects[1]], macFilters: macFilters.filter(m => m.id !== "local") });
    await flushPromises();
    expect(deviceMenu()).toBe(menu);
    expect(menu.style.left).toBe("100px");
    expect(menu.style.top).toBe("124px");
    expect(document.activeElement).toBe(item("agents"));
  });

  it("dismisses the menu when blocked, filtered or removed and omits mixed and local-only sources", async () => {
    const { w, projects } = workspaceSidebar();
    expect(w.find(".inbox-row-host").exists()).toBe(false);
    const remote = w.findAll(".device-source")[1];
    await remote.trigger("click");
    await w.setProps({ blocked: true });
    expect(deviceMenu()).toBeNull();
    await w.setProps({ blocked: false });
    await remote.trigger("click");
    await w.setProps({ macFilter: "mac-a" });
    expect(deviceMenu()).toBeNull();
    expect(w.find(".device-source").exists()).toBe(false);
    await w.setProps({ macFilter: "all" });
    await w.findAll(".device-source")[1].trigger("click");
    await w.setProps({ projects: [projects[0]], macFilters: [] });
    expect(deviceMenu()).toBeNull();
    expect(w.find(".device-source").exists()).toBe(false);
    await w.setProps({ projects: [{ ...projects[1], rows: projects.flatMap(group => group.rows) }] });
    expect(w.find(".device-source").exists()).toBe(false);
    expect(w.findAll(".inbox-row-host").map(badge => badge.text())).toEqual(["Studio Mac"]);
  });

  async function openWorkspace() {
    vi.stubGlobal("CSS", { escape: (s: string) => s });
    const requests = [
      makeRequest("local", 1, { kind: "permission", interaction: { type: "confirm", request: {
        id: "local", title: "Run command?", context: [], detail: { summary: "Verify changes", bodyMd: "" },
        choices: [
          { id: "allow", label: "Allow once", description: "", role: "primary" },
          { id: "deny", label: "Deny", description: "", role: "destructive" },
        ],
        presentation: { type: "singleSelectSubmit", submitLabel: "Submit" },
        dismissActionId: "deny", createdAtMs: 1, expiresAtMs: 2,
      } } }),
      makeRequest("remote/a", 2, { project: "mac:mac-a:/work/app", origin: makeRemoteOrigin() }),
    ];
    const peer = { hostId: "mac-a", receivePaused: false };
    const readPeers = vi.fn(async () => ({ kind: "state", state: { macPeers: [{ ...peer }] } }));
    const setPaused = vi.fn(async (paused: boolean) => { peer.receivePaused = paused; });
    mocks.invoke.mockImplementation(async (command: string, args: { op: IosOp }) => {
      if (command === "popup_inbox_init") return { persistent: true, presented: true, recovered: false, requests, focusedRequestId: "local" };
      if (command === "popup_init") return { ...requests[0], theme: "light", alwaysOnTop: false, language: "en",
        sourceName: requests[0].source, projectName: "app", popupSubmitKey: "enter", warm: true };
      if (command === "todos_list") return [];
      if (command === "popup_update_state") return { available: false, pending: false };
      if (command === "popup_inbox_layout") return { revision: 1, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0 };
      if (command === "session_marks_load" || command === "session_marks_remote_load") return {};
      if (command === "ios_op") {
        if (args.op.op === "state") return readPeers();
        if (args.op.op === "macSetReceivePaused") return setPaused(args.op.paused);
      }
    });
    const w = mount(PopupInboxView, {
      attachTo: document.body,
      global: {
        plugins: [createTestI18n()],
        stubs: {
          InboxSettings: { template: "<div />", methods: { prepareClose: () => true } },
        },
      },
    });
    wrappers.push(w);
    await flushPromises();
    const sidebar = w.getComponent(InboxSidebar);
    async function choose(label: string, action: string) {
      await sidebar.findAll(".device-source").find(button => button.text() === label)!.trigger("click");
      await flushPromises();
      item(action)!.click();
      await flushPromises();
      expect(deviceMenu()).toBeNull();
    }
    return { w, sidebar, choose, peer, readPeers, setPaused };
  }

  it("leaves bare Enter on the device button and its menu to the browser while a permission is ready", async () => {
    const { w, sidebar } = await openWorkspace();
    await w.get(".confirm-options [role=radio]").trigger("click");
    const enter = (target: HTMLElement) => {
      target.focus();
      return target.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    };
    const trigger = sidebar.get<HTMLButtonElement>(".device-source").element;
    expect(enter(trigger)).toBe(true);
    trigger.click();
    await flushPromises();
    expect(enter(item("agents")!)).toBe(true);
    item("agents")!.click();
    await flushPromises();
    const submissions = () => mocks.invoke.mock.calls.filter(([command]) => command === "submit_confirm_action");
    expect(submissions()).toHaveLength(0);
    expect(enter(document.body)).toBe(false);
    await flushPromises();
    expect(submissions()).toHaveLength(1);
  });

  it("opens Agents and device settings for the chosen host and refreshes peers on leaving settings", async () => {
    const { sidebar, choose, peer, readPeers } = await openWorkspace();
    expect(readPeers).toHaveBeenCalledTimes(1);
    await choose("This computer", "agents");
    expect(mocks.invoke).toHaveBeenCalledWith("open_console_target", { targetHost: "local", session: null });
    await choose("This computer", "settings");
    expect(mocks.invoke).toHaveBeenCalledWith("open_settings", { tab: "remote/ios#channel-ios" });
    expect(readPeers).toHaveBeenCalledTimes(1);
    await choose("Studio Mac", "agents");
    expect(mocks.invoke).toHaveBeenCalledWith("open_console_target", { targetHost: "mac-a", session: null });
    await choose("Studio Mac", "settings");
    expect(mocks.invoke).toHaveBeenCalledWith("open_settings", { tab: "remote/ios#ios-macs" });
    expect(readPeers).toHaveBeenCalledTimes(3);
    mocks.emitEvent("popup-inbox-settings", "remote/ios#ios-macs");
    await flushPromises();
    peer.receivePaused = true;
    mocks.emitEvent("popup-inbox-close", undefined);
    await flushPromises();
    expect(readPeers).toHaveBeenCalledTimes(4);
    expect(sidebar.props("macReceivePaused")).toEqual({ "mac-a": true });
  });

  it("pauses and resumes the chosen Mac and reports the updated state", async () => {
    const { w, sidebar, choose } = await openWorkspace();
    expect(sidebar.props("macReceivePaused")).toEqual({ "mac-a": false });
    await choose("Studio Mac", "toggleReceivePaused");
    expect(mocks.invoke).toHaveBeenCalledWith("ios_op", { op: { op: "macSetReceivePaused", hostId: "mac-a", paused: true } });
    expect(sidebar.props("macReceivePaused")).toEqual({ "mac-a": true });
    expect(w.get(".inbox-notice").text()).toBe("Paused requests from Studio Mac");
    await choose("Studio Mac", "toggleReceivePaused");
    expect(mocks.invoke).toHaveBeenCalledWith("ios_op", { op: { op: "macSetReceivePaused", hostId: "mac-a", paused: false } });
    expect(sidebar.props("macReceivePaused")).toEqual({ "mac-a": false });
    expect(w.get(".inbox-notice").text()).toBe("Resumed requests from Studio Mac");
  });

  it.each(["before", "during"])("discards stale peer reads started %s a pause write", async when => {
    const { sidebar, choose, peer, readPeers, setPaused } = await openWorkspace();
    let finishWrite!: () => void;
    setPaused.mockImplementationOnce(paused => new Promise(resolve => {
      finishWrite = () => { peer.receivePaused = paused; resolve(); };
    }));
    if (when === "during") await choose("Studio Mac", "toggleReceivePaused");
    let finishRead!: () => void;
    readPeers.mockImplementationOnce(() => new Promise(resolve => {
      const snapshot = { ...peer };
      finishRead = () => resolve({ kind: "state", state: { macPeers: [snapshot] } });
    }));
    if (when === "before") await choose("Studio Mac", "toggleReceivePaused");
    else await sidebar.findAll(".device-source").find(button => button.text() === "Studio Mac")!.trigger("click");
    finishWrite();
    await flushPromises();
    expect(peer.receivePaused).toBe(true);
    finishRead();
    await flushPromises();
    expect(sidebar.props("macReceivePaused")).toEqual({ "mac-a": true });
  });

  it("warns and refreshes the peer state after a failed device update", async () => {
    const { w, sidebar, choose, readPeers, setPaused } = await openWorkspace();
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      setPaused.mockImplementationOnce(() => { throw new Error("offline"); });
      await choose("Studio Mac", "toggleReceivePaused");
      expect(warn).toHaveBeenCalledWith(expect.any(String), expect.any(Error));
      expect(w.get('.inbox-notice[role="alert"]').text()).toBe("Could not update computer settings");
      expect(readPeers).toHaveBeenCalledTimes(3);
      expect(sidebar.props("macReceivePaused")).toEqual({ "mac-a": false });
    } finally {
      warn.mockRestore();
    }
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

    // Uncached remote attachment chip is not draggable yet, never opens receiver-local paths,
    // and exposes the remote native menu on contextmenu.
    const chip = w.get(".attachment");
    expect(chip.attributes("draggable")).toBe("false");
    expect(chip.attributes("title")).toBe("report.pdf");
    await chip.trigger("contextmenu");
    expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_menu", { requestId: "remote/ask-todo", index: 0 });
    expect(mocks.invoke).not.toHaveBeenCalledWith("open_path", expect.anything());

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
