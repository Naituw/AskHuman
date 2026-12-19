import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { PopupInboxRequest } from "../../lib/types";
import PopupInboxView from "../PopupInboxView.vue";
import PopupMember from "./PopupMember.vue";
import { answerTransition } from "./inboxTransition";
import type { InboxLayout } from "./usePopupCore";

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  listeners: new Map<string, Set<(event: { payload: unknown }) => void>>(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, convertFileSrc: (path: string) => path }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async (name: string, handler: (event: { payload: unknown }) => void) => {
  let listeners = mocks.listeners.get(name);
  if (!listeners) mocks.listeners.set(name, listeners = new Set());
  listeners.add(handler);
  return () => { listeners.delete(handler); };
} }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setAlwaysOnTop: vi.fn(), setFocus: vi.fn() }) }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }) }));
vi.mock("../../lib/platform", async original => ({
  ...(await original<typeof import("../../lib/platform")>()),
  isMac: true, desktopPlatform: "mac", primaryModifierPressed: (e: KeyboardEvent) => e.metaKey,
}));

const rect = { x: 566, y: 48, width: 320, height: 572 };
function note(id: string, sequence: number, session = "group"): PopupInboxRequest {
  const files = [0, 1].map(index => ({ name: `${id}-${index}.pdf`, path: `/tmp/${id}-${index}.pdf`, size: 1024, isImage: false }));
  return { requestId: id, sequence, project: "/project", source: "Codex", lang: "en", createdAtMs: sequence,
    agentKind: "codex", agentSessionId: session,
    interaction: { type: "ask", request: {
      id, isMarkdown: true, async: true, replyMode: "interject", selectOnly: true, single: true, outputFormat: "text",
      message: { text: `Note ${id}`, files }, questions: [{ message: "", predefinedOptions: [{ text: "Received", recommended: false }] }],
    } } };
}
function deferred<T = void>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(done => { resolve = done; });
  return { promise, resolve };
}
function emit(name: string, payload?: unknown) {
  for (const handler of mocks.listeners.get(name) ?? []) handler({ payload });
}
interface Args {
  requestId: string; index: number | null; version: number; generation: number; preview: boolean; revision: number;
  rect: typeof rect | null; mainExtent: number; finished: boolean; page?: string[];
}
const calls = (command: string) => mocks.invoke.mock.calls.filter(([name]) => name === command).map(([, args]) => args as Args);
const nativeCalls = () => calls("popup_preview_native");
const shows = () => nativeCalls().filter(call => call.index !== null);
const commands = () => mocks.invoke.mock.calls.map(([name]) => name);

describe("attachment ownership in the real inbox", () => {
  let wrapper: VueWrapper;
  let requests: PopupInboxRequest[];
  let intercept: (name: string, args: Args) => unknown;
  let hostNative: Args | null;
  let frames: Map<number, FrameRequestCallback>;
  let observers: ResizeObserverCallback[];
  let revision: number;
  let reducedMotion: boolean;
  const layout = (preview: boolean, mainWidth = 560): InboxLayout => ({
    revision: ++revision, sidebarWidth: 240, mainWidth, mainHeight: 620, previewWidth: preview ? 320 : 0,
    limited: false, frame: { width: preview ? mainWidth + 572 : mainWidth + 246, height: 620 },
    canvas: { left: 0, width: 2400, height: 620, frozen: true },
  });
  const activeShell = () => wrapper.get('.inbox-request[inert="false"] .popup-shell');
  const pill = (id: string, index: number) => activeShell().get(`.note-message[data-note-member="${id}"] .attachments .attachment[data-attachment-index="${index}"]`).element as HTMLElement;
  const panel = () => activeShell().get(".attachment-preview");
  const panelName = () => panel().get(".attachment-preview-name").text();
  const memberScope = (id: string) => wrapper.findAllComponents(PopupMember).find(w => w.props("scope").requestId === id)!.props("scope");
  const select = async (id: string) => { emit("popup-inbox-focus", id); await flushPromises(); };
  const end = async (id: string) => { emit("popup-inbox-terminal", { requestId: id, winner: "agent" }); await flushPromises(); };
  async function open(id: string, index = 0) {
    pill(id, index).click();
    await flushPromises();
    await vi.dynamicImportSettled();
  }
  async function close() { await panel().get(".attachment-preview-actions button:last-child").trigger("click"); await flushPromises(); }
  async function paint() {
    const callbacks = [...frames.values()]; frames.clear();
    callbacks.forEach(fn => fn(0));
    await flushPromises();
  }
  async function startSwapToGroup(choose = () => wrapper.get('[data-inbox-row="n1"]').trigger("click")) {
    reducedMotion = false;
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    await choose();
    await flushPromises();
    expect(wrapper.get('[data-inbox-request="out"]').attributes("data-answer-phase")).toBe("out");
    await vi.advanceTimersByTimeAsync(answerTransition.exit);
    await flushPromises();
  }
  async function start() {
    wrapper = mount(PopupInboxView, { attachTo: document.body,
      global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] } });
    await flushPromises();
    await paint();
    mocks.invoke.mockClear();
  }

  beforeEach(() => {
    mocks.listeners.clear();
    revision = 0;
    reducedMotion = true;
    hostNative = null;
    frames = new Map();
    observers = [];
    let frameId = 0;
    requests = [note("n1", 1), note("n2", 2), note("n3", 3)];
    intercept = () => undefined;
    vi.stubGlobal("CSS", { escape: (s: string) => s.replace(/[^a-z0-9_-]/gi, c => `\\${c}`) });
    vi.stubGlobal("matchMedia", () => ({ get matches() { return reducedMotion; }, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    vi.stubGlobal("requestAnimationFrame", (fn: FrameRequestCallback) => { frames.set(++frameId, fn); return frameId; });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => { frames.delete(id); });
    vi.stubGlobal("ResizeObserver", class {
      constructor(readonly callback: ResizeObserverCallback) {}
      observe(element: Element) { if (element.classList.contains("attachment-preview-native")) observers.push(this.callback); }
      unobserve() {}
      disconnect() {}
    });
    vi.stubGlobal("IntersectionObserver", class {
      observe() {}
      unobserve() {}
      disconnect() {}
      takeRecords() { return []; }
    });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      return DOMRect.fromRect(this.classList.contains("attachment-preview-native") ? rect : {});
    });
    mocks.invoke.mockReset();
    mocks.invoke.mockImplementation(async (command: string, args: Args) => {
      const replacement = intercept(command, args);
      if (command === "popup_preview_native") {
        if (replacement !== undefined) await replacement;
        hostNative = args;
        return;
      }
      if (command === "popup_inbox_activate") {
        if (replacement !== undefined) await replacement;
        hostNative = null;
        return { replyMode: "interject" };
      }
      if (replacement !== undefined) return replacement;
      switch (command) {
        case "popup_inbox_init": return { recovered: false, presented: true, requests, focusedRequestId: requests[0].requestId };
        case "popup_init": {
          const req = requests.find(request => request.requestId === args.requestId)!;
          return { theme: "light", alwaysOnTop: false, sourceName: "Codex", project: req.project,
            projectName: "project", language: "en", warm: true, popupSubmitKey: "cmdEnter",
            origin: req.origin, interaction: req.interaction };
        }
        case "popup_remote_todos_get": return { id: "proj-1", found: true, rev: 1, name: "project", pending: [] };
        case "popup_remote_seen": return undefined;
        case "popup_inbox_layout": return layout(args.preview);
        case "popup_inbox_resize_preview": return layout(true, args.mainExtent);
        case "popup_preview_read": return { ...args, content: { kind: "native" } };
        case "attachments_exist": return [true, true];
        case "popup_agent_resolved": return {};
        case "popup_update_state": return { available: false, pending: false };
        case "popup_app_active": return true;
        case "todos_list": return [];
      }
    });
  });

  afterEach(() => {
    wrapper?.unmount();
    vi.useRealTimers();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("keeps the answer visible through a failed import and opens a preview-only layout on retry", async () => {
    const loading = deferred();
    const fail = deferred();
    vi.doMock("./AttachmentPreviewPanel.vue", async () => {
      loading.resolve();
      await fail.promise;
      throw new Error("missing preview chunk");
    });
    const log = vi.spyOn(console, "error").mockImplementation(() => {});
    intercept = (command, args) => {
      if (command === "popup_inbox_init") return { recovered: false, presented: true, persistent: true, requests, focusedRequestId: "n1" };
      if (command === "popup_inbox_layout" && args.preview) return layout(true, 1);
    };
    await start();
    const answer = activeShell().get(".popup-main").element;
    pill("n2", 0).click();
    await loading.promise;
    await flushPromises();
    expect(wrapper.classes()).not.toContain("preview-only");
    expect(activeShell().get(".popup-main").element).toBe(answer);
    expect(activeShell().find(".attachment-preview").exists()).toBe(false);
    expect(calls("popup_inbox_layout")).toHaveLength(0);
    fail.resolve();
    await flushPromises();
    vi.doUnmock("./AttachmentPreviewPanel.vue");
    expect(log).toHaveBeenCalledWith("Attachment layout failed", expect.anything());
    expect(calls("popup_inbox_commit")).toHaveLength(0);
    await open("n2");
    expect(wrapper.classes()).toContain("preview-only");
    expect(panelName()).toBe("n2-0.pdf");
    expect(calls("popup_inbox_commit")).toHaveLength(1);
  });

  it.each(["note", "confirm", "expired confirm"])("preserves readiness for a %s when preview supersedes its layout", async kind => {
    await start();
    const arrival = note("c", 4, "other");
    if (kind !== "note") arrival.interaction = {
      type: "confirm", request: { id: "c", title: "Review", context: [], detail: { summary: "", bodyMd: "" },
        choices: [], presentation: { type: "singleSelectSubmit", submitLabel: "Continue" }, dismissActionId: "deny",
        createdAtMs: 1, expiresAtMs: Date.now() + 60_000 },
    };
    const pending = deferred<InboxLayout>();
    const finish = deferred();
    const stale = layout(false);
    intercept = (command, args) => {
      if (command === "popup_inbox_layout" && !args.preview) return pending.promise;
      if (command === "popup_inbox_finish" && args.revision !== stale.revision) return finish.promise;
    };
    emit("popup-inbox-show", arrival);
    await flushPromises();
    expect(calls("popup_inbox_layout").map(call => call.preview)).toEqual([false]);
    await open("n2");
    pending.resolve(stale);
    await flushPromises();
    expect(calls("popup_inbox_layout").map(call => call.preview)).toEqual([false, true]);
    expect(calls("popup_inbox_commit")).toEqual([{ revision: stale.revision + 1 }]);
    expect(calls("popup_show_window")).toEqual([]);
    expect(calls("confirm_popup_ready")).toEqual([]);
    if (kind === "expired confirm") emit("popup-inbox-terminal", { requestId: "c", winner: "agent" });
    finish.resolve();
    await flushPromises();
    const shown = kind === "expired confirm" ? [] : [{ requestId: "c" }];
    const receipts = kind === "confirm" ? [{ requestId: "c" }] : [];
    expect(calls("popup_show_window")).toEqual(shown);
    expect(calls("confirm_popup_ready")).toEqual(receipts);
    expect(calls("popup_inbox_finish")).toEqual([
      { revision: stale.revision, arrival: false }, { revision: stale.revision + 1, arrival: kind !== "note" },
    ]);
    emit("popup-inbox-reconcile");
    await flushPromises();
    expect(calls("popup_show_window")).toEqual(shown);
    expect(calls("confirm_popup_ready")).toEqual(receipts);
    expect(panelName()).toBe("n2-0.pdf");
    expect(wrapper.find(".inbox-error").exists()).toBe(false);
  });

  it("opens only n2's panel and waits for its measured native show before commit", async () => {
    await start();
    const representative = vi.fn(() => new Promise<void>(() => {}));
    memberScope("n1").nativePreviewSync!(representative);
    const holdShow = deferred();
    intercept = (command, args) => command === "popup_preview_native" && args.index !== null ? holdShow.promise : undefined;
    await open("n2", 1);
    expect(activeShell().findAll(".attachment-preview")).toHaveLength(1);
    expect(panelName()).toBe("n2-1.pdf");
    expect(calls("popup_preview_read")).toEqual([expect.objectContaining({ requestId: "n2", index: 1 })]);
    expect(wrapper.get('.inbox-request[inert="false"]').attributes("data-inbox-request")).toBe("n1");
    expect(calls("popup_inbox_activate")).toEqual([]);
    expect(calls("popup_inbox_layout").map(call => call.preview)).toEqual([true]);
    expect(shows()).toEqual([expect.objectContaining({ requestId: "n2", index: 1, rect })]);
    expect(representative).not.toHaveBeenCalled();
    expect(calls("popup_inbox_commit")).toEqual([]);
    holdShow.resolve();
    await flushPromises();
    expect(calls("popup_inbox_commit")).toHaveLength(1);
    expect(commands().indexOf("popup_preview_native")).toBeLessThan(commands().indexOf("popup_inbox_commit"));

    mocks.invoke.mockClear();
    emit("popup-inbox-reconcile");
    await flushPromises();
    expect(shows()).toEqual([expect.objectContaining({ requestId: "n2", index: 1, rect })]);
    expect(commands().indexOf("popup_preview_native")).toBeLessThan(commands().indexOf("popup_inbox_commit"));
    expect(representative).not.toHaveBeenCalled();
  });

  it("commits the first allocation while the file is still being read", async () => {
    await start();
    const read = deferred<object>();
    intercept = command => command === "popup_preview_read" ? read.promise : undefined;
    await open("n2", 1);
    expect(calls("popup_inbox_commit")).toHaveLength(1);
    expect(panel().find(".attachment-preview-native").exists()).toBe(false);
    expect(nativeCalls()).toEqual([]);
    read.resolve({ ...calls("popup_preview_read")[0], content: { kind: "native" } });
    await flushPromises();
    await paint();
    expect(shows()).toEqual([expect.objectContaining({ requestId: "n2", index: 1, rect })]);
  });

  it("keeps the divider through takeover and drops the old close and resize broadcast", async () => {
    await start();
    await open("n2");
    const oldScope = memberScope("n2");
    const resize = deferred<InboxLayout>();
    const prepared = deferred<InboxLayout>();
    intercept = command => {
      if (command === "popup_inbox_resize_preview") return resize.promise;
      if (command === "popup_inbox_layout") {
        expect(activeShell().find(".attachment-preview-divider").exists()).toBe(true);
        return prepared.promise;
      }
    };
    await activeShell().get(".attachment-preview-divider").trigger("keydown", { key: "ArrowRight" });
    await flushPromises();
    expect(calls("popup_inbox_resize_preview")).toEqual([{ requestId: "n2", mainExtent: 580, finished: true }]);
    await open("n3");
    expect(panelName()).toBe("n3-0.pdf");
    expect(activeShell().findAll(".attachment-preview-divider")).toHaveLength(1);
    expect(pill("n2", 0).classList.contains("selected")).toBe(false);
    const staleClose = oldScope.preview(false).catch(error => error);
    const staleResize = oldScope.preview(true, 900, true).catch(error => error);
    const staleAllocation = layout(true, 900);
    emit("popup-inbox-layout", staleAllocation);
    resize.resolve(staleAllocation);
    await flushPromises();
    expect(activeShell().element.getAttribute("style")).toContain("560px 6px 320px");
    expect(panelName()).toBe("n3-0.pdf");
    prepared.resolve(layout(true));
    await flushPromises();
    await Promise.all([staleClose, staleResize]);
    emit("popup-inbox-layout", staleAllocation);
    await flushPromises();
    expect(calls("popup_inbox_layout").map(call => call.preview)).toEqual([true, true]);
    expect(calls("popup_inbox_resize_preview")).toHaveLength(1);
    expect(activeShell().element.getAttribute("style")).toContain("560px 6px 320px");
    expect(panelName()).toBe("n3-0.pdf");
  });

  it("preserves n2's panel when n1 leaves and folds the column once when n2 leaves", async () => {
    await start();
    await open("n2", 1);
    const element = panel().element;
    mocks.invoke.mockClear();
    await end("n1");
    expect(wrapper.get('.inbox-request[inert="false"]').attributes("data-inbox-request")).toBe("n2");
    expect(panel().element).toBe(element);
    expect(panelName()).toBe("n2-1.pdf");
    expect(shows()).toEqual([expect.objectContaining({ requestId: "n2", index: 1 })]);
    expect(calls("popup_inbox_layout").map(call => call.preview)).toEqual([true]);
    mocks.invoke.mockClear();
    await end("n2");
    expect(activeShell().find(".attachment-preview").exists()).toBe(false);
    expect(activeShell().find(".attachment-preview-divider").exists()).toBe(false);
    expect(calls("popup_inbox_layout").map(call => call.preview)).toEqual([false]);
  });

  it("keeps the open window's columns until native has prepared the closed one", async () => {
    await start();
    await open("n2", 1);
    mocks.invoke.mockClear();
    // The page follows the window, never the request to close: before native has prepared the closed window, the
    // window is still wide and the main column must stay pinned to its open columns, or the reader's place jumps.
    const shell: Record<string, string> = {};
    intercept = command => {
      if (command === "popup_inbox_layout" || command === "popup_inbox_commit") shell[command] = activeShell().element.getAttribute("style") ?? "";
      return undefined;
    };
    await close();
    expect(calls("popup_inbox_layout").map(call => call.preview)).toEqual([false]);
    expect(shell.popup_inbox_layout).toContain("560px 6px 320px");
    expect(shell.popup_inbox_commit).toContain("grid-template-columns: 560px;");
    expect(activeShell().find(".attachment-preview-divider").exists()).toBe(false);
  });

  it("remembers each visit's owner and reads its native attachment again on return", async () => {
    requests.push(note("m1", 4, "other"), note("m2", 5, "other"));
    await start();
    await open("n2", 1);
    mocks.invoke.mockClear();
    await select("m1");
    expect(activeShell().find(".attachment-preview").exists()).toBe(false);
    expect(calls("popup_inbox_layout").map(call => call.preview)).toEqual([false]);

    await open("m2");
    expect(panelName()).toBe("m2-0.pdf");
    mocks.invoke.mockClear();
    await select("n1");
    expect(panelName()).toBe("n2-1.pdf");
    expect(calls("popup_preview_read")).toEqual([expect.objectContaining({ requestId: "n2", index: 1 })]);
    expect(calls("popup_inbox_layout").map(call => call.preview)).toEqual([true]);
    expect(shows()).toEqual([expect.objectContaining({ requestId: "n2", index: 1, rect })]);
  });

  it("settles the old hide before showing the new native owner, with no late old IPC", async () => {
    await start();
    await open("n2", 1);
    await paint();
    const oldObservers = [...observers];
    mocks.invoke.mockClear();
    const hide = deferred();
    intercept = (command, args) => command === "popup_preview_native" && args.requestId === "n2" && args.index === null
      ? hide.promise : undefined;
    await open("n3");
    await paint();
    expect(nativeCalls()).toEqual([expect.objectContaining({ requestId: "n2", index: null })]);
    expect(calls("popup_inbox_commit")).toEqual([]);
    expect(calls("popup_preview_cancel_read").map(call => call.requestId)).not.toContain("n2");
    expect(hostNative).toMatchObject({ requestId: "n2", index: 1 });
    hide.resolve();
    await flushPromises();
    expect(shows()).toEqual([expect.objectContaining({ requestId: "n3", index: 0, rect })]);
    expect(calls("popup_inbox_commit")).toHaveLength(1);
    const nativeCount = nativeCalls().length;
    for (const observer of oldObservers) observer([], {} as ResizeObserver);
    await paint();
    expect(nativeCalls().slice(nativeCount).some(call => call.requestId === "n2")).toBe(false);
    expect(hostNative).toMatchObject({ requestId: "n3", index: 0 });
  });

  it.each([false, true])("only repositions the still-open owner after the last reactivation (closed while waiting: %s)", async closed => {
    await start();
    await open("n2", 1);
    await paint();
    mocks.invoke.mockClear();
    const activation = deferred();
    intercept = (command, args) => command === "popup_inbox_activate" && args.requestId === "n1" ? activation.promise : undefined;
    emit("popup-app-active", false);
    emit("popup-app-active", true);
    await flushPromises();
    expect(calls("popup_inbox_activate").map(call => call.requestId)).toEqual(["n2", "n3", "n1"]);
    for (const observer of observers) observer([], {} as ResizeObserver);
    await paint();
    expect(shows()).toEqual([]);
    if (closed) await close();
    activation.resolve();
    await flushPromises();
    await paint();
    if (closed) {
      expect(shows()).toEqual([]);
      expect(activeShell().find(".attachment-preview").exists()).toBe(false);
    } else {
      expect(shows()).toEqual([expect.objectContaining({ requestId: "n2", index: 1, rect })]);
      expect(commands().lastIndexOf("popup_inbox_activate")).toBeLessThan(commands().indexOf("popup_preview_native"));
    }
  });

  it("releases native positioning when the app leaves again during activation", async () => {
    await start();
    await open("n2", 1);
    await paint();
    mocks.invoke.mockClear();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const activation = deferred();
    intercept = (command, args) => command === "popup_inbox_activate" && args.requestId === "n1" ? activation.promise : undefined;
    emit("popup-app-active", true);
    await flushPromises();
    expect(calls("popup_inbox_activate").map(call => call.requestId)).toEqual(["n2", "n3", "n1"]);
    emit("popup-app-active", false);
    activation.resolve();
    await flushPromises();
    expect(shows()).toEqual([]);

    for (const observer of observers) observer([], {} as ResizeObserver);
    await paint();
    expect(shows()).toEqual([expect.objectContaining({ requestId: "n2", index: 1, rect })]);
    expect(calls("popup_inbox_layout")).toHaveLength(0);
    expect(calls("popup_inbox_activate")).toHaveLength(3);
  });

  it("releases native positioning when layout rejects after activation", async () => {
    await start();
    await open("n2", 1);
    await paint();
    mocks.invoke.mockClear();
    intercept = command => command === "popup_inbox_layout" ? Promise.reject("test layout rejected") : undefined;
    await select("n1");
    expect(wrapper.get(".inbox-error").text()).toBe("test layout rejected");
    expect(calls("popup_inbox_activate").map(call => call.requestId)).toEqual(["n2", "n3", "n1"]);
    expect(calls("popup_inbox_commit")).toEqual([]);

    for (const observer of observers) observer([], {} as ResizeObserver);
    await paint();
    expect(shows()).toEqual([expect.objectContaining({ requestId: "n2", index: 1, rect })]);
    expect(calls("popup_inbox_layout")).toHaveLength(1);
  });

  it.each(["modal", "cancelBusy"])("blocks even the incoming native owner under %s", async blocker => {
    const outgoing = note("out", 0, "outgoing");
    if (blocker === "modal" && outgoing.interaction.type === "ask") outgoing.interaction.request.async = false;
    requests.unshift(outgoing);
    await start();
    await select("n1");
    await open("n2", 1);
    await select("out");
    const holdCommit = deferred();
    intercept = command => command === "popup_inbox_commit" ? holdCommit.promise : undefined;
    await startSwapToGroup();
    const scope = memberScope("n2");
    expect(wrapper.get('[data-inbox-request="n1"]').attributes("data-answer-phase")).toBe("prepare");
    expect(scope.blocked.value).toBe(true);
    expect(scope.nativePreviewBlocked!.value).toBe(false);
    expect(hostNative).toMatchObject({ requestId: "n2", index: 1 });

    mocks.invoke.mockClear();
    emit("popup-inbox-close");
    await flushPromises();
    await paint();
    expect(wrapper.find(".inbox-close-dialog").exists()).toBe(blocker === "modal");
    expect(scope.nativePreviewBlocked!.value).toBe(true);
    expect(nativeCalls()).toEqual([expect.objectContaining({ requestId: "n2", index: null })]);
    holdCommit.resolve();
    await flushPromises();
  });

  it("blocks a fading-in owner in the mini list and allows it during expansion", async () => {
    requests.unshift(note("out", 0, "outgoing"));
    await start();
    await select("n1");
    await open("n2", 1);
    await select("out");
    await startSwapToGroup(async () => memberScope("out").markLater!());
    const scope = memberScope("n2");
    const phase = () => wrapper.get('[data-inbox-request="n1"]').attributes("data-answer-phase");
    expect(phase()).toBe("in");
    expect(scope.nativePreviewBlocked!.value).toBe(false);

    scope.markLater!();
    await flushPromises();
    expect(wrapper.attributes("data-view")).toBe("collapsed");
    expect(phase()).toBe("in");
    expect(scope.active.value).toBe(false);
    expect(scope.nativePreviewBlocked!.value).toBe(true);

    const holdLayout = deferred<InboxLayout>();
    intercept = command => command === "popup_inbox_layout" ? holdLayout.promise : undefined;
    await select("n1");
    expect(wrapper.attributes("data-shifting")).toBe("yes");
    expect(phase()).toBe("in");
    expect(scope.blocked.value).toBe(true);
    expect(scope.active.value).toBe(true);
    expect(scope.nativePreviewBlocked!.value).toBe(false);
    holdLayout.resolve(layout(true));
    await flushPromises();
  });

  it.each([null, "n2"])("grants the incoming transition exception to precisely the sync target (%s)", async owner => {
    requests.unshift(note("out", 0, "outgoing"), note("hidden", 4, "hidden"));
    await start();
    await select("hidden");
    await select("n1");
    if (owner) await open(owner);
    await select("out");
    const holdCommit = deferred();
    const holdShow = deferred();
    const fallback = vi.fn(async () => {});
    memberScope("n1").nativePreviewSync!(fallback);
    intercept = (command, args) => command === "popup_inbox_commit" ? holdCommit.promise
      : command === "popup_show_window" && args.requestId === "n1" ? holdShow.promise : undefined;
    await end("out");
    const check = (phase: string) => {
      expect(wrapper.attributes("data-completion-phase")).toBe(phase);
      expect(memberScope("n1").nativePreviewBlocked!.value).toBe(owner !== null);
      expect(memberScope("n2").nativePreviewBlocked!.value).toBe(owner !== "n2");
      expect(memberScope("n3").nativePreviewBlocked!.value).toBe(true);
      expect(memberScope("out").nativePreviewBlocked!.value).toBe(true);
      expect(memberScope("hidden").nativePreviewBlocked!.value).toBe(true);
    };
    check("prepare");
    if (owner) expect(fallback).not.toHaveBeenCalled();
    else expect(fallback).toHaveBeenCalledTimes(1);
    holdCommit.resolve();
    await flushPromises();
    check("in");
    holdShow.resolve();
    await flushPromises();
  });

  it("moves attachment search and registration to n3 while keeping one find bar", async () => {
    intercept = (command, args) => command === "popup_preview_read"
      ? { ...args, content: { kind: "text", text: `shared ${args.requestId} text` } } : undefined;
    await start();
    const session = memberScope("n2").noteFind!.session.value;
    const register = vi.spyOn(session, "registerAttachmentFind");
    await open("n2");
    const firstAdapter = register.mock.calls.find(([id, adapter]) => id === "n2" && adapter)![1]!;
    const firstSearch = vi.spyOn(firstAdapter, "search");
    await open("n3");
    const thirdAdapter = register.mock.calls.find(([id, adapter]) => id === "n3" && adapter)![1]!;
    const thirdSearch = vi.spyOn(thirdAdapter, "search");
    const body = panel().get(".attachment-preview-body");
    (body.element as HTMLElement).focus();
    await body.trigger("keydown", { key: "f", metaKey: true });
    await flushPromises();
    await panel().get("input[type=search]").setValue("n3");
    await flushPromises();
    expect(register).toHaveBeenCalledWith("n2", null);
    expect(firstSearch).not.toHaveBeenCalled();
    expect(thirdSearch).toHaveBeenCalled();
    expect(panelName()).toBe("n3-0.pdf");
    expect(body.get("[data-popup-find]").text()).toBe("n3");
    expect(panel().get(".popup-find-count").text()).toBe("1/1");
    expect(activeShell().findAll(".popup-find-bar")).toHaveLength(1);
  });

  it("renders both annotation layers directly in the group's frame", async () => {
    requests.pop();
    await start();
    expect(activeShell().findAll(".an-layer")).toHaveLength(2);
    expect(activeShell().findAll(":scope > .an-layer")).toHaveLength(2);
  });

  it("reopens a remote image attachment across message switches and releases its scope only on terminal", async () => {
    const remoteImage: PopupInboxRequest = {
      requestId: "remote/r-img",
      sequence: 1,
      project: "mac:mac-a:/work/app",
      source: "Claude Code",
      lang: "en",
      createdAtMs: 1,
      agentKind: "claude",
      agentSessionId: "s-remote",
      origin: {
        kind: "remote",
        hostId: "mac-a",
        hostName: "Studio Mac",
        originRequestId: "orig-1",
        originProjectKey: "/work/app",
        displayProject: "app",
        originSequence: 1,
        agentKey: "claude:s-remote",
        popupKind: "ask",
        bodyState: "ready",
      },
      interaction: {
        type: "ask",
        request: {
          id: "remote/r-img",
          isMarkdown: true,
          selectOnly: false,
          single: false,
          outputFormat: "json",
          message: {
            text: "Inspect screenshot",
            files: [{ name: "shot.png", path: "remote:mac-a:a1", size: 2048, isImage: true }],
          },
          questions: [{ message: "Looks good?", predefinedOptions: [] }],
        },
      },
    };
    requests = [remoteImage, note("local-other", 2, "other-session")];
    intercept = (command, args) => {
      if (command === "popup_preview_read") {
        return {
          ...args,
          content: {
            kind: "image",
            url: `token-${args.requestId}-${args.index}-${args.generation}`,
            width: 320,
            height: 200,
            resource: { scope: `scope-${args.requestId}-${args.index}-${args.generation}`, byteLength: 2048, displayPixels: 64_000 },
          },
        };
      }
    };
    await start();

    // First view: reads the remote image once and renders it.
    (activeShell().get('.attachments .attachment[data-attachment-index="0"]').element as HTMLElement).click();
    await flushPromises();
    const firstRead = calls("popup_preview_read")[0];
    const expectedToken = `token-remote/r-img-0-${firstRead.generation}`;
    const expectedScope = `scope-remote/r-img-0-${firstRead.generation}`;
    expect(panel().get("img").attributes("src")).toBe(expectedToken);
    expect(calls("popup_preview_read")).toHaveLength(1);

    // Switch to another message and back while the preview stays open: keeps the same image without re-reading.
    await select("local-other");
    expect(calls("local_image_release_scope")).toHaveLength(0);
    await select("remote/r-img");
    expect(panel().get("img").attributes("src")).toBe(expectedToken);
    expect(calls("popup_preview_read")).toHaveLength(1);

    // Close preview, switch away and back, then reopen the same image: still reuses the cached image.
    await close();
    await select("local-other");
    await select("remote/r-img");
    (activeShell().get('.attachments .attachment[data-attachment-index="0"]').element as HTMLElement).click();
    await flushPromises();
    expect(panel().get("img").attributes("src")).toBe(expectedToken);
    expect(calls("popup_preview_read")).toHaveLength(1);
    expect(calls("local_image_release_scope")).toHaveLength(0);

    // Ending the remote request unmounts it and releases its local_image scope.
    await end("remote/r-img");
    expect(calls("local_image_release_scope")).toEqual([{ scope: expectedScope }]);
  });
});
