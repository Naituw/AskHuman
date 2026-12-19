import { flushPromises } from "@vue/test-utils";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useRequestPageInbox } from "./requestPageInbox.testkit";
import * as tauriEvent from "@tauri-apps/api/event";
import { holdSubmissions, noteToSend } from "./requestPageSend.testkit";

vi.hoisted(() => {
  Object.defineProperty(navigator, "userAgent", { configurable: true, value: "Mozilla/5.0 (Macintosh)" });
});

describe("native preview keys on a default-module note page", () => {
  const rig = useRequestPageInbox(true);
  const { invoke } = rig;
  const page = () => rig.pane("n1");
  const registrations = vi.mocked(tauriEvent.listen);
  const latestNativeSurface = () => invoke.mock.calls
    .filter(([command]) => command === "popup_preview_native").slice(-1).map(([, args]) => [args.requestId, args.index]);

  afterEach(() => {
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  function emit(name: string, payload: unknown) {
    for (const [registered, listener] of registrations.mock.calls) {
      if (registered === name) listener({ event: name, id: 1, payload });
    }
  }

  async function pdf() {
    vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      return this.matches(".attachment-preview-native") ? new DOMRect(578, 48, 320, 570) : new DOMRect();
    });
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation(async (command, ...args) => {
      if (command === "popup_inbox_layout" && args[0].preview) {
        return { ...await original(command, ...args), previewWidth: 320, frame: { width: 1132, height: 620 } };
      }
      if (command === "popup_preview_read") return { ...args[0], content: { kind: "native" } };
      return original(command, ...args);
    });
    const owner = noteToSend("n2", 2);
    if (owner.interaction.type !== "ask") throw new Error("Expected note");
    owner.interaction.request.message.files = [{ path: "/tmp/n2.pdf", name: "n2.pdf", size: 24, isImage: false }];
    await rig.mountInbox(noteToSend("n1", 1), owner);
    await page().get('[data-note-member="n2"] .attachment').trigger("click");
    await vi.dynamicImportSettled();
    await flushPromises();
    expect(rig.inbox.get('.inbox-request:not([inert="true"])').attributes("data-inbox-request")).toBe("n1");
    expect(page().get(".attachment-preview-name").text()).toBe("n2.pdf");
    expect(latestNativeSurface()).toEqual([["n2", 0]]);
  }

  async function key(key: string, metadata: object = {}) {
    emit("popup-preview-native-key", { requestId: "n2", index: 0, key, ...metadata });
    await flushPromises();
  }

  it("closes the nonrepresentative note's PDF on native Escape", async () => {
    await pdf();
    await key("Escape");
    expect(page().find(".attachment-preview").exists()).toBe(false);
    expect(latestNativeSurface()).toEqual([["n2", null]]);
  });

  it("advances the nonrepresentative note's native PDF Find once", async () => {
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    await pdf();
    await key("f", { metaKey: true, selection: "selected PDF text" });
    expect(page().get<HTMLInputElement>(".popup-find-input").element.value).toBe("selected PDF text");
    await vi.advanceTimersByTimeAsync(100);
    const searches = () => invoke.mock.calls.filter(([command]) => command === "popup_preview_find").map(([, args]) => args.search);
    const search = searches().find(payload => payload.action === "search")!;
    expect(search).toMatchObject({ requestId: "n2", index: 0, query: "selected PDF text" });
    emit("popup-preview-find", { requestId: "n2", index: 0, generation: search.generation, current: 0, total: 3, status: "ready" });
    await flushPromises();
    await key("g", { metaKey: true });
    expect(searches().filter(payload => payload.action === "go")).toEqual([{ ...search, action: "go", navigate: false, delta: 1 }]);
    expect(page().get(".popup-main").classes()).not.toContain("cmd-held");
  });

  it("opens the window close dialog once on native Cmd-W from the nonrepresentative note", async () => {
    await pdf();
    await rig.openReply("n2");
    await page().get('[data-note-reply="n2"] textarea').setValue("Keep this draft");
    await flushPromises();
    vi.spyOn(Date, "now").mockReturnValue(Date.now() + 1000);
    await key("w", { metaKey: true });
    expect(rig.inbox.findAll(".inbox-close-dialog")).toHaveLength(1);
    expect(invoke.mock.calls.filter(([command]) => command === "submit_popup" || command === "cancel_popup")).toEqual([]);
  });

  it("closes the workspace from a native PDF without acknowledging a note or losing its reply", async () => {
    rig.workspace();
    await pdf();
    await rig.openReply("n2");
    const editor = () => page().get<HTMLTextAreaElement>('[data-note-reply="n2"] textarea');
    await editor().setValue("keep this");
    await flushPromises();
    vi.spyOn(Date, "now").mockReturnValue(Date.now() + 1000);
    await key("w", { metaKey: true });
    expect(invoke.mock.calls).toContainEqual(["popup_workspace", { action: { kind: "close" } }]);
    expect(rig.inbox.find(".inbox-close-dialog").exists()).toBe(false);
    expect(invoke.mock.calls.some(([cmd]) => cmd === "submit_popup" || cmd === "cancel_popup")).toBe(false);
    emit("popup-inbox-focus", "");
    await flushPromises();
    expect(editor().element.value).toBe("keep this");
  });

  it("starts one legacy note batch on native Cmd-Enter from the nonrepresentative note", async () => {
    const host = holdSubmissions(rig);
    await pdf();
    await key("Enter", { metaKey: true });
    expect(host.ids()).toEqual(["n1"]);
    await host.settle("n1");
    expect(host.ids()).toEqual(["n1", "n2"]);
    await host.settle("n2");
    await host.terminal("n1", "popup", "sent");
    await host.terminal("n2", "popup", "sent");
    expect(host.ids()).toEqual(["n1", "n2"]);
  });
});
