import { h, nextTick, onMounted } from "vue";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { PopupInboxRequest, PopupInboxSnapshot } from "../../lib/types";
import { arrivalTiming } from "./inboxArrival";

const landedAt = arrivalTiming.appear + arrivalTiming.first + arrivalTiming.second + arrivalTiming.fly;

const platform = vi.hoisted(() => ({ mac: false }));
vi.mock("../../lib/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/platform")>()),
  get isMac() { return platform.mac; },
}));
const mocks = vi.hoisted(() => ({ invoke: vi.fn(), focus: vi.fn(), pin: vi.fn(), handlers: new Map<string, (e: { payload: unknown }) => void>() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async (name: string, fn: (e: { payload: unknown }) => void) => {
  mocks.handlers.set(name, fn); return () => mocks.handlers.delete(name);
} }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setFocus: mocks.focus, setAlwaysOnTop: mocks.pin }) }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }) }));
vi.mock("./PopupMember.vue", () => ({ default: fakePopupMember(scope => {
  onMounted(() => scope.ready(scope.requestId));
}) }));
vi.mock("./PopupRegions.vue", () => ({ default: fakePopupRegions(scope =>
  h("div", { class: "popup-main" }, [h("textarea", { "data-editor": scope.requestId })])
) }));
import { fakePopupMember, fakePopupRegions } from "./PopupInboxView.testkit";
import InboxSidebar from "./InboxSidebar.vue";
import PopupInboxView from "../PopupInboxView.vue";

function request(id: string, sequence: number): PopupInboxRequest {
  return { requestId: id, sequence, project: "/project", source: "Codex", lang: "en", createdAtMs: 1,
    interaction: { type: "ask", request: { id, isMarkdown: true, selectOnly: false, single: false, outputFormat: "text",
      message: { text: id, files: [] }, questions: [] } } };
}
function noteRequest(id: string, sequence: number, noteAlert = false) {
  const note = request(id, sequence);
  if (note.interaction.type === "ask") Object.assign(note.interaction.request, { async: true, noteAlert });
  return note;
}
function rect(left: number, top: number, width: number, height: number) {
  return { left, top, width, height, right: left + width, bottom: top + height, x: left, y: top, toJSON: () => ({}) } as DOMRect;
}
describe("inbox arrival lifecycle", () => {
  let wrapper: VueWrapper | undefined, now: number, frameId: number, mainWidth: number, hidden: boolean, reduced: boolean;
  let snapshot: PopupInboxSnapshot;
  let initiallyActive: boolean;
  const frames = new Map<number, FrameRequestCallback>();
  beforeEach(() => {
    platform.mac = false;
    initiallyActive = true;
    vi.clearAllMocks(); mocks.handlers.clear(); frames.clear();
    now = 0; frameId = 0; mainWidth = 560; hidden = false; reduced = false;
    snapshot = { requests: [request("a", 1)], recovered: false, presented: true };
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    vi.spyOn(performance, "now").mockImplementation(() => now);
    vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
    vi.stubGlobal("CSS", { escape: (id: string) => id });
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => { frames.set(++frameId, cb); return frameId; });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
    vi.stubGlobal("matchMedia", () => ({ get matches() { return reduced; }, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      if (this.classList.contains("inbox-root")) return rect(0, 0, 1600, 620);
      if (this.classList.contains("popup-main")) return rect(606, 0, mainWidth, 620);
      if (this.classList.contains("inbox-sidebar")) return rect(360, 0, 240, 620);
      if (this.classList.contains("inbox-navigation")) return rect(360, 70, 240, 520);
      const row = this.closest<HTMLElement>(".inbox-row");
      if (row) {
        const index = [...row.parentElement!.parentElement!.querySelectorAll(".inbox-row")].indexOf(row);
        const scroll = row.closest(".inbox-navigation")!.scrollTop;
        if (this.classList.contains("inbox-avatar")) return rect(376, 110 + index * 72 - scroll, 22, 22);
        if (this.classList.contains("inbox-dot")) return rect(378, 115 + index * 72 - scroll, 6, 6);
        return rect(368, 100 + index * 72 - scroll, 224, 72);
      }
      return rect(0, 0, 560, 620);
    });
    mocks.invoke.mockImplementation(async (command: string, args?: { sidebar?: boolean }) => {
      if (command === "popup_inbox_init") return snapshot;
      if (command === "popup_app_active") return initiallyActive;
      if (command === "inbox_notification_status") return { supported: true, status: "notDetermined" };
      if (command === "popup_inbox_layout" || command === "popup_inbox_finish") return { revision: 1, mainWidth, mainHeight: 620,
        sidebarWidth: command === "popup_inbox_finish" ? 240 : args?.sidebar ? 240 : 0, previewWidth: 0, limited: false,
        frame: { x: 0, y: 0, width: 806, height: 620 }, canvas: { left: 606, frozen: false } };
    });
  });
  afterEach(() => { wrapper?.unmount(); wrapper = undefined; document.body.innerHTML = ""; vi.restoreAllMocks(); vi.unstubAllGlobals(); vi.useRealTimers(); });
  const flushSettings = vi.fn(async () => true);
  async function open() {
    wrapper = mount(PopupInboxView, { attachTo: document.body, global: {
      plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })],
      stubs: {
        UnreadRipple: true,
        teleport: true,
        SettingsView: {
          props: ["embedded"],
          template: '<div class="config-page">{{ embedded.address }}</div>',
          methods: { flushSettings },
        },
      },
    } });
    await flushPromises(); return wrapper;
  }
  async function emit(name: string, payload?: unknown) { mocks.handlers.get(name)!({ payload }); await flushPromises(); }
  async function step(time: number) {
    now = time; const batch = [...frames.values()]; frames.clear(); batch.forEach(cb => cb(time)); await nextTick();
  }
  const actions = () => mocks.invoke.mock.calls.filter(([name]) => name === "popup_workspace").map(([, args]) => args.action);
  const finishes = () => mocks.invoke.mock.calls.filter(([name]) => name === "popup_inbox_finish").map(([, args]) => args.arrival);
  it("pauses only a closed or minimized persistent workspace, including before its first reveal", async () => {
    snapshot = { persistent: true, requests: [], recovered: false };
    const view = await open();
    const paused = () => view.get(".inbox-root").element.hasAttribute("data-motion-paused");
    expect(paused()).toBe(true);
    await emit("popup-inbox-raised");
    expect(paused()).toBe(false);
    await emit("popup-app-active", false);
    expect(paused()).toBe(false);
    await emit("popup-inbox-minimized", true);
    expect(paused()).toBe(true);
    await emit("popup-inbox-minimized", false);
    expect(paused()).toBe(false);
    await emit("popup-inbox-close");
    expect(paused()).toBe(true);
    await emit("popup-inbox-raised");
    expect(paused()).toBe(false);
  });

  describe("settings in the workspace", () => {
    beforeEach(() => {
      HTMLDialogElement.prototype.showModal = function () { this.open = true; };
      HTMLDialogElement.prototype.close = function () { this.open = false; };
    });
    it("opens the cold destination only once, retargets and closes before the empty window", async () => {
      snapshot = { persistent: true, requests: [], recovered: false, settingsTab: "remote/telegram" };
      const view = await open();
      expect(actions()).toContainEqual({ kind: "reveal" });
      expect(view.get(".config-page").text()).toBe("remote/telegram");
      await emit("popup-inbox-settings", "popup#speech");
      await emit("popup-inbox-settings", "");
      expect(view.findAll(".inbox-settings")).toHaveLength(1);
      expect(view.get(".config-page").text()).toBe("popup#speech");
      expect(view.get(".settings-drag").attributes("data-tauri-drag-region")).toBeDefined();
      expect(view.get(".settings-title").attributes("data-tauri-drag-region")).toBeDefined();
      await emit("popup-inbox-close");
      expect(view.find("dialog").exists()).toBe(false);
      expect(actions()).not.toContainEqual({ kind: "close" });
      await emit("popup-inbox-close");
      expect(actions()).toContainEqual({ kind: "close" });
    });
    it("reveals a targeted test question over embedded Settings even with automatic raising off", async () => {
      snapshot = { persistent: true, requests: [request("a", 1)], recovered: false, focusedRequestId: "a", raiseOnAsk: false };
      const view = await open();
      await emit("popup-inbox-settings", "popup#persistent-inbox");
      const preview = request("preview", 2);
      if (preview.interaction.type === "ask") preview.interaction.request.setupProbe = true;
      await emit("popup-inbox-show", preview);
      expect(view.find(".config-page").exists()).toBe(true);
      mocks.invoke.mockClear();
      await emit("popup-inbox-focus", "preview");
      expect(flushSettings).toHaveBeenCalledOnce();
      expect(view.find(".config-page").exists()).toBe(false);
      expect(view.get('[data-inbox-row="preview"]').classes()).toContain("selected");
      expect(actions()).toContainEqual({ kind: "reveal" });
    });
    it("keeps the same settings page on failure and refuses an unsafe reload", async () => {
      snapshot = { persistent: true, requests: [], recovered: false, settingsTab: "popup" };
      const view = await open();
      flushSettings.mockResolvedValueOnce(false);
      await emit("popup-host-reload", { handoffId: "edit" });
      expect(mocks.invoke).toHaveBeenCalledWith("popup_inbox_reload_commit", { handoffId: "edit", snapshot: null });
      expect(view.get(".config-page").text()).toBe("popup");
      expect(actions()).not.toContainEqual({ kind: "settingsClosed" });
      await view.get(".settings-done").trigger("click");
      await flushPromises();
      expect(actions()).toContainEqual({ kind: "settingsClosed" });
    });
    it("omits the sidebar hidden behind Settings from flight measurements", async () => {
      snapshot = { persistent: true, requests: [request("a", 1)], recovered: false, focusedRequestId: "a" };
      const view = await open();
      await emit("popup-inbox-settings", "");
      expect(view.find(".inbox-settings").exists()).toBe(true);
      expect(view.find(".inbox-sidebar").exists()).toBe(true);
      await emit("popup-flight-targets", ["a"]);
      const action = actions().pop();
      expect(action?.kind).toBe("fly");
      expect(action.targets[0]).not.toHaveProperty("row");
    });
    it("preserves the selection, leaves new mail unread and jumps only on View", async () => {
      snapshot = { persistent: true, requests: [request("a", 1)], recovered: false, focusedRequestId: "a" };
      const view = await open();
      await emit("popup-app-active", true);
      const editor = view.get<HTMLTextAreaElement>("[data-editor=a]").element;
      editor.value = "saved draft";
      editor.focus();
      editor.setSelectionRange(1, 3);
      await emit("popup-inbox-settings", "");
      await emit("settings-updated", { inboxRaiseOnAsk: true });
      await emit("popup-app-active", false);
      expect(view.get(".inbox-root").attributes("inert")).toBeDefined();
      await emit("popup-inbox-show", request("b", 2));
      expect(actions().some(a => a.delivery === "raise")).toBe(false);
      await emit("popup-app-active", true);
      expect(view.get(".settings-arrivals").text()).toContain("1 new message");
      expect(view.get('[data-inbox-row="b"]').classes()).toContain("unread");
      await view.get(".settings-done").trigger("click");
      await flushPromises();
      expect(document.activeElement).toBe(editor);
      expect([editor.value, editor.selectionStart, editor.selectionEnd]).toEqual(["saved draft", 1, 3]);
      expect(view.get('[data-inbox-row="a"]').classes()).toContain("selected");
      expect(view.get('[data-inbox-row="b"]').classes()).toContain("unread");
      await emit("popup-inbox-settings", "");
      await emit("popup-inbox-show", request("c", 3));
      await view.get(".settings-arrivals button").trigger("click");
      await flushPromises();
      expect(view.find("dialog").exists()).toBe(false);
      expect(view.get('[data-inbox-row="c"]').classes()).toContain("selected");
    });
  });

  it("offers macOS notifications only when idle and follows the live preference without prompting", async () => {
    platform.mac = true;
    snapshot = { persistent: true, requests: [], recovered: false, focusedRequestId: "", systemNotifications: true };
    const view = await open();
    const hint = () => view.find(".notification-actions").exists();
    expect(hint()).toBe(true);
    await emit("settings-updated", { inboxSystemNotifications: false });
    expect(hint()).toBe(false);
    await emit("settings-updated", { inboxSystemNotifications: true });
    expect(hint()).toBe(true);
    await emit("popup-inbox-show", request("a", 1));
    expect(hint()).toBe(false);
    expect(mocks.invoke).not.toHaveBeenCalledWith("inbox_notification_request_permission");
  });

  it("keeps the empty list static on cold open and after reopening the sidebar", async () => {
    snapshot = { persistent: true, requests: [], recovered: false, focusedRequestId: "" };
    const view = await open();
    expect(view.get(".workspace-list-empty").attributes("data-empty-phase")).toBeUndefined();
    await view.get(".workspace-chrome > button:last-of-type").trigger("click");
    await flushPromises();
    expect(view.find(".inbox-sidebar").exists()).toBe(false);
    await view.get(".workspace-toggle").trigger("click");
    await flushPromises();
    expect(view.get(".workspace-list-empty").attributes("data-empty-phase")).toBeUndefined();
  });

  it("opens the empty workspace, keeps its tools after a round and never submits on close", async () => {
    snapshot = { persistent: true, requests: [], recovered: false, focusedRequestId: "" };
    const view = await open();
    expect(actions()).toContainEqual({ kind: "reveal" });
    expect(view.get(".workspace-empty").text()).toContain("All caught up");
    expect(view.get(".workspace-empty").attributes("data-tauri-drag-region")).toBe("deep");
    expect(view.get(".inbox-body").attributes("data-tauri-drag-region")).toBe("");
    // The list beside the page says what it is for rather than standing blank.
    expect(view.get(".inbox-sidebar .workspace-list-empty").text()).toBe("Questions and notes from your agents will show up here.");
    for (const tool of view.findAll(".workspace-tools button")) await tool.trigger("click");
    await flushPromises();
    expect(mocks.invoke.mock.calls.filter(([cmd]) => cmd.startsWith("open_")).map(([cmd]) => cmd))
      .toEqual(["open_console_target", "open_todos", "open_history", "open_settings"]);
    expect(view.findAll(".workspace-tools button")).toHaveLength(4);
    await emit("popup-inbox-show", request("a", 1));
    expect(view.find(".inbox-sidebar").exists()).toBe(true);
    expect(view.get(".workspace-list-empty").attributes("data-empty-phase")).toBe("out");
    expect(view.get(".inbox-group").classes()).toContain("inbox-group-arrive");
    await vi.advanceTimersByTimeAsync(139);
    expect(view.get(".workspace-list-empty").attributes("data-empty-phase")).toBe("out");
    await vi.advanceTimersByTimeAsync(1);
    expect(view.find(".workspace-list-empty").exists()).toBe(false);
    expect(view.get(".inbox-group").classes()).toContain("inbox-group-arrive");
    await vi.advanceTimersByTimeAsync(60);
    expect(view.get(".inbox-group").classes()).not.toContain("inbox-group-arrive");
    expect(view.find(".flag-archive").exists()).toBe(false);
    await emit("popup-inbox-close");
    expect(actions()).toContainEqual({ kind: "close" });
    expect(mocks.invoke.mock.calls.some(([command]) => ["submit_popup", "cancel_popup"].includes(command))).toBe(false);
    await emit("popup-inbox-focus", "");
    await emit("popup-inbox-terminal", { requestId: "a", winner: "phone" });
    expect(view.find(".workspace-empty").exists()).toBe(true);
    expect(view.get(".workspace-list-empty").attributes("data-empty-phase")).toBeUndefined();
    expect(view.findAll(".workspace-tools button")).toHaveLength(4);
    expect(actions().filter(a => a.kind === "reveal")).toHaveLength(2);
  });
  it("reveals a warm host's workspace on focus after switching to persistent mode", async () => {
    snapshot = { persistent: false, requests: [], recovered: false };
    await open();
    await emit("popup-inbox-mode", true);
    expect(actions()).not.toContainEqual({ kind: "reveal" });
    await emit("popup-inbox-focus", "");
    expect(actions()).toContainEqual({ kind: "reveal" });
  });
  it("keeps classic focus in the current round when persistent mode starts later", async () => {
    await open();
    await emit("popup-inbox-focus", "");
    expect(mocks.focus).toHaveBeenCalledOnce();
    await emit("popup-inbox-terminal", { requestId: "a", winner: "phone" });
    expect(mocks.invoke).toHaveBeenCalledWith("popup_inbox_idle");
    await emit("popup-inbox-mode", true);
    expect(actions()).not.toContainEqual({ kind: "reveal" });
  });
  it("animates the local last submission into the empty workspace, with its row collapsing throughout", async () => {
    snapshot = { persistent: true, requests: [request("a", 1)], recovered: false, focusedRequestId: "a" };
    const view = await open();
    await emit("popup-inbox-terminal", { requestId: "a", winner: "popup", completion: "submitted" });
    expect(view.get(".inbox-request").attributes("data-answer-phase")).toBe("out");
    expect(view.find(".workspace-empty").exists()).toBe(false);
    await vi.advanceTimersByTimeAsync(126);
    await flushPromises();
    expect(view.get(".workspace-empty").attributes("data-answer-phase")).toBe("in");
    expect(view.get(".inbox-entry").classes()).toContain("inbox-entry-collapse");
    expect(view.get(".workspace-list-empty").attributes("data-empty-phase")).toBe("in");
    expect(view.get(".workspace-counts").text()).toBe("Asks 0");
    await vi.advanceTimersByTimeAsync(174);
    await flushPromises();
    expect(view.find(".inbox-request").exists()).toBe(false);
    expect(view.get(".workspace-empty").attributes("data-answer-phase")).toBeUndefined();
    expect(view.find(".inbox-row").exists()).toBe(false);
    expect(view.get(".workspace-list-empty").attributes("data-empty-phase")).toBe("in");
    await vi.advanceTimersByTimeAsync(111);
    expect(view.get(".workspace-list-empty").attributes("data-empty-phase")).toBe("in");
    await vi.advanceTimersByTimeAsync(1);
    expect(view.get(".workspace-list-empty").attributes("data-empty-phase")).toBeUndefined();
  });

  it("zeros the collapsed list count when the empty page enters", async () => {
    snapshot = { persistent: true, requests: [request("a", 1)], recovered: false, focusedRequestId: "a" };
    const view = await open();
    await emit("popup-inbox-layout", { revision: 2, sidebarWidth: 0, mainWidth: 390, mainHeight: 620, previewWidth: 0 });
    await emit("popup-inbox-terminal", { requestId: "a", winner: "popup", completion: "submitted" });
    await vi.advanceTimersByTimeAsync(125);
    expect(view.get(".workspace-toggle").text()).toBe("1");
    await vi.advanceTimersByTimeAsync(1);
    expect(view.get(".workspace-toggle").text()).toBe("0");
    expect(view.get(".workspace-empty").attributes("data-answer-phase")).toBe("in");
  });

  async function cancelAll() {
    snapshot = { persistent: true, requests: [request("a", 1), request("b", 2)], recovered: false, focusedRequestId: "a" };
    const view = await open();
    view.getComponent(InboxSidebar).vm.$emit("cancelAll");
    await nextTick();
    await view.get(".inbox-cancel").trigger("click");
    await flushPromises();
    return view;
  }

  it("clears all local rows together and lets the list hint finish after removal", async () => {
    const view = await cancelAll();
    expect(view.get(".inbox-group-batch-clear").findAll(".inbox-row")).toHaveLength(2);
    expect(view.find(".workspace-list-empty").exists()).toBe(false);
    await vi.advanceTimersByTimeAsync(126);
    expect(view.get(".workspace-empty").attributes("data-answer-phase")).toBe("in");
    expect(view.get(".workspace-list-empty").attributes("data-empty-phase")).toBe("in");
    expect(view.get(".workspace-counts").text()).toBe("Asks 0");
    expect(view.findAll(".inbox-row")).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(174);
    expect(view.find(".inbox-row").exists()).toBe(false);
    expect(view.get(".workspace-list-empty").attributes("data-empty-phase")).toBe("in");
    await vi.advanceTimersByTimeAsync(112);
    expect(view.get(".workspace-list-empty").attributes("data-empty-phase")).toBeUndefined();
  });

  it("queues a newcomer behind a batch clear, preserves its body update, and ignores late cancellations", async () => {
    const view = await cancelAll();
    const remoteOrigin = {
      kind: "remote" as const, hostId: "mac-b", hostName: "Studio",
      originRequestId: "c", originProjectKey: "/work/app", displayProject: "app", popupKind: "ask",
    };
    const baseRemote: PopupInboxRequest = {
      ...request("c", 3),
      origin: { ...remoteOrigin, bodyState: "loading" },
    };
    const readyRemote: PopupInboxRequest = {
      ...baseRemote,
      interaction: {
        type: "ask",
        request: {
          id: "c", isMarkdown: true, selectOnly: false, single: false, outputFormat: "json",
          message: { text: "Loaded remote body", files: [] },
          questions: [{ message: "Loaded remote question", predefinedOptions: [] }],
        },
      },
      origin: { ...remoteOrigin, bodyState: "ready" },
    };
    await emit("popup-inbox-show", baseRemote);
    await emit("popup-body-state", { requestId: "c", status: "ready", show: readyRemote });
    expect(view.find('[data-inbox-row="c"]').exists()).toBe(false);
    await vi.advanceTimersByTimeAsync(300);
    await emit("popup-inbox-terminal", { requestId: "a", winner: "popup", completion: "cancelled" });
    expect(view.get(".inbox-group-arrive .inbox-row").attributes("data-inbox-row")).toBe("c");
    expect(view.get('[data-inbox-row="c"]').text()).toContain("Loaded remote question");
    expect(view.get(".workspace-list-empty").attributes("data-empty-phase")).toBe("out");
    expect(view.find('[data-editor="c"]').exists()).toBe(true);
  });

  it("scopes the empty-to-row arrival fade to the initial project group during bursts", async () => {
    snapshot = { persistent: true, requests: [], recovered: false, focusedRequestId: "" };
    const view = await open();
    await emit("popup-inbox-show", request("a", 1));
    await vi.advanceTimersByTimeAsync(150);
    await emit("popup-inbox-show", { ...request("b", 2), project: "/work/other" });
    expect(view.findAll(".inbox-group-arrive")).toHaveLength(1);
    expect(view.get(".inbox-group-arrive .inbox-row").attributes("data-inbox-row")).toBe("a");
  });

  it("animates a local cancellation into the successor and empty workspace in persistent mode", async () => {
    snapshot = { persistent: true, requests: [request("a", 1), request("b", 2)], recovered: false, focusedRequestId: "a" };
    const view = await open();
    await emit("popup-inbox-terminal", { requestId: "a", winner: "popup", completion: "cancelled" });
    expect(view.get('[data-inbox-request="a"]').attributes("data-answer-phase")).toBe("out");
    expect(view.get('.inbox-entry:has([data-inbox-row="a"])').classes()).toContain("inbox-entry-collapse");
    await vi.advanceTimersByTimeAsync(126);
    await flushPromises();
    expect(view.get('[data-inbox-request="b"]').attributes("data-answer-phase")).toBe("in");
    await vi.advanceTimersByTimeAsync(174);
    await flushPromises();
    expect(view.findAll(".inbox-row")).toHaveLength(1);

    await emit("popup-inbox-terminal", { requestId: "b", winner: "popup", completion: "cancelled" });
    expect(view.get('[data-inbox-request="b"]').attributes("data-answer-phase")).toBe("out");
    expect(view.find(".workspace-empty").exists()).toBe(false);
    await vi.advanceTimersByTimeAsync(126);
    await flushPromises();
    expect(view.get(".workspace-empty").attributes("data-answer-phase")).toBe("in");
    expect(view.get(".inbox-entry").classes()).toContain("inbox-entry-collapse");
    await vi.advanceTimersByTimeAsync(174);
    await flushPromises();
    expect(view.find(".inbox-request").exists()).toBe(false);
    expect(view.get(".workspace-empty").attributes("data-answer-phase")).toBeUndefined();
  });
  it("goes straight to a newcomer during the last answer's exit", async () => {
    snapshot = { persistent: true, requests: [request("a", 1)], recovered: false, focusedRequestId: "a" };
    const view = await open();
    await emit("popup-inbox-terminal", { requestId: "a", winner: "popup", completion: "sent" });
    await emit("popup-inbox-show", request("b", 2));
    await vi.advanceTimersByTimeAsync(126);
    await flushPromises();
    expect(view.find(".workspace-empty").exists()).toBe(false);
    expect(view.get('[data-inbox-request="b"]').attributes("data-answer-phase")).toBe("in");
  });

  it("keeps a remote newcomer's ready body when it arrives during a single-row exit", async () => {
    snapshot = { persistent: true, requests: [request("a", 1)], recovered: false, focusedRequestId: "a" };
    const view = await open();
    const remoteOrigin = {
      kind: "remote" as const, hostId: "mac-b", hostName: "Studio",
      originRequestId: "b", originProjectKey: "/work/app", displayProject: "app", popupKind: "ask",
    };
    const loadingRemote: PopupInboxRequest = {
      ...request("b", 2),
      interaction: {
        type: "ask",
        request: {
          id: "b", isMarkdown: true, selectOnly: false, single: false, outputFormat: "json",
          message: { text: "Loading stub", files: [] },
          questions: [{ message: "Loading stub question", predefinedOptions: [] }],
        },
      },
      origin: { ...remoteOrigin, bodyState: "loading" },
    };
    const readyRemote: PopupInboxRequest = {
      ...loadingRemote,
      interaction: {
        type: "ask",
        request: {
          id: "b", isMarkdown: true, selectOnly: false, single: false, outputFormat: "json",
          message: { text: "Full remote body", files: [] },
          questions: [{ message: "Full remote question", predefinedOptions: [] }],
        },
      },
      origin: { ...remoteOrigin, bodyState: "ready" },
    };
    const rowOrigin = () => view.getComponent(InboxSidebar).props("projects")
      .flatMap(g => g.rows).find(r => r.representativeId === "b")?.face.origin;

    await emit("popup-inbox-terminal", { requestId: "a", winner: "popup", completion: "sent" });
    await emit("popup-inbox-show", loadingRemote);
    await emit("popup-body-state", { requestId: "b", status: "ready", show: readyRemote });
    await vi.advanceTimersByTimeAsync(300);
    await flushPromises();

    expect(rowOrigin()).toMatchObject({ kind: "remote", bodyState: "ready" });
    expect(view.get('[data-inbox-row="b"]').text()).toContain("Full remote question");
    expect(view.get('[data-inbox-row="b"]').text()).not.toContain("Loading stub question");
    expect(view.find('[data-editor="b"]').exists()).toBe(true);

    // A stale loading re-delivery must not regress an already-ready remote request.
    await emit("popup-inbox-show", loadingRemote);
    expect(rowOrigin()).toMatchObject({ kind: "remote", bodyState: "ready" });
    expect(view.get('[data-inbox-row="b"]').text()).toContain("Full remote question");
  });

  it("preserves a failed remote body state on an early arrival during a single-row exit", async () => {
    snapshot = { persistent: true, requests: [request("a", 1)], recovered: false, focusedRequestId: "a" };
    const view = await open();
    const remoteOrigin = {
      kind: "remote" as const, hostId: "mac-b", hostName: "Studio",
      originRequestId: "b", originProjectKey: "/work/app", displayProject: "app", popupKind: "ask",
    };
    const loadingRemote: PopupInboxRequest = {
      ...request("b", 2),
      origin: { ...remoteOrigin, bodyState: "loading" },
    };
    const rowOrigin = () => view.getComponent(InboxSidebar).props("projects")
      .flatMap(g => g.rows).find(r => r.representativeId === "b")?.face.origin;

    await emit("popup-inbox-terminal", { requestId: "a", winner: "popup", completion: "sent" });
    await emit("popup-inbox-show", loadingRemote);
    await emit("popup-inbox-show", loadingRemote);
    await emit("popup-body-state", { requestId: "b", status: "failed" });
    await vi.advanceTimersByTimeAsync(300);
    await flushPromises();

    expect(rowOrigin()).toMatchObject({ kind: "remote", bodyState: "failed" });
  });
  it("skips the empty transition and full-screen flight with reduced motion", async () => {
    reduced = true;
    snapshot = { persistent: true, requests: [], recovered: false, focusedRequestId: "" };
    const view = await open();
    await emit("popup-inbox-show", request("a", 1));
    expect(view.find(".inbox-group-arrive").exists()).toBe(false);
    expect(view.find(".workspace-list-empty").exists()).toBe(false);
    expect(actions().find(a => a.arrival)?.animate).toBe(false);
    await emit("popup-inbox-terminal", { requestId: "a", winner: "popup", completion: "sent" });
    expect(view.get(".workspace-list-empty").attributes("data-empty-phase")).toBeUndefined();
    expect(view.find(".inbox-request").exists()).toBe(false);
    expect(view.get(".workspace-empty").attributes("data-answer-phase")).toBeUndefined();
  });
  it("keeps a covered inbox expanded even for quiet messages with auto-raise enabled", async () => {
    snapshot = { persistent: true, raiseOnAsk: true, requests: [request("a", 1)], recovered: false, focusedRequestId: "a" };
    const view = await open();
    await emit("popup-app-active", false);
    hidden = true;
    await emit("popup-inbox-show", noteRequest("n", 2));
    expect(actions().find(a => a.arrival)).toMatchObject({ arrival: "n", expanded: true, delivery: "quiet" });
    await emit("popup-flight-targets", ["n"]);
    expect(actions().pop()).toEqual({ kind: "fly", targets: [{ id: "n", x: 27, y: 193, row: { x: 8, y: 172, width: 224, height: 72 } }] });
    expect(view.get('[data-inbox-row="n"]').classes()).toContain("unread");
    expect(view.get('[data-inbox-row="a"]').classes()).toContain("selected");
    expect(mocks.focus).not.toHaveBeenCalled();
    await emit("popup-inbox-layout", { revision: 2, sidebarWidth: 0, mainWidth: 390, mainHeight: 620, previewWidth: 0 });
    expect(actions().pop()).toStrictEqual({ kind: "fly", targets: [{ id: "n", x: 280, y: 310 }] });
  });
  it("clips a flight row to the navigation viewport on retarget", async () => {
    snapshot = { persistent: true, requests: [request("a", 1)], recovered: false, focusedRequestId: "a" };
    const view = await open();
    await emit("popup-flight-targets", ["a"]);
    view.get(".inbox-navigation").element.scrollTop = 40;
    await emit("popup-flight-targets", ["a"]);
    expect(actions().pop().targets[0]).toEqual({ id: "a", x: 27, y: 81, clipTop: 10, row: { x: 8, y: 70, width: 224, height: 62 } });
  });
  it("excludes an overlapping attachment preview drawer from the measured row", async () => {
    snapshot = { persistent: true, requests: [request("a", 1)], recovered: false, focusedRequestId: "a" };
    const view = await open();
    const preview = document.createElement("aside");
    preview.className = "attachment-preview drawer";
    preview.getBoundingClientRect = () => rect(520, 8, 280, 604);
    view.get(".inbox-body").element.appendChild(preview);
    await emit("popup-flight-targets", ["a"]);
    expect(actions().pop()).toEqual({ kind: "fly", targets: [{ id: "a", x: 27, y: 121, row: { x: 8, y: 100, width: 152, height: 72 } }] });
    preview.getBoundingClientRect = () => rect(360, 8, 440, 604);
    await emit("popup-flight-targets", ["a"]);
    expect(actions().pop()).toStrictEqual({ kind: "fly", targets: [{ id: "a", x: 27, y: 121 }] });
    preview.remove();
  });
  it("tracks a non-activating notification fallback without requesting focus", async () => {
    initiallyActive = false;
    snapshot = { persistent: true, requests: [request("a", 1)], recovered: false };
    const view = await open();
    await emit("popup-inbox-raised");
    await emit("popup-inbox-show", request("b", 2));
    expect(actions()).toContainEqual(expect.objectContaining({ arrival: "b", expanded: true }));
    expect(actions().some(a => a.kind === "reveal")).toBe(false);
    expect(view.get('[data-inbox-row="a"]').classes()).toContain("unread");
    expect(mocks.focus).not.toHaveBeenCalled();
  });

  describe("closing the persistent workspace", () => {
    async function closeWith(requests: PopupInboxRequest[], raiseOnAsk: boolean) {
      snapshot = { persistent: true, recovered: false, requests, raiseOnAsk, focusedRequestId: requests[0]?.requestId ?? "" };
      await open();
      await emit("popup-inbox-close");
      expect(actions()).toContainEqual({ kind: "close" });
    }
    const arrival = (id: string) => actions().find(a => a.arrival === id);

    it("reopens an empty workspace in place only for the first ask", async () => {
      await closeWith([], false);
      await emit("popup-inbox-show", request("a", 1));
      expect(arrival("a")).toMatchObject({ kind: "update", delivery: "normal", reopenInPlace: true });
      await emit("popup-inbox-show", request("b", 2));
      expect(arrival("b")).toMatchObject({ expanded: true, delivery: "normal" });
      expect(arrival("b")).not.toHaveProperty("reopenInPlace");
    });

    it.each([false, true])("quietly reopens an empty workspace for a note (raise %s)", async raiseOnAsk => {
      await closeWith([], raiseOnAsk);
      await emit("popup-inbox-show", noteRequest("n", 1));
      expect(arrival("n")).toMatchObject({ kind: "update", delivery: "quiet", reopenInPlace: true });
    });

    it("keeps pending work tucked when another ask arrives without auto-raise", async () => {
      await closeWith([request("a", 1)], false);
      await emit("popup-inbox-show", request("b", 2));
      expect(arrival("b")).toMatchObject({ expanded: false, delivery: "normal" });
      expect(arrival("b")).not.toHaveProperty("reopenInPlace");
    });

    it("raises a tucked workspace for an ask and keeps it expanded for the next note", async () => {
      await closeWith([request("a", 1)], true);
      await emit("popup-inbox-show", request("b", 2));
      expect(arrival("b")).toMatchObject({ delivery: "raise" });
      expect(arrival("b")).not.toHaveProperty("reopenInPlace");
      await emit("popup-inbox-show", noteRequest("n", 3));
      expect(arrival("n")).toMatchObject({ expanded: true, delivery: "quiet" });
    });

    it("reopens in place after the last tucked request finishes remotely", async () => {
      await closeWith([request("a", 1)], false);
      await emit("popup-inbox-terminal", { requestId: "a", winner: "phone" });
      await emit("popup-inbox-show", request("b", 2));
      expect(arrival("b")).toMatchObject({ delivery: "normal", reopenInPlace: true });
    });
  });

  it("opens in place without marking the request read or stealing focus, then reveals that row", async () => {
    initiallyActive = false;
    snapshot = { persistent: true, requests: [request("a", 1)], recovered: false };
    const view = await open();
    expect(actions()).toContainEqual(expect.objectContaining({ kind: "update", arrival: "a", expanded: false, reopenInPlace: true }));
    expect(actions().some(a => a.kind === "reveal")).toBe(false);
    expect(view.get(".inbox-row").classes()).toContain("unread");
    expect(mocks.invoke.mock.calls.some(([name]) => name === "popup_show_window")).toBe(true);
    await emit("popup-inbox-focus", "a");
    await emit("popup-app-active", true);
    expect(view.get(".inbox-row").classes()).not.toContain("unread");
    await emit("popup-app-active", false);
    expect(actions().some(a => a.kind === "close")).toBe(false);
    await emit("popup-inbox-show", request("b", 2));
    expect(actions()).toContainEqual(expect.objectContaining({ kind: "update", arrival: "b", expanded: true }));
    expect(mocks.focus).not.toHaveBeenCalled();
    await emit("popup-inbox-focus", "gone");
    expect(actions().filter(a => a.kind === "reveal")).toHaveLength(1);
    await emit("popup-inbox-focus", "b");
    expect(view.get('[data-inbox-row="b"]').classes()).toContain("selected");
    expect(actions().filter(a => a.kind === "reveal")).toHaveLength(2);
  });
  it("flies the first foreground request into its row even after it is opened", async () => {
    snapshot = { persistent: true, requests: [], recovered: false, focusedRequestId: "" };
    const view = await open();
    await emit("popup-app-active", true);
    await emit("popup-inbox-show", request("a", 1));
    await emit("popup-inbox-presented");
    expect(view.get(".inbox-row").classes()).not.toContain("unread");
    await emit("popup-flight-targets", ["a"]);
    expect(view.find(".inbox-arrival-layer").exists()).toBe(false);
    expect(actions()).toContainEqual({ kind: "fly", targets: [{ id: "a", x: 27, y: 121, row: { x: 8, y: 100, width: 224, height: 72 } }] });
    await emit("popup-flight-settled", ["a", true]);
    expect(view.get(".inbox-row").classes()).toContain("flash");
    expect(actions()).toContainEqual(expect.objectContaining({ kind: "update", arrival: "a", expanded: true }));
  });
  it("notifies about each new member of a cold mixed page only on first delivery", async () => {
    const session = { agentKind: "codex", agentSessionId: "same" };
    const note = { ...request("n", 1), ...session };
    if (note.interaction.type === "ask") note.interaction.request.async = true;
    snapshot = { persistent: true, requests: [note, { ...request("q", 2), ...session }], recovered: false };
    const view = await open();
    await emit("popup-inbox-layout", { revision: 2, sidebarWidth: 0, mainWidth: 390, mainHeight: 620, previewWidth: 0 });
    expect(view.get(".workspace-toggle").text()).toBe("1");
    const arrivals = actions().filter(a => a.arrival);
    expect(arrivals).toMatchObject([
      { arrival: "n", delivery: "quiet", expanded: false, reopenInPlace: true },
      { arrival: "q", delivery: "normal", expanded: true },
    ]);
    expect(arrivals[1]).not.toHaveProperty("reopenInPlace");
    expect(actions().some(a => a.kind === "reveal")).toBe(false);
    wrapper?.unmount();
    mocks.invoke.mockClear();
    snapshot.reloaded = true;
    await open();
    expect(actions().some(a => a.arrival)).toBe(false);
  });
  it("retains the draft, raises a new question without focus and leaves the new page unread", async () => {
    snapshot = { persistent: true, requests: [request("a", 1)], recovered: false, focusedRequestId: "a" };
    const view = await open();
    const editor = view.get<HTMLTextAreaElement>("[data-editor=a]").element;
    editor.value = "work in progress";
    await emit("settings-updated", { inboxRaiseOnAsk: true });
    await emit("popup-app-active", false);
    await emit("popup-inbox-minimized", true);
    await emit("popup-inbox-show", request("b", 2));
    await emit("popup-inbox-presented");
    expect(actions().filter(a => a.arrival).map(a => a.delivery)).toEqual(["raise"]);
    expect(view.get('[data-inbox-row="b"]').classes()).toEqual(expect.arrayContaining(["selected", "unread"]));
    await emit("popup-flight-targets", ["b"]);
    expect(view.find(".inbox-arrival-layer").exists()).toBe(false);
    expect(actions()).toContainEqual({ kind: "fly", targets: [{ id: "b", x: 27, y: 193, row: { x: 8, y: 172, width: 224, height: 72 } }] });
    expect(actions().filter(a => a.kind === "reveal")).toHaveLength(1);
    expect(mocks.focus).not.toHaveBeenCalled();
    await emit("popup-app-active", true);
    expect(view.get('[data-inbox-row="b"]').classes()).not.toContain("unread");
    await emit("popup-inbox-show", request("c", 3));
    expect(view.get('[data-inbox-row="b"]').classes()).toContain("selected");
    await emit("popup-inbox-focus", "a");
    expect(view.get<HTMLTextAreaElement>("[data-editor=a]").element.value).toBe("work in progress");
  });
  it.each(["permission", "stop"] as const)("also raises a %s confirmation, but not after the switch is turned off", async kind => {
    snapshot = { persistent: true, raiseOnAsk: true, requests: [], recovered: false };
    const view = await open();
    await emit("popup-app-active", false);
    const confirmation: PopupInboxRequest = { ...request("b", 2), kind, interaction: {
      type: "confirm", request: { id: "b", title: "Review", context: [], detail: { summary: "", bodyMd: "" },
        choices: [], presentation: { type: "singleSelectSubmit", submitLabel: "Continue" }, dismissActionId: "deny",
        createdAtMs: 1, expiresAtMs: Date.now() + 60_000 },
    } };
    await emit("popup-inbox-show", confirmation);
    await emit("settings-updated", { inboxRaiseOnAsk: false });
    await emit("popup-inbox-show", request("c", 3));
    expect(actions().filter(a => a.arrival).map(a => a.delivery)).toEqual(["raise", "normal"]);
    expect(view.get('[data-inbox-row="b"]').classes()).toContain("selected");
  });
  it.each([true, false])("uses the question delivery setting for an alerting note (raise %s)", async raiseOnAsk => {
    snapshot = { persistent: true, raiseOnAsk, requests: [noteRequest("loud", 1, true)], recovered: false };
    await open();
    expect(actions().filter(a => a.arrival).map(a => [a.arrival, a.delivery]))
      .toEqual([["loud", raiseOnAsk ? "raise" : "normal"]]);
  });
  it("keeps notes and reports quiet with pending questions", async () => {
    snapshot = { persistent: true, raiseOnAsk: true, requests: [request("a", 1)], recovered: false };
    const view = await open();
    await emit("popup-app-active", false);
    for (const [index, id] of ["note", "report"].entries()) {
      const note = request(id, index + 2);
      if (note.interaction.type === "ask") Object.assign(note.interaction.request, { async: true, awayReport: index === 1 });
      await emit("popup-inbox-show", note);
    }
    expect(actions().filter(a => a.arrival).map(a => a.delivery)).toEqual(["raise", "quiet", "quiet"]);
    expect(view.get('[data-inbox-row="a"]').classes()).toContain("selected");
  });
  it("raises only the newest live question in a cold burst and skips recovered content", async () => {
    const note = request("n", 3);
    if (note.interaction.type === "ask") note.interaction.request.async = true;
    snapshot = { persistent: true, raiseOnAsk: true, requests: [request("a", 1), request("b", 2), note], recovered: false };
    const view = await open();
    expect(actions().filter(a => a.delivery === "raise").map(a => a.arrival)).toEqual(["b"]);
    expect(actions().filter(a => a.arrival && a.arrival !== "b").every(a => a.expanded)).toBe(true);
    expect(actions().filter(a => a.arrival).map(a => a.arrival).sort()).toEqual(["a", "b", "n"]);
    expect(view.get('[data-inbox-row="b"]').classes()).toContain("selected");
    expect(finishes()).toEqual([false]);
    view.unmount();
    mocks.invoke.mockClear();
    snapshot.recovered = true;
    await open();
    expect(actions().some(a => a.arrival)).toBe(false);
  });
  it("keeps a minimized first arrival unread until the window is actually restored", async () => {
    snapshot = { persistent: true, requests: [], recovered: false, focusedRequestId: "" };
    const view = await open();
    await emit("popup-app-active", true);
    await emit("popup-inbox-minimized", true);
    await emit("popup-inbox-show", request("a", 1));
    expect(actions()).toContainEqual(expect.objectContaining({ kind: "update", arrival: "a", expanded: false }));
    expect(view.get(".inbox-row").classes()).toContain("unread");
    await emit("popup-inbox-minimized", false);
    expect(view.get(".inbox-row").classes()).not.toContain("unread");
    expect(actions()).toContainEqual({ kind: "foreground" });
  });
  it("restores a minimized workspace on switching back to the app, without selecting a newer arrival", async () => {
    snapshot = { persistent: true, requests: [request("a", 1)], recovered: false, focusedRequestId: "a" };
    const view = await open();
    await emit("popup-app-active", true);
    await emit("popup-inbox-minimized", true);
    await emit("popup-app-active", false);
    await emit("popup-inbox-show", request("b", 2));
    expect(actions().filter(a => a.kind === "reveal")).toHaveLength(1);
    await emit("popup-app-active", true);
    expect(actions().filter(a => a.kind === "reveal")).toHaveLength(2);
    expect(view.get('[data-inbox-row="a"]').classes()).toContain("selected");
    expect(view.get('[data-inbox-row="b"]').classes()).toContain("unread");
  });
  it("does not acknowledge unread notes or cancel the caller when closing a workspace", async () => {
    const note = request("n", 1);
    if (note.interaction.type === "ask") note.interaction.request.async = true;
    snapshot = { persistent: true, requests: [note], recovered: false, focusedRequestId: "" };
    const view = await open();
    await emit("popup-inbox-close");
    expect(actions()).toContainEqual({kind: "close"});
    expect(view.find(".inbox-close-dialog").exists()).toBe(false);
    expect(mocks.invoke.mock.calls.some(([name]) => ["submit_popup","cancel_popup"].includes(name))).toBe(false);
  });
  it("keeps the current editor, selection and composition focus while two notices overlap", async () => {
    const view = await open();
    expect(view.findAll(".inbox-arrival-floater")).toHaveLength(0);
    const editor = view.get("textarea").element as HTMLTextAreaElement;
    editor.value = "draftabcdef"; editor.focus(); editor.setSelectionRange(3, 8);
    editor.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
    await emit("popup-inbox-show", { ...request("b", 2), agentKind: "claude" }); await step(400);
    await emit("popup-inbox-show", request("c", 3)); await step(800);
    expect(view.findAll(".inbox-arrival-floater")).toHaveLength(2);
    expect(view.get('[data-arrival-id="b"]').attributes("data-arrival-badge")).toBe("claude");
    expect(view.get('[data-arrival-id="c"]').attributes("data-arrival-badge")).toBe("askhuman");
    expect(document.activeElement).toBe(editor); expect(editor.value).toBe("draftabcdef");
    expect([editor.selectionStart, editor.selectionEnd]).toEqual([3, 8]); expect(mocks.focus).not.toHaveBeenCalled();
    expect(view.get('[data-inbox-row="b"] .inbox-dot').classes()).not.toContain("unread");
    await step(landedAt); expect(view.findAll(".inbox-arrival-floater")).toHaveLength(1);
    expect(view.get('[data-inbox-row="b"] .inbox-dot').classes()).toContain("unread");
    expect(view.get('[data-inbox-row="b"]').classes()).toContain("flash");
    await step(landedAt + 400); expect(view.findAll(".inbox-arrival-floater")).toHaveLength(0);
  });
  it("uses the answer and sidebar bounds, excluding a native preview and offscreen canvas reserve", async () => {
    mainWidth = 400; const view = await open(); await emit("popup-inbox-show", request("b", 2)); await step(220);
    expect(view.get(".inbox-arrival-floater").attributes("style")).toContain("translate3d(639px, 256px, 0)");
  });
  it("waits for first native presentation and cancels terminal requests before queued removal", async () => {
    snapshot.presented = false; const view = await open(); await emit("popup-inbox-show", request("b", 2));
    expect(view.findAll(".inbox-arrival-floater")).toHaveLength(0);
    await emit("popup-inbox-presented"); expect(view.findAll(".inbox-arrival-floater")).toHaveLength(1);
    await emit("popup-inbox-terminal", { requestId: "b", winner: "slack" }); await step(2000);
    expect(view.find('[data-inbox-row="b"]').exists()).toBe(false);
    expect(view.findAll(".inbox-arrival-floater")).toHaveLength(0); expect(frames.size).toBe(0);
  });
  it("plays a cold-start burst after presentation without animating its first request", async () => {
    snapshot.presented = false; snapshot.requests.push(request("b", 2));
    const view = await open(); expect(view.findAll(".inbox-arrival-floater")).toHaveLength(0);
    await emit("popup-inbox-presented");
    expect(view.findAll(".inbox-arrival-floater").map(item => item.attributes("data-arrival-id"))).toEqual(["b"]);
  });
  it("opens the focused row directly and keeps an unopened row unread", async () => {
    snapshot = { recovered: true, requests: [request("a", 1), request("b", 2)], focusedRequestId: "b" };
    const view = await open();
    expect(finishes()).toEqual([false]);
    expect(mocks.invoke.mock.calls.filter(([name]) => name === "popup_inbox_activate")).toEqual([
      ["popup_inbox_activate", { requestId: "b" }],
    ]);
    expect(mocks.focus).toHaveBeenCalledOnce();
    expect(view.get('[data-inbox-row="a"]').classes()).toContain("unread");
    expect(view.get('[data-inbox-row="b"]').classes()).toContain("selected");
  });
  it.each([true, false])("combines a quiet opening with a question (remote snapshot %s)", async fromSnapshot => {
    const question = request("q", 2);
    question.origin = { kind: "remote", hostId: "other", hostName: "Other", originRequestId: "question",
      originProjectKey: "/project", displayProject: "Project", bodyState: "ready", popupKind: "ask", fromSnapshot };
    snapshot = { recovered: false, pinPreference: true, requests: [noteRequest("n", 1), question, noteRequest("later", 3)] };
    const view = await open();
    expect(finishes()).toEqual([!fromSnapshot]);
    expect(mocks.pin).toHaveBeenCalledTimes(fromSnapshot ? 0 : 1);
    expect(view.get('[data-inbox-row="n"]').classes()).toContain("selected");
    await emit("popup-inbox-presented");
    expect(view.findAll(".inbox-arrival-floater").map(item => item.attributes("data-arrival-id")))
      .toEqual(fromSnapshot ? ["later"] : ["q", "later"]);
  });
  it("does not replay recovered requests but still animates later arrivals", async () => {
    snapshot.recovered = true; snapshot.presented = false; snapshot.requests.push(request("b", 2));
    const view = await open(); await emit("popup-inbox-presented");
    expect(view.findAll(".inbox-arrival-floater")).toHaveLength(0);
    await emit("popup-inbox-show", request("c", 3));
    expect(view.findAll(".inbox-arrival-floater").map(item => item.attributes("data-arrival-id"))).toEqual(["c"]);
  });
  it("does not resurrect unread state when the flying request is opened", async () => {
    const view = await open(); await emit("popup-inbox-show", request("b", 2)); await step(500);
    // Opening the row starts the body swap; it takes the exit fade before the request is shown.
    await view.get('[data-inbox-row="b"]').trigger("click"); await flushPromises();
    await vi.advanceTimersByTimeAsync(126); await flushPromises(); await step(2000);
    expect(view.findAll(".inbox-arrival-floater")).toHaveLength(0);
    expect(view.get('[data-inbox-row="b"] .inbox-dot').classes()).not.toContain("unread");
    expect(view.get('[data-inbox-row="b"]').classes()).not.toContain("flash");
  });
  it("flies a quiet note into the legacy sidebar without requesting a native raise", async () => {
    const view = await open();
    mocks.invoke.mockClear();
    await emit("popup-inbox-show", noteRequest("n", 2));
    expect(view.get('[data-inbox-row="a"]').classes()).toContain("selected");
    expect(view.get(".inbox-arrival-floater").attributes("data-arrival-id")).toBe("n");
    await step(landedAt);
    expect(view.get('[data-inbox-row="n"] .inbox-dot').classes()).toContain("unread");
    expect(view.get('[data-inbox-row="n"]').classes()).toContain("flash");
    expect(mocks.invoke).toHaveBeenCalledWith("popup_inbox_finish", expect.objectContaining({ arrival: false }));
    expect(mocks.invoke).not.toHaveBeenCalledWith("popup_inbox_finish", expect.objectContaining({ arrival: true }));
  });
  it("keeps a collapsed legacy window collapsed for a quiet note, then opens for an alerting note", async () => {
    const view = await open();
    (view.vm as unknown as { markLater(id: string): void }).markLater("a"); await flushPromises();
    await emit("popup-inbox-show", noteRequest("quiet", 2));
    expect(view.attributes("data-view")).toBe("collapsed");
    expect(view.get(".inbox-arrival-floater").attributes("data-arrival-id")).toBe("quiet");
    await emit("popup-inbox-show", noteRequest("alert", 3, true));
    expect(view.attributes("data-view")).toBe("expanded");
    expect(view.get('[data-inbox-row="alert"]').classes()).toContain("selected");
  });
  it("defers the configured pin until the first strong request and ignores unrelated saves", async () => {
    snapshot = { requests: [noteRequest("one", 1)], recovered: false, pinPreference: true };
    await open();
    await emit("popup-inbox-presented");
    await emit("settings-updated", { alwaysOnTop: true });
    await emit("popup-inbox-show", noteRequest("two", 2));
    expect(mocks.pin).not.toHaveBeenCalled();
    await emit("popup-inbox-show", request("question", 3));
    expect(mocks.pin).toHaveBeenCalledWith(true);
    await emit("popup-inbox-show", noteRequest("alert", 4, true));
    expect(mocks.pin).toHaveBeenCalledTimes(1);
  });
  it("plays the bubble onto the open row when the small window opens onto a new request", async () => {
    const view = await open();
    (view.vm as unknown as { markLater(id: string): void }).markLater("a"); await flushPromises();
    expect(view.attributes("data-view")).toBe("collapsed");
    await emit("popup-inbox-show", request("b", 2));
    expect(view.attributes("data-view")).toBe("expanded");
    // The newcomer is open, so it is not unread; the bubble still lands on its row.
    expect(view.get('[data-inbox-row="b"]').classes()).toContain("selected");
    expect(view.findAll(".inbox-arrival-floater").map(item => item.attributes("data-arrival-id"))).toEqual(["b"]);
    expect(view.get('[data-inbox-row="b"] .inbox-dot').classes()).not.toContain("unread");
    await step(landedAt);
    expect(view.get('[data-inbox-row="b"]').classes()).toContain("flash");
    await step(landedAt + 400); expect(view.findAll(".inbox-arrival-floater")).toHaveLength(0);
  });
  it("does not play a bubble for a request that arrives while the small window stays small", async () => {
    reduced = true;
    const view = await open();
    (view.vm as unknown as { markLater(id: string): void }).markLater("a"); await flushPromises();
    await emit("popup-inbox-show", request("b", 2));
    expect(view.findAll(".inbox-arrival-floater")).toHaveLength(0);
    expect(view.get('[data-inbox-row="b"]').classes()).not.toContain("flash");
  });
  it("scrolls only navigation once and lets user scrolling end an offscreen flight", async () => {
    snapshot.requests.push(...Array.from({ length: 7 }, (_, i) => request(`old${i}`, i + 2)));
    const view = await open(); await emit("popup-inbox-show", request("b", 20));
    const nav = view.get(".inbox-navigation").element;
    expect(nav.scrollTop).toBeGreaterThan(0); const initial = nav.scrollTop; await step(300);
    expect(view.findAll(".inbox-arrival-floater")).toHaveLength(1);
    nav.scrollTop = 0; await step(400);
    expect(view.findAll(".inbox-arrival-floater")).toHaveLength(0);
    expect(nav.scrollTop).toBe(0); expect(initial).toBeGreaterThan(0);
    expect(view.get('[data-inbox-row="b"] .inbox-dot').classes()).toContain("unread");
  });
  it("keeps static unread indicators with reduced motion and releases hidden/unmounted frames", async () => {
    reduced = true; const view = await open(); await emit("popup-inbox-show", request("b", 2));
    expect(view.findAll(".inbox-arrival-floater")).toHaveLength(0);
    expect(view.get('[data-inbox-row="b"] .inbox-dot').classes()).toContain("unread");
    reduced = false; await emit("popup-inbox-show", request("c", 3)); expect(frames.size).toBe(1);
    hidden = true; document.dispatchEvent(new Event("visibilitychange")); await nextTick(); expect(frames.size).toBe(0);
    hidden = false; await emit("popup-inbox-show", request("d", 4)); view.unmount(); wrapper = undefined;
    expect(frames.size).toBe(0);
  });
});
