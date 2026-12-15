// The per-session AskHuman setting (follow / away / off) is made in the "…" menu of the detail header, through the real page.
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import { resetSessionMarksForTest } from "../../lib/sessionMarkStore";
import type { AwaySnapshot } from "../../lib/types";
import AgentsView from "../AgentsView.vue";

const mocks = vi.hoisted(() => {
  const listeners = new Map<string, Set<(event: { payload: unknown }) => void>>();
  return {
    listeners,
    invoke: vi.fn(),
    emitTauri(name: string, payload: unknown) {
      for (const fn of listeners.get(name) ?? []) fn({ payload });
    },
  };
});
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => mocks.invoke(...args), Channel: class {} }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    let set = mocks.listeners.get(name);
    if (!set) mocks.listeners.set(name, (set = new Set()));
    set.add(handler);
    return () => {
      set?.delete(handler);
    };
  }),
}));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: vi.fn(async () => () => {}) }) }));
vi.mock("../../lib/desktopV7", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/desktopV7")>()),
  connectDesktopV7: vi.fn(async () => ({
    send: vi.fn(async () => undefined),
    uploadFiles: vi.fn(async () => []),
    onEvent: () => () => undefined,
    close: () => undefined,
  })),
}));

const session = (patch: Record<string, unknown> = {}) => ({
  kind: "claude", sessionId: "s1", title: "Fix the cache", cwd: "/work/app", startedAt: 1_700_000_000, lastActivity: 1_700_000_020, state: "idle", ...patch,
});
const own = (mode: "away" | "mute" | "normal") => ({ sessionKey: "sid:s1", mode, sinceMs: 1, replies: 0 });

describe("the AskHuman setting of a session, in the header menu", () => {
  const wrappers: VueWrapper[] = [];
  let away: AwaySnapshot = { global: null, sessions: [], escalatedWaiting: 0 };

  beforeEach(() => {
    mocks.listeners.clear();
    mocks.invoke.mockReset();
    localStorage.clear();
    resetSessionMarksForTest();
    away = { global: null, sessions: [], escalatedWaiting: 0 };
    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "agents_init") return { theme: "light", lang: "en", newTaskSupported: true, popupSubmitKey: "cmdEnter" };
      if (cmd === "session_marks_load" || cmd === "session_marks_remote_load") return {};
      if (cmd === "session_title_pinned") return false;
      if (cmd === "todos_list" || cmd === "todos_projects" || cmd === "new_task_projects") return [];
      if (cmd === "away_cached") return away;
      if (cmd === "away_apply") return away;
      if (cmd === "interject_peek") return { text: "", entries: 0, attachments: [] };
      return null;
    });
  });
  afterEach(() => {
    wrappers.splice(0).forEach((w) => w.unmount());
    document.body.innerHTML = "";
  });

  async function openMenu(state = "idle") {
    const wrapper = mount(AgentsView, { attachTo: document.body, global: { plugins: [createI18n({ legacy: false, locale: "en", fallbackLocale: "en", messages: { en } })] } });
    wrappers.push(wrapper);
    await flushPromises();
    mocks.emitTauri("agents-updated", [session({ state })]);
    await flushPromises();
    await wrapper.get(".sess").trigger("click");
    await flushPromises();
    await wrapper.get("[data-testid='console-more']").trigger("click");
    await flushPromises();
    return wrapper;
  }
  const choices = () => [...document.body.querySelectorAll<HTMLButtonElement>(".inbox-row-menu [role='menuitemradio'][data-setting]")];
  const texts = () => choices().map((c) => c.textContent?.trim());
  const checked = () => choices().map((c) => c.getAttribute("aria-checked"));

  it("offers normal, away and off for this session, the usual one checked", async () => {
    await openMenu();
    expect(texts()).toEqual(["Normal", "Away mode (this session)", "Stop using AskHuman (this session)"]);
    expect(checked()).toEqual(["true", "false", "false"]);
  });

  it("checks the choice the session was given on its own", async () => {
    away = { global: null, sessions: [own("away")], escalatedWaiting: 0 };
    await openMenu();
    expect(checked()).toEqual(["false", "true", "false"]);
  });

  it("picking a choice puts it on the session and closes the menu", async () => {
    await openMenu();
    choices().find((c) => c.dataset.setting === "mute")!.click();
    await flushPromises();
    expect(mocks.invoke).toHaveBeenCalledWith("away_apply", { op: { op: "session", sessionKey: "sid:s1", setting: "mute" } });
    expect(document.body.querySelector(".inbox-row-menu")).toBeNull();
  });

  it("while away mode is on for everyone, the choices are about following it", async () => {
    away = { global: { sinceMs: 1, replies: 0 }, sessions: [], escalatedWaiting: 0 };
    await openMenu();
    expect(texts()).toEqual(["Follow global", "Always ask normally", "Stop using AskHuman (this session)"]);
    expect(checked()).toEqual(["true", "false", "false"]);
  });

  it("leaves a session that has ended without a setting", async () => {
    await openMenu("ended");
    expect(choices()).toHaveLength(0);
  });
});
