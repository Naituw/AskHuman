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
  /** The handlers of the Console's control stream: what the daemon says of the other Macs reaches the page through them. */
  const streams = new Set<(event: unknown) => void>();
  return {
    listeners,
    streams,
    invoke: vi.fn(),
    emitTauri(name: string, payload: unknown) {
      for (const fn of listeners.get(name) ?? []) fn({ payload });
    },
    emitStream(event: unknown) {
      for (const fn of [...streams]) fn(event);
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
    onEvent: (handler: (event: unknown) => void) => {
      mocks.streams.add(handler);
      return () => mocks.streams.delete(handler);
    },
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
  let remoteMarks: Record<string, Record<string, unknown>> = {};
  /** What the Mac that owns a session answers to an edit; a string refuses it. */
  let refusal: string | null = null;

  beforeEach(() => {
    mocks.listeners.clear();
    mocks.streams.clear();
    mocks.invoke.mockReset();
    localStorage.clear();
    marks = { "claude:s1": frontend };
    remoteMarks = {};
    refusal = null;
    resetSessionMarksForTest();
    mocks.invoke.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "agents_init") return { theme: "light", lang: "en", newTaskSupported: true, popupSubmitKey: "cmdEnter" };
      if (cmd === "session_marks_load") return marks;
      if (cmd === "session_marks_remote_load") return remoteMarks;
      if (cmd === "session_title_pinned") return false;
      if (cmd === "session_edit_mark") {
        if (args?.hostId && refusal) throw new Error(refusal);
        return { mark: args?.mark ?? null };
      }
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
  /** The header's "…" menu holds the mark's entry; it is drawn in the body, like the row's menu. */
  const headItem = async (w: VueWrapper) => {
    await w.get("[data-testid='console-more']").trigger("click");
    await flushPromises();
    return document.body.querySelector<HTMLButtonElement>("[data-testid='console-edit-mark']")!;
  };

  it("draws the mark on the row and, once the session is selected, in the detail header", async () => {
    const w = await open([session()]);
    expect(w.get(".sess .session-mark-chip").text()).toBe("F\uFE0E");
    expect(w.get(".sess .mark-pill").text()).toBe("前端");
    await w.get(".sess").trigger("click");
    await flushPromises();
    expect(w.get(".ws-head .ws-head-badge .session-mark-chip").text()).toBe("F\uFE0E");
    expect(w.get(".ws-head .dt-mark-label").text()).toBe("前端");
  });

  it.each(["Escape", "composer focus"])("cancels a pending editor on %s without stealing focus when the module arrives", async action => {
    const actual = await import("../../components/SessionMarkEditor.vue");
    let finish!: () => void;
    const delayed = new Promise<void>(resolve => { finish = resolve; });
    let started!: () => void;
    const loading = new Promise<void>(resolve => { started = resolve; });
    vi.doMock("../../components/SessionMarkEditor.vue", async () => {
      started();
      await delayed;
      return actual;
    });
    try {
      const w = await open([session({ state: "working" })]);
      (await headItem(w)).click();
      await loading;
      if (action === "Escape") window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
      else w.get<HTMLTextAreaElement>(".composer-input").element.focus();
      const focused = document.activeElement;
      await flushPromises();
      finish();
      await vi.dynamicImportSettled();
      await flushPromises();
      expect(editor()).toBeNull();
      expect(document.activeElement).toBe(focused);
    } finally {
      finish();
      vi.doUnmock("../../components/SessionMarkEditor.vue");
    }
  });

  it("starts a fresh editor when switching sessions with an unsaved draft", async () => {
    const w = await open([session(), session({ sessionId: "s2", title: "Another task", lastActivity: 1 })]);
    (await headItem(w)).click();
    await vi.dynamicImportSettled();
    await flushPromises();
    const original = editor()!;
    const title = original.querySelector<HTMLInputElement>("#sme-title")!;
    title.value = "Unsaved";
    title.dispatchEvent(new Event("input", { bubbles: true }));
    mocks.emitTauri("agents-goto", { session: "s2" });
    await flushPromises();
    (await headItem(w)).click();
    await flushPromises();
    expect(editor()).not.toBe(original);
    expect(editor()!.querySelector<HTMLInputElement>("#sme-title")!.value).toBe("Another task");
  });

  it("opens the editor from the header, with the session's title", async () => {
    const w = await open([session()]);
    await w.get(".sess").trigger("click");
    await flushPromises();
    (await headItem(w)).click();
    await vi.dynamicImportSettled();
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
    await vi.dynamicImportSettled();
    await flushPromises();
    expect(editor()).not.toBeNull();
    expect(editor()!.style.left).toBe("30px");
    expect(editor()!.style.top).toBe("40px");
    expect([...editor()!.querySelectorAll<HTMLInputElement>("#sme-title")].map((field) => field.value)).toEqual([expect.stringMatching(/Fix the cache|Other/)]);
  });

  describe("on a session of another Mac", () => {
    /** The Macs the daemon reports: this one, and Studio with one session of the id the first Mac also has. */
    const studio = (patch: Record<string, unknown> = {}) => ({
      hostId: "mac-a",
      hostName: "Studio Mac",
      online: true,
      receivePaused: false,
      brokerConnected: true,
      caps: { sessionMarks: true },
      recentProjects: [],
      away: null,
      agents: [
        { key: "claude:s1", kind: "claude", kindLabel: "Claude Code", sessionId: "s1", title: "Studio work", project: { key: "/work/app", name: "app" }, state: "idle", startedAt: 1_700_000_000, lastActivityAt: 1_700_000_020, activeElapsedSecs: 0, turnSteps: 0 },
      ],
      ...patch,
    });
    async function openWithStudio(host = studio()) {
      const w = await open([]);
      mocks.emitStream({ event: "consoleState", hosts: [{ hostId: "local", hostName: "This Mac", online: true, receivePaused: false, brokerConnected: true, recentProjects: [], agents: [] }, host] });
      await flushPromises();
      return w;
    }
    const rightClickRow = async (w: VueWrapper) => {
      w.get(".sess").element.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 30, clientY: 40 }));
      await flushPromises();
    };

    it("draws the copy of the mark that Mac sent, in the row and the header, and not this Mac's mark of the same id", async () => {
      remoteMarks = { "mac-a": { "claude:s1": { glyph: "S", color: "green", label: "Studio", updatedAtMs: 2 } } };
      const w = await openWithStudio();
      expect(w.get(".sess .session-mark-chip").text()).toBe("S\uFE0E");
      expect(w.get(".sess .mark-pill").text()).toBe("Studio");
      await w.get(".sess").trigger("click");
      await flushPromises();
      expect(w.get(".ws-head .ws-head-badge .session-mark-chip").text()).toBe("S\uFE0E");
      expect(w.get(".ws-head .dt-mark-label").text()).toBe("Studio");
    });

    it("leaves a session unmarked that Mac has not marked, whatever this Mac holds for the same id", async () => {
      const w = await openWithStudio();
      expect(w.find(".sess .session-mark-chip").exists()).toBe(false);
    });

    it("has that Mac apply a colour from the row's menu", async () => {
      const w = await openWithStudio();
      await rightClickRow(w);
      menu()!.querySelector<HTMLButtonElement>("[role='menuitemradio']")!.click();
      await flushPromises();
      expect(mocks.invoke).toHaveBeenCalledWith("session_edit_mark", { agent: "claude", sessionId: "s1", mark: { glyph: "i:circle", color: "red", label: "" }, hostId: "mac-a" });
      expect(w.find(".sess .session-mark-chip").exists()).toBe(true);
    });

    it("opens the editor from the header, naming that Mac and starting from that session's title", async () => {
      const w = await openWithStudio();
      await w.get(".sess").trigger("click");
      await flushPromises();
      const button = await headItem(w);
      expect(button.disabled).toBe(false);
      button.click();
      await vi.dynamicImportSettled();
      await flushPromises();
      expect(editor()).not.toBeNull();
      expect(editor()!.textContent).toContain("Studio Mac");
      expect(editor()!.querySelector<HTMLInputElement>("#sme-title")!.value).toBe("Studio work");
    });

    it.each([
      ["offline", { online: false }, "sessionMarks.remote.offline"],
      ["on an older AskHuman", { caps: {} }, "sessionMarks.remote.tooOld"],
    ])("says why it cannot be changed while that Mac is %s", async (_state, patch, key) => {
      const w = await openWithStudio(studio(patch));
      const reason = createI18n({ legacy: false, locale: "en", messages: { en } }).global.t(key, { mac: "Studio Mac" });
      await rightClickRow(w);
      expect(menu()!.querySelector("[data-testid='mark-blocked']")!.textContent).toBe(reason);
      expect(menu()!.querySelectorAll("[role='menuitemradio']")).toHaveLength(0);
      menu()!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      await flushPromises();
      await w.get(".sess").trigger("click");
      await flushPromises();
      const button = await headItem(w);
      expect(button.disabled).toBe(true);
      expect(button.getAttribute("title")).toBe(reason);
      expect(mocks.invoke).not.toHaveBeenCalledWith("session_edit_mark", expect.anything());
    });
  });
});
