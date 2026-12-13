// A session's notes in the inbox's list (docs/specs/agent-note-groups.md H3, H13, E7), through the real inbox with the real
// forms and nothing but the native window mocked: one row for the notes, opened as one page, set aside and cleared together.
import { mount, flushPromises, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { PopupInboxRequest, PopupInit } from "../../lib/types";
const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  events: new Map<string, (event: { payload: unknown }) => void>(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, convertFileSrc: (path: string) => path }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async (name: string, handler: (event: { payload: unknown }) => void) => {
  mocks.events.set(name, handler);
  return () => mocks.events.delete(name);
} }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setAlwaysOnTop: vi.fn(), setFocus: vi.fn() }) }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn() }));
import PopupInboxView from "../PopupInboxView.vue";
import { noteContent, noteHeads, noteRoot } from "./noteVisit.testkit";

if (typeof globalThis.CSS === "undefined") {
  (globalThis as unknown as { CSS: { escape: (s: string) => string } }).CSS = {
    escape: (s: string) => s.replace(/[^a-zA-Z0-9_-]/g, (c) => `\\${c}`),
  };
}

const ACK_OPTION = "Wire label";
const PROJECT = "/project";

function note(id: string, session = "s1", sequence = Number(id.slice(1)) || 9): PopupInboxRequest {
  return {
    requestId: id, sequence, project: PROJECT, source: "Codex", lang: "en", createdAtMs: 1,
    agentKind: "codex", agentSessionId: session,
    interaction: { type: "ask", request: {
      id, isMarkdown: true, async: true, replyMode: "interject", selectOnly: true, single: true, outputFormat: "json",
      annotatable: false, message: { text: `Note ${id}`, files: [] },
      questions: [{ message: "", predefinedOptions: [{ text: ACK_OPTION, recommended: false }] }],
    } },
  };
}
function question(id: string, sequence: number): PopupInboxRequest {
  return {
    requestId: id, sequence, project: PROJECT, source: "Codex", lang: "en", createdAtMs: 1, agentKind: "codex", agentSessionId: "separate-question",
    interaction: { type: "ask", request: {
      id, isMarkdown: true, selectOnly: false, single: false, outputFormat: "text",
      message: { text: `Context ${id}`, files: [] }, questions: [{ message: `Question ${id}`, predefinedOptions: [] }],
    } },
  };
}

describe("a session's notes in the inbox list", () => {
  const wrappers: VueWrapper[] = [];
  let items: PopupInboxRequest[];
  let initGate: Map<string, Promise<void>>;

  beforeEach(() => {
    vi.clearAllMocks();
    mocks.events.clear();
    items = [question("q1", 0), note("n1"), note("n2"), note("n3")];
    initGate = new Map();
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.stubGlobal("requestAnimationFrame", (f: FrameRequestCallback) => { queueMicrotask(() => f(0)); return 1; });
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    vi.stubGlobal("matchMedia", () => ({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    vi.stubGlobal("IntersectionObserver", class {
      observe() {}
      unobserve() {}
      disconnect() {}
      takeRecords() { return []; }
    });
    Element.prototype.scrollIntoView = function scrollIntoView() {};
    mocks.invoke.mockImplementation(async (command: string, args?: { requestId?: string; collapsed?: unknown }) => {
      switch (command) {
        case "popup_inbox_init": return { recovered: false, presented: true, requests: items, focusedRequestId: items[0].requestId };
        case "popup_inbox_layout": return { revision: 1, sidebarWidth: 240, sidebarPreferred: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0,
          frame: { width: 806, height: 620 }, collapsed: !!args?.collapsed };
        case "popup_init": {
          await initGate.get(args?.requestId ?? "");
          return { theme: "light", alwaysOnTop: false, sourceName: "Codex", project: PROJECT, projectName: "project",
            language: "en", warm: true, popupSubmitKey: "cmdEnter",
            interaction: items.find(item => item.requestId === args?.requestId)!.interaction } satisfies Partial<PopupInit>;
        }
        case "popup_agent_resolved": return {};
        case "popup_update_state": return { available: false, pending: false };
        case "speech_available": return false;
        case "todos_list": return [];
        default: return false;
      }
    });
  });

  afterEach(() => {
    wrappers.splice(0).forEach(w => { try { w.unmount(); } catch { /* already unmounted */ } });
    document.body.innerHTML = "";
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  async function mountInbox() {
    const w = mount(PopupInboxView, { attachTo: document.body,
      global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] } });
    wrappers.push(w);
    await flushPromises();
    vi.setSystemTime(Date.now() + 1000);
    await flushPromises();
    return w;
  }
  async function settle() {
    await flushPromises();
  }

  it.each([true, false])("shows a pending installation in just one location (workspace: %s)", async persistent => {
    const invoke = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation(async (command: string, args: unknown) => {
      if (command === "popup_inbox_init") return { ...await invoke(command, args), persistent };
      if (command === "popup_update_state") return { available: false, pending: true };
      return invoke(command, args);
    });
    const w = await mountInbox();
    expect(w.find(".update-pending-banner").exists()).toBe(!persistent);
    expect(w.find('.workspace-bottom [data-kind="pending"]').exists()).toBe(persistent);
    if (!persistent) return;
    expect(w.find(".hn-go").exists()).toBe(false);
    mocks.events.get("popup-host-outdated")!({ payload: true });
    await settle();
    expect(w.findAll(".host-notice")).toHaveLength(1);
    expect(w.find(".workspace-bottom .hn-go").exists()).toBe(true);
    mocks.events.get("popup-host-outdated")!({ payload: false });
    mocks.events.get("update-state")!({ payload: { available: false, pending: false } });
    await settle();
    expect(w.find(".host-notice, .update-pending-banner").exists()).toBe(false);
  });

  const calls = (command: string) => mocks.invoke.mock.calls.filter(([name]) => name === command).map(([, args]) => args);
  const rows = () => Array.from(document.querySelectorAll<HTMLElement>("[data-inbox-row]")).map(row => row.dataset.inboxRow);
  const row = (id: string) => document.querySelector<HTMLElement>(`[data-inbox-row="${id}"]`)!;
  const entry = (id: string) => row(id).closest<HTMLElement>(".inbox-entry")!;
  const flag = (id: string, kind: "ack" | "archive") => entry(id).querySelector<HTMLButtonElement>(`.flag-${kind}`);
  const shown = () => Array.from(document.querySelectorAll<HTMLElement>("[data-inbox-request]")).find(el => el.style.display !== "none");
  const cards = () => {
    const visit = shown();
    return visit ? noteHeads(noteContent(visit)).map(head => head.dataset.noteMember) : [];
  };
  const memberRoot = (id: string, selector: string) =>
    noteRoot(noteContent(shown()!), id, selector);
  const click = async (el: Element | null) => { (el as HTMLElement).click(); await settle(); };
  /** Opens a card's reply field the way a press on its row does, then types into it. */
  async function type(id: string, text: string) {
    const reply = memberRoot(id, ".question-pane")!;
    if (reply.dataset.replyState !== "typing") {
      reply.querySelector<HTMLElement>("[data-reply-primary]")!.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true, button: 0 }));
      await flushPromises();
    }
    const area = reply.querySelector<HTMLTextAreaElement>("textarea")!;
    area.focus();
    area.value = text;
    area.dispatchEvent(new Event("input", { bubbles: true }));
    await flushPromises();
  }
  const received = () => calls("submit_popup").map(args => ({ id: (args as { requestId: string }).requestId, picked: (args as { submission: { answers: { selectedOptions: string[] }[] } }).submission.answers[0].selectedOptions }));

  describe("the list", () => {
    it("shows the session's notes as one row next to the rows that are not notes, standing where the oldest note stands", async () => {
      await mountInbox();
      expect(rows()).toEqual(["q1", "n1"]);
      expect(entry("n1").dataset.noteGroup).toBe("3");
      expect(row("n1").querySelector(".inbox-kind")!.textContent).toBe("Notes ×3");
      expect(document.querySelector(".inbox-group h2 span")!.textContent).toBe("2");
      expect(document.querySelector(".inbox-count")!.textContent).toBe("1");
      expect(document.querySelector(".inbox-note-count")!.textContent).toContain("Notes 1");
    });

    it("keeps a session's notes apart from another session's", async () => {
      items = [question("q1", 0), note("n1"), note("n2"), note("o1", "s2", 5), note("o2", "s2", 6)];
      await mountInbox();
      expect(rows()).toEqual(["q1", "n1", "o1"]);
      expect(entry("n1").dataset.noteGroup).toBe("2");
      expect(entry("o1").dataset.noteGroup).toBe("2");
    });
  });

  describe("a note that arrives", () => {
    it("joins its session's row: the number grows, and the row is unread again until the page is opened", async () => {
      items = [question("q1", 0), note("n1"), note("n2")];
      await mountInbox();
      await click(row("n1"));
      await click(row("q1"));
      expect(row("n1").classList.contains("unread")).toBe(false);
      const late = note("n3");
      items.push(late);
      mocks.events.get("popup-inbox-show")!({ payload: late });
      await settle();
      expect(rows()).toEqual(["q1", "n1"]);
      expect(row("n1").querySelector(".inbox-kind")!.textContent).toBe("Notes ×3");
      expect(row("n1").classList.contains("unread")).toBe(true);
      await click(row("n1"));
      expect(cards()).toEqual(["n1", "n2", "n3"]);
      expect(row("n1").classList.contains("unread")).toBe(false);
    });

    it("makes a row of two notes that were two rows", async () => {
      items = [question("q1", 0), note("n1")];
      await mountInbox();
      expect(rows()).toEqual(["q1", "n1"]);
      expect(entry("n1").dataset.noteGroup).toBeUndefined();
      const second = note("n2");
      items.push(second);
      mocks.events.get("popup-inbox-show")!({ payload: second });
      await settle();
      expect(rows()).toEqual(["q1", "n1"]);
      expect(entry("n1").dataset.noteGroup).toBe("2");
    });
  });

  describe("opening a row (E7)", () => {
    it("opens one page with every note's card, and counts every note as seen", async () => {
      await mountInbox();
      expect(cards()).toEqual([]);
      expect(row("n1").classList.contains("unread")).toBe(true);
      await click(row("n1"));
      expect(cards()).toEqual(["n1", "n2", "n3"]);
      expect(row("n1").classList.contains("selected")).toBe(true);
      expect(row("n1").classList.contains("unread")).toBe(false);
      expect(row("q1").classList.contains("selected")).toBe(false);
      for (const id of ["n1", "n2", "n3"]) expect(memberRoot(id, "[data-annotation-root]")?.textContent).toContain(`Note ${id}`);
    });

    it("activates every note once, each for its own reply mode, the oldest last so that it is the daemon's current request", async () => {
      await mountInbox();
      mocks.invoke.mockClear();
      await click(row("n1"));
      expect(calls("popup_inbox_activate").map(args => args.requestId)).toEqual(["n2", "n3", "n1"]);
    });

    it("names the page on the oldest note's activation (H17), and a single request is activated alone", async () => {
      await mountInbox();
      mocks.invoke.mockClear();
      await click(row("n1"));
      expect(calls("popup_inbox_activate")).toEqual([{ requestId: "n2" }, { requestId: "n3" }, { requestId: "n1", page: ["n1", "n2", "n3"] }]);
      mocks.invoke.mockClear();
      await click(row("q1"));
      expect(calls("popup_inbox_activate")).toEqual([{ requestId: "q1" }]);
    });

    it("opens the page by any of its notes' ids: a request that is a member is shown as its page", async () => {
      await mountInbox();
      await click(row("n1"));
      await click(row("q1"));
      expect(cards()).toEqual([]);
      mocks.events.get("popup-inbox-focus")!({ payload: "n3" });
      await settle();
      expect(cards()).toEqual(["n1", "n2", "n3"]);
      expect(row("n1").classList.contains("selected")).toBe(true);
    });

    it("waits for every note's form before showing the page, so no card appears after it", async () => {
      let release!: () => void;
      initGate.set("n3", new Promise<void>(resolve => { release = resolve; }));
      await mountInbox();
      await click(row("n1"));
      // n3's form has not answered: the page has not opened, and q1 is still the open request.
      expect(row("q1").classList.contains("selected")).toBe(true);
      expect(row("n1").classList.contains("selected")).toBe(false);
      release();
      await settle();
      expect(row("n1").classList.contains("selected")).toBe(true);
      expect(cards()).toEqual(["n1", "n2", "n3"]);
      for (const id of ["n1", "n2", "n3"]) {
        expect(memberRoot(id, ".note-message"), id).not.toBeNull();
        expect(memberRoot(id, ".question-pane"), id).not.toBeNull();
      }
    });

    it("shows the page with the cards that are ready when a note's form does not answer, and the note joins when it does", async () => {
      let release!: () => void;
      initGate.set("n3", new Promise<void>(resolve => { release = resolve; }));
      const timers = vi.spyOn(globalThis, "setTimeout");
      await mountInbox();
      await click(row("n1"));
      expect(row("n1").classList.contains("selected")).toBe(false);
      // The deadline of the wait: the one timer of that length that is pending.
      const deadline = timers.mock.calls.find(([, delay]) => delay === 3000);
      expect(deadline).toBeDefined();
      (deadline![0] as () => void)();
      await settle();
      expect(row("n1").classList.contains("selected")).toBe(true);
      // A card that cannot be shown yet is not drawn as an empty one.
      expect(cards()).toEqual(["n1", "n2"]);
      expect(memberRoot("n3", ".note-message")).toBeNull();
      expect(memberRoot("n3", ".question-pane")).toBeNull();
      release();
      await settle();
      expect(cards()).toEqual(["n1", "n2", "n3"]);
      expect(memberRoot("n3", ".note-message")).not.toBeNull();
      expect(memberRoot("n3", ".question-pane")).not.toBeNull();
    });

    it("lets a note that has ended since leave the group instead of failing the opening", async () => {
      mocks.invoke.mockImplementation(async (command: string, args?: { requestId?: string; collapsed?: unknown }) => {
        if (command === "popup_inbox_activate" && args?.requestId === "n2") throw new Error("request is no longer pending");
        switch (command) {
          case "popup_inbox_init": return { recovered: false, presented: true, requests: items, focusedRequestId: "q1" };
          case "popup_inbox_layout": return { revision: 1, sidebarWidth: 240, sidebarPreferred: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0, frame: { width: 806, height: 620 } };
          case "popup_init": return { theme: "light", alwaysOnTop: false, sourceName: "Codex", project: PROJECT, projectName: "project", language: "en", warm: true,
            popupSubmitKey: "cmdEnter", interaction: items.find(item => item.requestId === args?.requestId)!.interaction } satisfies Partial<PopupInit>;
          case "popup_agent_resolved": return {};
          case "popup_update_state": return { available: false, pending: false };
          case "todos_list": return [];
          default: return false;
        }
      });
      await mountInbox();
      mocks.invoke.mockClear();
      await click(row("n1"));
      expect(cards()).toEqual(["n1", "n3"]);
      expect(entry("n1").dataset.noteGroup).toBe("2");
      expect(document.querySelector(".inbox-error")).toBeNull();
      // The page that is named to the host is the page that is shown.
      const activations = calls("popup_inbox_activate");
      expect(activations[activations.length - 1]).toEqual({ requestId: "n1", page: ["n1", "n3"] });
    });
  });

  describe("answer later (H13)", () => {
    beforeEach(() => { items = [note("n1"), note("n2"), note("n3")]; });
    const footerLater = () => document.querySelector<HTMLButtonElement>('[data-inbox-request="n1"] .btn-later')!;

    it("sets the whole group aside from the row, and brings it back from the row", async () => {
      items = [question("q1", 0), note("n1"), note("n2"), note("n3")];
      await mountInbox();
      await click(flag("n1", "archive"));
      expect(row("n1").classList.contains("secondary")).toBe(true);
      expect(flag("n1", "archive")!.classList.contains("is-secondary")).toBe(true);
      await click(flag("n1", "archive"));
      expect(row("n1").classList.contains("secondary")).toBe(false);
    });

    it("sets the whole group aside from the page's footer, and the footer then offers to undo it", async () => {
      await mountInbox();
      expect(footerLater().textContent).toContain("Answer later");
      await click(footerLater());
      // Nothing else waits: the window goes small, as it does for one request put away.
      expect(mocks.invoke.mock.calls.some(([name, args]) => name === "popup_inbox_layout" && (args as { collapsed?: unknown }).collapsed)).toBe(true);
      expect(row("n1").classList.contains("secondary")).toBe(true);
      expect(rows()).toEqual(["n1"]);
      // The small window's row opens the page and keeps the mark: the footer reads it for the whole group.
      await click(row("n1"));
      expect(document.querySelector<HTMLElement>(".inbox-root")!.dataset.view).toBe("expanded");
      expect(cards()).toEqual(["n1", "n2", "n3"]);
      expect(footerLater().textContent).toContain("Undo answer later");
      await click(footerLater());
      expect(row("n1").classList.contains("secondary")).toBe(false);
      expect(footerLater().textContent).toContain("Answer later");
    });

    it("brings the whole group back from the small window's row box, and opens its page", async () => {
      await mountInbox();
      await click(footerLater());
      expect(document.querySelector<HTMLElement>(".inbox-root")!.dataset.view).toBe("collapsed");
      await click(flag("n1", "archive"));
      expect(document.querySelector<HTMLElement>(".inbox-root")!.dataset.view).toBe("expanded");
      expect(row("n1").classList.contains("secondary")).toBe(false);
      expect(footerLater().textContent).toContain("Answer later");
      expect(cards()).toEqual(["n1", "n2", "n3"]);
    });

    it("goes on to the next row when the open group is put away while another waits", async () => {
      items = [note("n1"), note("n2"), question("q1", 9)];
      await mountInbox();
      await click(footerLater());
      expect(row("q1").classList.contains("selected")).toBe(true);
      expect(row("n1").classList.contains("secondary")).toBe(true);
      expect(document.querySelector<HTMLElement>(".inbox-root")!.dataset.view).toBe("expanded");
    });
  });

  describe("all received (H3)", () => {
    it("marks every note received on its own and takes the row out of the list", async () => {
      await mountInbox();
      await click(flag("n1", "ack"));
      expect(received()).toEqual([
        { id: "n1", picked: [ACK_OPTION] },
        { id: "n2", picked: [ACK_OPTION] },
        { id: "n3", picked: [ACK_OPTION] },
      ]);
      expect(rows()).toEqual(["q1"]);
      expect(row("q1").classList.contains("selected")).toBe(true);
      expect(calls("cancel_popup")).toEqual([]);
    });

    it("ends the round when the group was all there was", async () => {
      items = [note("n1"), note("n2")];
      await mountInbox();
      await click(flag("n1", "ack"));
      expect(received().map(r => r.id)).toEqual(["n1", "n2"]);
      expect(calls("popup_inbox_idle")).toHaveLength(1);
      expect(rows()).toEqual([]);
    });

    it("is not offered once a note holds a reply: the row says draft instead, and a click could lose it", async () => {
      await mountInbox();
      await click(row("n1"));
      expect(flag("n1", "ack")).not.toBeNull();
      expect(entry("n1").querySelector("em")).toBeNull();
      await type("n2", "wait, why?");
      expect(flag("n1", "ack")).toBeNull();
      expect(entry("n1").querySelector("em")!.textContent).toBe("Draft");
      expect(received()).toEqual([]);
    });
  });
});
