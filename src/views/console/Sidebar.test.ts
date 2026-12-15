import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import { remoteSessionMarks, resetSessionMarksForTest, sessionMarks } from "../../lib/sessionMarkStore";
import type { ConsoleHost } from "../../lib/desktopV7";
import type { StoredSessionMark } from "../../lib/sessionMarks";
import type { AgentRecord } from "../../lib/types";
import Sidebar from "./Sidebar.vue";

/** What the store file holds: the sidebar reads it when it starts, so what a test seeds must be there to be read. */
let storedMarks: Record<string, StoredSessionMark> = {};
let storedRemote: Record<string, Record<string, StoredSessionMark>> = {};
const markEdits: unknown[][] = [];
/** What the Mac that owns a session answers to an edit; a string refuses it. */
let refusal: string | null = null;
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => undefined) }));
vi.mock("../../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/ipc")>()),
  sessionMarksLoad: vi.fn(async () => storedMarks),
  sessionMarksRemoteLoad: vi.fn(async () => storedRemote),
  sessionEditMark: vi.fn(async (...args: unknown[]) => {
    markEdits.push(args);
    if (args[3] && refusal) throw new Error(refusal);
    return { mark: args[2] };
  }),
}));

const record = (overrides: Partial<AgentRecord>): AgentRecord => ({
  seq: 5,
  kind: "codex",
  sessionId: "parent-session",
  title: "Same native title",
  cwd: "/tmp/project",
  startedAt: 1_700_000_000,
  lastActivity: 1_700_000_010,
  state: "working",
  ...overrides,
});

describe("Agent console Sidebar", () => {
  beforeEach(() => {
    i18n.global.locale.value = "zh";
    localStorage.clear();
  });

  it("distinguishes a forked session with its direct parent sequence", () => {
    const parent = record({});
    const child = record({
      seq: 6,
      sessionId: "child-session",
      forkedFromSessionId: parent.sessionId,
      state: "idle",
    });
    const wrapper = mount(Sidebar, {
      props: {
        groups: [
          {
            key: "/tmp/project",
            label: "project",
            path: "/tmp/project",
            items: [parent, child],
          },
        ],
        recent: [],
        selectedId: child.sessionId,
        newTaskSupported: true,
        todoCounts: {},
        nowMs: 1_700_000_020_000,
      },
      global: { plugins: [i18n] },
    });

    const rows = wrapper.findAll(".sess");
    expect(rows).toHaveLength(2);
    expect(rows[0].find(".fork-mini").exists()).toBe(false);
    expect(rows[1].find(".fork-mini").attributes("title")).toBe("从 #5 分叉");
  });

  it("shows Agent brand badges with corner status dots and deduplicates known Agent names", () => {
    const working = record({ kind: "claude", sessionId: "s-work", state: "working" });
    const waiting = record({
      kind: "codex",
      sessionId: "s-wait",
      state: "working",
      waitingRequestId: "req-1",
    });
    const ended = record({ kind: "pi", sessionId: "s-end", state: "ended", endedAt: 1_700_000_010 });
    const custom = record({
      kind: "custom-cli" as AgentRecord["kind"],
      sessionId: "s-custom",
      state: "idle",
    });
    const wrapper = mount(Sidebar, {
      props: {
        groups: [
          {
            key: "/tmp/project",
            label: "project",
            path: "/tmp/project",
            items: [working, waiting, ended, custom],
          },
        ],
        recent: [],
        selectedId: working.sessionId,
        newTaskSupported: true,
        todoCounts: {},
        nowMs: 1_700_000_020_000,
      },
      global: { plugins: [i18n] },
    });

    const rows = wrapper.findAll(".sess");
    expect(rows).toHaveLength(4);

    // Known working Agent: brand badge + green working dot, name omitted from subtext.
    expect(rows[0].find('[data-badge="claude"]').exists()).toBe(true);
    expect(rows[0].find('.sess-status-dot[data-status="working"]').exists()).toBe(true);
    expect(rows[0].text()).not.toContain("Claude");

    // Waiting Agent: avatar carries waiting class for the logo bounce + amber corner dot.
    expect(rows[1].find('[data-badge="codex"]').exists()).toBe(true);
    expect(rows[1].find(".sess-avatar").classes()).toContain("waiting");
    expect(rows[1].find('.sess-status-dot[data-status="waiting"]').exists()).toBe(true);

    // Ended session: no corner status dot.
    expect(rows[2].find('[data-badge="pi"]').exists()).toBe(true);
    expect(rows[2].find(".sess-status-dot").exists()).toBe(false);

    // Unknown / non-Agent caller: falls back to askhuman badge and keeps text label in subtext.
    expect(rows[3].find('[data-badge="askhuman"]').exists()).toBe(true);
    expect(rows[3].find('.sess-status-dot[data-status="idle"]').exists()).toBe(true);
    expect(rows[3].find(".sess-kind").text()).toContain("custom-cli");
  });

  it("shows the state at the end of the row: an animation, a bell, or the time of the last word", () => {
    const working = record({ kind: "claude", sessionId: "s-work", state: "working", activeElapsedSecs: 5400 });
    const waiting = record({ kind: "codex", sessionId: "s-wait", state: "working", waitingRequestId: "req-1" });
    const idle = record({ kind: "cursor", sessionId: "s-idle", state: "idle" });
    const ended = record({ kind: "pi", sessionId: "s-end", state: "ended", endedAt: 1_700_000_010 });
    const wrapper = mount(Sidebar, {
      props: {
        groups: [{ key: "/tmp/project", label: "project", path: "/tmp/project", items: [working, waiting, idle, ended] }],
        recent: [],
        selectedId: null,
        newTaskSupported: true,
        todoCounts: {},
        nowMs: 1_700_000_020_000,
      },
      global: { plugins: [i18n] },
    });

    const [a, b, c, d] = wrapper.findAll(".sess-state");
    expect(a.findAll(".ind.working .sweep i")).toHaveLength(3);
    expect(a.find(".sess-time").exists()).toBe(false);
    // How long the session has worked in all is on the tooltip, not on the row.
    expect(a.attributes("title")).toContain("工作中");
    expect(a.attributes("title")).toContain("累计工作 1 小时 30 分");
    expect(b.find(".ind.waiting .bell").exists()).toBe(true);
    expect(c.find(".ind").exists()).toBe(false);
    expect(c.get(".sess-time").text()).not.toBe("");
    expect(d.find(".ind").exists()).toBe(false);
    expect(d.get(".sess-time").text()).not.toBe("");
    // A row is one line: there is no second line under the title.
    expect(wrapper.find(".sess-sub").exists()).toBe(false);
  });

  describe("session marks", () => {
    const seed = (marks: Record<string, StoredSessionMark>) => {
      storedMarks = marks;
      sessionMarks.value = marks;
    };
    const frontend: StoredSessionMark = { glyph: "F", color: "blue", label: "前端", updatedAtMs: 1 };
    const studio = (patch: Partial<ConsoleHost> = {}): ConsoleHost =>
      ({ hostId: "mac2", name: "Studio", online: true, caps: { sessionMarks: true }, ...patch }) as ConsoleHost;
    function mountMarked(items: AgentRecord[], remoteHosts: ConsoleHost[] = []) {
      return mount(Sidebar, {
        attachTo: document.body,
        props: {
          groups: [{ key: "/tmp/project", label: "project", path: "/tmp/project", items }],
          recent: [],
          selectedId: null,
          newTaskSupported: true,
          todoCounts: {},
          nowMs: 1_700_000_020_000,
          remoteHosts,
        },
        global: { plugins: [i18n] },
      });
    }
    const menu = () => document.querySelector<HTMLElement>(".inbox-row-menu");
    const rightClick = (target: Element) => {
      const event = new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 41, clientY: 52 });
      target.dispatchEvent(event);
      return event;
    };

    beforeEach(() => {
      markEdits.length = 0;
      storedMarks = {};
      storedRemote = {};
      refusal = null;
      resetSessionMarksForTest();
    });
    afterEach(() => {
      document.body.innerHTML = "";
    });

    it("wears the mark of a session on its avatar and its label under the title, and leaves the others plain", () => {
      seed({ "claude:s-mark": frontend });
      const wrapper = mountMarked([record({ kind: "claude", sessionId: "s-mark" }), record({ kind: "claude", sessionId: "s-plain", seq: 6 })]);
      const [marked, plain] = wrapper.findAll(".sess");
      expect(marked.get(".session-mark-chip").text()).toBe("F\uFE0E");
      expect(marked.get(".mark-pill").text()).toBe("前端");
      expect(marked.find(".sess-status-dot").exists()).toBe(true);
      expect(plain.find(".session-mark-chip").exists()).toBe(false);
      expect(plain.find(".mark-pill").exists()).toBe(false);
      wrapper.unmount();
    });

    it("wears the copy of the mark another Mac sent on its session, and not this Mac's mark of the same id", async () => {
      seed({ "claude:s-mark": frontend });
      storedRemote = { mac2: { "claude:s-other": { glyph: "S", color: "green", label: "Studio", updatedAtMs: 2 } } };
      remoteSessionMarks.value = storedRemote;
      const wrapper = mountMarked(
        [record({ kind: "claude", sessionId: "s-mark", hostId: "mac2" }), record({ kind: "claude", sessionId: "s-other", hostId: "mac2", seq: 6 })],
        [studio()],
      );
      const [sameId, other] = wrapper.findAll(".sess");
      expect(sameId.find(".session-mark-chip").exists()).toBe(false);
      expect(other.get(".session-mark-chip").text()).toBe("S\uFE0E");
      expect(other.get(".mark-pill").text()).toBe("Studio");
      wrapper.unmount();
    });

    it("answers a right click on a session that has not reported its id with the reason, and offers no colour", async () => {
      const wrapper = mountMarked([record({ kind: "claude", sessionId: "", seq: 6 })]);
      const event = rightClick(wrapper.get(".sess").element);
      await flushPromises();
      expect(event.defaultPrevented).toBe(true);
      const entry = menu()!.querySelector<HTMLButtonElement>("[data-testid='mark-unavailable']")!;
      expect(entry.disabled).toBe(true);
      expect(entry.textContent!.trim()).toBe(i18n.global.t("sessionMarks.menu.noSessionId"));
      expect(menu()!.querySelectorAll("[role='menuitemradio']")).toHaveLength(0);
      wrapper.unmount();
    });

    describe("on a session of another Mac", () => {
      const remote = () => record({ kind: "claude", sessionId: "s-r", hostId: "mac2", hostName: "Studio" });

      it("offers the colours, and has that Mac apply one", async () => {
        const wrapper = mountMarked([remote()], [studio()]);
        rightClick(wrapper.get(".sess").element);
        await flushPromises();
        expect(menu()!.querySelectorAll("[role='menuitemradio']")).toHaveLength(10);
        menu()!.querySelector<HTMLButtonElement>("[role='menuitemradio']")!.click();
        await flushPromises();
        expect(markEdits).toEqual([["claude", "s-r", { glyph: "i:circle", color: "red", label: "" }, "mac2"]]);
        expect(wrapper.find(".session-mark-chip").exists()).toBe(true);
        expect(sessionMarks.value).toEqual({});
        wrapper.unmount();
      });

      it("hands the editor to the page with the session of that Mac", async () => {
        const wrapper = mountMarked([remote()], [studio()]);
        rightClick(wrapper.get(".sess").element);
        await flushPromises();
        const edit = Array.from(menu()!.querySelectorAll<HTMLButtonElement>("[role='menuitem']")).find((item) => item.textContent!.includes(i18n.global.t("sessionMarks.menu.edit")))!;
        edit.click();
        await flushPromises();
        expect(wrapper.emitted("editMark")).toEqual([[remote(), { x: 41, y: 52 }]]);
        wrapper.unmount();
      });

      it("keeps the menu open with the Mac's refusal, and the mark it had", async () => {
        refusal = "That Mac is offline";
        const wrapper = mountMarked([remote()], [studio()]);
        rightClick(wrapper.get(".sess").element);
        await flushPromises();
        menu()!.querySelector<HTMLButtonElement>("[role='menuitemradio']")!.click();
        await flushPromises();
        expect(menu()!.querySelector("[data-testid='mark-failure']")!.textContent).toContain("That Mac is offline");
        expect(wrapper.find(".session-mark-chip").exists()).toBe(false);
        wrapper.unmount();
      });

      it.each([
        ["offline", studio({ online: false }), "sessionMarks.remote.offline"],
        ["too old", studio({ caps: {} as ConsoleHost["caps"] }), "sessionMarks.remote.tooOld"],
        ["no longer paired", null, "sessionMarks.remote.notPaired"],
      ])("says why nothing can change while that Mac is %s", async (_state, host, key) => {
        const wrapper = mountMarked([remote()], host ? [host] : []);
        rightClick(wrapper.get(".sess").element);
        await flushPromises();
        expect(menu()!.querySelector("[data-testid='mark-blocked']")!.textContent).toBe(i18n.global.t(key, { mac: "Studio" }));
        expect(menu()!.querySelectorAll("[role='menuitemradio']")).toHaveLength(0);
        expect(markEdits).toEqual([]);
        wrapper.unmount();
      });
    });

    it("opens the menu of marks on a right click and hands the editor to the page, with where it was asked", async () => {
      const record1 = record({ kind: "claude", sessionId: "s-mark" });
      const wrapper = mountMarked([record1]);
      const event = rightClick(wrapper.get(".sess").element);
      await flushPromises();
      expect(event.defaultPrevented).toBe(true);
      expect(menu()!.querySelectorAll("[role='menuitemradio']")).toHaveLength(10);
      expect(menu()!.textContent).not.toContain("稍后回答");
      const edit = Array.from(menu()!.querySelectorAll<HTMLButtonElement>("[role='menuitem']")).find((item) => item.textContent!.includes(i18n.global.t("sessionMarks.menu.edit")))!;
      edit.click();
      await flushPromises();
      expect(wrapper.emitted("editMark")).toEqual([[record1, { x: 41, y: 52 }]]);
      expect(menu()).toBeNull();
      wrapper.unmount();
    });

    it("puts a colour on the session from the menu without opening the editor", async () => {
      const wrapper = mountMarked([record({ kind: "claude", sessionId: "s-new" })]);
      rightClick(wrapper.get(".sess").element);
      await flushPromises();
      menu()!.querySelector<HTMLButtonElement>("[role='menuitemradio']")!.click();
      await flushPromises();
      expect(markEdits).toEqual([["claude", "s-new", { glyph: "i:circle", color: "red", label: "" }]]);
      expect(wrapper.emitted("editMark")).toBeUndefined();
      expect(wrapper.find(".session-mark-chip").exists()).toBe(true);
      wrapper.unmount();
    });
  });
});
