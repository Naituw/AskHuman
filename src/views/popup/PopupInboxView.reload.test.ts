import { onBeforeUnmount, onMounted } from "vue";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { PopupInboxRequest, ReloadCardSnapshot } from "../../lib/types";
import type { PopupScope } from "./usePopupCore";

const mock = vi.hoisted(() => ({
  invoke: vi.fn(),
  scopes: new Map<string, PopupScope>(),
  reloadReaders: new Map<string, () => ReloadCardSnapshot | null>(),
  handlers: new Map<string, (event: { payload: unknown }) => void>(),
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: mock.invoke }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, handler: (event: { payload: unknown }) => void) => {
    mock.handlers.set(name, handler);
    return () => mock.handlers.delete(name);
  },
}));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setFocus: vi.fn() }) }));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));
vi.mock("./PopupMember.vue", () => ({
  default: fakePopupMember((scope) => {
    const id = scope.requestId;
    mock.scopes.set(id, scope);
    onMounted(() => {
      scope.ready(id);
      scope.reloadReader?.(() => mock.reloadReaders.get(id)?.() ?? null);
    });
    onBeforeUnmount(() => {
      scope.reloadReader?.(null);
      mock.scopes.delete(id);
    });
  }),
}));
vi.mock("./PopupRegions.vue", () => ({ default: fakePopupRegions() }));

import { fakePopupMember, fakePopupRegions } from "./PopupInboxView.testkit";
import PopupInboxView from "../PopupInboxView.vue";

function request(id: string): PopupInboxRequest {
  return {
    requestId: id,
    sequence: id.charCodeAt(0),
    project: "/project",
    source: "Codex",
    lang: "en",
    createdAtMs: 1,
    interaction: {
      type: "ask",
      request: {
        id,
        isMarkdown: true,
        selectOnly: false,
        single: false,
        outputFormat: "text",
        message: { text: "", files: [] },
        questions: [{ message: `Request ${id}`, predefinedOptions: [] }],
      },
    },
  };
}

function emit(name: string, payload: unknown) {
  mock.handlers.get(name)!({ payload });
}

describe("Popup Host explicit lossless reload", () => {
  let wrapper: VueWrapper;

  beforeEach(() => {
    mock.handlers.clear();
    mock.invoke.mockReset();
    mock.scopes.clear();
    mock.reloadReaders.clear();
    vi.stubGlobal("CSS", { escape: (s: string) => s });
  });

  afterEach(() => {
    wrapper?.unmount();
    vi.unstubAllGlobals();
  });

  async function mountWith(snapshot: Record<string, unknown>, sidebarWidth = 240) {
    mock.invoke.mockImplementation(async (command: string) => {
      if (command === "popup_inbox_init") return snapshot;
      if (command === "popup_inbox_layout") {
        return { revision: 1, sidebarWidth, mainWidth: 560, mainHeight: 620, previewWidth: 0 };
      }
    });
    wrapper = mount(PopupInboxView, {
      attachTo: document.body,
      global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] },
    });
    await flushPromises();
  }

  it("shows the outdated notice on event without auto-reloading, and triggers reload on explicit click", async () => {
    await mountWith({ recovered: false, requests: [request("a"), request("b")] });
    expect(wrapper.find(".host-notice").exists()).toBe(false);

    emit("popup-host-outdated", true);
    await flushPromises();
    expect(wrapper.find('.host-notice[data-kind="outdated"]').exists()).toBe(true);
    expect(wrapper.find(".host-notice").text()).toContain(en.popup.inbox.hostOutdated);
    expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === "popup_inbox_reload")).toEqual([]);

    await wrapper.find('[data-testid="host-notice-reload"]').trigger("click");
    await flushPromises();
    expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === "popup_inbox_reload")).toEqual([
      ["popup_inbox_reload"],
    ]);
  });

  it("docks updates with the sidebar tools without taking title space and allows retry after an abort", async () => {
    await mountWith({ persistent: true, recovered: false, focusedRequestId: "", requests: [], outdated: true });
    expect(wrapper.find(".workspace-bottom .host-notice-bar + .workspace-tools").exists()).toBe(true);
    expect(wrapper.find(".inbox-body .host-notice-bar").exists()).toBe(false);
    emit("popup-host-reload", { handoffId: "demo" });
    await flushPromises();
    expect(wrapper.get(".host-notice").attributes("data-kind")).toBe("reloading");
    expect(wrapper.find(".inbox-drag-shield").exists()).toBe(true);
    emit("popup-host-reload-aborted", "Reload interrupted");
    await flushPromises();
    expect(wrapper.find(".inbox-drag-shield").exists()).toBe(false);
    const failed = wrapper.get('.workspace-bottom [data-kind="reloadFailed"]');
    expect(failed.attributes("title")).toBe("Reload interrupted");
    expect(failed.get(".hn-sr").text()).toBe("Reload interrupted");
    expect(failed.get(".hn-go").text()).toBe("Retry");
    expect(wrapper.find(".inbox-notice").exists()).toBe(false);
    await wrapper.get(".hn-go").trigger("click");
    expect(mock.invoke).toHaveBeenCalledWith("popup_inbox_reload");
  });

  it("reports a completed workspace reload in the tools row and leaves the answer area clear", async () => {
    await mountWith({ persistent: true, recovered: false, reloaded: true, focusedRequestId: "a", requests: [request("a")] });
    expect(wrapper.get('.workspace-bottom [data-kind="reloaded"] .hn-sr').text()).toBe(en.popup.inbox.reloaded);
    expect(wrapper.find(".inbox-notice, .inbox-body .host-notice").exists()).toBe(false);
  });

  it("allows a failed workspace reload request to be retried without a second error in the body", async () => {
    await mountWith({ persistent: true, recovered: false, focusedRequestId: "", outdated: true, requests: [] });
    mock.invoke.mockRejectedValueOnce(new Error("Still starting"));
    await wrapper.get(".hn-go").trigger("click");
    await flushPromises();
    expect(wrapper.get(".workspace-bottom .hn-sr").text()).toContain("Still starting");
    expect(wrapper.find(".inbox-error").exists()).toBe(false);
    await wrapper.get(".hn-go").trigger("click");
    expect(wrapper.get(".workspace-bottom .host-notice").attributes("data-kind")).toBe("reloading");
  });

  it("keeps the update reachable from the drawer after dismissing the brief prompt", async () => {
    await mountWith({ persistent: true, focusedRequestId: "", requests: [] }, 0);
    emit("popup-host-outdated", true);
    await flushPromises();
    await wrapper.get(".inbox-body .hn-x").trigger("click");
    expect(wrapper.find(".host-notice").exists()).toBe(false);
    await wrapper.get(".workspace-toggle.update-ready").trigger("click");
    await flushPromises();
    expect(wrapper.find(".workspace-bottom .hn-go").exists()).toBe(true);
    await wrapper.get(".workspace-toggle").trigger("click");
    await flushPromises();
    expect(wrapper.find(".host-notice").exists()).toBe(false);
  });

  it("allows dismissing the outdated notice without triggering reload", async () => {
    await mountWith({ recovered: false, outdated: true, requests: [request("a")] });
    expect(wrapper.find(".host-notice").exists()).toBe(true);

    await wrapper.find('[data-testid="host-notice-dismiss"]').trigger("click");
    await flushPromises();
    expect(wrapper.find(".host-notice").exists()).toBe(false);
    expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === "popup_inbox_reload")).toEqual([]);
  });

  it("hands the title strip to the notice only while there is one", async () => {
    await mountWith({ recovered: false, requests: [request("a")] });
    // The body says so, and the stylesheet hides the Agent session title under that mark.
    expect(wrapper.get(".inbox-body").attributes("data-host-notice")).toBeUndefined();

    emit("popup-host-outdated", true);
    await flushPromises();
    expect(wrapper.get(".inbox-body").attributes("data-host-notice")).toBe("outdated");

    emit("popup-host-outdated", false);
    await flushPromises();
    expect(wrapper.get(".inbox-body").attributes("data-host-notice")).toBeUndefined();
  });

  it("keeps the title strip draggable while the page reloads, and gives it back when the reload is abandoned", async () => {
    await mountWith({ recovered: false, outdated: true, requests: [request("a"), request("b")] });
    expect(wrapper.find(".inbox-drag-shield").exists()).toBe(false);

    emit("popup-host-reload", { handoffId: "123e4567-e89b-12d3-a456-426614174000" });
    await flushPromises();
    // The page is disabled: the body is inert and with it the drag regions inside the body and the list.
    const body = wrapper.get(".inbox-body");
    expect(body.attributes("inert")).toBe("true");
    expect(wrapper.get(".host-notice").attributes("data-kind")).toBe("reloading");
    // The strip that still moves the window lives outside every disabled subtree.
    const shield = wrapper.get(".inbox-drag-shield");
    expect(shield.attributes("data-tauri-drag-region")).toBeDefined();
    expect(body.element.contains(shield.element)).toBe(false);
    expect(wrapper.find(".inbox-sidebar").element.contains(shield.element)).toBe(false);

    emit("popup-host-reload-aborted", null);
    await flushPromises();
    expect(wrapper.find(".inbox-drag-shield").exists()).toBe(false);
    expect(body.attributes("inert")).toBe("false");
    expect(wrapper.get(".host-notice").attributes("data-kind")).toBe("outdated");
  });

  it("snapshots all mounted ask and confirm drafts plus view state when popup-host-reload arrives", async () => {
    vi.stubGlobal("matchMedia", () => ({
      matches: true,
      addEventListener: () => {},
      removeEventListener: () => {},
    }));
    await mountWith({ recovered: false, outdated: true, requests: [request("a"), request("b")] });
    // Visit `b` too so both cards are mounted.
    await wrapper.find('[data-inbox-row="b"]').trigger("click");
    await flushPromises();

    mock.reloadReaders.set("a", () => ({
      kind: "ask",
      state: {
        answers: [{ selectedOptions: ["Yes"], userInput: "draft a", images: [], files: [] }],
        annotations: [{ quote: "hello", note: "note a" }],
      },
    }));
    mock.reloadReaders.set("b", () => ({
      kind: "confirm",
      state: { choiceIndex: 1, variantLevel: 2, comment: "confirm note" },
    }));

    const handoffId = "123e4567-e89b-12d3-a456-426614174000";
    emit("popup-host-reload", { handoffId });
    await flushPromises();

    const commitCall = mock.invoke.mock.calls.find(([cmd]) => cmd === "popup_inbox_reload_commit");
    expect(commitCall).toBeDefined();
    expect(commitCall![1]).toEqual({
      handoffId,
      snapshot: {
        asks: {
          a: {
            answers: [{ selectedOptions: ["Yes"], userInput: "draft a", images: [], files: [] }],
            annotations: [{ quote: "hello", note: "note a" }],
          },
        },
        confirms: {
          b: { choiceIndex: 1, variantLevel: 2, comment: "confirm note" },
        },
        view: expect.objectContaining({
          activeRequestId: "b",
          visited: expect.arrayContaining(["a", "b"]),
          secondary: [],
          view: "expanded",
        }),
      },
    });
  });

  it("restores view state and active request on reloaded startup while ignoring ended ids", async () => {
    await mountWith({
      recovered: false,
      reloaded: true,
      reloadView: {
        activeRequestId: "b",
        lastBrowsed: "a",
        visited: ["a", "b", "ended-mid-reload"],
        secondary: ["a", "ended-mid-reload"],
        view: "expanded",
        macFilter: "all",
        groupOrder: ["/project"],
      },
      requests: [request("a"), request("b"), request("c")],
    });

    // `b` is restored as active, `a` is mounted because it was visited, and `c` stays unread.
    expect(mock.scopes.get("b")?.active.value).toBe(true);
    expect(mock.scopes.has("a")).toBe(true);
    expect(mock.scopes.get("a")?.secondary?.value).toBe(true);
    expect(mock.scopes.get("b")?.reloaded?.value).toBe(true);
    expect(wrapper.find(".inbox-notice").text()).toContain(en.popup.inbox.reloaded);
    expect(wrapper.find(".host-notice").exists()).toBe(false);
  });

  it("shows a proactive reload notice in Classic when newWindowDesign turns on, and reloads on click", async () => {
    await mountWith({ persistent: false, preferredPersistent: false, recovered: false, requests: [request("a")] });
    expect(wrapper.find(".host-notice").exists()).toBe(false);

    emit("popup-inbox-preferred-mode", true);
    await flushPromises();
    expect(wrapper.find('.host-notice[data-kind="modeSwitch"]').exists()).toBe(true);
    expect(wrapper.get(".host-notice").text()).toContain(en.popup.inbox.switchNewReady);

    // Reverting the setting hides the banner cleanly.
    emit("popup-inbox-preferred-mode", false);
    await flushPromises();
    expect(wrapper.find(".host-notice").exists()).toBe(false);

    // Re-enabling shows it again, and clicking Reload invokes lossless popup_inbox_reload.
    emit("popup-inbox-preferred-mode", true);
    await flushPromises();
    await wrapper.get('[data-testid="host-notice-reload"]').trigger("click");
    await flushPromises();
    expect(mock.invoke).toHaveBeenCalledWith("popup_inbox_reload");
  });

  it("shows a proactive reload notice in Workspace when switching back to Classic with pending requests", async () => {
    await mountWith({ persistent: true, preferredPersistent: true, recovered: false, requests: [request("a")] });
    expect(wrapper.find(".host-notice").exists()).toBe(false);

    emit("popup-inbox-preferred-mode", false);
    await flushPromises();
    expect(wrapper.find('.workspace-bottom [data-kind="modeSwitch"]').exists()).toBe(true);
    expect(wrapper.get(".workspace-bottom .host-notice").text()).toContain(en.popup.inbox.switchClassicReady);

    await wrapper.get('[data-testid="host-notice-dismiss"]').trigger("click");
    await flushPromises();
    expect(wrapper.find(".host-notice").exists()).toBe(false);
  });

  it("keeps pending work tucked on the next ask after a mini-window reload", async () => {
    await mountWith({
      persistent: true, raiseOnAsk: false, recovered: false, reloaded: true, requests: [request("a")],
      reloadView: {
        activeRequestId: "a", visited: ["a"], secondary: [], view: "expanded",
        workspace: { open: false, minimized: false, mini: true },
      },
    });
    emit("popup-inbox-show", request("b"));
    await flushPromises();
    const update = mock.invoke.mock.calls.find(([name, args]) => name === "popup_workspace" && args.action.arrival === "b");
    expect(update?.[1].action).toMatchObject({ kind: "update", expanded: false, delivery: "normal" });
    expect(update?.[1].action).not.toHaveProperty("reopenInPlace");
  });

  it("reveals the workspace on a cross-mode Classic -> Workspace reload even without focus", async () => {
    await mountWith({
      persistent: true,
      preferredPersistent: true,
      recovered: false,
      reloaded: true,
      restoreFocus: false,
      reloadView: {
        activeRequestId: "a",
        visited: ["a"],
        secondary: [],
        view: "expanded",
      },
      requests: [request("a")],
    });
    expect(mock.invoke).toHaveBeenCalledWith("popup_workspace", { action: { kind: "reveal" } });
    expect(wrapper.get('.workspace-bottom [data-kind="reloaded"] .hn-sr').text()).toBe(en.popup.inbox.reloaded);
  });

  it("keeps the workspace outdated reload notice across empty rounds and subsequent requests", async () => {
    await mountWith({ persistent: true, recovered: false, focusedRequestId: "a", requests: [request("a")] });
    emit("popup-host-outdated", true);
    await flushPromises();
    expect(wrapper.find('.workspace-bottom [data-kind="outdated"]').exists()).toBe(true);

    emit("popup-inbox-terminal", { requestId: "a", reason: "cancelled", winner: null });
    await flushPromises();
    expect(wrapper.find('.workspace-bottom [data-kind="outdated"]').exists()).toBe(true);

    emit("popup-inbox-show", request("b"));
    await flushPromises();
    expect(wrapper.find('.workspace-bottom [data-kind="outdated"]').exists()).toBe(true);

    await wrapper.get('.workspace-bottom .hn-go').trigger("click");
    await flushPromises();
    expect(mock.invoke).toHaveBeenCalledWith("popup_inbox_reload");
  });
});
