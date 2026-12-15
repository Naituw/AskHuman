// The "more" menu at the end of the persistent page's heading (docs/specs/persistent-popup-inbox.md): the windows that show the
// page's session, then its mark. What the session card and the project card already hold (the id, the folder, the terminal)
// is not offered a second time.
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { nextTick, ref } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import { resetSessionMarksForTest } from "../../lib/sessionMarkStore";
import type { SessionMark } from "../../lib/sessionMarks";

/** The edits asked for: the Mac that owns the session is the fourth item, when it is not this one. */
const edits: Array<[string, string, SessionMark | null] | [string, string, SessionMark | null, string]> = [];
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => undefined) }));
vi.mock("../../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/ipc")>()),
  popupSetSessionTitle: vi.fn(async () => undefined),
  popupAgentInfo: vi.fn(async () => null),
  sessionTitleTimeline: vi.fn(async () => []),
  sessionMarksLoad: vi.fn(async () => ({})),
  sessionMarksRemoteLoad: vi.fn(async () => ({})),
  sessionTitlePinned: vi.fn(async () => false),
  sessionEditMark: vi.fn(async (agent: string, sessionId: string, mark: SessionMark | null, hostId?: string | null) => {
    edits.push(hostId ? [agent, sessionId, mark, hostId] : [agent, sessionId, mark]);
    return { mark };
  }),
}));
vi.mock("../../lib/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/platform")>()),
  isMac: false,
}));
import PopupNavbar from "./PopupNavbar.vue";
import { PopupCtxKey, type PopupContext } from "./context";
import { workspaceKey } from "./inboxWorkspace";

interface Page {
  agentKind: string | null;
  agentSessionId: string | null;
  agentConsoleAvailable: boolean;
  todosShortcutAvailable: boolean;
  /** The name of the Mac the page's session is on, when it is not this one, and that Mac's id. */
  remote: string | null;
  remoteHostId: string | null;
  persistent: boolean;
  /** The project chip's label; none, as for a session that has no project. */
  project: string;
}

describe("the more menu of the persistent page", () => {
  const wrappers: VueWrapper[] = [];
  const calls = { console: vi.fn(), history: vi.fn(), todos: vi.fn(async () => undefined) };
  beforeEach(() => {
    edits.length = 0;
    resetSessionMarksForTest();
    Object.values(calls).forEach((fn) => fn.mockClear());
  });
  afterEach(() => {
    wrappers.splice(0).forEach((wrapper) => wrapper.unmount());
    document.body.innerHTML = "";
  });

  function navbar(page: Partial<Page> = {}) {
    const {
      agentKind = "claude", agentSessionId = "s1", agentConsoleAvailable = true, todosShortcutAvailable = true,
      remote = null, remoteHostId = null, persistent = true, project = "app",
    } = page;
    const context = {
      request: ref(null),
      isRemote: ref(remote !== null),
      remoteHostName: ref(remote),
      remoteHostId: ref(remoteHostId),
      agentKind: ref(agentKind),
      agentLabel: ref("Claude Code"),
      agentSessionId: ref(agentSessionId),
      agentSessionTitle: ref("Fix the cache"),
      projectName: ref(project),
      projectPath: ref(project ? "/work/app" : ""),
      popupRequestId: ref("req-1"),
      popupActive: ref(true),
      agentConsoleAvailable: ref(agentConsoleAvailable),
      todosShortcutAvailable: ref(todosShortcutAvailable),
      openAgentConsoleWindow: calls.console,
      openHistoryWindow: calls.history,
      onTodosShortcut: calls.todos,
    };
    const wrapper = mount(PopupNavbar, {
      attachTo: document.body,
      props: { grouped: false },
      global: {
        plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })],
        provide: { [PopupCtxKey as symbol]: context as unknown as PopupContext, [workspaceKey as symbol]: ref(persistent) },
        stubs: { transition: false },
      },
    });
    wrappers.push(wrapper);
    return { wrapper, context };
  }
  const menu = () => document.querySelector<HTMLElement>(".inbox-row-menu");
  const toolNames = () => Array.from(menu()!.querySelectorAll<HTMLElement>("[data-session-tool]")).map((item) => item.dataset.sessionTool);
  async function openMenu(wrapper: VueWrapper) {
    await wrapper.get(".workspace-more").trigger("click");
    await flushPromises();
  }

  it("ends the heading, after the project chip, as a button named More", () => {
    const { wrapper } = navbar();
    const heading = wrapper.get(".workspace-heading");
    const button = heading.get(".workspace-more");
    expect(button.attributes("aria-label")).toBe("More");
    expect(button.attributes("aria-haspopup")).toBe("menu");
    expect(button.attributes("aria-expanded")).toBe("false");
    expect(heading.element.lastElementChild).toBe(button.element);
    expect(button.element.previousElementSibling!.contains(heading.get(".workspace-folder").element)).toBe(true);
  });

  it("is the second half of one capsule with the project chip, and a plain icon where there is no chip", () => {
    const withProject = navbar().wrapper;
    expect(withProject.get(".workspace-more").classes()).toContain("joined");

    const without = navbar({ project: "" }).wrapper;
    expect(without.find(".workspace-folder").exists()).toBe(false);
    expect(without.get(".workspace-more").classes()).not.toContain("joined");
  });

  it("is the persistent heading's own: the classic page has its buttons in the bar", () => {
    const { wrapper } = navbar({ persistent: false });
    expect(wrapper.find(".workspace-more").exists()).toBe(false);
  });

  it("offers the windows of the session, then the mark, and none of what the cards hold", async () => {
    const { wrapper } = navbar();
    await openMenu(wrapper);
    expect(wrapper.get(".workspace-more").attributes("aria-expanded")).toBe("true");
    expect(toolNames()).toEqual(["console", "history", "todos"]);
    expect(Array.from(menu()!.querySelectorAll("[data-session-tool]")).map((item) => item.textContent!.trim())).toEqual([
      "View in Agent Window", "View in History", "Project Todos",
    ]);
    expect(menu()!.querySelectorAll("[role='menuitemradio']")).toHaveLength(10);
    expect(menu()!.textContent).toContain("Edit mark and title…");
    for (const held of ["copyId", "folder", "terminal"]) expect(menu()!.querySelector(`[data-session-tool="${held}"]`), held).toBeNull();
    // A rule sets the mark apart from the windows.
    const children = Array.from(menu()!.children);
    const lastTool = children.indexOf(menu()!.querySelector("[data-session-tool='todos']")!);
    expect(children[lastTool + 1].getAttribute("role")).toBe("separator");
  });

  it("leaves out the Agent window and the todos where the page has none, but never History", async () => {
    const { wrapper } = navbar({ agentConsoleAvailable: false, todosShortcutAvailable: false });
    await openMenu(wrapper);
    expect(toolNames()).toEqual(["history"]);
  });

  it("opens what was chosen, as the buttons of the classic bar do, and closes", async () => {
    const { wrapper } = navbar();
    for (const [tool, call] of [["console", calls.console], ["history", calls.history], ["todos", calls.todos]] as const) {
      await openMenu(wrapper);
      menu()!.querySelector<HTMLButtonElement>(`[data-session-tool="${tool}"]`)!.click();
      await flushPromises();
      expect(call, tool).toHaveBeenCalledTimes(1);
      expect(menu(), tool).toBeNull();
      expect(wrapper.get(".workspace-more").attributes("aria-expanded"), tool).toBe("false");
    }
  });

  it("closes again on a second press of the button", async () => {
    const { wrapper } = navbar();
    await openMenu(wrapper);
    expect(menu()).not.toBeNull();
    await wrapper.get(".workspace-more").trigger("click");
    await flushPromises();
    expect(menu()).toBeNull();
  });

  it("puts a colour on the page's session with one click, and closes", async () => {
    const { wrapper } = navbar();
    await openMenu(wrapper);
    menu()!.querySelector<HTMLButtonElement>("[aria-label='Green']")!.click();
    await flushPromises();
    expect(edits).toEqual([["claude", "s1", { glyph: "i:circle", color: "green", label: "" }]]);
    expect(menu()).toBeNull();
  });

  it("opens the editor under the button, with the title the page shows, and the menu goes", async () => {
    const { wrapper } = navbar();
    await openMenu(wrapper);
    Array.from(menu()!.querySelectorAll<HTMLButtonElement>("[role='menuitem']")).find((item) => item.textContent!.includes("Edit mark"))!.click();
    await flushPromises();
    expect(menu()).toBeNull();
    const editor = document.body.querySelector<HTMLElement>("[data-testid='session-mark-editor']");
    expect(editor).not.toBeNull();
    expect(editor!.querySelector<HTMLInputElement>("#sme-title")!.value).toBe("Fix the cache");
  });

  it("goes with the page when another page becomes the open one", async () => {
    const { wrapper, context } = navbar();
    await openMenu(wrapper);
    expect(menu()).not.toBeNull();
    context.popupActive.value = false;
    await nextTick();
    expect(menu()).toBeNull();
  });

  describe("a session that cannot carry a mark", () => {
    it("offers the windows alone, with no rule below them, for a page of no Agent session", async () => {
      for (const page of [{ agentSessionId: null }, { agentKind: null }] as Array<Partial<Page>>) {
        const { wrapper } = navbar(page);
        await openMenu(wrapper);
        expect(toolNames(), JSON.stringify(page)).toEqual(["console", "history", "todos"]);
        expect(menu()!.querySelectorAll("[role='menuitemradio']"), JSON.stringify(page)).toHaveLength(0);
        expect(menu()!.querySelector("[role='separator']"), JSON.stringify(page)).toBeNull();
        await wrapper.get(".workspace-more").trigger("click");
        await flushPromises();
      }
    });

    it("gives a session of another Mac no mark while the page does not carry its id", async () => {
      const { wrapper } = navbar({ remote: "Studio" });
      await openMenu(wrapper);
      expect(menu()!.querySelectorAll("[role='menuitemradio']")).toHaveLength(0);
      expect(toolNames()).toEqual(["console", "history", "todos"]);
    });
  });

  it("has the Mac that owns a session of another Mac apply the colour", async () => {
    const { wrapper } = navbar({ remote: "Studio", remoteHostId: "mac2" });
    await openMenu(wrapper);
    menu()!.querySelector<HTMLButtonElement>("[aria-label='Red']")!.click();
    await flushPromises();
    expect(edits).toEqual([["claude", "s1", { glyph: "i:circle", color: "red", label: "" }, "mac2"]]);
  });
});
