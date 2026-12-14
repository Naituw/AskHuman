import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, vi } from "vitest";
import type { Component } from "vue";
import en from "../../i18n/en";
import type { PopupInboxRequest, PopupInit } from "../../lib/types";
import PopupInboxView from "../PopupInboxView.vue";
import PopupView from "../PopupView.vue";
import type { DragPayload } from "./inboxDrop";

type Listener = (event: { payload: unknown }) => void;
const { invoke, listeners } = vi.hoisted(() => ({
  invoke: vi.fn(),
  listeners: new Map<string, Set<Listener>>(),
}));
const events = {
  get(name: string): Listener | undefined {
    const subscribers = listeners.get(name);
    if (subscribers?.size) return event => { for (const handler of [...subscribers]) handler(event); };
  },
};
const drag = vi.hoisted(() => ({ handler: null as ((event: { payload: DragPayload }) => void) | null,
  register: vi.fn(), focus: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async (name: string, handler: Listener) => {
  const subscribers = listeners.get(name) ?? new Set<Listener>();
  subscribers.add(handler);
  listeners.set(name, subscribers);
  return () => { subscribers.delete(handler); };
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
  let persistent: boolean;
  let inbox: VueWrapper;
  let requests: Map<string, PopupInboxRequest>;
  let initGate: Map<string, Promise<void>>;

  beforeEach(() => {
    vi.clearAllMocks();
    listeners.clear();
    initGate = new Map();
    initialFocus = undefined;
    persistent = false;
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
        case "popup_app_active": return persistent;
        case "popup_inbox_init": return { recovered: false, presented, persistent, focusedRequestId: initialFocus ?? (persistent ? "" : undefined), requests: [...requests.values()] };
        case "popup_inbox_layout": return { revision: 1, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0,
          frame: { width: 806, height: 620 } };
        case "popup_init": {
          const item = args?.requestId === undefined ? requests.values().next().value : requests.get(args.requestId);
          if (!item) throw new Error(`No popup_init fixture for ${args?.requestId}`);
          await initGate.get(item.requestId);
          return { ...item, theme: "light", alwaysOnTop: false, sourceName: "Codex", projectName: `Project ${item.requestId}`,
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

  async function mountForm(view: Component, items: PopupInboxRequest[]) {
    requests = new Map(items.map(request => [request.requestId, request]));
    inbox = mount(view, { attachTo: document.body,
      global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] } });
    await flushPromises();
  }
  const mountInbox = (...items: PopupInboxRequest[]) => mountForm(PopupInboxView, items);
  const mountStandalone = (item: PopupInboxRequest) => mountForm(PopupView, [item]);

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
  async function openReply(id: string) {
    await inbox.get(`[data-note-reply="${id}"] [data-reply-primary]`).trigger("mousedown", { button: 0 });
    await flushPromises();
  }
  async function select(id: string) {
    await row(id).trigger("click");
    await flushPromises();
  }
  return { get inbox() { return inbox; }, get initGate() { return initGate; },
    workspace() { persistent = true; },
    initialFocus(id: string) { initialFocus = id; }, holdSnapshot, mountInbox, mountStandalone, arrive, end, pane, row, select, openReply, invoke, events,
    dragEvent: (payload: DragPayload) => drag.handler!({ payload }), dragRegistration: drag.register, windowFocus: drag.focus,
    drop: (paths: string[]) => drag.handler!({ payload: { type: "drop", paths, position: { x: 300, y: 300 } } }),
  };
}
