import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import { remoteSessionMarks, resetSessionMarksForTest, sessionMarks } from "../../lib/sessionMarkStore";
import type { ConsoleHost } from "../../lib/desktopV7";
import type { StoredSessionMark } from "../../lib/sessionMarks";
import type { AgentRecord } from "../../lib/types";
import type { ProjectGroup } from "./model";
import { sessionProjects } from "./tree";
import Sidebar from "./Sidebar.vue";
import type { MacOption } from "./sidebarTypes";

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

  describe("with more than one Mac", () => {
    // Given out of order on purpose: the list puts this Mac first and the others by name.
    const macs: MacOption[] = [
      { id: "studio", label: "Studio", icon: "imac", count: 3, status: "online", online: true },
      { id: "local", label: "MacBook Pro", icon: "macbook", count: 2, status: "online", online: true },
      { id: "air", label: "Air", icon: null, count: 1, status: "offline", online: false },
    ];
    const studio: ConsoleHost = {
      hostId: "studio", hostName: "Studio", online: true, receivePaused: true, brokerConnected: true,
      caps: { newTask: true }, recentProjects: [], agents: [],
    };
    const group = (key: string, label: string, hostId: string, items: AgentRecord[], patch: Partial<ProjectGroup> = {}): ProjectGroup => ({
      key,
      label,
      path: key.replace(/^.*::/, ""),
      items,
      hostId,
      hostName: hostId,
      online: hostId !== "air",
      hostStatus: hostId === "air" ? "offline" : "online",
      ...patch,
    });
    const onStudio = (sessionId: string, patch: Partial<AgentRecord> = {}) => record({ sessionId, hostId: "studio", hostName: "Studio", ...patch });
    const groups = (): ProjectGroup[] => [
      group("/p/alpha", "alpha", "local", [record({ sessionId: "l1", state: "idle" }), record({ sessionId: "l2", state: "idle" })]),
      group("studio::/p/beta", "beta", "studio", [
        onStudio("s1", { state: "working" }),
        onStudio("s2", { state: "working", waitingRequestId: "q1" }),
        onStudio("s3", { state: "working", waitingRequestId: "q2" }),
      ]),
      group("studio::/p/gamma", "gamma", "studio", [onStudio("s4", { state: "idle" })]),
      group("air::/p/delta", "delta", "air", [record({ sessionId: "a1", hostId: "air", hostName: "Air", state: "ended" })]),
    ];
    interface Patch {
      groups?: ProjectGroup[];
      macs?: MacOption[];
      showHostHeaders?: boolean;
      newTaskSupported?: boolean;
      recent?: { path: string; label: string }[];
    }
    const mountMacs = (patch: Patch = {}) =>
      mount(Sidebar, {
        props: {
          groups: groups(),
          recent: [{ path: "/p/relay", label: "relay" }],
          selectedId: null,
          newTaskSupported: true,
          todoCounts: {},
          nowMs: 1_700_000_020_000,
          macs,
          remoteHosts: [studio, { ...studio, hostId: "air", online: false }],
          showHostHeaders: true,
          ...patch,
        },
        global: { plugins: [i18n] },
      });
    const deviceOf = (wrapper: ReturnType<typeof mountMacs>, id: string) => wrapper.get(`.dev[data-host-id="${id}"]`);
    /** Whether the body of a Mac is hidden. (`isVisible` reads a style that jsdom keeps from before it was shown again.) */
    const folded = (wrapper: ReturnType<typeof mountMacs>, id: string) => (deviceOf(wrapper, id).get(".dev-body").element as HTMLElement).style.display === "none";

    it("puts the projects of each Mac under a head of that Mac: this one first, the others by name", () => {
      const wrapper = mountMacs();
      expect(wrapper.findAll(".dev").map((dev) => dev.attributes("data-host-id"))).toEqual(["local", "air", "studio"]);
      expect(wrapper.findAll(".dev-name").map((name) => name.text())).toEqual(["本机", "Air", "Studio"]);
      expect(wrapper.findAll(".dev-icon").map((icon) => icon.attributes("data-device-icon"))).toEqual(["macbook", "pc", "imac"]);
      expect(deviceOf(wrapper, "studio").findAll(".dev-body .proj-name").map((name) => name.text())).toEqual(["beta", "gamma"]);
      expect(deviceOf(wrapper, "studio").findAll(".dev-body .sess")).toHaveLength(4);
      expect(deviceOf(wrapper, "local").findAll(".dev-body .proj-name").map((name) => name.text())).toEqual(["alpha", "最近项目"]);
      // The Mac is named once, by its head: no project carries a pill of it any more.
      expect(wrapper.find(".host-pill").exists()).toBe(false);
    });

    it("calls this Mac \"this Mac\", as Rex does, whatever its owner named it, and keeps that name in the tooltip", async () => {
      const wrapper = mountMacs();
      const local = deviceOf(wrapper, "local");
      expect(local.get(".dev-name").text()).toBe("本机");
      expect(local.get(".dev-toggle").attributes("title")).toBe("MacBook Pro");
      // The name of a Mac that is not this one is its own, and has the room of the head to itself.
      expect(deviceOf(wrapper, "studio").get(".dev-name").text()).toBe("Studio");
      expect(wrapper.find(".dev-tag").exists()).toBe(false);
      // The plus of its head says which Mac it starts a task on in the same words.
      expect(local.get(".dev-head .plus-btn").attributes("title")).toContain("本机");
    });

    it("says on the head of a Mac that is off, paused or not connected, and dims what is under one that is off", async () => {
      const wrapper = mountMacs();
      const air = deviceOf(wrapper, "air");
      expect(air.get(".dev-note").text()).toBe("离线");
      expect(air.attributes("data-host-status")).toBe("offline");
      expect(air.classes()).toContain("dev-offline");
      expect(deviceOf(wrapper, "studio").find(".dev-note").exists()).toBe(false);
      expect(deviceOf(wrapper, "studio").classes()).not.toContain("dev-offline");

      await wrapper.setProps({
        macs: macs.map((mac) => (mac.id === "studio" ? { ...mac, status: "paused" as const } : mac.id === "local" ? { ...mac, status: "disconnected" as const } : mac)),
      });
      expect(deviceOf(wrapper, "studio").get(".dev-note").text()).toBe("已暂停");
      expect(deviceOf(wrapper, "local").get(".dev-note").text()).toBe("未连接");
      // A Mac that answers still takes a task, whatever else is said of it.
      expect(deviceOf(wrapper, "studio").find(".dev-head .plus-btn").exists()).toBe(true);
    });

    it("folds a Mac as a whole, keeps what is folded, and leaves the others as they are", async () => {
      const wrapper = mountMacs();
      const studio = deviceOf(wrapper, "studio");
      expect(studio.get(".dev-toggle").attributes("aria-expanded")).toBe("true");
      await studio.get(".dev-toggle").trigger("click");
      expect(studio.get(".dev-toggle").attributes("aria-expanded")).toBe("false");
      expect(folded(wrapper, "studio")).toBe(true);
      expect(folded(wrapper, "local")).toBe(false);
      expect(JSON.parse(localStorage.getItem("askhuman.console.collapsed")!)).toEqual(["host:studio"]);

      // A window opened later finds it folded, and the project heads under it keep their own state.
      const later = mountMacs();
      expect(folded(later, "studio")).toBe(true);
      expect(folded(later, "local")).toBe(false);
      await deviceOf(later, "studio").get(".dev-toggle").trigger("click");
      expect(folded(later, "studio")).toBe(false);
      expect(JSON.parse(localStorage.getItem("askhuman.console.collapsed")!)).toEqual([]);
    });

    it("unfolds only the requested host without highlighting a session and clears a prior highlight", async () => {
      const storage = "askhuman.console.collapsed";
      localStorage.setItem(storage, JSON.stringify(["host:studio", "host:air", "studio::/p/gamma"]));
      const wrapper = mountMacs();
      await wrapper.setProps({ locateRequest: { key: "l1", seq: 1 } });
      await flushPromises();
      expect(wrapper.find(".located").exists()).toBe(true);
      expect(folded(wrapper, "studio")).toBe(true);
      await wrapper.setProps({ locateRequest: { hostId: "studio", seq: 2 } });
      expect(folded(wrapper, "studio")).toBe(false);
      expect(folded(wrapper, "air")).toBe(true);
      expect(JSON.parse(localStorage.getItem(storage)!)).toEqual(["host:air", "studio::/p/gamma"]);
      expect(wrapper.find(".located").exists()).toBe(false);

      await wrapper.setProps({ locateRequest: { key: "l1", seq: 3 } });
      await flushPromises();
      expect(wrapper.find(".located").exists()).toBe(true);
      await wrapper.setProps({ locateRequest: null });
      expect(wrapper.find(".located").exists()).toBe(false);
    });

    it("folds a Mac from the control at the end of its head too, which only the pointer needs", async () => {
      const wrapper = mountMacs();
      const studio = deviceOf(wrapper, "studio");
      const fold = studio.get(".dev-head .dev-fold");
      // The name beside it is the button that the keyboard and assistive technology use.
      expect(fold.attributes("aria-hidden")).toBe("true");
      expect(fold.element.tagName).toBe("SPAN");
      expect(studio.get(".dev-head").classes()).not.toContain("folded");
      await fold.trigger("click");
      expect(folded(wrapper, "studio")).toBe(true);
      expect(studio.get(".dev-toggle").attributes("aria-expanded")).toBe("false");
      expect(studio.get(".dev-head").classes()).toContain("folded");
      expect(studio.get(".dev-fold .chevron").classes()).toContain("closed");
      await fold.trigger("click");
      expect(folded(wrapper, "studio")).toBe(false);
      expect(studio.get(".dev-head").classes()).not.toContain("folded");
    });

    it("tells on the head of a folded Mac what waits and what works in it, and only then", async () => {
      const wrapper = mountMacs();
      const studio = deviceOf(wrapper, "studio");
      expect(studio.find(".dev-tally").exists()).toBe(false);
      await studio.get(".dev-toggle").trigger("click");
      // One session works and two wait for an answer; the number is said only when there are more than one.
      const waiting = studio.get('.dev-tally [data-tally="waiting"]');
      expect(waiting.find(".ind.waiting .bell").exists()).toBe(true);
      expect(waiting.get("small").text()).toBe("2");
      const working = studio.get('.dev-tally [data-tally="working"]');
      expect(working.find(".ind.working .sweep").exists()).toBe(true);
      expect(working.find("small").exists()).toBe(false);
      // A Mac with nothing running says nothing when folded.
      await deviceOf(wrapper, "local").get(".dev-toggle").trigger("click");
      expect(deviceOf(wrapper, "local").find(".dev-tally").exists()).toBe(false);
    });

    it("starts a task on a Mac from the plus of its head, with the project still to be chosen", async () => {
      const wrapper = mountMacs();
      await deviceOf(wrapper, "studio").get(".dev-head .plus-btn").trigger("click");
      await deviceOf(wrapper, "local").get(".dev-head .plus-btn").trigger("click");
      expect(wrapper.emitted("plusHost")).toEqual([["studio"], ["local"]]);
      // The plus of a project still starts a task in that project, on the Mac it is of.
      await deviceOf(wrapper, "studio").get(".group .plus-btn").trigger("click");
      expect(wrapper.emitted("plus")).toEqual([["/p/beta", "studio"]]);
    });

    it("gates each device and project on that computer's launcher", async () => {
      const wrapper = mountMacs();
      expect(deviceOf(wrapper, "air").find(".plus-btn").exists()).toBe(false);
      await wrapper.setProps({ newTaskSupported: false });
      expect(deviceOf(wrapper, "local").find(".plus-btn").exists()).toBe(false);
      expect(wrapper.find(".group.recent").exists()).toBe(false);
      expect(deviceOf(wrapper, "studio").findAll(".plus-btn")).toHaveLength(3);
      await wrapper.setProps({ remoteHosts: [{ ...studio, brokerConnected: false }] });
      expect(wrapper.find(".plus-btn").exists()).toBe(false);
      await wrapper.setProps({ newTaskSupported: true, remoteHosts: [{ ...studio, caps: { newTask: false } }] });
      expect(deviceOf(wrapper, "studio").find(".plus-btn").exists()).toBe(false);
      expect(deviceOf(wrapper, "local").find(".plus-btn").exists()).toBe(true);
    });

    it("closes the head of this Mac with the projects that have no session, and no other Mac's", () => {
      const wrapper = mountMacs();
      expect(deviceOf(wrapper, "local").find(".group.recent").exists()).toBe(true);
      expect(wrapper.findAll(".group.recent")).toHaveLength(1);
    });

    it("shows no head for a Mac that has nothing to show, but keeps this one while it has projects to start in", () => {
      const quiet: MacOption = { id: "quiet", label: "Quiet", icon: null, count: 0, status: "online", online: true };
      const wrapper = mountMacs({ macs: [...macs, quiet], groups: groups().filter((g) => g.hostId !== "local") });
      expect(wrapper.find('.dev[data-host-id="quiet"]').exists()).toBe(false);
      expect(deviceOf(wrapper, "local").findAll(".group")).toHaveLength(1);
      expect(deviceOf(wrapper, "local").find(".group.recent").exists()).toBe(true);

      const bare = mountMacs({ macs: [...macs, quiet], groups: groups().filter((g) => g.hostId !== "local"), recent: [] });
      expect(bare.find('.dev[data-host-id="local"]').exists()).toBe(false);
    });

    it("names a Mac that the list does not know by what its projects say", () => {
      const wrapper = mountMacs({
        macs: [],
        groups: [group("far::/p/omega", "omega", "far", [record({ sessionId: "f1", hostId: "far" })], { hostName: "Far Mac", hostIcon: "imac" })],
        recent: [],
      });
      expect(wrapper.findAll(".dev-name").map((name) => name.text())).toEqual(["Far Mac"]);
    });

    it("has no heads at all when the window shows one Mac, and the projects stand as they did", () => {
      const wrapper = mountMacs({ showHostHeaders: false, groups: groups().filter((g) => g.hostId === "local") });
      expect(wrapper.find(".dev-head").exists()).toBe(false);
      expect(wrapper.findAll(".dev")).toHaveLength(1);
      expect(wrapper.get(".dev").classes()).toContain("plain");
      expect(wrapper.findAll(".proj-name").map((name) => name.text())).toEqual(["alpha", "最近项目"]);
    });
  });
});

describe("console collaboration rows", () => {
  beforeEach(() => {
    localStorage.clear();
    i18n.global.locale.value = "zh";
  });

  function render(items: AgentRecord[]) {
    return mount(Sidebar, {
      props: {
        groups: [{ key: "/project", label: "project", path: "/project", items }],
        recent: [], selectedId: null, newTaskSupported: false, todoCounts: {}, nowMs: 1_700_000_020_000,
      },
      global: { plugins: [i18n] },
    });
  }
  const child = (sessionId: string, parent = "parent-session", patch: Partial<AgentRecord> = {}) =>
    record({ sessionId, title: sessionId, parentSessionId: parent, supervisorSessionId: parent, ...patch });

  it("shows silent labels and icons with a solid rail only for nested sessions", () => {
    const wrapper = render([
      record({}), child("child", "parent-session", { silent: true, supervisorSessionId: null, spawnLabel: "tests" }),
      record({ sessionId: "standalone", silent: true }),
    ]);
    const [, nested, standalone] = wrapper.findAll(".sess-item");
    expect((nested.element as HTMLElement).style.marginLeft).toBe("14px");
    expect(nested.find(".tree-guide.edge:not(.adopted)").exists()).toBe(true);
    expect(nested.get(".tree-tag.silent").text()).toBe("tests");
    expect((standalone.element as HTMLElement).style.marginLeft).toBe("");
    expect(standalone.find(".tree-guide").exists()).toBe(false);
    expect(standalone.get(".tree-tag.silent").text()).toBe("静默");
    for (const row of [nested, standalone]) {
      expect(row.find(".tree-tag.silent svg").exists()).toBe(true);
      expect(row.find(".detached").exists()).toBe(false);
    }
  });

  it("marks detached roots and draws dashed adopted edges only under the supervisor", () => {
    const wrapper = render([
      record({}), child("adopted", "parent-session", { supervisorSessionId: "new" }),
      child("detached", "parent-session", { supervisorSessionId: null }), record({ sessionId: "new" }),
    ]);
    const [parent, detached, supervisor, adopted] = wrapper.findAll(".sess-item");
    expect(parent.find(".tree-toggle").exists()).toBe(false);
    expect(detached.get(".detached").text()).toBe("来自父树");
    expect(detached.find(".detached svg").exists()).toBe(true);
    expect(detached.find(".tree-guide").exists()).toBe(false);
    expect(supervisor.find(".tree-toggle").exists()).toBe(true);
    expect(adopted.find(".tree-guide.adopted").exists()).toBe(true);
    expect(adopted.get(".supervised").text()).toBe("托管");
    expect((adopted.element as HTMLElement).style.marginLeft).toBe("14px");
  });

  it("tags an independent session adopted by another project without drawing a local edge", async () => {
    const wrapper = render([record({ sessionId: "adopted", supervisorSessionId: "outside" })]);
    await wrapper.setProps({
      groups: [
        ...wrapper.props("groups"),
        { key: "/other", label: "other", path: "/other", items: [record({ sessionId: "outside" })] },
      ],
    });
    const [adopted, supervisor] = wrapper.findAll(".sess-item");
    expect(adopted.get(".tree-tag.supervised").text()).toBe("托管");
    expect(adopted.find(".tree-guide").exists()).toBe(false);
    expect(supervisor.find(".tree-tag.supervised").exists()).toBe(false);
  });

  it.each([
    ["working", "idle", "idle", "2 个已空闲子会话", "2 idle sub-sessions"],
    ["working", "ended", "ended", "2 个已结束子会话", "2 ended sub-sessions"],
    ["idle", "idle", "idle", "2 个子会话", "2 sub-sessions"],
    ["ended", "ended", "ended", "2 个子会话", "2 sub-sessions"],
    ["working", "idle", "ended", "2 个子会话（1 空闲，1 已结束）", "2 sub-sessions (1 idle, 1 ended)"],
  ] as const)("summarizes a %s parent with %s and %s children in both locales", (state, first, second, zh, en) => {
    const items = [record({ state }), child("a", "parent-session", { state: first }), child("b", "a", { state: second })];
    for (const locale of ["zh", "en"] as const) {
      i18n.global.locale.value = locale;
      const wrapper = render(items);
      expect(wrapper.get(".fold-label").text()).toBe(locale === "zh" ? zh : en);
      expect(wrapper.findAll(".sess")).toHaveLength(1);
      expect(wrapper.findAll(".tree-guide.stem")).toHaveLength(1);
      wrapper.unmount();
    }
  });

  it("toggles the disclosure in place and exposes only visible session keys", async () => {
    const kinds = ["codex", "codex", "claude", "pi", "grok"] as const;
    const wrapper = render([
      record({}), child("active"),
      ...kinds.map((kind, i) => child(String(i), "parent-session", { kind, state: "idle" })),
    ]);
    const fold = wrapper.get('.fold-row[data-fold-parent="parent-session"]');
    expect(fold.findAll('.fold-logos [data-size="mini"]').map(el => el.attributes("data-badge")))
      .toEqual(["codex", "claude", "pi"]);
    const edge = wrapper.get(".fold-item .tree-guide.edge");
    const visible = ["parent-session", "active"];
    expect(fold.attributes("aria-expanded")).toBe("false");
    expect(edge.classes()).toContain("last");
    expect(wrapper.vm.visibleKeys).toEqual(visible);
    await fold.trigger("click");
    expect(fold.attributes("aria-expanded")).toBe("true");
    expect(edge.classes()).not.toContain("last");
    const expanded = [...visible, "0", "1", "2", "3", "4"];
    expect(wrapper.findAll(".sess").map(row => row.attributes("data-session-key"))).toEqual(expanded);
    expect(wrapper.vm.visibleKeys).toEqual(expanded);
    await fold.trigger("click");
    expect(fold.attributes("aria-expanded")).toBe("false");
    expect(edge.classes()).toContain("last");
    expect(wrapper.vm.visibleKeys).toEqual(visible);
    expect(wrapper.findAll(".sess")).toHaveLength(2);
    expect(wrapper.emitted("select")).toBeUndefined();
  });

  it("distinguishes consecutive disclosure buttons with parent-scoped accessible names", () => {
    const wrapper = render([
      record({ sessionId: "root", title: "Lead" }),
      child("active-child", "root", { title: "Worker" }),
      child("idle-under-worker", "active-child", { state: "idle" }),
      child("idle-under-lead", "root", { state: "idle" }),
    ]);
    const labels = wrapper.findAll(".fold-row").map(el => el.attributes("aria-label"));
    expect(labels).toEqual(["Worker：1 个已空闲子会话", "Lead：1 个已空闲子会话"]);
  });

  it("hides the stem, active branch and disclosure together under one parent toggle", async () => {
    const wrapper = render([record({}), child("active"), child("quiet", "parent-session", { state: "idle" })]);
    const toggle = wrapper.get(".tree-toggle");
    expect(wrapper.findAll(".tree-toggle")).toHaveLength(1);
    expect(wrapper.findAll(".fold-row")).toHaveLength(1);
    expect(wrapper.findAll(".tree-guide.stem")).toHaveLength(1);
    await toggle.trigger("click");
    expect(wrapper.vm.visibleKeys).toEqual(["parent-session"]);
    expect(wrapper.find(".tree-guide.stem, .fold-row, [data-session-key=active]").exists()).toBe(false);
    expect(wrapper.get(".tally").text()).toBe("2 子 · 1 活");
    await toggle.trigger("click");
    expect(wrapper.vm.visibleKeys).toEqual(["parent-session", "active"]);
    expect(wrapper.findAll(".tree-toggle")).toHaveLength(1);
    expect(wrapper.findAll(".fold-row")).toHaveLength(1);
    expect(wrapper.findAll(".tree-guide.stem")).toHaveLength(1);
    expect(wrapper.emitted("select")).toBeUndefined();
  });

  it("switches from parent stems to a continuous edge at depth three", () => {
    const wrapper = render([record({}), child("a"), child("b", "a"), child("c", "b"), child("leaf", "c")]);
    const rows = wrapper.findAll(".sess-item");
    expect(rows.map(row => row.find(".tree-guide.stem").exists())).toEqual([true, true, true, false, false]);
    expect(rows[3].get(".tree-guide.edge").classes()).not.toContain("last");
    expect(rows[4].get(".tree-guide.edge").classes()).toContain("last");
  });

  it.each(["working", "idle"] as const)("shows the %s matches and ancestors without disclosures", async filter => {
    const items = [record({}), child("active"), child("quiet", "parent-session", { state: "idle" })];
    const wrapper = render(items);
    await wrapper.setProps({ filter, groups: sessionProjects(items, item => item.state === filter) });
    expect(wrapper.find(".fold-row").exists()).toBe(false);
    expect(wrapper.vm.visibleKeys).toEqual(["parent-session", filter === "working" ? "active" : "quiet"]);
  });

  it("opens the blocking disclosure and locates a nested inactive session", async () => {
    const wrapper = render([
      record({}), child("quiet", "parent-session", { state: "idle" }), child("target", "quiet", { state: "ended" }),
    ]);
    expect(wrapper.get(".fold-row").attributes("aria-expanded")).toBe("false");
    await wrapper.setProps({ locateRequest: { key: "target", seq: 1 } });
    await flushPromises();
    expect(wrapper.get(".fold-row").attributes("aria-expanded")).toBe("true");
    expect(wrapper.get(".sess.located").attributes("data-session-key")).toBe("target");
    expect(wrapper.vm.visibleKeys).toEqual(["parent-session", "quiet", "target"]);
    wrapper.unmount();
  });

  it("persists parent folds without selecting and tallies the whole hidden subtree", async () => {
    const items = [record({}), child("mid", "parent-session", { state: "idle" }), child("leaf", "mid")];
    const wrapper = render(items);
    expect(wrapper.findAll(".tree-guide.edge:not(.adopted)")).toHaveLength(2);
    await wrapper.get(".tree-toggle").trigger("click");
    expect(wrapper.emitted("select")).toBeUndefined();
    expect(wrapper.findAll(".sess")).toHaveLength(1);
    expect(wrapper.get(".tally").text()).toBe("2 子 · 1 活");
    const later = render(items);
    expect(later.get(".tree-toggle").attributes("aria-expanded")).toBe("false");
    await later.get(".tree-toggle").trigger("click");
    expect(later.findAll(".sess")).toHaveLength(3);
    expect(later.find(".tally").exists()).toBe(false);
  });

  it("keeps the ancestor chain of working children in a collapsed project", async () => {
    const wrapper = render([
      record({ state: "idle" }), child("mid", "parent-session", { state: "idle" }), child("leaf", "mid"),
      record({ sessionId: "quiet", state: "idle" }), child("done", "parent-session", { state: "ended" }),
    ]);
    expect(wrapper.find(".fold-row").exists()).toBe(true);
    await wrapper.get(".proj-toggle").trigger("click");
    expect(wrapper.find(".fold-row").exists()).toBe(false);
    expect(wrapper.vm.visibleKeys).toEqual(["parent-session", "mid", "leaf"]);
    expect(wrapper.findAll(".sess-title").map(el => el.text())).toEqual(["Same native title", "mid", "leaf"]);
  });

  it.each([
    ["waitingChildren", "等待子任务"],
    ["parkedOnBackground", "等待后台任务"],
  ] as const)("keeps %s visible and sweeping in a collapsed project", async (quiescence, label) => {
    const wrapper = render([record({ state: "idle", quiescence })]);
    await wrapper.get(".proj-toggle").trigger("click");
    expect(wrapper.get(".sess-status-dot").classes()).toContain(quiescence);
    const state = wrapper.get(".sess-state");
    expect(state.attributes("title")).toContain(label);
    expect(state.get(".sr-only").text()).toBe(label);
    expect(state.find(".ind.working .sweep").exists()).toBe(true);
  });

  it("separates supervisor bubbles and inbox counts from human bells", () => {
    const wrapper = render([
      record({ pendingInboxCount: 2 }), child("agent", "parent-session", { waitingSupervisor: true }),
      child("human", "parent-session", { waitingRequestId: "request" }),
    ]);
    const [parent, agent, human] = wrapper.findAll(".sess");
    expect(parent.get(".inbox").text()).toBe("2");
    expect(parent.find(".inbox svg").exists()).toBe(true);
    expect(agent.find(".sess-status-dot.supervisor").exists()).toBe(true);
    expect(agent.find(".sess-state.supervisor svg.bubble").exists()).toBe(true);
    expect(agent.find(".bell").exists()).toBe(false);
    expect(human.find(".sess-status-dot.waiting").exists()).toBe(true);
    expect(human.find(".ind.waiting .bell").exists()).toBe(true);
    expect(human.find(".bubble").exists()).toBe(false);
  });

  it("keeps flat rows plain and uses no emoji or dingbats in either locale", () => {
    const flat = render([record({})]);
    expect(flat.find(".tree-guide, .tree-toggle, .tree-tag, .bubble").exists()).toBe(false);
    for (const locale of ["zh", "en"] as const) {
      i18n.global.locale.value = locale;
      const wrapper = render([record({ pendingInboxCount: 1, pendingInterject: true }), child("detached", "parent-session", { supervisorSessionId: null })]);
      const copy = JSON.stringify(i18n.global.tm("console.tree"));
      expect(copy + wrapper.text()).not.toMatch(/[\p{Extended_Pictographic}\u2700-\u27bf]/u);
    }
  });
});
