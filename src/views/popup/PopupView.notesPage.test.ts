// A session's notes as one page (docs/specs/agent-note-groups.md), in the real inbox with the real forms: every note keeps
// its own form and its own core, and the page only lays their cards out in one place. This file began as the feasibility
// spike of docs/plans/agent-note-groups.md (P0); each test is one of its must-pass items.
import { mount, flushPromises, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import { desktopPlatform } from "../../lib/platform";
import type { PopupInboxRequest, PopupInit } from "../../lib/types";
const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  // jsdom's FileReader finishes after an unknown number of event-loop turns, so a pasted picture is read by a stand-in
  // that finishes in microtasks, which `flushPromises` always outlasts.
  read: vi.fn(async () => "data:image/png;base64,cG5n"),
  events: new Map<string, (event: { payload: unknown }) => void>(),
  drag: { handler: null as null | ((event: { payload: unknown }) => void) },
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, convertFileSrc: (path: string) => path }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async (name: string, handler: (event: { payload: unknown }) => void) => {
  mocks.events.set(name, handler);
  return () => mocks.events.delete(name);
} }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setAlwaysOnTop: vi.fn(), setFocus: vi.fn() }) }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: async (handler: (event: { payload: unknown }) => void) => {
  mocks.drag.handler = handler;
  return () => {};
} }) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn() }));
vi.mock("../../lib/theme", async (original) => ({
  ...(await original<typeof import("../../lib/theme")>()),
  fileToDataUrl: mocks.read,
}));
import PopupInboxView from "../PopupInboxView.vue";
import { noteContent, noteHeads, noteRoot } from "./noteVisit.testkit";

// jsdom has no CSS.escape, which the in-page find uses to address its segments.
if (typeof globalThis.CSS === "undefined") {
  (globalThis as unknown as { CSS: { escape: (s: string) => string } }).CSS = {
    escape: (s: string) => s.replace(/[^a-zA-Z0-9_-]/g, (c) => `\\${c}`),
  };
}

const PRIMARY: KeyboardEventInit = desktopPlatform === "mac" ? { metaKey: true } : { ctrlKey: true };
const ACK_OPTION = "Wire label";
const PROJECT = "/project";
const TEXTS: Record<string, string> = {
  n1: "First note: the migration drops three **indexes** and rewrites the cache layer.",
  n2: "Second note: regression tests were added; staging looks 18% slower.",
  n3: "Third note: the rollback script is ready, nothing else changed.",
  other: "A note of another session.",
};

function noteRequest(id: string, session: string | null = "s1", sequence = Number(id.slice(1)) || 9): PopupInboxRequest {
  return {
    requestId: id, sequence, project: PROJECT, source: "Codex", lang: "en", createdAtMs: 1,
    agentKind: "codex", agentSessionId: session,
    interaction: { type: "ask", request: {
      id, isMarkdown: true, async: true, replyMode: "interject", selectOnly: true, single: true, outputFormat: "json",
      annotatable: false, message: { text: TEXTS[id] ?? `Note ${id}`, files: [] },
      questions: [{ message: "", predefinedOptions: [{ text: ACK_OPTION, recommended: false }] }],
    } },
  };
}

describe("a session's notes as one page", () => {
  const wrappers: VueWrapper[] = [];
  let items: PopupInboxRequest[];
  let scrolled: Element[];
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.events.clear();
    items = [noteRequest("n1"), noteRequest("n2"), noteRequest("n3")];
    scrolled = [];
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
    // jsdom has no layout: give a selection a box, and let a scroll be seen.
    Range.prototype.getBoundingClientRect = () => ({
      x: 100, y: 120, left: 100, top: 120, right: 220, bottom: 140, width: 120, height: 20, toJSON: () => ({}),
    }) as DOMRect;
    Element.prototype.scrollIntoView = function scrollIntoView(this: Element) { scrolled.push(this); };
    mocks.invoke.mockImplementation(async (command: string, args?: { requestId?: string; preview?: boolean; index?: number; generation?: number }) => {
      switch (command) {
        case "popup_inbox_init": return { recovered: false, presented: true, requests: items, focusedRequestId: items[0].requestId };
        case "popup_inbox_layout": return { revision: 1, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: args?.preview ? 320 : 0 };
        case "popup_preview_read": return { requestId: args?.requestId, index: args?.index, generation: args?.generation,
          content: { kind: "text", text: `content of ${args?.requestId}:${args?.index}` } };
        case "popup_init": return { theme: "light", alwaysOnTop: false, sourceName: "Codex", project: PROJECT, projectName: "project",
          language: "en", warm: true, popupSubmitKey: "cmdEnter",
          interaction: items.find(item => item.requestId === args?.requestId)!.interaction } satisfies Partial<PopupInit>;
        case "popup_agent_resolved": return {};
        case "popup_update_state": return { available: false, pending: false };
        case "speech_available": return false;
        case "todos_list": return [];
        default: return false;
      }
    });
  });

  afterEach(() => {
    wrappers.splice(0).forEach((w) => { try { w.unmount(); } catch { /* already unmounted */ } });
    document.body.innerHTML = "";
    window.getSelection()?.removeAllRanges();
    vi.useRealTimers();
    vi.unstubAllGlobals();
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

  const shown = () => Array.from(document.querySelectorAll<HTMLElement>("[data-inbox-request]")).find(el => el.style.display !== "none");
  const memberRoot = (id: string, selector: string) =>
    noteRoot(noteContent(shown()!), id, selector);
  const cards = () => {
    const visit = shown();
    return visit ? noteHeads(noteContent(visit)).map(head => head.dataset.noteMember) : [];
  };
  const root = (id: string) => memberRoot(id, "[data-annotation-root]")!;
  const reply = (id: string) => memberRoot(id, ".question-pane")!;
  const press = (target: EventTarget, init: KeyboardEventInit) =>
    target.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init }));

  it("lays the notes of one session out as cards in one scroll area, oldest first", async () => {
    await mountInbox();
    expect(cards()).toEqual(["n1", "n2", "n3"]);
    for (const id of ["n1", "n2", "n3"]) {
      expect(root(id)?.textContent).toContain(TEXTS[id].slice(0, 20));
      expect(reply(id)).not.toBeNull();
    }
    const content = noteContent(shown()!);
    expect(root("n3").parentElement).toBe(memberRoot("n3", ".note-message"));
    expect(root("n3").parentElement!.parentElement).toBe(content);
    expect(reply("n3").parentElement).toBe(content);
  });

  it("marks the card of an Agent's away report on the page: its head and message say so, the other cards keep the plain tag", async () => {
    const report = noteRequest("n3");
    if (report.interaction.type !== "ask") throw new Error("Expected an ask interaction");
    report.interaction.request.awayReport = true;
    items = [noteRequest("n1"), noteRequest("n2"), report];
    await mountInbox();
    expect(cards()).toEqual(["n1", "n2", "n3"]);
    const marked = (id: string) => [".ng-head", ".note-message"].map(selector => memberRoot(id, selector)!.hasAttribute("data-away-report"));
    expect(marked("n3")).toEqual([true, true]);
    expect(marked("n1")).toEqual([false, false]);
    expect(marked("n2")).toEqual([false, false]);
    expect(memberRoot("n3", ".ng-head")!.querySelector(".note-tag")!.textContent!.trim()).toBe("Away report");
    expect(memberRoot("n1", ".ng-head")!.querySelector(".note-tag")!.textContent!.trim()).toBe("Note");
  });

  it("does not group notes of another session, or a note without a session", async () => {
    items = [noteRequest("n1"), noteRequest("n2"), noteRequest("other", "s2", 4), noteRequest("n3", null, 5)];
    await mountInbox();
    expect(cards()).toEqual(["n1", "n2"]);
  });

  function textNodeWith(from: HTMLElement, needle: string): { node: Text; index: number } {
    const walker = document.createTreeWalker(from, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const index = (node as Text).data.indexOf(needle);
      if (index >= 0) return { node: node as Text, index };
    }
    throw new Error(`no text node holds "${needle}"`);
  }

  /** Select text the way a mouse drag does: press, the selection forms, release. */
  async function select(from: string, within: HTMLElement) {
    const head = textNodeWith(within, from);
    const range = document.createRange();
    range.setStart(head.node, head.index);
    range.setEnd(head.node, head.index + from.length);
    within.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
    const selection = window.getSelection()!;
    selection.removeAllRanges();
    selection.addRange(range);
    document.dispatchEvent(new MouseEvent("pointerup", { bubbles: true }));
    // The layer reads the final selection on a zero-delay timer after the release; a timer that is set after it fires after it.
    await new Promise((resolve) => setTimeout(resolve, 10));
    await flushPromises();
  }

  describe("P0 · 1 · notes on a passage of one card", () => {
    it("offers the button for the card whose text is selected, floats the editor over the page, and puts the mark on that card only", async () => {
      await mountInbox();
      await select("regression tests", root("n2"));
      const fabs = document.querySelectorAll<HTMLButtonElement>(".an-fab");
      expect(fabs).toHaveLength(1);
      fabs[0].click();
      await flushPromises();

      const editors = document.querySelectorAll(".an-editor");
      expect(editors).toHaveLength(1);
      expect(editors[0].closest(".an-layer")!.parentElement).toBe(shown()!.querySelector(".popup-shell"));
      const input = document.querySelector<HTMLTextAreaElement>(".an-editor .an-textarea")!;
      input.value = "is this the cause?";
      input.dispatchEvent(new Event("input", { bubbles: true }));
      await flushPromises();
      document.querySelector<HTMLButtonElement>(".an-editor .btn-primary")!.click();
      await flushPromises();

      expect(root("n2").querySelectorAll("mark.an-mark")).toHaveLength(1);
      expect(root("n1").querySelectorAll("mark.an-mark")).toHaveLength(0);
      expect(root("n3").querySelectorAll("mark.an-mark")).toHaveLength(0);
      expect(document.querySelectorAll(".an-editor")).toHaveLength(0);
    });

    it("takes the editor's keys in the card that owns it: Esc closes it, the send key adds the note and sends nothing", async () => {
      await mountInbox();
      await select("regression tests", root("n2"));
      document.querySelector<HTMLButtonElement>(".an-fab")!.click();
      await flushPromises();
      const input = document.querySelector<HTMLTextAreaElement>(".an-editor .an-textarea")!;
      expect(document.activeElement).toBe(input);
      press(input, { key: "Escape" });
      await flushPromises();
      expect(document.querySelectorAll(".an-editor")).toHaveLength(0);

      await select("staging looks", root("n2"));
      document.querySelector<HTMLButtonElement>(".an-fab")!.click();
      await flushPromises();
      const again = document.querySelector<HTMLTextAreaElement>(".an-editor .an-textarea")!;
      again.value = "slow";
      again.dispatchEvent(new Event("input", { bubbles: true }));
      press(again, { key: "Enter", ...PRIMARY });
      await flushPromises();
      expect(root("n2").querySelectorAll("mark.an-mark")).toHaveLength(1);
      expect(calls("submit_popup")).toEqual([]);
    });
  });

  describe("annotation roots in a shared frame", () => {
    const passage = "the same words";
    const mark = (el: HTMLElement) => el.querySelector<HTMLElement>('mark[data-annotation-n="1"]');
    const editorInput = () => document.querySelector<HTMLTextAreaElement>(".an-editor .an-textarea")!;

    async function mountIdenticalNotes(otherSession = false) {
      items = items.slice(0, 2);
      for (const item of items) {
        if (item.interaction.type === "ask") item.interaction.request.message.text = `Two cards with **${passage}**.`;
      }
      if (otherSession) items.push(noteRequest("other", "s2"));
      return mountInbox();
    }

    async function annotate(id: string, text: string) {
      await select(passage, root(id));
      const buttons = document.querySelectorAll<HTMLButtonElement>(".an-fab");
      expect(buttons).toHaveLength(1);
      buttons[0].click();
      await flushPromises();
      const input = editorInput();
      input.value = text;
      input.dispatchEvent(new Event("input", { bubbles: true }));
      await flushPromises();
      document.querySelector<HTMLButtonElement>(".an-editor .btn-primary")!.click();
      await flushPromises();
    }

    it("opens the second card's annotation 1 on its own passage when both cards have the same text", async () => {
      await mountIdenticalNotes();
      await annotate("n1", "first annotation");
      await annotate("n2", "second annotation");
      const first = mark(root("n1"));
      const second = mark(root("n2"));
      expect(first?.textContent).toBe(passage);
      expect(second?.textContent).toBe(passage);
      const rect = new DOMRect(100, 240, 120, 20);
      vi.spyOn(second!, "getClientRects").mockReturnValue(Object.assign([rect], {
        item: (index: number) => index === 0 ? rect : null,
      }));

      second!.click();
      await flushPromises();

      const input = editorInput();
      expect(input.value).toBe("second annotation");
      expect(input.closest<HTMLElement>(".an-editor")!.style.top).toBe("268px");
      expect(document.activeElement).toBe(input);
      expect(scrolled[scrolled.length - 1]).toBe(second);
      expect(mark(root("n1"))).toBe(first);
    });

    it("places the second card's annotation on its new root after each source toggle", async () => {
      await mountIdenticalNotes();
      await annotate("n1", "first annotation");
      await annotate("n2", "second annotation");
      const first = mark(root("n1"));
      const markdown = root("n2");
      expect(first?.textContent).toBe(passage);
      expect(mark(markdown)?.textContent).toBe(passage);
      const toggle = memberRoot("n2", ".msg-tools")!.querySelector<HTMLButtonElement>("button:last-child")!;

      toggle.click();
      await flushPromises();
      const source = root("n2");
      expect(source.tagName).toBe("PRE");
      expect(markdown.isConnected).toBe(false);
      expect(mark(source)?.textContent).toBe(passage);
      expect(mark(root("n1"))).toBe(first);

      toggle.click();
      await flushPromises();
      expect(root("n2").classList.contains("markdown-body")).toBe(true);
      expect(source.isConnected).toBe(false);
      expect(mark(root("n2"))?.textContent).toBe(passage);
      expect(mark(root("n1"))).toBe(first);
    });

    it.each(["visible", "hidden"])("reapplies annotations only in the non-representative card whose Markdown was redrawn (%s visit)", async (visibility) => {
      const inbox = await mountIdenticalNotes(visibility === "hidden");
      const first = root("n1");
      const second = root("n2");
      const html = second.innerHTML;
      await annotate("n1", "first annotation");
      await annotate("n2", "second annotation");
      const firstMark = mark(first);
      expect(firstMark?.textContent).toBe(passage);
      expect(mark(second)?.textContent).toBe(passage);

      if (visibility === "hidden") {
        await inbox.get('[data-inbox-row="other"]').trigger("click");
        await flushPromises();
        expect(shown()!.dataset.inboxRequest).toBe("other");
        expect(second.hasAttribute("data-note-member")).toBe(false);
      }

      second.innerHTML = html;
      expect(mark(second)).toBeNull();
      second.dispatchEvent(new CustomEvent("markdown-content-updated", { bubbles: true, detail: { heightDelta: 0 } }));
      await flushPromises();

      expect(mark(second)?.textContent).toBe(passage);
      expect(mark(first)).toBe(firstMark);
    });
  });

  const calls = (command: string) => mocks.invoke.mock.calls.filter(([name]) => name === command).map(([, args]) => args);
  const box = (id: string) => reply(id).querySelector<HTMLTextAreaElement>("textarea")!;
  const replyState = (id: string) => reply(id).dataset.replyState;
  /** A press on the reply row (or on a waiting reply's edit button) opens the card's field. */
  async function openField(id: string) {
    reply(id).querySelector<HTMLElement>("[data-reply-primary]")!.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true, button: 0 }));
    await flushPromises();
  }
  /** Opens a card's reply field, as a press on its row does, then types into it. */
  async function type(id: string, text: string) {
    if (replyState(id) !== "typing") await openField(id);
    const area = box(id);
    area.focus();
    area.value = text;
    area.dispatchEvent(new Event("input", { bubbles: true }));
    await flushPromises();
    return area;
  }
  const emit = (name: string, payload: unknown) => mocks.events.get(name)!({ payload });
  /** Pastes pictures, one per name, the way the clipboard hands them over. */
  const paste = async (...names: string[]) => {
    const event = new Event("paste", { bubbles: true, cancelable: true });
    const clips = names.map((name) => {
      const file = new File(["png"], `${name}.png`, { type: "image/png" });
      return { kind: "file", type: "image/png", getAsFile: () => file };
    });
    Object.defineProperty(event, "clipboardData", { value: { items: clips } });
    window.dispatchEvent(event);
    await flushPromises();
  };
  const thumbs = (id: string) => reply(id).querySelectorAll(".thumb").length;

  describe("P0 · 2 · writing a reply in a card", () => {
    it("keeps each card's text in its own core: the draft each form reports is its own", async () => {
      await mountInbox();
      await type("n3", "reply to the third");
      await type("n1", "reply to the first");
      expect(box("n3").value).toBe("reply to the third");
      for (const id of ["n1", "n2", "n3"]) emit("popup-inbox-terminal", { requestId: id, winner: "agent", keepDraft: true });
      await flushPromises();
      const drafts = Object.fromEntries(calls("popup_inbox_draft").map((a) => {
        const { requestId, draft } = a as { requestId: string; draft: { answers?: { userInput?: string }[]; text?: string } | null };
        return [requestId, draft === null ? null : JSON.stringify(draft)];
      }));
      expect(drafts.n1).toContain("reply to the first");
      expect(drafts.n3).toContain("reply to the third");
      expect(drafts.n2).toBeNull();
      expect(drafts.n1).not.toContain("third");
    });

    it.each([
      { isComposing: true, keyCode: 13 },
      { isComposing: false, keyCode: 229 },
    ])("ignores the window send key during IME with $isComposing / $keyCode", async (ime) => {
      await mountInbox();
      const area = await type("n3", "ni");
      press(area, { key: "Enter", ...PRIMARY, ...ime });
      await flushPromises();
      expect(replyState("n3")).toBe("typing");
      expect(calls("submit_popup")).toEqual([]);
    });
  });

  describe("P0 · 3 · a pasted picture", () => {
    it("goes once to the card being written in", async () => {
      await mountInbox();
      await type("n2", "look at this");
      await paste("shot");
      expect(thumbs("n2")).toBe(1);
      expect(thumbs("n1") + thumbs("n3")).toBe(0);
    });

    it("goes once to the newest card when nothing is being written in", async () => {
      await mountInbox();
      (document.activeElement as HTMLElement | null)?.blur();
      await paste("shot");
      expect(thumbs("n3")).toBe(1);
      expect(thumbs("n1") + thumbs("n2")).toBe(0);
    });
  });

  describe("P0 · 4 · files dropped on the window", () => {
    const replyFiles = (id: string) => reply(id).querySelectorAll(".reply-file").length;
    async function dropFile() {
      // jsdom has no layout: whatever is under the pointer is the page's body.
      (document as unknown as { elementFromPoint: () => Element | null }).elementFromPoint = () => document.querySelector(".inbox-body .content");
      mocks.drag.handler!({ payload: { type: "drop", paths: ["/tmp/report.pdf"], position: { x: 300, y: 300 } } });
      await flushPromises();
    }

    it("go to the card being written in", async () => {
      await mountInbox();
      await type("n2", "here is the report");
      await dropFile();
      expect(replyFiles("n2")).toBe(1);
      expect(replyFiles("n1") + replyFiles("n3")).toBe(0);
    });

    it("go to the newest card when nothing is being written in", async () => {
      await mountInbox();
      (document.activeElement as HTMLElement | null)?.blur();
      await dropFile();
      expect(replyFiles("n3")).toBe(1);
      expect(replyFiles("n1") + replyFiles("n2")).toBe(0);
    });
  });

  describe("P0 · 5 · the send key", () => {
    it("is handled once, by the page: a reply being typed is finished, once, and nothing is sent", async () => {
      await mountInbox();
      const area = await type("n2", "typed");
      press(area, { key: "Enter", ...PRIMARY });
      await flushPromises();
      // One handling: the reply is finished (it waits as a bubble), and a second handling would have sent the page.
      expect(replyState("n2")).toBe("waiting");
      expect(box("n2").value).toBe("typed");
      expect(calls("submit_popup")).toEqual([]);
    });
  });

  describe("P0 · 6 · in-page find", () => {
    it("searches every card, in reading order, and shows the current match in its own card", async () => {
      await mountInbox();
      press(window, { key: "f", ...PRIMARY });
      await flushPromises();
      expect(document.querySelectorAll(".popup-find-bar")).toHaveLength(1);
      const input = document.querySelector<HTMLInputElement>(".popup-find-bar input")!;
      input.value = "note:";
      input.dispatchEvent(new Event("input", { bubbles: true }));
      await flushPromises();
      const hits = Array.from(noteContent(shown()!).querySelectorAll<HTMLElement>("[data-popup-find]"));
      expect(hits.map((hit) => hit.closest<HTMLElement>("[data-note-member]")!.dataset.noteMember)).toEqual(["n1", "n2", "n3"]);
      expect(document.querySelector(".popup-find-count")?.textContent).toContain("1/3");
      press(input, { key: "Enter" });
      await flushPromises();
      const current = noteContent(shown()!).querySelector<HTMLElement>(".popup-find-hit-current");
      expect(current!.closest<HTMLElement>("[data-note-member]")!.dataset.noteMember).toBe("n2");
    });
  });

  describe("P0 · 7 · what a card's own tools do", () => {
    it("copies and shows the source of that card only", async () => {
      const written: string[] = [];
      vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: async (text: string) => { written.push(text); } } });
      await mountInbox();
      const tools = (id: string) => memberRoot(id, ".msg-tools")!.querySelectorAll<HTMLButtonElement>(".mt-btn");
      tools("n2")[0].click();
      await flushPromises();
      expect(written).toEqual([TEXTS.n2]);
      tools("n2")[1].click();
      await flushPromises();
      expect(memberRoot("n2", "pre.plain-body")).not.toBeNull();
      expect(memberRoot("n1", "pre.plain-body")).toBeNull();
      expect(memberRoot("n3", "pre.plain-body")).toBeNull();
    });
  });

  describe("P0 · 8 · a card moves when the page's shell changes", () => {
    it("keeps the text, the caret and the element when the oldest note leaves, and the focus can be put back", async () => {
      await mountInbox();
      const area = await type("n3", "hello there");
      area.setSelectionRange(3, 8);
      await emitEnd("n1");
      expect(cards()).toEqual(["n2", "n3"]);
      expect(box("n3")).toBe(area);
      expect(reply("n3").contains(area)).toBe(true);
      expect(area.value).toBe("hello there");
      expect([area.selectionStart, area.selectionEnd]).toEqual([3, 8]);
      area.focus();
      expect(document.activeElement).toBe(area);
    });

    it("keeps the tab order of the cards", async () => {
      await mountInbox();
      const order = Array.from(noteContent(shown()!).querySelectorAll<HTMLElement>(":scope > .question-pane[data-note-member] :is([data-reply-primary], textarea)"));
      expect(order.map((el) => el.closest<HTMLElement>("[data-note-member]")!.dataset.noteMember)).toEqual(["n1", "n2", "n3"]);
    });
  });

  describe("P0 · 9 · the attachment panel", () => {
    const file = (id: string, name: string) => ({ name, path: `/tmp/${id}/${name}`, size: 2048, isImage: false });
    const filesOf = (id: string, names: string[]) => {
      const item = items.find((entry) => entry.requestId === id)!;
      if (item.interaction.type === "ask") item.interaction.request.message.files = names.map((name) => file(id, name));
    };
    const pill = (id: string, index: number) => memberRoot(id, ".attachments")!.querySelector<HTMLElement>(`.attachment[data-attachment-index="${index}"]`)!;
    const panels = () => document.querySelectorAll<HTMLElement>(".attachment-preview");
    const panelName = () => panels()[0]?.querySelector(".attachment-preview-name")?.textContent;
    const layoutCalls = () => calls("popup_inbox_layout") as { preview: boolean }[];
    const lastLayout = () => { const all = layoutCalls(); return all[all.length - 1]; };
    const shell = (id = "n1") => document.querySelector<HTMLElement>(`[data-inbox-request="${id}"] .popup-shell`)!;
    const settle = async () => { await flushPromises(); await vi.dynamicImportSettled(); };
    async function open(id: string, index: number) { pill(id, index).click(); await settle(); }

    beforeEach(() => {
      filesOf("n2", ["report.md", "details.txt"]);
      filesOf("n3", ["trace.log"]);
    });

    async function findInSecondNotesAttachment() {
      await mountInbox();
      await open("n2", 1);
      const body = panels()[0].querySelector<HTMLElement>(".attachment-preview-body")!;
      body.focus();
      press(body, { key: "f", ...PRIMARY });
      await settle();
      const input = panels()[0].querySelector<HTMLInputElement>(".popup-find-input")!;
      expect(document.querySelectorAll(".popup-find-bar")).toHaveLength(1);
      expect(document.activeElement).toBe(input);
      input.value = "n2";
      input.dispatchEvent(new Event("input", { bubbles: true }));
      await settle();
      expect(panels()[0].querySelector(".popup-find-count")?.textContent).toBe("1/1");
      expect(body.querySelector("[data-popup-find]")?.textContent).toBe("n2");
      return { body, input };
    }

    it("finds in a non-representative note's attachment and restores focus when find or the preview closes", async () => {
      const { body, input } = await findInSecondNotesAttachment();
      press(input, { key: "Escape" });
      await settle();
      expect(document.querySelectorAll(".popup-find-bar")).toHaveLength(0);
      expect(panels()).toHaveLength(1);
      expect(body.querySelector("[data-popup-find]")).toBeNull();
      expect(document.activeElement).toBe(body);

      press(body, { key: "f", ...PRIMARY });
      await settle();
      expect(document.querySelectorAll(".popup-find-bar")).toHaveLength(1);
      const close = panels()[0].querySelector(".attachment-preview-actions")!.lastElementChild as HTMLButtonElement;
      close.click();
      await settle();
      expect(panels()).toHaveLength(0);
      expect(document.querySelectorAll(".popup-find-bar")).toHaveLength(0);
      expect(document.activeElement).toBe(pill("n2", 1));
    });

    it.each(["scope picker", "find shortcut"])("moves the non-representative attachment search to the page body via the %s", async (control) => {
      const { body } = await findInSecondNotesAttachment();
      panels()[0].querySelector<HTMLButtonElement>(".popup-find-case")!.click();
      await settle();

      if (control === "scope picker") {
        const scope = panels()[0].querySelector<HTMLSelectElement>(".popup-find-scope")!;
        scope.value = "question";
        scope.dispatchEvent(new Event("change", { bubbles: true }));
      } else {
        const message = root("n2");
        message.dispatchEvent(new Event("pointerdown", { bubbles: true }));
        press(message, { key: "f", ...PRIMARY });
      }
      await settle();

      expect(document.querySelectorAll(".popup-find-bar")).toHaveLength(1);
      expect(body.querySelector("[data-popup-find]")).toBeNull();
      const main = shell().querySelector(".popup-main")!;
      const input = main.querySelector<HTMLInputElement>(".popup-find-input")!;
      expect(main.querySelector<HTMLSelectElement>(".popup-find-scope")!.value).toBe("question");
      expect(input.value).toBe("n2");
      expect(main.querySelector(".popup-find-case")!.getAttribute("aria-pressed")).toBe("true");
      expect(document.activeElement).toBe(input);
    });

    it("opens a card's file in the page's one panel, in the shell's grid, with that card's content", async () => {
      await mountInbox();
      await open("n2", 1);
      expect(panels()).toHaveLength(1);
      expect(panelName()).toBe("details.txt");
      expect(calls("popup_preview_read")).toContainEqual(expect.objectContaining({ requestId: "n2", index: 1 }));
      expect(panels()[0].textContent).toContain("content of n2:1");
      // The panel and its divider sit in the shell's grid, next to the page; the card that opened it keeps owning them.
      expect(shell().contains(panels()[0])).toBe(true);
      // The panel is a Transition's child, which renders no element of its own; the test renderer's stub does, so look through it.
      const host = panels()[0].parentElement;
      expect(host?.localName === "transition-stub" ? host.parentElement : host).toBe(shell());
      expect(shell().querySelectorAll(".attachment-preview-divider")).toHaveLength(1);
      expect(shell().style.gridTemplateAreas).toContain("preview");
      expect(lastLayout().preview).toBe(true);
      expect(pill("n2", 1).classList.contains("selected")).toBe(true);
    });

    it("shows one panel at a time: another card's file takes it over without the window giving the column up", async () => {
      await mountInbox();
      const before = layoutCalls().length;
      await open("n2", 0);
      expect(panelName()).toBe("report.md");
      await open("n3", 0);
      expect(panels()).toHaveLength(1);
      expect(panelName()).toBe("trace.log");
      expect(pill("n2", 0).classList.contains("selected")).toBe(false);
      // Every layout the window was asked for from the first opening on kept the panel column.
      const asked = layoutCalls().slice(before);
      expect(asked.length).toBeGreaterThan(0);
      expect(asked.every((call) => call.preview)).toBe(true);
    });

    it("goes back to the page's width when the panel is closed, by its button or by Esc", async () => {
      await mountInbox();
      await open("n2", 0);
      const close = panels()[0].querySelector(".attachment-preview-actions")!.lastElementChild as HTMLButtonElement;
      close.click();
      await settle();
      expect(panels()).toHaveLength(0);
      expect(shell().querySelectorAll(".attachment-preview-divider")).toHaveLength(0);
      expect(shell().style.gridTemplateAreas).not.toContain("preview");
      expect(lastLayout().preview).toBe(false);

      await open("n3", 0);
      expect(panels()).toHaveLength(1);
      // Esc from the panel, and from a card's text that is not the card that opened it: either way the one open panel closes.
      press(root("n1"), { key: "Escape" });
      await settle();
      expect(panels()).toHaveLength(0);
      expect(lastLayout().preview).toBe(false);
    });

    it("steps through the files of the card the arrow keys are in, and no other card's", async () => {
      await mountInbox();
      await open("n2", 0);
      pill("n2", 0).focus();
      press(pill("n2", 0), { key: "ArrowRight" });
      await settle();
      expect(panelName()).toBe("details.txt");
      expect(document.activeElement).toBe(pill("n2", 1));
      expect(pill("n3", 0).classList.contains("selected")).toBe(false);
    });

    it("opens a pasted picture of a card in the panel", async () => {
      await mountInbox();
      await type("n3", "see below");
      await paste("shot");
      reply("n3").querySelector<HTMLElement>(".thumb-preview")!.click();
      await settle();
      expect(panels()).toHaveLength(1);
      expect(panelName()).toBe("shot.png");
      expect(shell().contains(panels()[0])).toBe(true);
    });

    it("keeps the panel when the oldest note leaves and the next one's page takes over", async () => {
      await mountInbox();
      await open("n3", 0);
      await emitEnd("n1");
      expect(cards()).toEqual(["n2", "n3"]);
      expect(panels()).toHaveLength(1);
      expect(panelName()).toBe("trace.log");
      expect(shell("n2").contains(panels()[0])).toBe(true);
      expect(lastLayout().preview).toBe(true);
    });

    it("gives the column back when the card that held the panel is the oldest note and leaves", async () => {
      filesOf("n1", ["first.log"]);
      await mountInbox();
      await open("n1", 0);
      expect(lastLayout().preview).toBe(true);
      await emitEnd("n1");
      expect(cards()).toEqual(["n2", "n3"]);
      expect(panels()).toHaveLength(0);
      expect(lastLayout().preview).toBe(false);
    });

    it("gives the column back when the card that held the panel is a later note and leaves", async () => {
      await mountInbox();
      await open("n2", 0);
      expect(lastLayout().preview).toBe(true);
      await emitEnd("n2");
      expect(cards()).toEqual(["n1", "n3"]);
      expect(panels()).toHaveLength(0);
      expect(lastLayout().preview).toBe(false);
    });

    it("leaves the window alone when a card that held no panel leaves", async () => {
      await mountInbox();
      await open("n2", 0);
      const before = layoutCalls().length;
      await emitEnd("n3");
      expect(panels()).toHaveLength(1);
      expect(layoutCalls().length).toBe(before);
      expect(lastLayout().preview).toBe(true);
    });
  });

  async function emitEnd(id: string) {
    emit("popup-inbox-terminal", { requestId: id, winner: "agent", completion: "sent" });
    await flushPromises();
  }
});
