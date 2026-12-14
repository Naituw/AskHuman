// The marks of sessions on the popup's list (docs/specs/session-marks.md §6): the chip on the avatar, the label on the tag
// line, and the right-click menu of a session's row, through the real Sidebar.
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import zh from "../../i18n/zh";
import { resetSessionMarksForTest, sessionMarks } from "../../lib/sessionMarkStore";
import type { SessionMark, StoredSessionMark } from "../../lib/sessionMarks";
import type { PopupInboxRequest, RemoteOrigin } from "../../lib/types";
import InboxSidebar from "./InboxSidebar.vue";
import { groupPages } from "./requestPageProjection";

const edits: Array<[string, string, SessionMark | null]> = [];
/** What the store file holds: the rows read it when they start, so what a test seeds must be there to be read. */
let stored: Record<string, StoredSessionMark> = {};
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => undefined) }));
vi.mock("../../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/ipc")>()),
  sessionMarksLoad: vi.fn(async () => stored),
  sessionTitlePinned: vi.fn(async () => false),
  sessionEditMark: vi.fn(async (agent: string, sessionId: string, mark: SessionMark | null) => {
    edits.push([agent, sessionId, mark]);
    return { mark };
  }),
}));

const PROJECT = "/work/app";
const FROM_STUDIO: RemoteOrigin = { kind: "remote", hostId: "mac2", hostName: "Studio", originRequestId: "r1", originProjectKey: PROJECT, displayProject: "App", popupKind: "ask", bodyState: "ready" };

function ask(id: string, sequence: number, patch: Partial<PopupInboxRequest> = {}): PopupInboxRequest {
  return {
    requestId: id, sequence, project: PROJECT, source: "Claude Code", lang: "en", createdAtMs: 1,
    agentKind: "claude", agentSessionId: "s1", agentSessionTitle: null,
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

describe("the popup list with session marks", () => {
  const wrappers: VueWrapper[] = [];
  const roots: HTMLElement[] = [];
  beforeEach(() => {
    edits.length = 0;
    stored = {};
    resetSessionMarksForTest();
  });
  afterEach(() => {
    wrappers.splice(0).forEach((wrapper) => wrapper.unmount());
    roots.splice(0).forEach((root) => root.remove());
    document.body.innerHTML = "";
  });

  function sidebar(requests: PopupInboxRequest[], options: { persistent?: boolean; locale?: "en" | "zh" } = {}) {
    const root = document.body.appendChild(document.createElement("div"));
    roots.push(root);
    root.className = "inbox-root";
    root.dataset.view = "expanded";
    const wrapper = mount(InboxSidebar, {
      attachTo: root,
      props: {
        projects: groupPages(requests, [PROJECT], null, { visited: new Set(), drafts: new Set(), secondary: new Set() }).projects,
        persistent: options.persistent,
        selectedId: null,
        arriving: new Set<string>(),
        flashed: new Set<string>(),
        blocked: false,
        motion: null,
        collapsingGroup: null,
      },
      global: { plugins: [createI18n({ legacy: false, locale: options.locale ?? "en", messages: { en, zh } })] },
    });
    wrappers.push(wrapper);
    return wrapper;
  }
  const mark = (glyph: string, color: SessionMark["color"], label = "", updatedAtMs = 1): StoredSessionMark => ({ glyph, color, label, updatedAtMs });
  function seed(marks: Record<string, StoredSessionMark>) {
    stored = marks;
    sessionMarks.value = marks;
  }
  const row = (w: VueWrapper, id: string) => w.get(`[data-inbox-row="${id}"]`);
  const menu = () => document.querySelector<HTMLElement>(".inbox-row-menu");
  const editor = () => document.querySelector<HTMLElement>("[data-testid='session-mark-editor']");
  function rightClick(target: Element) {
    const event = new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 60, clientY: 80 });
    target.dispatchEvent(event);
    return event;
  }

  describe("the avatar and the label", () => {
    it("puts the chip of a session's mark on the avatar of each of its rows, and none on a session without a mark", () => {
      seed({ "claude:s1": mark("F", "blue", "前端") });
      const w = sidebar([ask("q1", 1), ask("q2", 2, { agentSessionId: "s2" })]);
      expect(row(w, "q1").get(".session-mark-chip").text()).toBe("F\uFE0E");
      expect(row(w, "q1").get(".brand-badge").attributes("style")).toContain("--mk: #1E75D8");
      expect(row(w, "q2").find(".session-mark-chip").exists()).toBe(false);
    });

    it("leaves a session of another Mac unmarked even when the same id is marked here", () => {
      seed({ "claude:s1": mark("F", "blue") });
      const w = sidebar([ask("q1", 1, { origin: FROM_STUDIO })]);
      expect(row(w, "q1").find(".session-mark-chip").exists()).toBe(false);
    });

    it("shows the label with the type tags of a note on the workspace list", () => {
      seed({ "claude:s1": mark("F", "blue", "前端") });
      const w = sidebar([note("n1", 1)], { persistent: true });
      const tags = w.get(".inbox-tags");
      expect(tags.find(".inbox-tag[data-kind='note']").exists()).toBe(true);
      expect(tags.get(".mark-pill").text()).toBe("前端");
    });

    it("gives a labelled question a line for the label alone, and an unlabelled one no extra line", () => {
      seed({ "claude:s1": mark("F", "blue", "前端"), "claude:s2": mark("G", "red") });
      const w = sidebar([ask("q1", 1), ask("q2", 2, { agentSessionId: "s2" }), ask("q3", 3, { agentSessionId: "s3" })], { persistent: true });
      const tags = row(w, "q1").find(".inbox-tags");
      expect(tags.exists()).toBe(true);
      expect(tags.findAll(".inbox-tag")).toHaveLength(0);
      expect(tags.get(".mark-pill").text()).toBe("前端");
      expect(row(w, "q2").find(".inbox-tags").exists()).toBe(false);
      expect(row(w, "q3").find(".inbox-tags").exists()).toBe(false);
    });

    it("follows the store when a mark is added or taken off", async () => {
      const w = sidebar([ask("q1", 1)]);
      await flushPromises();
      expect(row(w, "q1").find(".session-mark-chip").exists()).toBe(false);
      seed({ "claude:s1": mark("F", "blue") });
      await flushPromises();
      expect(row(w, "q1").find(".session-mark-chip").exists()).toBe(true);
      seed({});
      await flushPromises();
      expect(row(w, "q1").find(".session-mark-chip").exists()).toBe(false);
    });
  });

  describe("the right-click menu", () => {
    it("opens on a row of a session, with the colours, the editor and no row actions for a single question", async () => {
      const w = sidebar([ask("q1", 1)]);
      const event = rightClick(row(w, "q1").element);
      await flushPromises();
      expect(event.defaultPrevented).toBe(true);
      expect(menu()!.querySelectorAll("[role='menuitemradio']")).toHaveLength(10);
      expect(Array.from(menu()!.querySelectorAll("[role='menuitem']")).map((item) => item.textContent!.trim())).toEqual(["Edit mark and title…"]);
      expect(menu()!.textContent).not.toContain("Answer later");
    });

    it("puts a plain-dot mark on the session with one click on a colour, and closes", async () => {
      const w = sidebar([ask("q1", 1)]);
      rightClick(row(w, "q1").element);
      await flushPromises();
      menu()!.querySelector<HTMLButtonElement>("[aria-label='Green']")!.click();
      await flushPromises();
      expect(edits).toEqual([["claude", "s1", { glyph: "i:circle", color: "green", label: "" }]]);
      expect(menu()).toBeNull();
      // The row wears it at once, without waiting for the file.
      expect(row(w, "q1").find(".session-mark-chip").exists()).toBe(true);
    });

    it("only changes the colour of a marked session, and offers to take the mark off", async () => {
      seed({ "claude:s1": mark("F", "blue", "前端") });
      const w = sidebar([ask("q1", 1)]);
      rightClick(row(w, "q1").element);
      await flushPromises();
      expect(menu()!.querySelector("[aria-label='Blue']")!.getAttribute("aria-checked")).toBe("true");
      menu()!.querySelector<HTMLButtonElement>("[aria-label='Red']")!.click();
      await flushPromises();
      expect(edits).toEqual([["claude", "s1", { glyph: "F", color: "red", label: "前端" }]]);

      rightClick(row(w, "q1").element);
      await flushPromises();
      Array.from(menu()!.querySelectorAll<HTMLButtonElement>("[role='menuitem']")).find((item) => item.textContent!.includes("Clear mark"))!.click();
      await flushPromises();
      expect(edits.pop()).toEqual(["claude", "s1", null]);
    });

    it("offers the marks other sessions wear, and applies one whole", async () => {
      seed({ "cursor:x": mark("B", "red", "后端", 2), "codex:y": mark("i:bug", "violet", "", 1) });
      const w = sidebar([ask("q1", 1)]);
      rightClick(row(w, "q1").element);
      await flushPromises();
      const common = Array.from(menu()!.querySelectorAll<HTMLButtonElement>("[role='menuitem'][data-mark-item]")).filter((item) => !item.textContent!.includes("Edit"));
      // The label, or the colour's name where there is none, and the colour's name on the right.
      expect(common.map((item) => item.textContent!.replace(/[\uFE0E\s]+/g, ""))).toEqual(["B后端Red", "VioletViolet"]);
      common[0].click();
      await flushPromises();
      expect(edits).toEqual([["claude", "s1", { glyph: "B", color: "red", label: "后端" }]]);
    });

    it("opens the editor where the menu was, and the menu goes", async () => {
      const w = sidebar([ask("q1", 1, { agentSessionTitle: "Fix the cache" })]);
      rightClick(row(w, "q1").element);
      await flushPromises();
      Array.from(menu()!.querySelectorAll<HTMLButtonElement>("[role='menuitem']")).find((item) => item.textContent!.includes("Edit mark"))!.click();
      await flushPromises();
      expect(menu()).toBeNull();
      expect(editor()).not.toBeNull();
      expect(editor()!.style.left).toBe("60px");
      expect(editor()!.style.top).toBe("80px");
    });

    it("keeps the row actions of a folded group after the items of the mark", async () => {
      const w = sidebar([note("n1", 1), note("n2", 2)]);
      rightClick(row(w, "n1").element);
      await flushPromises();
      const all = Array.from(menu()!.querySelectorAll<HTMLElement>("[role='menuitem'], [role='menuitemradio']")).map((item) => item.textContent!.trim());
      expect(all.indexOf("Edit mark and title…")).toBeGreaterThan(-1);
      expect(all.indexOf("Answer later")).toBeGreaterThan(all.indexOf("Edit mark and title…"));
      expect(menu()!.querySelector("[role='separator'].irm-separator")).not.toBeNull();
    });

    it("is left to the browser on a row without a session, and on a session of another Mac", async () => {
      const w = sidebar([
        ask("q1", 1, { agentSessionId: null }),
        ask("q2", 2, { agentSessionId: "s2", origin: FROM_STUDIO }),
        ask("q3", 3, { agentSessionId: "s3", agentKind: null, source: "AskHuman CLI" }),
      ]);
      for (const id of ["q1", "q2", "q3"]) {
        const event = rightClick(row(w, id).element);
        await flushPromises();
        expect(event.defaultPrevented, id).toBe(false);
        expect(menu(), id).toBeNull();
      }
    });
  });
});
