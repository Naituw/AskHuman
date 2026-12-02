import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, vi } from "vitest";
import en from "../../i18n/en";
import type { PopupInboxRequest, PopupInit } from "../../lib/types";
import PopupInboxView from "../PopupInboxView.vue";
import type { DragPayload } from "./inboxDrop";

const { invoke, events } = vi.hoisted(() => ({
  invoke: vi.fn(),
  events: new Map<string, (event: { payload: unknown }) => void>(),
}));
const drag = vi.hoisted(() => ({ handler: null as ((event: { payload: DragPayload }) => void) | null,
  register: vi.fn(), focus: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
  events.set(name, handler);
  return () => events.delete(name);
}) }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setAlwaysOnTop: vi.fn(), setFocus: drag.focus }) }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: async (handler: typeof drag.handler) => {
  drag.register();
  drag.handler = handler;
  return () => { drag.handler = null; };
} }) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn(async () => {}) }));

export function useRequestPageInbox(presented: boolean) {
  let initialFocus: string | undefined;
  let inbox: VueWrapper;
  let requests: Map<string, PopupInboxRequest>;
  let initGate: Map<string, Promise<void>>;

  beforeEach(() => {
    vi.clearAllMocks();
    events.clear();
    initGate = new Map();
    initialFocus = undefined;
    vi.stubGlobal("CSS", { escape: (id: string) => id });
    vi.stubGlobal("matchMedia", () => ({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    vi.stubGlobal("requestAnimationFrame", (run: FrameRequestCallback) => { queueMicrotask(() => run(0)); return 1; });
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    vi.stubGlobal("IntersectionObserver", class {
      observe() {}
      unobserve() {}
      disconnect() {}
      takeRecords() { return []; }
    });
    invoke.mockImplementation(async (command: string, args?: { requestId: string }) => {
      switch (command) {
        case "popup_inbox_init": return { recovered: false, presented, focusedRequestId: initialFocus, requests: [...requests.values()] };
        case "popup_inbox_layout": return { revision: 1, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0,
          frame: { width: 806, height: 620 } };
        case "popup_init": {
          const id = args!.requestId;
          await initGate.get(id);
          return { ...requests.get(id)!, theme: "light", alwaysOnTop: false, sourceName: "Codex", projectName: `Project ${id}`,
            language: "en", warm: true } satisfies Partial<PopupInit>;
        }
        case "popup_agent_resolved": return {};
        case "popup_update_state": return { available: false, pending: false };
        case "todos_list": return [];
        default: return false;
      }
    });
  });

  afterEach(() => {
    inbox.unmount();
    vi.unstubAllGlobals();
  });

  async function mountInbox(...items: PopupInboxRequest[]) {
    requests = new Map(items.map(request => [request.requestId, request]));
    inbox = mount(PopupInboxView, { attachTo: document.body,
      global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] } });
    await flushPromises();
  }

  async function arrive(request: PopupInboxRequest) {
    requests.set(request.requestId, request);
    events.get("popup-inbox-show")!({ payload: request });
    await flushPromises();
  }

  async function end(requestId: string) {
    events.get("popup-inbox-terminal")!({ payload: { requestId, winner: "agent" } });
    await flushPromises();
  }

  function holdSnapshot() {
    const original = invoke.getMockImplementation()!;
    let release!: () => void;
    const gate = new Promise<void>(resolve => { release = resolve; });
    invoke.mockImplementation(async (command, ...args) => {
      if (command === "popup_inbox_init") await gate;
      return original(command, ...args);
    });
    return async (items: PopupInboxRequest[]) => {
      requests = new Map(items.map(request => [request.requestId, request]));
      release();
      await flushPromises();
    };
  }

  const pane = (id: string) => inbox.get(`[data-inbox-request="${id}"]`);
  const row = (id: string) => inbox.get(`[data-inbox-row="${id}"]`);
  async function select(id: string) {
    await row(id).trigger("click");
    await flushPromises();
  }
  return { get inbox() { return inbox; }, get initGate() { return initGate; },
    initialFocus(id: string) { initialFocus = id; }, holdSnapshot, mountInbox, arrive, end, pane, row, select, invoke, events,
    dragEvent: (payload: DragPayload) => drag.handler!({ payload }), dragRegistration: drag.register, windowFocus: drag.focus,
    drop: (paths: string[]) => drag.handler!({ payload: { type: "drop", paths, position: { x: 300, y: 300 } } }),
  };
}
