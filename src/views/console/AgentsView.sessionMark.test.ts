// The marks of sessions in the Console (docs/specs/session-marks.md §6): the chip on a row and in the detail header, and the two
// ways into the editor, through the real page.
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import { resetSessionMarksForTest } from "../../lib/sessionMarkStore";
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

const frontend = { glyph: "F", color: "blue", label: "前端", updatedAtMs: 1 };
const session = (patch: Record<string, unknown> = {}) => ({
  kind: "claude", sessionId: "s1", title: "Fix the cache", cwd: "/work/app", startedAt: 1_700_000_000, lastActivity: 1_700_000_020, state: "idle", ...patch,
});

describe("session marks in the Console", () => {
  const wrappers: VueWrapper[] = [];
  let marks: Record<string, unknown> = {};

  beforeEach(() => {
    mocks.listeners.clear();
    mocks.invoke.mockReset();
    localStorage.clear();
    marks = { "claude:s1": frontend };
    resetSessionMarksForTest();
    mocks.invoke.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "agents_init") return { theme: "light", lang: "en", newTaskSupported: true, popupSubmitKey: "cmdEnter" };
      if (cmd === "session_marks_load") return marks;
      if (cmd === "session_title_pinned") return false;
      if (cmd === "session_edit_mark") return { mark: args?.mark ?? null };
      if (cmd === "todos_list" || cmd === "todos_projects" || cmd === "new_task_projects") return [];
      if (cmd === "away_cached") return { global: null, sessions: [], escalatedWaiting: 0 };
      if (cmd === "interject_peek") return { text: "", entries: 0, attachments: [] };
      return null;
    });
  });
  afterEach(() => {
    wrappers.splice(0).forEach((w) => w.unmount());
    document.body.innerHTML = "";
  });

  async function open(records: unknown[]) {
    const wrapper = mount(AgentsView, { attachTo: document.body, global: { plugins: [createI18n({ legacy: false, locale: "en", fallbackLocale: "en", messages: { en } })] } });
    wrappers.push(wrapper);
    await flushPromises();
    mocks.emitTauri("agents-updated", records);
    await flushPromises();
    return wrapper;
  }
  const editor = () => document.body.querySelector<HTMLElement>("[data-testid='session-mark-editor']");
  const menu = () => document.body.querySelector<HTMLElement>(".inbox-row-menu");

  it("draws the mark on the row and, once the session is selected, in the detail header", async () => {
    const w = await open([session()]);
    expect(w.get(".sess .session-mark-chip").text()).toBe("F\uFE0E");
    expect(w.get(".sess .mark-pill").text()).toBe("前端");
    await w.get(".sess").trigger("click");
    await flushPromises();
    expect(w.get(".dt-head .dt-agent-badge .session-mark-chip").text()).toBe("F\uFE0E");
    expect(w.get(".dt-head .dt-mark-label").text()).toBe("前端");
  });

  it("opens the editor from the header, with the session's title", async () => {
    const w = await open([session()]);
    await w.get(".sess").trigger("click");
    await flushPromises();
    await w.get("[data-testid='console-edit-mark']").trigger("click");
    await flushPromises();
    expect(editor()).not.toBeNull();
    expect(editor()!.querySelector<HTMLInputElement>("#sme-title")!.value).toBe("Fix the cache");
  });

  it("opens the editor from a row's menu, and a colour from that menu is put on the session at once", async () => {
    marks = {};
    const w = await open([session(), session({ sessionId: "s2", title: "Other", startedAt: 1_700_000_001 })]);
    const rows = w.findAll(".sess");
    rows[0].element.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 30, clientY: 40 }));
    await flushPromises();
    menu()!.querySelector<HTMLButtonElement>("[role='menuitemradio']")!.click();
    await flushPromises();
    expect(mocks.invoke).toHaveBeenCalledWith("session_edit_mark", { agent: "claude", sessionId: expect.any(String), mark: { glyph: "i:circle", color: "red", label: "" } });
    expect(w.findAll(".sess .session-mark-chip")).toHaveLength(1);

    const second = w.findAll(".sess").find((row) => !row.find(".session-mark-chip").exists())!;
    second.element.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 30, clientY: 40 }));
    await flushPromises();
    Array.from(menu()!.querySelectorAll<HTMLButtonElement>("[role='menuitem']")).find((item) => item.textContent!.includes("Edit mark"))!.click();
    await flushPromises();
    expect(editor()).not.toBeNull();
    expect(editor()!.style.left).toBe("30px");
    expect(editor()!.style.top).toBe("40px");
    expect([...editor()!.querySelectorAll<HTMLInputElement>("#sme-title")].map((field) => field.value)).toEqual([expect.stringMatching(/Fix the cache|Other/)]);
  });

  it("has no mark and no editor for a session of another Mac", async () => {
    const w = await open([session({ hostId: "mac-a", hostName: "Studio Mac" })]);
    expect(w.find(".sess .session-mark-chip").exists()).toBe(false);
    await w.get(".sess").trigger("click");
    await flushPromises();
    expect(w.find("[data-testid='console-edit-mark']").exists()).toBe(false);
    w.get(".sess").element.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
    await flushPromises();
    expect(menu()).toBeNull();
  });
});
