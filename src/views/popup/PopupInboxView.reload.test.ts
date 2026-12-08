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

  async function mountWith(snapshot: Record<string, unknown>) {
    mock.invoke.mockImplementation(async (command: string) => {
      if (command === "popup_inbox_init") return snapshot;
      if (command === "popup_inbox_layout") {
        return { revision: 1, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0 };
      }
    });
    wrapper = mount(PopupInboxView, {
      attachTo: document.body,
      global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] },
    });
    await flushPromises();
  }

  it("shows the outdated banner on event without auto-reloading, and triggers reload on explicit click", async () => {
    await mountWith({ recovered: false, requests: [request("a"), request("b")] });
    expect(wrapper.find(".inbox-outdated").exists()).toBe(false);

    emit("popup-host-outdated", true);
    await flushPromises();
    expect(wrapper.find(".inbox-outdated").exists()).toBe(true);
    expect(wrapper.find(".inbox-outdated").text()).toContain(en.popup.inbox.hostOutdated);
    expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === "popup_inbox_reload")).toEqual([]);

    await wrapper.find(".inbox-reload-btn").trigger("click");
    await flushPromises();
    expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === "popup_inbox_reload")).toEqual([
      ["popup_inbox_reload"],
    ]);
  });

  it("allows dismissing the outdated banner without triggering reload", async () => {
    await mountWith({ recovered: false, outdated: true, requests: [request("a")] });
    expect(wrapper.find(".inbox-outdated").exists()).toBe(true);

    await wrapper.find(".inbox-dismiss-btn").trigger("click");
    await flushPromises();
    expect(wrapper.find(".inbox-outdated").exists()).toBe(false);
    expect(mock.invoke.mock.calls.filter(([cmd]) => cmd === "popup_inbox_reload")).toEqual([]);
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
    expect(wrapper.find(".inbox-recovery").exists()).toBe(false);
  });
});
