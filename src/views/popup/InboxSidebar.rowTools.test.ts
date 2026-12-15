// The general actions at the head of a row's right-click menu in the persistent window (docs/specs/persistent-popup-inbox.md):
// the windows that show the session, then its project's folder and terminal and its id, ahead of the menu of its mark.
// The classic merged window keeps the menu it had.
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import { resetSessionMarksForTest } from "../../lib/sessionMarkStore";
import type { PopupInboxRequest, RemoteOrigin } from "../../lib/types";
import InboxSidebar from "./InboxSidebar.vue";
import { groupPages } from "./requestPageProjection";

vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => undefined) }));
vi.mock("../../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/ipc")>()),
  sessionMarksLoad: vi.fn(async () => ({})),
  sessionMarksRemoteLoad: vi.fn(async () => ({})),
  sessionTitlePinned: vi.fn(async () => false),
}));
// The reveal label names the platform's file manager, and the test machine is whichever it is.
vi.mock("../../lib/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/platform")>()),
  desktopPlatform: "mac",
}));

const PROJECT = "/work/app";
const FROM_STUDIO: RemoteOrigin = { kind: "remote", hostId: "mac2", hostName: "Studio", originRequestId: "r1", originProjectKey: PROJECT, displayProject: "App", popupKind: "ask", bodyState: "ready" };

function ask(id: string, sequence: number, patch: Partial<PopupInboxRequest> = {}): PopupInboxRequest {
  return {
    requestId: id, sequence, project: PROJECT, source: "Claude Code", lang: "en", createdAtMs: 1,
    agentKind: "claude", agentSessionId: "s1", agentConsoleSessionId: "console-1", agentSessionTitle: null,
    interaction: { type: "ask", request: {
      id, isMarkdown: true, async: false, replyMode: "interject", selectOnly: true, single: true, outputFormat: "json",
      message: { text: "", files: [] }, questions: [{ message: `Question ${id}`, predefinedOptions: [] }],
    } },
    ...patch,
  };
}
function note(id: string, sequence: number, patch: Partial<PopupInboxRequest> = {}): PopupInboxRequest {
  const base = ask(id, sequence, patch);
  if (base.interaction.type !== "ask") throw new Error("Expected an ask interaction");
  return { ...base, interaction: { type: "ask", request: { ...base.interaction.request, async: true, message: { text: `Note ${id}`, files: [] }, questions: [{ message: "", predefinedOptions: [{ text: "Received", recommended: false }] }] } } };
}

describe("the right-click menu of a row's general actions", () => {
  const wrappers: VueWrapper[] = [];
  const roots: HTMLElement[] = [];
  beforeEach(() => resetSessionMarksForTest());
  afterEach(() => {
    wrappers.splice(0).forEach((wrapper) => wrapper.unmount());
    roots.splice(0).forEach((root) => root.remove());
    document.body.innerHTML = "";
  });

  function sidebar(requests: PopupInboxRequest[], persistent = true) {
    const root = document.body.appendChild(document.createElement("div"));
    roots.push(root);
    root.className = "inbox-root";
    root.dataset.view = "expanded";
    const wrapper = mount(InboxSidebar, {
      attachTo: root,
      props: {
        projects: groupPages(requests, [PROJECT], null, { visited: new Set(), drafts: new Set(), secondary: new Set() }).projects,
        persistent,
        selectedId: null,
        arriving: new Set<string>(),
        flashed: new Set<string>(),
        blocked: false,
        motion: null,
        collapsingGroup: null,
      },
      global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] },
    });
    wrappers.push(wrapper);
    return wrapper;
  }
  const row = (w: VueWrapper, id: string) => w.get(`[data-inbox-row="${id}"]`);
  const menu = () => document.querySelector<HTMLElement>(".inbox-row-menu");
  const tools = () => Array.from(menu()!.querySelectorAll<HTMLButtonElement>("[data-session-tool]"));
  const toolNames = () => tools().map((item) => item.dataset.sessionTool);
  async function rightClick(w: VueWrapper, id: string) {
    row(w, id).element.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 60, clientY: 80 }));
    await flushPromises();
  }
  /** The entry `back` places from the end of a list (1 is the last). */
  const fromEnd = <T>(list: T[], back = 1): T => list[list.length - back]!;
  /** What the menu holds, in order: its items by their words, and the rules between them. */
  const outline = () => Array.from(menu()!.children).map((child) => (child.getAttribute("role") === "separator" ? "---" : child.textContent!.trim())).filter((entry) => entry !== "");

  it("begins with the windows, the project and the id, and leaves the mark of the session below them", async () => {
    const w = sidebar([ask("q1", 1)]);
    await rightClick(w, "q1");
    expect(toolNames()).toEqual(["console", "history", "todos", "folder", "terminal", "copyId"]);
    expect(tools().map((item) => item.textContent!.trim())).toEqual([
      "View in Agent Window", "View in History", "Project Todos", "Show Project in Finder", "Open Project in Terminal", "Copy Session ID",
    ]);
    // Two groups and the mark: a rule between each, and the colours come after the last of the tools.
    const entries = outline();
    expect(entries.filter((entry) => entry === "---")).toHaveLength(3);
    const lastTool = Array.from(menu()!.children).indexOf(fromEnd(tools()));
    expect(Array.from(menu()!.children).slice(lastTool + 1).some((child) => child.getAttribute("role") === "separator")).toBe(true);
    expect(menu()!.querySelectorAll("[role='menuitemradio']")).toHaveLength(10);
    expect(Array.from(menu()!.querySelectorAll("[role='menuitem']:not([data-session-tool])")).map((item) => item.textContent!.trim())).toEqual(["Edit mark and title…"]);
  });

  it("tells which request and which action was chosen, and the menu goes", async () => {
    const w = sidebar([ask("q1", 1)]);
    for (const tool of ["console", "history", "todos", "folder", "terminal", "copyId"]) {
      await rightClick(w, "q1");
      menu()!.querySelector<HTMLButtonElement>(`[data-session-tool="${tool}"]`)!.click();
      await flushPromises();
      expect(menu(), tool).toBeNull();
    }
    expect(w.emitted("rowTool")).toEqual(["console", "history", "todos", "folder", "terminal", "copyId"].map((tool) => [tool, "q1"]));
  });

  it("answers for the row's own request, not for the one that is open", async () => {
    const w = sidebar([ask("q1", 1), ask("q2", 2, { agentSessionId: "s2", agentConsoleSessionId: "console-2" })]);
    await rightClick(w, "q2");
    menu()!.querySelector<HTMLButtonElement>("[data-session-tool='history']")!.click();
    await flushPromises();
    expect(w.emitted("rowTool")).toEqual([["history", "q2"]]);
  });

  it("leaves out what the request cannot do: the Agent window of an unmatched session and the id of none", async () => {
    const w = sidebar([ask("q1", 1, { agentConsoleSessionId: null, agentSessionId: null, agentKind: null, source: "AskHuman CLI" })]);
    await rightClick(w, "q1");
    expect(toolNames()).toEqual(["history", "todos", "folder", "terminal"]);
    // It still says why it has no mark to set, below the tools and set apart from them.
    expect(menu()!.querySelector<HTMLButtonElement>("[data-testid='mark-unavailable']")!.disabled).toBe(true);
    const entries = outline();
    expect(fromEnd(entries, 2)).toBe("---");
    expect(fromEnd(entries)).toBe("This request belongs to no Agent session, so it cannot carry a mark");
  });

  it("offers a session of another Mac its Agent window and id, and leaves its project to that Mac", async () => {
    const w = sidebar([ask("q2", 2, { agentSessionId: "s2", agentConsoleSessionId: null, origin: FROM_STUDIO })]);
    await rightClick(w, "q2");
    expect(toolNames()).toEqual(["console", "history", "copyId"]);
    expect(menu()!.querySelectorAll("[role='menuitemradio']")).toHaveLength(10);
  });

  it("keeps the actions of a folded group after the tools and the mark", async () => {
    const w = sidebar([note("n1", 1), note("n2", 2)]);
    await rightClick(w, "n1");
    expect(toolNames()).toEqual(["console", "history", "todos", "folder", "terminal", "copyId"]);
    const all = Array.from(menu()!.querySelectorAll<HTMLElement>("[role='menuitem'], [role='menuitemradio']")).map((item) => item.textContent!.trim());
    expect(all.indexOf("Edit mark and title…")).toBeGreaterThan(all.indexOf("Copy Session ID"));
    expect(fromEnd(all)).toBe("All received");
  });

  it("leaves the classic merged window's menu as it was", async () => {
    const w = sidebar([ask("q1", 1)], false);
    await rightClick(w, "q1");
    expect(menu()).not.toBeNull();
    expect(tools()).toHaveLength(0);
    expect(menu()!.querySelectorAll("[role='menuitemradio']")).toHaveLength(10);
    // No rule above the colours either, where there is nothing above them.
    expect(menu()!.firstElementChild!.getAttribute("role")).not.toBe("separator");
  });
});
