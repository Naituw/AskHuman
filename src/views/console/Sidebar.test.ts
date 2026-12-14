import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import { resetSessionMarksForTest, sessionMarks } from "../../lib/sessionMarkStore";
import type { StoredSessionMark } from "../../lib/sessionMarks";
import type { AgentRecord } from "../../lib/types";
import Sidebar from "./Sidebar.vue";

/** What the store file holds: the sidebar reads it when it starts, so what a test seeds must be there to be read. */
let storedMarks: Record<string, StoredSessionMark> = {};
const markEdits: unknown[][] = [];
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => undefined) }));
vi.mock("../../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/ipc")>()),
  sessionMarksLoad: vi.fn(async () => storedMarks),
  sessionEditMark: vi.fn(async (...args: unknown[]) => {
    markEdits.push(args);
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
    expect(rows[1].find(".fork-mini").text()).toBe("从 #5 分叉");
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
    expect(rows[0].find(".sess-sub").text()).not.toContain("Claude");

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
    expect(rows[3].find(".sess-sub").text()).toContain("custom-cli");
  });

  describe("session marks", () => {
    const seed = (marks: Record<string, StoredSessionMark>) => {
      storedMarks = marks;
      sessionMarks.value = marks;
    };
    const frontend: StoredSessionMark = { glyph: "F", color: "blue", label: "前端", updatedAtMs: 1 };
    function mountMarked(items: AgentRecord[]) {
      return mount(Sidebar, {
        attachTo: document.body,
        props: {
          groups: [{ key: "/tmp/project", label: "project", path: "/tmp/project", items }],
          recent: [],
          selectedId: null,
          newTaskSupported: true,
          todoCounts: {},
          nowMs: 1_700_000_020_000,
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
      expect(marked.get(".sess-sub .mark-pill").text()).toBe("前端");
      expect(marked.find(".sess-status-dot").exists()).toBe(true);
      expect(plain.find(".session-mark-chip").exists()).toBe(false);
      expect(plain.find(".mark-pill").exists()).toBe(false);
      wrapper.unmount();
    });

    it("does not mark a session of another Mac, nor one that has not reported its id", () => {
      seed({ "claude:s-mark": frontend });
      const wrapper = mountMarked([
        record({ kind: "claude", sessionId: "s-mark", hostId: "mac2" }),
        record({ kind: "claude", sessionId: "", seq: 6 }),
      ]);
      expect(wrapper.findAll(".session-mark-chip")).toHaveLength(0);
      for (const row of wrapper.findAll(".sess")) {
        const event = rightClick(row.element);
        expect(event.defaultPrevented).toBe(false);
      }
      expect(menu()).toBeNull();
      wrapper.unmount();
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
