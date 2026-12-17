// The buttons at the end of the persistent page's heading (docs/specs/persistent-popup-inbox.md): History on the page's
// session and Todos on its project, one click each. Where the strip is too narrow for them they fold into a "more"
// button (a container query in workspace.css), whose menu holds the same entries. The Agent window, the mark and what the
// session card and the project card already hold (the id, the folder, the terminal) are not offered here.
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { nextTick, ref } from "vue";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import { resetSessionMarksForTest } from "../../lib/sessionMarkStore";

vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => undefined) }));
vi.mock("../../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/ipc")>()),
  popupSetSessionTitle: vi.fn(async () => undefined),
  popupAgentInfo: vi.fn(async () => null),
  sessionTitleTimeline: vi.fn(async () => []),
  sessionMarksLoad: vi.fn(async () => ({})),
  sessionMarksRemoteLoad: vi.fn(async () => ({})),
  sessionTitlePinned: vi.fn(async () => false),
  sessionEditMark: vi.fn(async () => ({ mark: null })),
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

describe("the History and Todos buttons of the persistent page", () => {
  const wrappers: VueWrapper[] = [];
  const calls = { console: vi.fn(), history: vi.fn(), todos: vi.fn(async () => undefined) };
  beforeEach(() => {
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
  const toolNames = (root: ParentNode) => Array.from(root.querySelectorAll<HTMLElement>("[data-session-tool]")).map((item) => item.dataset.sessionTool);
  async function openMenu(wrapper: VueWrapper) {
    await wrapper.get(".workspace-more").trigger("click");
    await flushPromises();
  }

  it("has a History and a Todos button, named as the menus name them, after the project chip", () => {
    const { wrapper } = navbar();
    const heading = wrapper.get(".workspace-heading");
    const group = heading.get(".heading-tools");
    expect(toolNames(group.element)).toEqual(["history", "todos"]);
    expect(group.findAll("button").map((button) => button.attributes("aria-label"))).toEqual(["View in History", "Project Todos"]);
    expect(group.findAll("button").map((button) => button.attributes("title"))).toEqual(["View in History", "Project Todos"]);
    // After the chip and before the "more" button the narrow strip falls back to.
    const children = Array.from(heading.element.children);
    expect(children.indexOf(group.element)).toBeGreaterThan(children.findIndex((child) => child.contains(heading.get(".workspace-folder").element)));
    expect(group.element.nextElementSibling).toBe(heading.get(".workspace-more").element);
    expect(heading.element.lastElementChild).toBe(heading.get(".workspace-more").element);
  });

  it("closes up on the project chip, and stands at the right edge where there is no chip", () => {
    const withProject = navbar().wrapper;
    expect(withProject.get(".heading-tools").classes()).toContain("joined");
    expect(withProject.get(".workspace-more").classes()).toContain("joined");

    const without = navbar({ project: "" }).wrapper;
    expect(without.find(".workspace-folder").exists()).toBe(false);
    expect(without.get(".heading-tools").classes()).not.toContain("joined");
    expect(without.get(".workspace-more").classes()).not.toContain("joined");
  });

  it("is the persistent heading's own: the classic page has its buttons in the bar", () => {
    const { wrapper } = navbar({ persistent: false });
    expect(wrapper.find(".heading-tools").exists()).toBe(false);
    expect(wrapper.find(".workspace-more").exists()).toBe(false);
  });

  it("opens the History window on the session and the Todos window on the project, as the classic bar does", async () => {
    const { wrapper } = navbar();
    await wrapper.get('.heading-tool[data-session-tool="history"]').trigger("click");
    expect(calls.history).toHaveBeenCalledTimes(1);
    expect(calls.todos).not.toHaveBeenCalled();
    await wrapper.get('.heading-tool[data-session-tool="todos"]').trigger("click");
    expect(calls.todos).toHaveBeenCalledTimes(1);
    expect(calls.history).toHaveBeenCalledTimes(1);
  });

  it("leaves out Todos where the page has no project to open them on, but never History", () => {
    const { wrapper } = navbar({ todosShortcutAvailable: false });
    expect(toolNames(wrapper.get(".heading-tools").element)).toEqual(["history"]);
    const remote = navbar({ remote: "Studio", remoteHostId: "mac2", todosShortcutAvailable: false }).wrapper;
    expect(toolNames(remote.get(".heading-tools").element)).toEqual(["history"]);
  });

  it("toggles inline session history and highlights the pure icon button when sessionHistory is provided", async () => {
    const open = ref(false);
    const toggle = vi.fn(async () => {
      open.value = !open.value;
      return open.value ? "opened" : "closed";
    });
    const context = {
      request: ref(null),
      isRemote: ref(false),
      remoteHostName: ref(null),
      remoteHostId: ref(null),
      agentKind: ref("claude"),
      agentLabel: ref("Claude Code"),
      agentSessionId: ref("s1"),
      agentSessionTitle: ref("Fix the cache"),
      projectName: ref("app"),
      projectPath: ref("/work/app"),
      popupRequestId: ref("req-1"),
      popupActive: ref(true),
      agentConsoleAvailable: ref(true),
      todosShortcutAvailable: ref(true),
      openAgentConsoleWindow: calls.console,
      openHistoryWindow: calls.history,
      onTodosShortcut: calls.todos,
      sessionHistory: { open, toggle },
    };
    const wrapper = mount(PopupNavbar, {
      attachTo: document.body,
      props: { grouped: false },
      global: {
        plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })],
        provide: { [PopupCtxKey as symbol]: context as unknown as PopupContext, [workspaceKey as symbol]: ref(true) },
        stubs: { transition: false },
      },
    });
    wrappers.push(wrapper);

    const btn = wrapper.get('.heading-tool[data-session-tool="history"]');
    // Pure icon without numeric count badge.
    expect(btn.text().trim()).toBe("");
    expect(btn.classes()).not.toContain("active");
    expect(btn.attributes("aria-pressed")).toBe("false");
    expect(btn.attributes("title")).toBe("Show Session History");

    await btn.trigger("click");
    await nextTick();
    expect(toggle).toHaveBeenCalledTimes(1);
    expect(calls.history).not.toHaveBeenCalled();
    expect(btn.classes()).toContain("active");
    expect(btn.attributes("aria-pressed")).toBe("true");
    expect(btn.attributes("title")).toBe("Hide Session History");
  });

  describe("where the strip is too narrow for them", () => {
    it("folds them into a button named More, whose menu holds the same entries", async () => {
      const { wrapper } = navbar();
      const button = wrapper.get(".workspace-more");
      expect(button.attributes("aria-label")).toBe("More");
      expect(button.attributes("aria-haspopup")).toBe("menu");
      expect(button.attributes("aria-expanded")).toBe("false");
      await openMenu(wrapper);
      expect(button.attributes("aria-expanded")).toBe("true");
      expect(toolNames(menu()!)).toEqual(["history", "todos"]);
      expect(Array.from(menu()!.querySelectorAll("[data-session-tool]")).map((item) => item.textContent!.trim())).toEqual([
        "View in History", "Project Todos",
      ]);
    });

    it("offers nothing of the Agent window, the mark or what the cards hold", async () => {
      const { wrapper } = navbar();
      await openMenu(wrapper);
      for (const other of ["console", "copyId", "folder", "terminal"]) expect(menu()!.querySelector(`[data-session-tool="${other}"]`), other).toBeNull();
      expect(menu()!.querySelectorAll("[role='menuitemradio']")).toHaveLength(0);
      expect(menu()!.querySelector("[role='separator']")).toBeNull();
    });

    it("opens what was chosen and closes", async () => {
      const { wrapper } = navbar();
      for (const [tool, call] of [["history", calls.history], ["todos", calls.todos]] as const) {
        await openMenu(wrapper);
        menu()!.querySelector<HTMLButtonElement>(`[data-session-tool="${tool}"]`)!.click();
        await flushPromises();
        expect(call, tool).toHaveBeenCalledTimes(1);
        expect(menu(), tool).toBeNull();
        expect(wrapper.get(".workspace-more").attributes("aria-expanded"), tool).toBe("false");
      }
    });

    it("holds History alone for a page that has no project", async () => {
      const { wrapper } = navbar({ todosShortcutAvailable: false });
      await openMenu(wrapper);
      expect(toolNames(menu()!)).toEqual(["history"]);
    });

    it("closes again on a second press of the button", async () => {
      const { wrapper } = navbar();
      await openMenu(wrapper);
      expect(menu()).not.toBeNull();
      await wrapper.get(".workspace-more").trigger("click");
      await flushPromises();
      expect(menu()).toBeNull();
    });

    it("goes with the page when another page becomes the open one", async () => {
      const { wrapper, context } = navbar();
      await openMenu(wrapper);
      expect(menu()).not.toBeNull();
      context.popupActive.value = false;
      await nextTick();
      expect(menu()).toBeNull();
    });
  });
});

// How that end of the heading looks (D148): the project chip and the buttons are one grey with no fill at rest, like the
// session chip beside them, and take a fill only under the pointer. These read the rules in workspace.css, as the other
// tests of that sheet do, because jsdom neither tracks :hover nor ranks competing rules.
describe("the look of the right end of the heading", () => {
  const css = { workspace: "" };
  beforeAll(async () => {
    // Vitest hands CSS imports an empty string, so the source is read from disk.
    const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
    css.workspace = readFileSync("src/views/popup/workspace.css", "utf8");
  });
  const rule = (selector: string) => {
    const start = css.workspace.indexOf(`${selector} {`);
    expect(start, `${selector} is in the stylesheet`).toBeGreaterThanOrEqual(0);
    return css.workspace.slice(start, css.workspace.indexOf("}", start));
  };

  it("has no fill of its own at rest: the chip takes the transparent one every heading button has, and the icons keep its grey", () => {
    expect(rule(".workspace-heading .workspace-folder")).not.toMatch(/background|border-radius/);
    expect(rule(".workspace-heading :is(.heading-tools, .workspace-more).joined")).not.toMatch(/background|border-radius/);
    // The folder is no longer drawn in the accent colour: it inherits the chip's text colour like the other two icons.
    expect(css.workspace).not.toMatch(/\.workspace-folder svg\s*\{[^}]*--accent/);
  });

  it("draws no rule between the buttons", () => {
    expect(css.workspace).not.toMatch(/\.(?:heading-tool|workspace-more)[^{]*::(?:before|after)/);
  });

  it("fills the chip or a button only under the pointer, or while the card or menu it opens is shown", () => {
    const fill = rule('.workspace-heading :is(.workspace-folder, .heading-tool, .workspace-more):is(:hover, [aria-expanded="true"])');
    expect(fill).toContain("background:color-mix(in srgb,var(--text-primary) 11%,transparent)");
    expect(fill).toContain("color:var(--text-primary)");
  });
});
