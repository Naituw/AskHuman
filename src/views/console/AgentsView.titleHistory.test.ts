import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { ConsoleHost, DesktopV7Event } from "../../lib/desktopV7";
import AgentsView from "../AgentsView.vue";

// The titles a session has had, behind a button beside the title of the selected session
// (docs/specs/session-title-sync.md §7.4).

const mocks = vi.hoisted(() => {
  const listeners = new Map<string, Set<(event: { payload: unknown }) => void>>();
  let v7Handler: ((event: DesktopV7Event) => void) | null = null;
  return {
    listeners,
    invoke: vi.fn(),
    emitTauri(name: string, payload: unknown) {
      for (const fn of listeners.get(name) ?? []) fn({ payload });
    },
    emitV7(event: DesktopV7Event) {
      v7Handler?.(event);
    },
    setV7Handler(fn: ((event: DesktopV7Event) => void) | null) {
      v7Handler = fn;
    },
    reset() {
      listeners.clear();
      v7Handler = null;
      this.invoke.mockReset();
    },
  };
});

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => mocks.invoke(...args),
  Channel: class {},
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    let set = mocks.listeners.get(name);
    if (!set) mocks.listeners.set(name, set = new Set());
    set.add(handler);
    return () => { set?.delete(handler); };
  }),
}));

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: vi.fn(async () => () => {}),
  }),
}));

vi.mock("../../lib/desktopV7", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../lib/desktopV7")>();
  return {
    ...actual,
    connectDesktopV7: vi.fn(async () => ({
      send: vi.fn(async () => {}),
      uploadFiles: vi.fn(async () => []),
      onEvent: (handler: (ev: DesktopV7Event) => void) => {
        mocks.setV7Handler(handler);
        return () => mocks.setV7Handler(null);
      },
      close: () => mocks.setV7Handler(null),
    })),
  };
});

const periods = [
  { title: "Fix the crash", src: "agent", fromMs: 1_700_000_000_000, toMs: 1_700_000_500_000, requests: 3 },
  { title: "Ship the fix", src: "agent", fromMs: 1_700_000_500_000, toMs: null, requests: 1 },
];

function remoteHosts(): ConsoleHost[] {
  return [
    {
      hostId: "local", hostName: "This Mac", online: true, receivePaused: false, brokerConnected: true,
      recentProjects: [], agents: [],
    },
    {
      hostId: "mac-a", hostName: "Studio Mac", online: true, receivePaused: false, brokerConnected: true,
      recentProjects: [],
      agents: [{
        key: "claude:s-remote", kind: "claude", kindLabel: "Claude Code", sessionId: "s-remote",
        title: "Studio work", project: { key: "/work/app", name: "app" }, state: "working",
        startedAt: 1_700_000_000_000, lastActivityAt: 1_700_000_010_000, activeElapsedSecs: 120, turnSteps: 2,
        canInterject: { ok: true }, followed: false,
      }],
    },
  ];
}

describe("Agents Console title history", () => {
  const wrappers: VueWrapper[] = [];

  beforeEach(() => {
    mocks.reset();
    localStorage.clear();
    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "agents_init") return { theme: "light", lang: "en", newTaskSupported: true, popupSubmitKey: "cmdEnter" };
      if (cmd === "session_title_timeline") return periods;
      if (cmd === "todos_list" || cmd === "todos_projects") return [];
      if (cmd === "away_cached") return { global: null, sessions: [], escalatedWaiting: 0 };
      if (cmd === "interject_peek") return { text: "", entries: 0, attachments: [] };
      return null;
    });
  });

  afterEach(() => {
    wrappers.splice(0).forEach((w) => w.unmount());
  });

  async function open() {
    const w = mount(AgentsView, {
      attachTo: document.body,
      global: { plugins: [createI18n({ legacy: false, locale: "en", fallbackLocale: "en", messages: { en } })] },
    });
    wrappers.push(w);
    await flushPromises();
    mocks.emitTauri("agents-updated", [{
      kind: "claude", sessionId: "s-local", title: "Ship the fix", cwd: "/work/app",
      startedAt: 1_700_000_000, lastActivity: 1_700_000_020, state: "working",
    }]);
    mocks.emitV7({ event: "consoleState", hosts: remoteHosts() });
    await flushPromises();
    return w;
  }

  const lookups = () => mocks.invoke.mock.calls.filter((c) => c[0] === "session_title_timeline");

  it("shows the button with the count beside the title of a session that has had two titles", async () => {
    const w = await open();
    await w.findAll(".sess").find((r) => r.text().includes("Ship the fix"))!.trigger("click");
    await flushPromises();

    const button = w.get('[data-testid="title-history-button"]');
    expect(button.text()).toContain("2");
    const asked = lookups();
    expect(asked[asked.length - 1]?.[1]).toEqual({ agentKind: "claude", sessionId: "s-local" });

    await button.trigger("click");
    await flushPromises();
    expect(document.body.querySelector('[data-testid="title-history-panel"]')?.textContent).toContain("Fix the crash");
  });

  it("leaves a session of another Mac alone: no button and no lookup", async () => {
    const w = await open();
    const before = lookups().length;
    await w.findAll(".sess").find((r) => r.text().includes("Studio work"))!.trigger("click");
    await flushPromises();

    expect(w.get('[data-testid="console-detail-mac"]').text()).toBe("Studio Mac");
    expect(w.find('[data-testid="title-history-button"]').exists()).toBe(false);
    expect(lookups().slice(before).filter((c) => (c[1] as { sessionId?: string }).sessionId === "s-remote")).toHaveLength(0);
  });

  it("shows no button for a session with a single title", async () => {
    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "agents_init") return { theme: "light", lang: "en", newTaskSupported: true, popupSubmitKey: "cmdEnter" };
      if (cmd === "session_title_timeline") return [periods[1]];
      if (cmd === "todos_list" || cmd === "todos_projects") return [];
      if (cmd === "away_cached") return { global: null, sessions: [], escalatedWaiting: 0 };
      if (cmd === "interject_peek") return { text: "", entries: 0, attachments: [] };
      return null;
    });
    const w = await open();
    await w.findAll(".sess").find((r) => r.text().includes("Ship the fix"))!.trigger("click");
    await flushPromises();
    expect(w.find('[data-testid="title-history-button"]').exists()).toBe(false);
  });
});
