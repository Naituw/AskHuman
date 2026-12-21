import { onMounted } from "vue";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { MessagePrompt, PopupInboxRequest } from "../../lib/types";
import type { PopupScope } from "./usePopupCore";
const mock = vi.hoisted(() => ({ invoke: vi.fn(), nativeSync: vi.fn(async (_id?: string) => {}), heldReady: new Set<string>(), scopes: new Map<string, PopupScope>(), handlers: new Map<string, (event: { payload: unknown }) => void>() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mock.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async (name: string, handler: (event: { payload: unknown }) => void) => {
  mock.handlers.set(name, handler); return () => mock.handlers.delete(name);
} }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setFocus: vi.fn() }) }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }) }));
vi.mock("./PopupMember.vue", () => ({ default: fakePopupMember(scope => {
  trackFakeMember(scope, mock.scopes, mock.heldReady);
  onMounted(() => scope.nativePreviewSync?.(() => mock.nativeSync(scope.requestId)));
}) }));
vi.mock("./PopupRegions.vue", () => ({ default: fakePopupRegions() }));
import { fakePopupMember, fakePopupRegions, trackFakeMember } from "./PopupInboxView.testkit";
import PopupInboxView from "../PopupInboxView.vue";
import UnreadRipple from "./UnreadRipple.vue";
import InboxArrivalNotice from "./InboxArrivalNotice.vue";
import * as workspace from "./inboxWorkspace";
function request(id: string, project = "/project"): PopupInboxRequest {
  return { requestId: id, sequence: id.charCodeAt(0), project, source: "Codex", lang: "en", createdAtMs: 1,
    interaction: { type: "ask", request: { id, isMarkdown: true, selectOnly: false, single: false, outputFormat: "text",
      message: { text: "", files: [] }, questions: [{ message: `Request ${id}`, predefinedOptions: [] }] } } };
}
function note(id: string, message: MessagePrompt = { text: `Note ${id}`, files: [] }): PopupInboxRequest {
  return { ...request(id), interaction: { type: "ask", request: {
    id, isMarkdown: true, async: true, replyMode: "interject", selectOnly: true, single: true, outputFormat: "json",
    message, questions: [{ message: "", predefinedOptions: [{ text: "Wire label", recommended: false }] }],
  } } };
}
function emit(name: string, payload: unknown) { mock.handlers.get(name)!({ payload }); }
describe("shared popup navigation", () => {
  let wrapper: VueWrapper;
  let unmounted = false;
  beforeEach(() => {
    unmounted = false;
    mock.handlers.clear(); mock.invoke.mockReset(); mock.nativeSync.mockReset(); mock.nativeSync.mockResolvedValue();
    mock.heldReady.clear(); mock.scopes.clear();
    vi.stubGlobal("CSS", { escape: (s: string) => s });
    mock.invoke.mockImplementation(async (command: string) => {
      if (command === "popup_inbox_init") return { recovered: false, requests: [request("a"), request("b")] };
      if (command === "popup_inbox_layout") return { revision: 1, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0 };
    });
  });
  afterEach(() => { if (!unmounted) wrapper?.unmount(); vi.useRealTimers(); vi.unstubAllGlobals(); });
  async function start() {
    wrapper = mount(PopupInboxView, { attachTo: document.body, global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] } });
    await flushPromises();
  }
  describe("initial layout", () => {
    const calls = (name: string) => mock.invoke.mock.calls.filter(([command]) => command === name).map(([, args]) => args);
    const transactions = () => mock.invoke.mock.calls.map(([name]) => name).filter(name =>
      ["popup_inbox_layout", "popup_inbox_commit", "popup_inbox_finish"].includes(name));
    const oneTransaction = ["popup_inbox_layout", "popup_inbox_commit", "popup_inbox_finish"];
    function snapshot(requests: PopupInboxRequest[]) {
      const original = mock.invoke.getMockImplementation()!;
      mock.invoke.mockImplementation((command, ...args) =>
        command === "popup_inbox_init" ? { recovered: false, requests } : original(command, ...args));
      vi.stubGlobal("requestAnimationFrame", vi.fn());
    }
    function confirmation(): PopupInboxRequest {
      return { ...request("c"), interaction: {
        type: "confirm", request: { id: "c", title: "Review", context: [], detail: { summary: "", bodyMd: "" },
          choices: [], presentation: { type: "singleSelectSubmit", submitLabel: "Continue" }, dismissActionId: "deny",
          createdAtMs: 1, expiresAtMs: Date.now() + 60_000 },
      } };
    }

    it("reports a slow initial page after switching away without taking back focus", async () => {
      snapshot([request("c"), request("a")]);
      mock.heldReady.add("c");
      await start();
      expect(calls("popup_show_window")).toEqual([{ requestId: "a" }]);
      emit("popup-inbox-focus", "a");
      await flushPromises();
      mock.invoke.mockClear();
      mock.scopes.get("c")!.ready("c");
      await flushPromises();
      expect(mock.invoke.mock.calls).toEqual([["popup_show_window", { requestId: "c" }]]);
      expect(wrapper.get('[data-inbox-row="a"]').classes()).toContain("selected");
    });

    it("drops a deferred confirmation when it ends before its core finishes", async () => {
      snapshot([confirmation(), request("a")]);
      mock.heldReady.add("c");
      await start();
      const slow = mock.scopes.get("c")!;
      expect(calls("confirm_popup_ready")).toEqual([]);
      emit("popup-inbox-focus", "a");
      await flushPromises();
      emit("popup-inbox-terminal", { requestId: "c", winner: "phone" });
      slow.ready("c");
      await flushPromises();
      expect(calls("confirm_popup_ready")).toEqual([]);
      expect(calls("popup_show_window")).not.toContainEqual({ requestId: "c" });
      expect(wrapper.find('[data-inbox-row="c"]').exists()).toBe(false);
    });

    it.each([
      { focus: "n1", ended: ["n1"], survivor: "n2" },
      { focus: "n2", ended: ["n1"], survivor: "n2" },
      { focus: "n1", ended: ["n1", "n2"], survivor: "b" },
    ])("commits a surviving snapshot page when $ended ends during preparation (focus $focus)", async ({ focus, ended, survivor }) => {
      const notes = ["n1", "n2"].map(id => ({ ...note(id), agentKind: "codex", agentSessionId: "notes" }));
      const original = mock.invoke.getMockImplementation()!;
      mock.invoke.mockImplementation((command, ...args) => {
        if (command === "popup_inbox_init") return { recovered: false, focusedRequestId: focus, requests: [...notes, request("b")] };
        if (command === "popup_inbox_activate" && ended.includes(args[0].requestId)) throw "request is no longer pending";
        return original(command, ...args);
      });
      mock.heldReady.add("n1");
      await start();
      expect(transactions()).toEqual([]);
      for (const requestId of ended) emit("popup-inbox-terminal", { requestId, winner: "phone" });
      await flushPromises();
      expect(calls("popup_inbox_activate")).toEqual([{ requestId: survivor }]);
      expect(transactions()).toEqual(oneTransaction);
      const commands = mock.invoke.mock.calls.map(([name]) => name);
      expect(commands.indexOf("popup_inbox_finish")).toBeLessThan(commands.indexOf("popup_show_window"));
      const shown = new Set(calls("popup_show_window").map(call => call.requestId));
      expect(shown).toEqual(new Set([survivor, "b"]));
      expect(wrapper.get('[data-inbox-row="' + survivor + '"]').classes()).toContain("selected");
      expect(wrapper.find(".inbox-error").exists()).toBe(false);
    });

    it("opens the next page when native activation reports expiry before the terminal event", async () => {
      snapshot([request("a"), request("b")]);
      const original = mock.invoke.getMockImplementation()!;
      mock.invoke.mockImplementation((command, ...args) => {
        if (command === "popup_inbox_activate" && args[0].requestId === "a") throw "request is no longer pending";
        return original(command, ...args);
      });
      await start();
      expect(calls("popup_inbox_activate")).toEqual([{ requestId: "a" }, { requestId: "b" }]);
      expect(transactions()).toEqual(oneTransaction);
      expect(calls("popup_show_window")).toContainEqual({ requestId: "b" });
      expect(calls("popup_show_window")).not.toContainEqual({ requestId: "a" });
      expect(wrapper.find(".inbox-error").exists()).toBe(false);
    });

    it("does not let queued core readiness bypass a failed initial layout commit", async () => {
      snapshot([request("a"), confirmation(), request("b")]);
      const original = mock.invoke.getMockImplementation()!;
      mock.invoke.mockImplementation((command, ...args) => {
        if (command === "popup_inbox_commit") throw "window unavailable";
        return original(command, ...args);
      });
      await start();
      expect(calls("popup_inbox_commit")).toHaveLength(1);
      expect(calls("popup_show_window")).toEqual([]);
      expect(calls("confirm_popup_ready")).toEqual([]);
      expect(wrapper.find(".inbox-avatar.arriving").exists()).toBe(false);
    });

    it("finishes initialization and releases sibling arrivals after a confirmation expires", async () => {
      snapshot([request("a"), confirmation(), request("b")]);
      vi.stubGlobal("matchMedia", () => ({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
      const original = mock.invoke.getMockImplementation()!;
      mock.invoke.mockImplementation((command, ...args) => command === "confirm_popup_ready"
        ? Promise.reject("request is no longer pending") : original(command, ...args));
      await start();
      expect(calls("popup_show_window")).toContainEqual({ requestId: "b" });
      expect((wrapper.vm as unknown as { loadingInitialSnapshot: boolean }).loadingInitialSnapshot).toBe(false);
      expect(wrapper.get('[data-inbox-row="b"] .inbox-avatar').classes()).toContain("arriving");
      emit("popup-inbox-presented", undefined);
      await flushPromises();
      expect(wrapper.get('[data-inbox-row="b"] .inbox-dot').classes()).toContain("unread");
      expect(wrapper.find(".inbox-error").exists()).toBe(false);
    });

    it.each([true, false])("lays out a live first request once and waits for its hidden page (strong %s)", async strong => {
      snapshot([]);
      await start();
      mock.heldReady.add("a");
      emit("popup-inbox-show", strong ? request("a") : note("a"));
      await flushPromises();
      expect(transactions()).toEqual(oneTransaction);
      expect(calls("popup_inbox_finish")).toEqual([{ revision: 1, arrival: strong }]);
      expect(mock.nativeSync).toHaveBeenCalledExactlyOnceWith("a");
      expect(calls("popup_show_window")).toEqual([]);
      mock.scopes.get("a")!.ready("a");
      await flushPromises();
      expect(calls("popup_show_window")).toEqual([{ requestId: "a" }]);
      expect(transactions()).toEqual(oneTransaction);
    });

    it("commits the full sidebar once before reporting readiness for every request", async () => {
      snapshot([request("a"), request("b"), confirmation(), note("d")]);
      mock.heldReady.add("a");
      await start();
      expect(transactions()).toEqual(oneTransaction);
      expect(calls("popup_inbox_layout")[0].sidebar).toBe(true);
      expect(calls("popup_inbox_finish")).toEqual([{ revision: 1, arrival: true }]);
      expect(mock.nativeSync).toHaveBeenCalledExactlyOnceWith("a");
      expect([...mock.scopes.keys()]).toEqual(["a"]);
      expect(wrapper.findAll(".inbox-row.unread")).toHaveLength(3);
      expect(calls("confirm_popup_ready")).toEqual([{ requestId: "c" }]);
      expect(calls("popup_show_window").map(args => args.requestId).sort()).toEqual(["b", "c", "d"]);
      const commands = mock.invoke.mock.calls.map(([name]) => name);
      expect(commands.indexOf("popup_inbox_finish")).toBeLessThan(commands.indexOf("popup_show_window"));
      expect(commands.indexOf("confirm_popup_ready")).toBeLessThan(mock.invoke.mock.calls.findIndex(
        ([name, args]) => name === "popup_show_window" && args.requestId === "c"));
      mock.scopes.get("a")!.ready("a");
      await flushPromises();
      expect(calls("popup_show_window").map(args => args.requestId).sort()).toEqual(["a", "b", "c", "d"]);
    });

    it("only builds the compact list while the workspace is enabled", async () => {
      const compact = vi.spyOn(workspace, "compactList");
      try {
        await start();
        emit("popup-inbox-show", request("c"));
        await flushPromises();
        expect(compact).not.toHaveBeenCalled();
        emit("popup-inbox-mode", true);
        await flushPromises();
        expect(compact).toHaveBeenCalledOnce();
        expect(calls("popup_workspace").pop().action.list.rows).toHaveLength(3);
      } finally { compact.mockRestore(); }
    });
  });
  describe("closing a window with Notes", () => {
    const calls = (name: string) => mock.invoke.mock.calls.filter(([command]) => command === name).map(([, args]) => args);
    const ack = { answers: [{ selectedOptions: ["Wire label"], userInput: "", images: [], files: [] }] };
    const close = async () => { emit("popup-inbox-close", undefined); await flushPromises(); };
    function setup(items: PopupInboxRequest[], rejected?: string) {
      mock.invoke.mockImplementation(async (command: string, args?: { requestId: string }) => {
        if (command === "popup_inbox_init") return { recovered: false, requests: items };
        if (command === "popup_inbox_layout") return { revision: 1, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0 };
        if (command === "submit_popup") {
          if (rejected === args!.requestId) throw "acknowledgement unavailable";
          emit("popup-inbox-terminal", { requestId: args!.requestId, winner: "popup", completion: "sent" });
        }
        if (command === "cancel_popup") emit("popup-inbox-terminal", { requestId: args!.requestId, winner: "popup", completion: "cancelled" });
      });
    }

    it("acknowledges every note without asking, including an unopened note", async () => {
      setup([note("a"), note("b")]);
      await start();
      expect(wrapper.find('[data-form-id="b"]').exists()).toBe(false);
      await close();
      expect(wrapper.find(".inbox-close-dialog").exists()).toBe(false);
      expect(calls("submit_popup")).toEqual(["a", "b"].map(requestId => ({ requestId, submission: ack })));
      expect(calls("cancel_popup")).toEqual([]);
      expect(calls("popup_inbox_idle")).toHaveLength(1);
    });

    it("keeps the failed note, acknowledges the rest, and shows the close error", async () => {
      setup([note("a"), note("b"), note("c")], "b");
      await start();
      await close();
      expect(calls("submit_popup").map(args => args.requestId)).toEqual(["a", "b", "c"]);
      expect(calls("popup_inbox_idle")).toHaveLength(0);
      expect(wrapper.get(".inbox-error").text()).toBe("acknowledgement unavailable");
      expect(wrapper.findAll(".inbox-row").map(row => row.attributes("data-inbox-row"))).toEqual(["b"]);
      expect(wrapper.find('[data-inbox-request="b"]').isVisible()).toBe(true);
    });

    it("acknowledges only the notes present when close was queued behind a layout", async () => {
      setup([note("a"), note("b")]);
      await start();
      let release!: () => void;
      mock.nativeSync.mockImplementationOnce(() => new Promise<void>(resolve => { release = resolve; }));
      emit("popup-inbox-reconcile", undefined);
      await flushPromises();
      emit("popup-inbox-show", request("q"));
      await close();
      expect(calls("submit_popup")).toEqual([]);
      release();
      await flushPromises();
      expect(calls("submit_popup")).toEqual(["a", "b"].map(requestId => ({ requestId, submission: ack })));
      expect(calls("cancel_popup")).toEqual([]);
      expect(wrapper.findAll(".inbox-row").map(row => row.attributes("data-inbox-row"))).toEqual(["q"]);
    });

    it("keeps the title strip draggable while the close dialog disables the page", async () => {
      setup([note("a"), request("b")]);
      await start();
      expect(wrapper.find(".inbox-drag-shield").exists()).toBe(false);
      await close();
      expect(wrapper.find(".inbox-close-dialog").exists()).toBe(true);
      const body = wrapper.get(".inbox-body");
      const shield = wrapper.get(".inbox-drag-shield");
      expect(body.attributes("inert")).toBe("true");
      expect(shield.attributes("data-tauri-drag-region")).toBeDefined();
      expect(body.element.contains(shield.element)).toBe(false);
      await wrapper.get(".inbox-continue").trigger("click");
      await flushPromises();
      expect(wrapper.find(".inbox-drag-shield").exists()).toBe(false);
    });

    it("describes both effects and leaves later arrivals outside Cancel all", async () => {
      setup([note("a"), request("b")]);
      await start();
      await close();
      expect(wrapper.get(".inbox-close-dialog").text()).toContain("1 question will be canceled; 1 note will be marked as read");
      emit("popup-inbox-show", note("c"));
      await flushPromises();
      expect(wrapper.get(".inbox-close-new").text()).toContain("1 newly arrived request");
      await wrapper.get(".inbox-cancel").trigger("click");
      await flushPromises();
      expect(calls("submit_popup")).toEqual([{ requestId: "a", submission: ack }]);
      expect(calls("cancel_popup")).toEqual([{ requestId: "b" }]);
      expect(wrapper.findAll(".inbox-row").map(row => row.attributes("data-inbox-row"))).toEqual(["c"]);
    });

    it("acknowledges only the current note for Cancel current request and animates its departure", async () => {
      setup([note("a"), request("b"), note("c")]);
      await start();
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      await close();
      const current = wrapper.get(".inbox-close-dialog button:nth-last-child(2)");
      expect(current.text()).toContain("1 note will be marked as read");
      await current.trigger("click");
      await flushPromises();
      expect(calls("submit_popup")).toEqual([{ requestId: "a", submission: ack }]);
      expect(calls("cancel_popup")).toEqual([]);
      expect(wrapper.find('[data-inbox-request="a"]').attributes("data-answer-phase")).toBe("out");
      expect(wrapper.find(".inbox-entry-collapse").exists()).toBe(true);
      await vi.advanceTimersByTimeAsync(126); await flushPromises();
      expect(wrapper.find('[data-inbox-request="b"]').attributes("data-answer-phase")).toBe("in");
      await vi.advanceTimersByTimeAsync(174); await flushPromises();
      expect(wrapper.findAll(".inbox-row").map(row => row.attributes("data-inbox-row"))).toEqual(["b", "c"]);
    });

    it("animates Cancel current request for an Ask while keeping Cancel all instant", async () => {
      setup([request("a"), request("b"), request("c")]);
      await start();
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      await close();
      await wrapper.get(".inbox-close-dialog button:nth-last-child(2)").trigger("click");
      await flushPromises();
      expect(wrapper.find('[data-inbox-request="a"]').attributes("data-answer-phase")).toBe("out");
      expect(wrapper.find(".inbox-entry-collapse").exists()).toBe(true);
      await vi.advanceTimersByTimeAsync(126); await flushPromises();
      expect(wrapper.find('[data-inbox-request="b"]').attributes("data-answer-phase")).toBe("in");
      await vi.advanceTimersByTimeAsync(174); await flushPromises();
      expect(wrapper.findAll(".inbox-row").map(row => row.attributes("data-inbox-row"))).toEqual(["b", "c"]);

      await close();
      await wrapper.get(".inbox-cancel").trigger("click");
      await flushPromises();
      expect(wrapper.attributes("data-completion-phase")).toBeUndefined();
      expect(wrapper.findAll(".inbox-row")).toHaveLength(0);
    });

    it("confirms when a note has a draft and keeps it if the user continues", async () => {
      setup([note("a"), note("b")]);
      await start();
      await wrapper.get('[data-form-id="a"]').setValue("Keep this reply");
      mock.scopes.get("a")!.draft("a", true);
      await close();
      expect(wrapper.get(".inbox-close-dialog").text()).toContain("2 notes will be marked as read; 1 unsubmitted draft will be discarded");
      await wrapper.get(".inbox-continue").trigger("click");
      await flushPromises();
      expect(wrapper.find(".inbox-close-dialog").exists()).toBe(false);
      expect(wrapper.get<HTMLTextAreaElement>('[data-form-id="a"]').element.value).toBe("Keep this reply");
      expect(calls("submit_popup")).toEqual([]);
      expect(calls("cancel_popup")).toEqual([]);
    });
  });
  it("describes a reopened window without claiming a draft was lost", async () => {
    mock.invoke.mockImplementation(async (command: string) => {
      if (command === "popup_inbox_init") return { recovered: true, requests: [request("a")] };
      if (command === "popup_inbox_layout") return { revision: 1, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0 };
    });
    await start();
    expect(wrapper.find('.host-notice[data-kind="recovered"]').text()).toContain("The answer window has reopened.");
    expect(wrapper.find(".host-notice").text()).not.toContain("drafts were lost");
    await wrapper.find('[data-testid="host-notice-dismiss"]').trigger("click");
    expect(wrapper.find(".host-notice").exists()).toBe(false);
  });
  it("preserves the draft during an update and clears its progress without a recovery warning", async () => {
    await start();
    const editor = wrapper.find('[data-form-id="a"]');
    await editor.setValue("retained draft");
    emit("popup-connection", true);
    await flushPromises();
    expect(wrapper.find('.host-notice[data-kind="updating"]').text()).toContain(en.popup.inbox.updating);
    emit("popup-connection", false);
    await flushPromises();
    expect(wrapper.find(".host-notice").exists()).toBe(false);
    expect(wrapper.find('[data-form-id="a"]').element).toBe(editor.element);
    expect((editor.element as HTMLTextAreaElement).value).toBe("retained draft");
  });
  it("shows the session task title as secondary text and keeps untitled entries compact", async () => {
    mock.invoke.mockImplementation(async (command: string) => {
      if (command === "popup_inbox_init") return { recovered: false, requests: [
        { ...request("a"), agentKind: "codex", agentSessionTitle: "Improve popup navigation" },
        { ...request("b"), kind: "stop" },
      ] };
      if (command === "popup_inbox_layout") return { revision: 1, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0 };
    });
    await start();
    const rows = wrapper.findAll(".inbox-row");
    expect(rows[0].find("strong").text()).toBe("Request a");
    expect(rows[0].find(".inbox-session-title").text()).toBe("Improve popup navigation");
    expect(rows[0].find(".inbox-session-title").attributes("title")).toBe("Improve popup navigation");
    expect(rows[0].find(".inbox-row-meta .inbox-session-title").exists()).toBe(true);
    // Known Agents show their brand badge with tooltip instead of repeating the Agent name in text.
    expect(rows[0].find('[data-badge="codex"]').attributes("title")).toBe("Codex");
    expect(rows[0].find(".inbox-row-agent").exists()).toBe(false);
    expect(rows[0].find(".inbox-kind").exists()).toBe(false);
    expect(rows[1].find('[data-badge="askhuman"]').exists()).toBe(true);
    expect(rows[1].find(".inbox-row-agent").text()).toBe("Codex");
    expect(rows[1].find(".inbox-session-title").exists()).toBe(false);
    expect(rows[1].find(".inbox-kind").text()).toBe("Finish task");
  });
  it("titles an attachment-only note with its first filename", async () => {
    await start();
    const files = ["proof_v1.md", "details.txt"].map(name => ({ name, path: `/tmp/${name}`, size: 1, isImage: false }));
    emit("popup-inbox-show", note("n", { text: "", files }));
    await flushPromises();
    const row = wrapper.get('[data-inbox-row="n"]');
    expect(row.get("strong").text()).toContain("proof_v1.md");
    expect(row.attributes("title")).toBe("proof_v1.md");
  });
  it("enriches only the matching request without remounting its draft and ignores late titles", async () => {
    await start();
    const editor = wrapper.find('[data-form-id="a"]');
    await editor.setValue("retained draft");
    emit("popup-session-title", { requestId: "a", title: "Task A" });
    await flushPromises();
    expect(wrapper.find('[data-inbox-row="a"] .inbox-session-title').text()).toBe("Task A");
    expect(wrapper.find('[data-inbox-row="b"] .inbox-session-title').exists()).toBe(false);
    expect(wrapper.find('[data-form-id="a"]').element).toBe(editor.element);
    expect((editor.element as HTMLTextAreaElement).value).toBe("retained draft");
    emit("popup-inbox-terminal", { requestId: "b", winner: "system" });
    emit("popup-session-title", { requestId: "b", title: "Late task B" });
    await flushPromises();
    expect(wrapper.find('[data-inbox-row="b"]').exists()).toBe(false);
    expect(wrapper.find(".inbox-navigation").text()).not.toContain("Late task B");
  });
  it("retains a title pushed after init was requested but before its snapshot was appended", async () => {
    let release!: (value: unknown) => void;
    const snapshot = new Promise(resolve => { release = resolve; });
    mock.invoke.mockImplementation(async (command: string) => {
      if (command === "popup_inbox_init") return snapshot;
      if (command === "popup_inbox_layout") return { revision: 1, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0 };
    });
    const started = start();
    await flushPromises();
    emit("popup-session-title", { requestId: "b", title: "Task B" });
    release({ recovered: false, requests: [request("a"), request("b")] });
    await started;
    await flushPromises();
    expect(wrapper.find('[data-inbox-row="b"] .inbox-session-title').text()).toBe("Task B");
  });
  it("uses an internal split for preview motion without preparing or committing the window", async () => {
    await start();
    await wrapper.find('[data-form-id="a"]').setValue("retained draft");
    mock.invoke.mockClear();
    mock.invoke.mockImplementation(async (command: string) => {
      if (command === "popup_inbox_resize_preview") return { revision: 3, sidebarWidth: 240, mainWidth: 620, mainHeight: 620, previewWidth: 640, limited: false };
    });
    const result = await mock.scopes.get("a")!.preview(true, 620, false);
    expect(mock.invoke.mock.calls).toEqual([["popup_inbox_resize_preview", { requestId: "a", mainExtent: 620, finished: false }]]);
    expect(result.mainWidth).toBe(620);
    expect((wrapper.find('[data-form-id="a"]').element as HTMLTextAreaElement).value).toBe("retained draft");
    mock.invoke.mockClear();
    await mock.scopes.get("a")!.preview(true, 620, true);
    expect(mock.invoke.mock.calls).toEqual([["popup_inbox_resize_preview", { requestId: "a", mainExtent: 620, finished: true }]]);
  });
  it("drags only the internal divider and persists the latest position after an in-flight update", async () => {
    await start();
    await wrapper.find('[data-form-id="a"]').setValue("retained draft");
    mock.invoke.mockClear();
    const frames = new Map<number, FrameRequestCallback>();
    let nextFrame = 0;
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => { frames.set(++nextFrame, callback); return nextFrame; });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
    const runFrame = () => { const callbacks = [...frames.values()]; frames.clear(); callbacks.forEach(callback => callback(0)); };
    let release!: () => void;
    const held = new Promise<void>(resolve => { release = resolve; });
    mock.invoke.mockImplementation(async (command: string, args: { width: number; finished: boolean }) => {
      if (command === "popup_inbox_resize_sidebar") {
        if (!args.finished) await held;
        return { revision: 2, sidebarWidth: args.width, mainWidth: 800 - args.width, mainHeight: 620, previewWidth: 0 };
      }
    });
    const divider = wrapper.find(".inbox-divider");
    Object.defineProperty(divider.element, "setPointerCapture", { value: vi.fn(), configurable: true });
    const pointer = (type: string, clientX: number) => {
      const event = new MouseEvent(type, { bubbles: true, cancelable: true, clientX });
      Object.defineProperty(event, "pointerId", { value: 1 });
      divider.element.dispatchEvent(event);
      if (type === "pointerdown") expect(event.defaultPrevented).toBe(true);
    };
    pointer("pointerdown", 240);
    pointer("pointermove", 300); runFrame(); await flushPromises();
    expect(mock.invoke).toHaveBeenCalledWith("popup_inbox_resize_sidebar", { width: 300, finished: false });
    pointer("pointermove", 330);
    await divider.trigger("lostpointercapture"); await flushPromises();
    expect(mock.invoke.mock.calls).toHaveLength(1);
    release(); await flushPromises(); runFrame(); await flushPromises();
    expect(mock.invoke.mock.calls).toEqual([
      ["popup_inbox_resize_sidebar", { width: 300, finished: false }],
      ["popup_inbox_resize_sidebar", { width: 330, finished: true }],
    ]);
    expect(wrapper.classes()).not.toContain("inbox-frozen");
    expect((wrapper.find('[data-form-id="a"]').element as HTMLTextAreaElement).value).toBe("retained draft");
    expect((wrapper.element as HTMLElement).style.getPropertyValue("--inbox-sidebar")).toBe("330px");
  });
  it("highlights once after landing, then starts ripple without clearing unread state", async () => {
    await start();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    emit("popup-inbox-show", request("c")); await flushPromises();
    const row = wrapper.findAll(".inbox-row")[2];
    expect(row.findComponent(UnreadRipple).props("active")).toBe(false);
    expect(row.classes()).not.toContain("flash");
    wrapper.findComponent(InboxArrivalNotice).vm.$emit("settled", "c", "landed");
    await flushPromises();
    await vi.advanceTimersByTimeAsync(639); expect(row.classes()).toContain("flash");
    await vi.advanceTimersByTimeAsync(1);
    expect(row.classes()).not.toContain("flash");
    expect(row.find(".inbox-dot").classes()).toContain("unread");
    expect(row.findComponent(UnreadRipple).props("active")).toBe(true);
    expect(wrapper.find('[data-inbox-request="a"]').isVisible()).toBe(true);
    await row.trigger("click"); await tick(126);
    expect(row.findComponent(UnreadRipple).props("active")).toBe(false);
    expect(row.classes()).not.toContain("unread");
  });
  it("skips a successor already ended by a batch and opens the surviving arrival", async () => {
    await start(); emit("popup-inbox-show", request("c", "/other")); await flushPromises();
    mock.invoke.mockImplementation(async (command: string, args: { requestId?: string }) => {
      if (command === "popup_inbox_activate" && args.requestId === "b") throw "popup request is no longer pending";
      if (command === "popup_inbox_layout") return { revision: 2, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0 };
    });
    emit("popup-inbox-terminal", { requestId: "a", winner: "popup" });
    emit("popup-inbox-terminal", { requestId: "b", winner: "popup" });
    await flushPromises();
    expect(wrapper.findAll(".inbox-row")).toHaveLength(1);
    expect(wrapper.find('[data-inbox-request="c"]').isVisible()).toBe(true);
    expect(wrapper.find(".inbox-error").exists()).toBe(false);
  });
  it("retains mounted drafts and keeps arrivals out of the close snapshot", async () => {
    await start(); await wrapper.find('[data-form-id="a"]').setValue("draft a");
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    await wrapper.findAll(".inbox-row")[1].trigger("click"); await tick(126);
    expect(wrapper.find('[data-inbox-request="b"]').isVisible()).toBe(true);
    await wrapper.findAll(".inbox-row")[0].trigger("click"); await tick(126);
    expect(wrapper.find('[data-inbox-request="a"]').isVisible()).toBe(true);
    expect((wrapper.find('[data-form-id="a"]').element as HTMLTextAreaElement).value).toBe("draft a");
    emit("popup-inbox-close", undefined); await flushPromises();
    emit("popup-inbox-show", request("c")); await flushPromises();
    await wrapper.find(".inbox-cancel").trigger("click"); await flushPromises();
    expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === "cancel_popup").map(([, args]) => args.requestId)).toEqual(["a", "b"]);
  });

  it("keeps main canvas coordinates fixed while native commit is pending", async () => {
    let release!: () => void;
    const frame = new Promise<void>(resolve => { release = resolve; });
    let sidebarFrame = false;
    let revision = 0;
    mock.invoke.mockImplementation(async (command: string, args: { sidebar?: boolean }) => {
      if (command === "popup_inbox_init") return { recovered: false, requests: [request("a")] };
      if (command === "popup_inbox_layout") {
        sidebarFrame = !!args.sidebar;
        return { revision: ++revision, sidebarWidth: args.sidebar ? 240 : 0, mainWidth: 560,
          mainHeight: 620, previewWidth: 0, canvas: { left: 606, width: 2766, height: 620 }, frame: { width: args.sidebar ? 806 : 560 } };
      }
      if (command === "popup_inbox_commit" && sidebarFrame) return frame;
    });
    await start();
    const before = (wrapper.element as HTMLElement).style.getPropertyValue("--inbox-canvas-left");
    mock.invoke.mockClear(); emit("popup-inbox-show", request("b")); await flushPromises();
    expect(wrapper.classes()).toContain("inbox-native");
    expect((wrapper.element as HTMLElement).style.getPropertyValue("--inbox-canvas-left")).toBe(before);
    expect((wrapper.element as HTMLElement).style.getPropertyValue("--inbox-main")).toBe("560px");
    expect(mock.invoke.mock.calls.some(([cmd]) => cmd === "popup_inbox_finish")).toBe(false);
    release(); await flushPromises();
    expect(mock.invoke.mock.calls.some(([cmd]) => cmd === "popup_inbox_finish")).toBe(true);
  });
  it("places the native preview before the window reveals it", async () => {
    await start(); mock.invoke.mockClear();
    let release!: () => void;
    mock.nativeSync.mockImplementationOnce(() => new Promise<void>(resolve => { release = resolve; }));
    emit("popup-inbox-show", request("c")); await flushPromises();
    expect(mock.invoke.mock.calls.some(([cmd]) => cmd === "popup_inbox_commit")).toBe(false);
    release(); await flushPromises();
    expect(mock.invoke.mock.calls.some(([cmd]) => cmd === "popup_inbox_finish")).toBe(true);
    const commitIndex = mock.invoke.mock.calls.findIndex(([cmd]) => cmd === "popup_inbox_commit");
    expect(mock.nativeSync.mock.invocationCallOrder[mock.nativeSync.mock.invocationCallOrder.length - 1]).toBeLessThan(mock.invoke.mock.invocationCallOrder[commitIndex]);
  });
  it("pins the used body before native preparation and resumes only after finish", async () => {
    let release!: () => void;
    const finish = new Promise<void>(resolve => { release = resolve; });
    const normal = { revision: 1, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0,
      canvas: { left: 606, width: 1166, height: 620, frozen: false }, frame: { width: 806, height: 620 } };
    mock.invoke.mockImplementation(async (command: string) => {
      if (command === "popup_inbox_init") return { requests: [request("a")], recovered: false };
      if (command === "popup_inbox_layout") return { ...normal, canvas: { ...normal.canvas, width: 4000, frozen: true } };
      if (command === "popup_inbox_finish") return normal;
    });
    await start();
    expect(wrapper.classes()).not.toContain("inbox-frozen");
    const measure = vi.spyOn(wrapper.find(".inbox-body").element, "getBoundingClientRect");
    measure.mockReturnValue({ width: 720 } as DOMRect);
    mock.invoke.mockImplementation(async (command: string) => {
      if (command === "popup_inbox_layout") {
        expect(wrapper.classes()).toContain("inbox-frozen");
        expect((wrapper.element as HTMLElement).style.getPropertyValue("--inbox-body-width")).toBe("720px");
        expect(measure).toHaveBeenCalled();
        return { ...normal, canvas: { ...normal.canvas, width: 4000, frozen: true } };
      }
      if (command === "popup_inbox_finish") { await finish; return normal; }
    });
    emit("popup-inbox-show", request("b")); await flushPromises();
    expect(wrapper.classes()).toContain("inbox-frozen");
    release(); await flushPromises();
    expect(wrapper.classes()).not.toContain("inbox-frozen");
    expect((wrapper.element as HTMLElement).style.getPropertyValue("--inbox-main")).toContain("100vw");
    measure.mockRestore();
  });
  it("reuses a responsive native canvas without toggling inbox-frozen on settled 2->3 arrivals", async () => {
    const responsive = (revision: number) => ({
      revision, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0, limited: false,
      canvas: { left: 246, width: 806, height: 620, frozen: false }, frame: { width: 806, height: 620 },
    });
    let rev = 0;
    mock.invoke.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
      if (command === "popup_inbox_init") return { requests: [request("a"), request("b")], recovered: false };
      if (command === "popup_inbox_layout") {
        const next = ++rev;
        if (args?.reuseOnly) {
          expect(wrapper.classes()).not.toContain("inbox-frozen");
          return responsive(next);
        }
        return { ...responsive(next), canvas: { ...responsive(next).canvas, width: 4000, frozen: true } };
      }
      if (command === "popup_inbox_finish") return responsive(rev);
    });
    await start();
    expect(wrapper.classes()).not.toContain("inbox-frozen");
    const measure = vi.spyOn(wrapper.find(".inbox-body").element, "getBoundingClientRect");
    mock.invoke.mockClear();
    emit("popup-inbox-show", request("c")); await flushPromises();
    expect(wrapper.classes()).not.toContain("inbox-frozen");
    expect(measure).not.toHaveBeenCalled();
    expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === "popup_inbox_layout")).toEqual([
      ["popup_inbox_layout", { sidebar: true, sidebarWidth: null, preview: false, mainExtent: null, reuseOnly: true }],
    ]);
    expect(mock.invoke.mock.calls.some(([cmd]) => cmd === "popup_inbox_commit")).toBe(true);
    expect(mock.invoke.mock.calls.some(([cmd]) => cmd === "popup_inbox_finish")).toBe(true);
    measure.mockRestore();
  });
  it("pins and retries popup_inbox_layout without finish cleanup when native declines reuse with needsPin", async () => {
    const responsive = (revision: number) => ({
      revision, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0, limited: false,
      canvas: { left: 246, width: 806, height: 620, frozen: false }, frame: { width: 806, height: 620 },
    });
    let rev = 0;
    mock.invoke.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
      if (command === "popup_inbox_init") return { requests: [request("a"), request("b")], recovered: false };
      if (command === "popup_inbox_layout") {
        if (args?.reuseOnly) {
          expect(wrapper.classes()).not.toContain("inbox-frozen");
          return { ...responsive(rev), needsPin: true };
        }
        const next = ++rev;
        if (next > 1) {
          expect(wrapper.classes()).toContain("inbox-frozen");
          expect((wrapper.element as HTMLElement).style.getPropertyValue("--inbox-body-width")).toBe("720px");
        }
        return { ...responsive(next), canvas: { ...responsive(next).canvas, width: 4000, frozen: true } };
      }
      if (command === "popup_inbox_finish") return responsive(rev);
    });
    await start();
    const measure = vi.spyOn(wrapper.find(".inbox-body").element, "getBoundingClientRect");
    measure.mockReturnValue({ width: 720 } as DOMRect);
    mock.invoke.mockClear();
    emit("popup-inbox-show", request("c")); await flushPromises();
    expect(measure).toHaveBeenCalled();
    expect(wrapper.classes()).not.toContain("inbox-frozen");
    expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === "popup_inbox_layout")).toEqual([
      ["popup_inbox_layout", { sidebar: true, sidebarWidth: null, preview: false, mainExtent: null, reuseOnly: true }],
      ["popup_inbox_layout", { sidebar: true, sidebarWidth: null, preview: false, mainExtent: null }],
    ]);
    expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === "popup_inbox_finish")).toHaveLength(1);
    measure.mockRestore();
  });
  it("restores the responsive allocation if a pinned retry rejects after needsPin", async () => {
    const responsive = (revision: number) => ({
      revision, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0, limited: false,
      canvas: { left: 246, width: 806, height: 620, frozen: false }, frame: { width: 806, height: 620 },
    });
    let rev = 0;
    mock.invoke.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
      if (command === "popup_inbox_init") return { requests: [request("a"), request("b")], recovered: false };
      if (command === "popup_inbox_layout") {
        if (args?.reuseOnly) return { ...responsive(rev), needsPin: true };
        if (rev >= 1) throw new Error("retry failed");
        const next = ++rev;
        return { ...responsive(next), canvas: { ...responsive(next).canvas, width: 4000, frozen: true } };
      }
      if (command === "popup_inbox_finish") return responsive(rev);
    });
    await start();
    expect(wrapper.classes()).not.toContain("inbox-frozen");
    mock.invoke.mockClear();
    emit("popup-inbox-show", request("c")); await flushPromises();
    expect(wrapper.classes()).not.toContain("inbox-frozen");
    expect((wrapper.element as HTMLElement).style.getPropertyValue("--inbox-main")).toContain("100vw");
    expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === "popup_inbox_finish")).toHaveLength(0);
  });
  it("rejects stale replay after a terminal and idles only when all requests ended", async () => {
    await start(); emit("popup-inbox-terminal", { requestId: "b", winner: "popup" }); await flushPromises();
    emit("popup-inbox-show", request("b")); await flushPromises();
    expect(wrapper.findAll(".inbox-row")).toHaveLength(1);
    expect(mock.invoke).not.toHaveBeenCalledWith("popup_inbox_idle", undefined);
    emit("popup-inbox-terminal", { requestId: "a", winner: "popup" }); await flushPromises();
    expect(wrapper.findAll(".inbox-row")).toHaveLength(0);
    expect(mock.invoke.mock.calls.some(([cmd]) => cmd === "popup_inbox_idle")).toBe(true);
  });
  const phase = () => wrapper.attributes("data-completion-phase");
  async function tick(ms: number) { await vi.advanceTimersByTimeAsync(ms); await flushPromises(); }
  it("immediately moves the body after success and restores the successor's draft and selection", async () => {
    await start();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    await wrapper.findAll(".inbox-row")[1].trigger("click"); await tick(126);
    const input = wrapper.find('[data-form-id="b"]').element as HTMLTextAreaElement;
    input.value = "saved answer"; input.focus(); input.setSelectionRange(2, 5);
    await wrapper.findAll(".inbox-row")[0].trigger("click"); await tick(126);
    emit("popup-inbox-terminal", { requestId: "a", winner: "popup", completion: "sent" }); await flushPromises();
    expect(phase()).toBe("out");
    expect(wrapper.find('[data-inbox-request="a"] .footer').text()).toBe("Send");
    expect(wrapper.text()).not.toContain("Sent");
    await wrapper.findAll(".inbox-row")[1].trigger("click"); await flushPromises();
    expect(wrapper.find('[data-inbox-request="a"]').isVisible()).toBe(true);
    expect(phase()).toBe("out");
    expect(wrapper.find('[data-inbox-request="a"]').attributes("data-answer-phase")).toBe("out");
    expect(wrapper.find(".inbox-entry-collapse").exists()).toBe(true);
    await tick(126); expect(phase()).toBe("in");
    expect(wrapper.find('[data-inbox-request="b"]').isVisible()).toBe(true);
    expect(wrapper.find('[data-inbox-request="b"] .footer').text()).toBe("Send");
    expect(mock.scopes.get("b")!.blocked.value).toBe(true);
    await tick(174);
    expect(phase()).toBeUndefined(); expect(wrapper.findAll(".inbox-row")).toHaveLength(1);
    expect(mock.scopes.get("b")!.blocked.value).toBe(false);
    expect(input.value).toBe("saved answer"); expect(document.activeElement).toBe(input);
    expect([input.selectionStart, input.selectionEnd]).toEqual([2, 5]);
  });
  it("waits for an unopened form and native preview before clearing unread or revealing its body", async () => {
    await start(); mock.heldReady.add("b");
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    emit("popup-inbox-terminal", { requestId: "a", winner: "popup", completion: "sent" }); await flushPromises();
    expect(wrapper.find('[data-inbox-request="b"]').isVisible()).toBe(false);
    await tick(600); expect(phase()).toBe("waiting");
    expect(wrapper.findAll(".inbox-row")[1].classes()).toContain("unread");
    mock.scopes.get("b")!.ready("b"); await flushPromises();
    expect(phase()).toBe("out");
    let release!: () => void;
    mock.nativeSync.mockImplementation(async id => { if (id === "b") {
      expect(mock.scopes.get("b")!.nativePreviewBlocked!.value).toBe(false);
      await new Promise<void>(resolve => { release = resolve; });
    } });
    await tick(126); expect(phase()).toBe("prepare");
    expect(wrapper.find('[data-inbox-request="b"]').attributes("data-answer-phase")).toBe("prepare");
    expect(wrapper.find('[data-inbox-request="b"]').classes()).toContain("inbox-preparing");
    expect(wrapper.find('[data-inbox-request="a"] .footer').text()).toBe("Send");
    expect(wrapper.findAll(".inbox-row")[0].classes()).toContain("selected");
    expect(wrapper.findAll(".inbox-row")[1].classes()).toContain("unread");
    release(); await flushPromises(); expect(phase()).toBe("in");
    expect(wrapper.findAll(".inbox-row")[1].classes()).not.toContain("unread");
    await tick(174); expect(phase()).toBeUndefined();
  });
  it("skips successors ended during preparation and incorporates arrivals while waiting for readiness", async () => {
    await start(); mock.heldReady.add("b");
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    emit("popup-inbox-terminal", { requestId: "a", winner: "popup", completion: "submitted" }); await flushPromises();
    emit("popup-inbox-terminal", { requestId: "b", winner: "slack" });
    emit("popup-inbox-show", request("c", "/other")); await flushPromises();
    await tick(126); await tick(174);
    expect(wrapper.findAll(".inbox-row")).toHaveLength(1);
    expect(wrapper.find('[data-inbox-request="c"]').isVisible()).toBe(true);
    expect(wrapper.find(".inbox-error").exists()).toBe(false);
    expect(mock.invoke.mock.calls.some(([cmd, args]) => cmd === "popup_inbox_activate" && args.requestId === "b")).toBe(false);
  });
  it("hides a successor ended during entrance and resumes with the next surviving request", async () => {
    await start(); emit("popup-inbox-show", request("c")); await flushPromises();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    emit("popup-inbox-terminal", { requestId: "a", winner: "popup", completion: "sent" }); await flushPromises();
    await tick(126); expect(phase()).toBe("in");
    emit("popup-inbox-terminal", { requestId: "b", winner: "slack" }); await flushPromises();
    expect(wrapper.find('[data-inbox-request="b"]').isVisible()).toBe(false);
    await tick(174); expect(wrapper.find('[data-inbox-request="c"]').isVisible()).toBe(true);
    await tick(174); expect(phase()).toBeUndefined();
    expect(wrapper.findAll(".inbox-row")).toHaveLength(1);
  });
  it("closes the last answered request immediately and accepts a subsequent arrival", async () => {
    mock.invoke.mockImplementation(async command => {
      if (command === "popup_inbox_init") return { requests: [request("a")], recovered: false };
      if (command === "popup_inbox_layout") return { revision: 1, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0 };
    });
    await start(); vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    emit("popup-inbox-terminal", { requestId: "a", winner: "popup", completion: "sent" }); await flushPromises();
    expect(phase()).toBeUndefined(); expect(wrapper.findAll(".inbox-row")).toHaveLength(0);
    expect(mock.invoke.mock.calls.some(([cmd]) => cmd === "popup_inbox_idle")).toBe(true);
    emit("popup-inbox-show", request("b")); await flushPromises();
    expect(wrapper.find('[data-inbox-request="b"]').isVisible()).toBe(true);
  });
  it("switches without a confirmation or animation timer when reduced motion is enabled", async () => {
    vi.stubGlobal("matchMedia", () => ({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    await start(); vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    emit("popup-inbox-terminal", { requestId: "a", winner: "popup", completion: "submitted" }); await flushPromises();
    expect(phase()).toBeUndefined();
    expect(wrapper.find('[data-inbox-request="b"]').isVisible()).toBe(true);
    expect(wrapper.find(".inbox-entry-collapse").exists()).toBe(false);
    emit("popup-inbox-terminal", { requestId: "b", winner: "popup", completion: "sent" }); await flushPromises();
    expect(wrapper.findAll(".inbox-row")).toHaveLength(0);
    expect(mock.invoke.mock.calls.some(([cmd]) => cmd === "popup_inbox_idle")).toBe(true);
    expect(vi.getTimerCount()).toBe(0);
  });
  it("prepares a successor during sending while retaining the current form and unread state", async () => {
    await start();
    expect(wrapper.find('[data-inbox-request="b"]').exists()).toBe(false);
    mock.scopes.get("a")!.sending?.(); await flushPromises();
    expect(wrapper.find('[data-inbox-request="b"]').exists()).toBe(true);
    expect(wrapper.find('[data-inbox-request="b"]').isVisible()).toBe(false);
    expect(wrapper.find('[data-inbox-request="a"]').isVisible()).toBe(true);
    expect(wrapper.findAll(".inbox-row")[1].classes()).toContain("unread");
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    emit("popup-inbox-terminal", { requestId: "a", winner: "popup", completion: "sent" }); await flushPromises();
    expect(phase()).toBe("out");
    await tick(126); await tick(174); expect(phase()).toBeUndefined();
  });
  it("animates a local cancellation into the successor and collapses its row", async () => {
    await start();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    emit("popup-inbox-terminal", { requestId: "a", winner: "popup", completion: "cancelled" }); await flushPromises();
    expect(phase()).toBe("out");
    expect(wrapper.find('[data-inbox-request="a"]').attributes("data-answer-phase")).toBe("out");
    expect(wrapper.find(".inbox-entry-collapse").exists()).toBe(true);
    await tick(126); expect(phase()).toBe("in");
    expect(wrapper.find('[data-inbox-request="b"]').isVisible()).toBe(true);
    expect(wrapper.find('[data-inbox-request="b"]').attributes("data-answer-phase")).toBe("in");
    await tick(174);
    expect(phase()).toBeUndefined();
    expect(wrapper.findAll(".inbox-row")).toHaveLength(1);
  });
  it("never animates a terminal without completion or with an external winner", async () => {
    await start(); vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    emit("popup-inbox-terminal", { requestId: "a", winner: "slack", completion: "cancelled" }); await flushPromises();
    expect(phase()).toBeUndefined(); expect(wrapper.find(".inbox-completed-check").exists()).toBe(false);
    emit("popup-inbox-terminal", { requestId: "b", winner: "popup" }); await flushPromises();
    expect(wrapper.findAll(".inbox-row")).toHaveLength(0); expect(phase()).toBeUndefined();
  });
  describe("a request that ends elsewhere while it is open (spec D13)", () => {
    const hint = () => wrapper.find(".inbox-hint");
    it("takes the user on to the next request at once and says what happened there", async () => {
      await start(); vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      emit("popup-inbox-terminal", { requestId: "a", winner: "Slack" }); await flushPromises();
      // No stop to read a notice and no animation: the next body is simply there, and a chip says what happened.
      expect(phase()).toBeUndefined();
      expect(wrapper.find('[data-inbox-request="a"]').exists()).toBe(false);
      expect(wrapper.find('[data-inbox-request="b"]').isVisible()).toBe(true);
      expect(mock.invoke.mock.calls.some(([cmd, args]) => cmd === "popup_inbox_activate" && args.requestId === "b")).toBe(true);
      expect(wrapper.find(".inbox-notice").exists()).toBe(false);
      expect(hint().find(".inbox-hint-text").text()).toBe(en.popup.inbox.ended);
      expect(hint().find(".inbox-hint-source").text()).toBe("Slack");
      await tick(2599); expect(hint().exists()).toBe(true);
      await tick(1); expect(hint().exists()).toBe(false);
      expect(vi.getTimerCount()).toBe(0);
    });
    it("keeps the ended body on screen, inert, until the next one is ready, so the window is never blank", async () => {
      await start(); mock.heldReady.add("b"); vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      emit("popup-inbox-terminal", { requestId: "a", winner: "Slack" }); await flushPromises();
      expect(wrapper.find('[data-inbox-request="a"]').isVisible()).toBe(true);
      expect(mock.scopes.get("a")!.blocked.value).toBe(true);
      expect(hint().exists()).toBe(false);
      // Readiness is the only gate: there is no deadline and no pause.
      await tick(5000); expect(wrapper.find('[data-inbox-request="a"]').isVisible()).toBe(true);
      mock.scopes.get("b")!.ready("b"); await flushPromises();
      expect(wrapper.find('[data-inbox-request="a"]').exists()).toBe(false);
      expect(wrapper.find('[data-inbox-request="b"]').isVisible()).toBe(true);
      expect(hint().exists()).toBe(true);
    });
    it("closes at once and says nothing when it was the last request", async () => {
      mock.invoke.mockImplementation(async command => {
        if (command === "popup_inbox_init") return { requests: [request("a")], recovered: false };
        if (command === "popup_inbox_layout") return { revision: 1, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0 };
      });
      await start(); vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      emit("popup-inbox-terminal", { requestId: "a", winner: "Slack" }); await flushPromises();
      expect(wrapper.findAll(".inbox-row")).toHaveLength(0);
      expect(mock.invoke.mock.calls.some(([cmd]) => cmd === "popup_inbox_idle")).toBe(true);
      expect(wrapper.find(".inbox-notice").exists()).toBe(false); expect(hint().exists()).toBe(false);
      expect(vi.getTimerCount()).toBe(0);
    });
    it("leaves a request that was not open alone and says nothing", async () => {
      await start();
      emit("popup-inbox-terminal", { requestId: "b", winner: "Slack" }); await flushPromises();
      expect(wrapper.find('[data-inbox-request="a"]').isVisible()).toBe(true);
      expect(wrapper.findAll(".inbox-row")).toHaveLength(1); expect(hint().exists()).toBe(false);
    });
    it("names no source when the request ended without one", async () => {
      await start();
      emit("popup-inbox-terminal", { requestId: "a", winner: "" }); await flushPromises();
      expect(hint().find(".inbox-hint-text").text()).toBe(en.popup.inbox.ended);
      expect(hint().find(".inbox-hint-source").exists()).toBe(false);
    });
    it("takes the hint away with the card it was said on", async () => {
      await start(); emit("popup-inbox-show", request("c", "/other")); await flushPromises();
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      emit("popup-inbox-terminal", { requestId: "a", winner: "Slack" }); await flushPromises();
      expect(wrapper.find('[data-inbox-request="b"]').isVisible()).toBe(true); expect(hint().exists()).toBe(true);
      await wrapper.find('[data-inbox-row="c"]').trigger("click"); await tick(126); await tick(174);
      expect(wrapper.find('[data-inbox-request="c"]').isVisible()).toBe(true);
      expect(hint().exists()).toBe(false);
    });
    it("replaces the hint when the next request ends as well", async () => {
      await start(); emit("popup-inbox-show", request("c")); await flushPromises();
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      emit("popup-inbox-terminal", { requestId: "a", winner: "Slack" }); await flushPromises();
      expect(hint().find(".inbox-hint-source").text()).toBe("Slack");
      await tick(1500);
      emit("popup-inbox-terminal", { requestId: "b", winner: "Telegram" }); await flushPromises();
      expect(wrapper.find('[data-inbox-request="c"]').isVisible()).toBe(true);
      expect(wrapper.findAll(".inbox-hint")).toHaveLength(1);
      expect(hint().find(".inbox-hint-source").text()).toBe("Telegram");
      // The first hint's time is over now; it must not take the second one away early.
      await tick(1100); expect(hint().exists()).toBe(true);
      await tick(1500); expect(hint().exists()).toBe(false);
    });
  });
  it("settles all readiness and animation waits on disposal", async () => {
    await start(); mock.heldReady.add("b"); vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    emit("popup-inbox-terminal", { requestId: "a", winner: "popup", completion: "sent" }); await flushPromises();
    wrapper.unmount(); unmounted = true; await flushPromises();
    const calls = mock.invoke.mock.calls.length;
    await tick(5000); expect(mock.invoke.mock.calls).toHaveLength(calls);
    expect(vi.getTimerCount()).toBe(0);
  });
  it("finishes a prepared native transaction without committing after disposal", async () => {
    await start(); vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    let release!: () => void;
    mock.nativeSync.mockImplementation(async id => { if (id === "b") await new Promise<void>(resolve => { release = resolve; }); });
    emit("popup-inbox-terminal", { requestId: "a", winner: "popup", completion: "sent" }); await flushPromises();
    await tick(126); expect(phase()).toBe("prepare");
    wrapper.unmount(); unmounted = true;
    mock.invoke.mockClear(); release(); await flushPromises();
    expect(mock.invoke.mock.calls).toEqual([["popup_inbox_finish", { revision: 1, arrival: false }]]);
    expect(vi.getTimerCount()).toBe(0);
  });
  it("never reopens a committed answer when the successor's geometry fails", async () => {
    await start(); vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    mock.invoke.mockImplementation(async (command: string) => { if (command === "popup_inbox_layout") throw "layout unavailable"; });
    emit("popup-inbox-terminal", { requestId: "a", winner: "popup", completion: "sent" }); await flushPromises();
    await tick(126);
    expect(wrapper.find('[data-inbox-request="a"]').exists()).toBe(false);
    expect(wrapper.find('[data-inbox-request="b"]').isVisible()).toBe(true);
    expect(wrapper.find(".inbox-error").text()).toBe("layout unavailable");
    expect(mock.scopes.get("b")!.blocked.value).toBe(false);
  });
  it("keeps an expired native transaction out of user alerts and continues the queue", async () => {
    await start(); mock.invoke.mockClear();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    let expired = true;
    mock.invoke.mockImplementation(async (command: string) => {
      if (command === "popup_inbox_layout") return { revision: 2, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0 };
      if (command === "popup_inbox_commit" && expired) { expired = false; throw "preview geometry changed"; }
    });
    emit("popup-inbox-reconcile", undefined); await flushPromises();
    expect(mock.invoke).toHaveBeenCalledWith("popup_inbox_finish", { revision: 2, arrival: false });
    expect(wrapper.find(".inbox-error").exists()).toBe(false);
    expect(wrapper.text()).not.toContain("preview geometry changed");
    await wrapper.findAll(".inbox-row")[1].trigger("click"); await tick(126);
    expect(wrapper.find('[data-inbox-request="b"]').isVisible()).toBe(true);
    expect(wrapper.find(".inbox-error").exists()).toBe(false);
  });
  it("clears a prior queue error after a successful manual request switch", async () => {
    await start();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    mock.invoke.mockRejectedValueOnce("window unavailable");
    emit("popup-inbox-focus", "b"); await flushPromises();
    expect(wrapper.find(".inbox-error").text()).toBe("window unavailable");
    await wrapper.findAll(".inbox-row")[1].trigger("click"); await tick(126);
    expect(wrapper.find('[data-inbox-request="b"]').isVisible()).toBe(true);
    expect(wrapper.find(".inbox-error").exists()).toBe(false);
  });
  it("does not carry an old queue error into another round on the same host", async () => {
    mock.invoke.mockImplementation(async command => {
      if (command === "popup_inbox_init") return { requests: [request("a")], recovered: false };
      if (command === "popup_inbox_layout") return { revision: 1, sidebarWidth: 0, mainWidth: 560, mainHeight: 620, previewWidth: 0 };
    });
    await start();
    mock.invoke.mockRejectedValueOnce("window unavailable");
    emit("popup-inbox-focus", "a"); await flushPromises();
    expect(wrapper.find(".inbox-error").exists()).toBe(true);
    emit("popup-inbox-terminal", { requestId: "a", winner: "popup" }); await flushPromises();
    expect(wrapper.find(".inbox-error").exists()).toBe(false);
    emit("popup-inbox-show", request("b")); await flushPromises();
    expect(wrapper.find('[data-inbox-request="b"]').isVisible()).toBe(true);
    expect(wrapper.find(".inbox-error").exists()).toBe(false);
  });
  it("retains a cancellation failure while background layout succeeds", async () => {
    await start(); emit("popup-inbox-close", undefined); await flushPromises();
    mock.invoke.mockImplementation(async command => {
      if (command === "cancel_popup") throw "cancellation unavailable";
      if (command === "popup_inbox_layout") return { revision: 2, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0 };
    });
    await wrapper.find(".inbox-cancel").trigger("click"); await flushPromises();
    emit("popup-inbox-reconcile", undefined); await flushPromises();
    expect(wrapper.find(".status-error").text()).toBe("cancellation unavailable");
  });
});
