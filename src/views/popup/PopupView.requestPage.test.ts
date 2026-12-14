// The note group page as the user works with it (docs/specs/agent-note-groups.md H4–H14; docs/plans/agent-note-groups.md P2 and
// P3): the reply slot of each card and its three states, the one footer, sending the page note by note, and a note that
// leaves or arrives while the page is open. It runs the real inbox with the real forms, like `PopupView.notesPage.test.ts`
// (the feasibility items of P0), whose harness it follows.
import { mount, flushPromises, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import { desktopPlatform } from "../../lib/platform";
import type { PopupInboxRequest, PopupInit } from "../../lib/types";
import { noteContent, noteHeads, noteRoot, noteRoots } from "./noteVisit.testkit";

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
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
import AnswerComposer from "./AnswerComposer.vue";
import NoteBody from "./NoteBody.vue";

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
  n4: "Fourth note: the idempotency key needs three call sites changed.",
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

interface Sent {
  requestId: string;
  submission: { answers: { selectedOptions: string[]; userInput: string }[]; annotations?: { note: string }[] };
  wake?: boolean;
}

describe("a request page at work", () => {
  const wrappers: VueWrapper[] = [];
  let items: PopupInboxRequest[];
  /** How the host answers a send: a note listed here is turned away with that message. */
  let turnedAway: Map<string, string>;
  /** A note listed here is taken only once its promise is settled: the host is slow over it. */
  let held: Map<string, Promise<void>>;
  let hasFocus: boolean;
  /** The machine can dictate (macOS 26), so that every card offers it. */
  let speechOn: boolean;

  beforeEach(() => {
    vi.clearAllMocks();
    mocks.events.clear();
    items = [noteRequest("n1"), noteRequest("n2"), noteRequest("n3")];
    turnedAway = new Map();
    held = new Map();
    hasFocus = true;
    speechOn = false;
    vi.spyOn(document, "hasFocus").mockImplementation(() => hasFocus);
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
    Range.prototype.getBoundingClientRect = () => ({
      x: 100, y: 120, left: 100, top: 120, right: 220, bottom: 140, width: 120, height: 20, toJSON: () => ({}),
    }) as DOMRect;
    Element.prototype.scrollIntoView = function scrollIntoView() {};
    mocks.invoke.mockImplementation(async (command: string, args?: { requestId?: string; preview?: boolean; index?: number; generation?: number }) => {
      switch (command) {
        case "popup_inbox_init": return { recovered: false, presented: true, requests: items, focusedRequestId: items[0].requestId };
        case "popup_inbox_layout": return { revision: 1, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: args?.preview ? 320 : 0 };
        case "popup_init": return { theme: "light", alwaysOnTop: false, sourceName: "Codex", project: PROJECT, projectName: "project",
          language: "en", warm: true, popupSubmitKey: "cmdEnter",
          interaction: items.find(item => item.requestId === args?.requestId)!.interaction } satisfies Partial<PopupInit>;
        case "submit_popup": {
          await held.get(args?.requestId ?? "");
          const refusal = turnedAway.get(args?.requestId ?? "");
          if (refusal !== undefined) throw refusal;
          return null;
        }
        case "popup_agent_resolved": return {};
        case "popup_update_state": return { available: false, pending: false };
        case "speech_available": return speechOn;
        case "todos_list": return [];
        default: return false;
      }
    });
  });

  afterEach(() => {
    wrappers.splice(0).forEach((w) => { try { w.unmount(); } catch { /* already unmounted */ } });
    document.body.innerHTML = "";
    window.getSelection()?.removeAllRanges();
    vi.restoreAllMocks();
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

  const memberRoot = (id: string, selector: string) =>
    noteRoot(noteContent(shown()!), id, selector)!;
  const head = (id: string) => memberRoot(id, ".ng-head");
  const cards = () => {
    const visit = shown();
    return visit ? noteHeads(noteContent(visit)).map(head => head.dataset.noteMember) : [];
  };
  const calls = (command: string) => mocks.invoke.mock.calls.filter(([name]) => name === command).map(([, args]) => args);
  const sends = () => calls("submit_popup") as Sent[];
  /** What was sent, as "id" for a note taken as received and "id=words" for a reply, in the order the host took them. */
  const sent = () => sends().map(({ requestId, submission, wake }) => {
    const answer = submission.answers[0];
    return `${requestId}${answer.userInput ? `=${answer.userInput}` : answer.selectedOptions.length ? "" : "=(nothing)"}${wake ? "!" : ""}`;
  });
  const reply = (id: string) => memberRoot(id, ".question-pane");
  const replyState = (id: string) => reply(id).dataset.replyState;
  const states = () => cards().map(id => `${id}:${replyState(id!)}`);
  const box = (id: string) => reply(id).querySelector<HTMLTextAreaElement>("textarea")!;
  const press = (target: EventTarget, init: KeyboardEventInit) =>
    target.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init }));
  const emit = (name: string, payload: unknown) => mocks.events.get(name)!({ payload });
  /** The window of the page being shown: the shell's, or the one request's. */
  const shown = () => Array.from(document.querySelectorAll<HTMLElement>("[data-inbox-request]")).find(el => el.style.display !== "none")!;
  const mainButton = () => shown().querySelector<HTMLButtonElement>(".note-send")!;
  const footerText = () => mainButton().textContent!.replace(/\s+/g, " ").trim();
  const finishButton = () => shown().querySelector<HTMLButtonElement>(".ng-finish");
  const wakeDialog = () => shown().querySelector<HTMLElement>(".note-wake-confirm");

  /** A press on a reply row, or on a waiting reply's pencil, opens that card's field: the press, not the release. */
  async function openField(id: string) {
    reply(id).querySelector<HTMLElement>("[data-reply-primary]")!.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true, button: 0 }));
    await flushPromises();
  }
  /** Opens a card's field, as a press on its row does (when it is not open), then types into it. */
  async function type(id: string, text: string) {
    if (replyState(id) !== "typing") await openField(id);
    const area = box(id);
    area.focus();
    area.value = text;
    area.dispatchEvent(new Event("input", { bubbles: true }));
    await flushPromises();
    return area;
  }
  /** Finishes the open field with the send key, which leaves the reply as a bubble. */
  async function finish(id: string) {
    press(box(id), { key: "Enter", ...PRIMARY });
    await flushPromises();
    expect(replyState(id)).toBe("waiting");
  }
  async function sendPage() {
    mainButton().click();
    await flushPromises();
  }
  /** The host ends a note it has taken: the popup hears of it as the daemon sends it. */
  async function landed(...ids: string[]) {
    for (const id of ids) emit("popup-inbox-terminal", { requestId: id, winner: "popup", completion: "sent" });
    await flushPromises();
  }
  async function emitEnd(id: string) {
    emit("popup-inbox-terminal", { requestId: id, winner: "agent", completion: "sent" });
    await flushPromises();
  }
  async function arrive(request: PopupInboxRequest) {
    items.push(request);
    emit("popup-inbox-show", request);
    for (let i = 0; i < 4; i++) await flushPromises();
  }
  const wakeMode = (id: string) => {
    const item = items.find(entry => entry.requestId === id)!;
    if (item.interaction.type === "ask") item.interaction.request.replyMode = "wake";
  };

  describe("NoteBody", () => {
    it("opens the single inbox note only when the user requests a reply", async () => {
      items = [noteRequest("n1")];
      const w = await mountInbox();
      const pane = w.get(".question-pane");
      expect(pane.attributes("data-reply-state")).toBe("quiet");
      expect(pane.find("textarea").exists()).toBe(false);
      await pane.get(".ng-ghost").trigger("click");
      expect(pane.get("textarea").element).toBe(document.activeElement);
      expect(pane.find(".is-collapsible").exists()).toBe(false);
    });

    it("marks quiet, typing and waiting replies on the question pane", async () => {
      await mountInbox();
      const expectState = (id: string, state: string) => {
        const pane = reply(id);
        expect([...pane.classList]).toEqual(["question-pane", "ng-reply", `is-${state}`]);
        expect(pane.getAttribute("data-note-reply")).toBe(id);
        expect(pane.getAttribute("data-reply-state")).toBe(state);
        return pane;
      };
      expect(expectState("n1", "quiet").querySelector(".ng-ghost")).not.toBeNull();
      await openField("n3");
      expect(expectState("n3", "typing").querySelector(".is-collapsible textarea")).not.toBeNull();
      await type("n3", "draft");
      await finish("n3");
      expect(expectState("n3", "waiting").querySelector(".ng-bubble-row")).not.toBeNull();
    });

    it("keeps tools in the header and marks only the final reply row in every state", async () => {
      const w = await mountInbox();
      const content = noteContent(shown());
      const lastRow = () => [...content.querySelectorAll(":scope > [data-note-end-row]")];
      expect(head("n3").querySelector(".msg-tools")).not.toBeNull();

      await openField("n3");
      expect(lastRow()).toEqual([reply("n3")]);
      press(window, { key: "Escape" });
      await flushPromises();
      expect(replyState("n3")).toBe("quiet");
      expect(lastRow()).toEqual([reply("n3")]);

      await type("n3", "waiting for send");
      await finish("n3");
      expect(replyState("n3")).toBe("waiting");
      expect(lastRow()).toEqual([reply("n3")]);

      await emitEnd("n1");
      await emitEnd("n2");
      expect(w.get(".content").attributes("class")).toBe("content");
      expect(lastRow()).toEqual([]);
      expect(content.querySelector("[data-sent], [data-note-member]")).toBeNull();
    });

    it("marks a quiet final reply without tools", async () => {
      const last = items.find(item => item.requestId === "n3")!;
      if (last.interaction.type === "ask") last.interaction.request.message.text = " ";
      await mountInbox();
      const content = noteContent(shown());
      expect(replyState("n3")).toBe("quiet");
      expect(noteRoot(content, "n3", ".msg-tools")).toBeNull();
      expect([...content.querySelectorAll(":scope > [data-note-end-row]")]).toEqual([reply("n3")]);
    });

    it("keeps the same composer instance and textarea as the page forms and dissolves", async () => {
      items = [noteRequest("n1")];
      const w = await mountInbox();
      await w.get(".ng-ghost").trigger("click");
      const composer = () => w.getComponent(NoteBody).getComponent(AnswerComposer);
      const composerId = composer().vm.$.uid;
      const area = composer().get("textarea").element;
      area.focus();
      area.value = "a reply";
      area.dispatchEvent(new Event("input", { bubbles: true }));
      await flushPromises();

      await arrive(noteRequest("n2"));
      expect(replyState("n1")).toBe("typing");
      expect(composer().vm.$.uid).toBe(composerId);
      expect(box("n1")).toBe(area);

      await emitEnd("n2");
      expect(cards()).toEqual([]);
      expect(composer().vm.$.uid).toBe(composerId);
      expect(composer().get("textarea").element).toBe(area);
    });

    it("keeps a composing note docked while its page forms, then returns it on compositionend", async () => {
      items = [noteRequest("n1")];
      const rect = (top: number, height: number) =>
        ({ x: 0, y: top, left: 0, right: 400, top, bottom: top + height, width: 400, height, toJSON: () => ({}) }) as DOMRect;
      vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
        if (this.matches(".content")) return rect(0, 300);
        if (this.matches(".composer-anchor, .input-wrap")) return rect(290, 80);
        if (this.matches("textarea")) return rect(290, 60);
        if (this.matches(".composer-dock")) return rect(240, 60);
        return rect(0, 0);
      });
      const w = await mountInbox();
      await w.get(".ng-ghost").trigger("click");
      const content = w.get(".content").element;
      const area = w.get<HTMLTextAreaElement>(".question-pane textarea").element;
      const dock = w.get(".composer-dock");
      const target = dock.get(".composer-dock-target").element;
      content.scrollTop = 120;
      area.focus();
      area.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
      area.dispatchEvent(new MouseEvent("click", { bubbles: true }));
      await flushPromises();
      content.dispatchEvent(new WheelEvent("wheel", { deltaY: -60, bubbles: true }));
      content.scrollTop = 60;
      content.dispatchEvent(new Event("scroll"));
      await flushPromises();
      expect(dock.get("textarea").element).toBe(area);
      expect(dock.isVisible()).toBe(true);

      area.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
      area.value = "组词";
      area.dispatchEvent(new InputEvent("input", { bubbles: true, isComposing: true }));
      await arrive(noteRequest("n2"));
      expect(replyState("n1")).toBe("typing");
      expect(w.get(".composer-dock").element).toBe(dock.element);
      expect(dock.get(".composer-dock-target").element).toBe(target);
      expect(dock.isVisible()).toBe(true);
      expect(dock.get("textarea").element).toBe(area);
      expect(document.activeElement).toBe(area);
      expect(area.value).toBe("组词");

      area.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "组词" }));
      await flushPromises();
      expect(dock.isVisible()).toBe(false);
      expect(target.contains(area)).toBe(false);
      expect(box("n1")).toBe(area);
      expect(document.activeElement).toBe(area);
      expect(area.value).toBe("组词");
    });
  });

  describe("the reply slot of a card (P2)", () => {
    it("starts every card with a quiet reply, including the newest", async () => {
      await mountInbox();
      expect(states()).toEqual(["n1:quiet", "n2:quiet", "n3:quiet"]);
    });

    it("focuses the newest field only after opening it", async () => {
      // A real layout: a member's own scroll area is hidden, so only the page's tells whether the field is in view.
      vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
        const hidden = this.closest<HTMLElement>("[data-inbox-request]")?.style.display === "none";
        const [top, height] = hidden ? [0, 0] : this.classList.contains("content") ? [0, 600] : [100, 40];
        return { x: 0, y: top, left: 0, top, right: 300, bottom: top + height, width: 300, height, toJSON: () => ({}) } as DOMRect;
      });
      await mountInbox();
      expect(document.activeElement).toBe(document.body);
      await openField("n3");
      expect(document.activeElement).toBe(box("n3"));
    });

    it("opens a field by the press, not the release; the keyboard's click opens it too", async () => {
      await mountInbox();
      const row = reply("n1").querySelector<HTMLElement>("[data-reply-primary]")!;
      row.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true, button: 0 }));
      await flushPromises();
      expect(states()).toEqual(["n1:typing", "n2:quiet", "n3:quiet"]);
      // The release (a click that has a position) changes nothing more; Enter on the focused row is a click without one.
      await type("n1", "");
      const second = reply("n2").querySelector<HTMLElement>("[data-reply-primary]")!;
      second.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 }));
      await flushPromises();
      expect(replyState("n2")).toBe("quiet");
      second.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 0 }));
      await flushPromises();
      expect(replyState("n2")).toBe("typing");
    });

    it("finishes a reply with Done: it waits as a bubble with its words, and the pencil opens it again", async () => {
      await mountInbox();
      await type("n2", "look at the staging numbers");
      finishButton()!.click();
      await flushPromises();
      expect(replyState("n2")).toBe("waiting");
      expect(reply("n2").querySelector(".ng-bubble-text")?.textContent).toBe("look at the staging numbers");
      await openField("n2");
      expect(replyState("n2")).toBe("typing");
      expect(box("n2").value).toBe("look at the staging numbers");
    });

    it("keeps one field open at a time: opening another folds the first, empty to a quiet row and with words to a bubble", async () => {
      await mountInbox();
      await type("n3", "words in the last");
      await openField("n1");
      expect(states()).toEqual(["n1:typing", "n2:quiet", "n3:waiting"]);
      expect(reply("n3").querySelector(".ng-bubble-text")?.textContent).toBe("words in the last");
      await openField("n2");
      expect(states()).toEqual(["n1:quiet", "n2:typing", "n3:waiting"]);
    });

    it("folds a field when the focus leaves it, but not when the window as a whole lost the focus", async () => {
      await mountInbox();
      await type("n3", "half a thought");
      hasFocus = false;
      box("n3").dispatchEvent(new FocusEvent("focusout", { bubbles: true, relatedTarget: null }));
      await flushPromises();
      expect(replyState("n3")).toBe("typing");
      hasFocus = true;
      box("n3").dispatchEvent(new FocusEvent("focusout", { bubbles: true, relatedTarget: null }));
      await flushPromises();
      expect(replyState("n3")).toBe("waiting");
    });

    it("folds the open field with Esc, and a cross drops a waiting reply back to the quiet row", async () => {
      await mountInbox();
      await type("n3", "keep this one");
      press(box("n3"), { key: "Escape" });
      await flushPromises();
      expect(replyState("n3")).toBe("waiting");
      reply("n3").querySelector<HTMLElement>(".ng-bubble-actions .ng-ico:last-child")!
        .dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true, button: 0 }));
      await flushPromises();
      expect(replyState("n3")).toBe("quiet");
      await openField("n3");
      expect(box("n3").value).toBe("");
    });

    it("tells assistive technology what its controls do: the row and the pencil open the field, and the bubble is a button of its own", async () => {
      await mountInbox();
      expect(reply("n1").querySelector("[data-reply-primary]")!.getAttribute("aria-expanded")).toBe("false");
      await type("n3", "keep this one");
      press(box("n3"), { key: "Escape" });
      await flushPromises();
      expect(reply("n3").querySelector("[data-reply-primary]")!.getAttribute("aria-expanded")).toBe("false");
      const bubble = reply("n3").querySelector<HTMLElement>(".ng-bubble-text")!;
      expect(bubble.getAttribute("role")).toBe("button");
      expect(bubble.tabIndex).toBe(0);
      // Enter and Space on the bubble open the field the way a press on it does.
      for (const key of ["Enter", " "]) {
        // Vue skips a handler for an event stamped before the handler was attached; the clock here is frozen, so move it on.
        vi.setSystemTime(Date.now() + 1000);
        press(bubble, { key });
        await flushPromises();
        expect(replyState("n3"), key).toBe("typing");
        expect(box("n3").value).toBe("keep this one");
        press(box("n3"), { key: "Escape" });
        await flushPromises();
        expect(replyState("n3")).toBe("waiting");
      }
    });

    it("dictates into the card the focus is in, and opening a field elsewhere ends it there", async () => {
      speechOn = true;
      await mountInbox();
      const area = await type("n2", "");
      press(area, { key: "d", code: "KeyD", ...PRIMARY });
      await flushPromises();
      expect(calls("start_speech")).toHaveLength(1);
      expect(replyState("n2")).toBe("typing");
      expect(reply("n2").querySelector(".mic-btn.loading, .mic-btn.recording")).not.toBeNull();
      expect(reply("n3").querySelector(".mic-btn")).toBeNull();
      await openField("n1");
      expect(calls("stop_speech")).toHaveLength(1);
      expect(replyState("n1")).toBe("typing");
      expect(document.querySelector(".mic-btn.loading, .mic-btn.recording")).toBeNull();
    });

    it("puts the send key's keycap on Done while words are typed, and on the main button otherwise", async () => {
      await mountInbox();
      expect(mainButton().querySelector(".sc")).not.toBeNull();
      expect(finishButton()).toBeNull();
      await type("n3", "words");
      expect(finishButton()!.querySelector(".sc")).not.toBeNull();
      expect(mainButton().querySelector(".sc")).toBeNull();
      await finish("n3");
      expect(finishButton()).toBeNull();
      expect(mainButton().querySelector(".sc")).not.toBeNull();
    });

    it("says on the main button what the page would send: all received, an interjection, or a wake", async () => {
      wakeMode("n2");
      await mountInbox();
      expect(footerText()).toContain("Received all");
      await type("n3", "a reply");
      await finish("n3");
      expect(footerText()).toContain("Interject");
      await type("n2", "wake me");
      await finish("n2");
      expect(footerText()).toContain("Wake");
    });

    it("offers the check only on a card that holds nothing, and takes just that note as received", async () => {
      await mountInbox();
      const check = (id: string) => head(id).querySelector<HTMLButtonElement>(".ng-ack");
      expect([check("n1"), check("n2"), check("n3")].map(Boolean)).toEqual([true, true, true]);
      await type("n2", "a reply on two");
      expect([check("n1"), check("n2"), check("n3")].map(Boolean)).toEqual([true, false, true]);
      check("n1")!.click();
      await flushPromises();
      expect(sent()).toEqual(["n1"]);
      // The page goes on without that card, and nothing else on it moved.
      expect(cards()).toEqual(["n2", "n3"]);
      expect(box("n2").value).toBe("a reply on two");
    });
  });

  describe("notes on passages", () => {
    const root = (id: string) => memberRoot(id, "[data-annotation-root]");
    function textNodeWith(from: HTMLElement, needle: string): { node: Text; index: number } {
      const walker = document.createTreeWalker(from, NodeFilter.SHOW_TEXT);
      for (let node = walker.nextNode(); node; node = walker.nextNode()) {
        const index = (node as Text).data.indexOf(needle);
        if (index >= 0) return { node: node as Text, index };
      }
      throw new Error(`no text node holds "${needle}"`);
    }
    /** Selects a passage of a card's text and adds a note on it, as the button and the editor do. */
    async function annotate(id: string, passage: string, note: string) {
      const head = textNodeWith(root(id), passage);
      const range = document.createRange();
      range.setStart(head.node, head.index);
      range.setEnd(head.node, head.index + passage.length);
      root(id).dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
      const selection = window.getSelection()!;
      selection.removeAllRanges();
      selection.addRange(range);
      document.dispatchEvent(new MouseEvent("pointerup", { bubbles: true }));
      await new Promise((resolve) => setTimeout(resolve, 10));
      await flushPromises();
      document.querySelector<HTMLButtonElement>(".an-fab")!.click();
      await flushPromises();
      const input = document.querySelector<HTMLTextAreaElement>(".an-editor .an-textarea")!;
      input.value = note;
      input.dispatchEvent(new Event("input", { bubbles: true }));
      await flushPromises();
      document.querySelector<HTMLButtonElement>(".an-editor .btn-primary")!.click();
      await flushPromises();
    }
    const numbers = (id: string) => Array.from(root(id).querySelectorAll<HTMLElement>("mark.an-last")).map(mark => mark.dataset.annotationN);

    it("numbers each card's notes from 1, shows the page's total on the footer's chip, and lists them grouped by card", async () => {
      await mountInbox();
      await annotate("n2", "regression tests", "was it tested?");
      await annotate("n3", "rollback script", "who runs it?");
      await annotate("n3", "nothing else", "really?");
      expect(numbers("n2")).toEqual(["1"]);
      expect(numbers("n3")).toEqual(["1", "2"]);
      const chip = shown().querySelector<HTMLButtonElement>(".an-chip")!;
      expect(chip.querySelector(".an-count")?.textContent).toBe("3");
      chip.click();
      await flushPromises();
      const list = shown().querySelector(".an-list")!;
      expect(Array.from(list.querySelectorAll(".an-card")).map(el => (el as HTMLElement).dataset.annotationCard)).toEqual(["n2", "n3"]);
      expect(Array.from(list.querySelectorAll(".an-num")).map(el => el.textContent)).toEqual(["1", "1", "2"]);
    });

    it("sends a card's notes with that card's own send, and the card that holds them is not offered the check", async () => {
      await mountInbox();
      await annotate("n2", "regression tests", "was it tested?");
      expect(head("n2").querySelector(".ng-ack")).toBeNull();
      expect(footerText()).toContain("Interject");
      await sendPage();
      expect(sends().map(entry => entry.requestId)).toEqual(["n1", "n2", "n3"]);
      expect(sends()[1].submission.annotations).toHaveLength(1);
      expect(sends()[0].submission.annotations).toBeUndefined();
      expect(sends()[2].submission.annotations).toBeUndefined();
    });

    it("releases the find shortcut when the only annotated card leaves the open list", async () => {
      await mountInbox();
      await annotate("n2", "regression tests", "was it tested?");
      shown().querySelector<HTMLButtonElement>(".an-chip")!.click();
      await flushPromises();
      expect(shown().querySelector(".an-list")).not.toBeNull();
      await emitEnd("n2");
      expect(cards()).toEqual(["n1", "n3"]);
      expect(shown().querySelector(".an-list")).toBeNull();
      press(document.body, { key: "f", ...PRIMARY });
      await flushPromises();
      expect(shown().querySelector(".popup-find-input")).not.toBeNull();
    });
  });

  describe("sending the page (P3)", () => {
    it("sends every note on its own route, oldest first: a reply as an interjection, the others as received", async () => {
      await mountInbox();
      await type("n2", "please also check staging");
      await finish("n2");
      await sendPage();
      expect(sent()).toEqual(["n1", "n2=please also check staging", "n3"]);
      expect(sends()[0].submission.answers[0].selectedOptions).toEqual([ACK_OPTION]);
      expect(sends()[1].submission.answers[0].selectedOptions).toEqual([]);
      expect(sends().every(entry => entry.wake === undefined)).toBe(true);
    });

    it("sends what is being typed when the main button is pressed, though neither the send key nor Done was", async () => {
      await mountInbox();
      const area = await type("n3", "typed and not finished");
      expect(replyState("n3")).toBe("typing");
      // The press of the button takes the focus out of the field, which folds it; the click then sends the page.
      area.dispatchEvent(new FocusEvent("focusout", { bubbles: true, relatedTarget: mainButton() }));
      await sendPage();
      expect(sent()).toEqual(["n1", "n2", "n3=typed and not finished"]);
    });

    it("takes the send key as 'finish this reply' while words are typed, and as 'send the page' otherwise", async () => {
      await mountInbox();
      const area = await type("n3", "one more thing");
      press(area, { key: "Enter", ...PRIMARY });
      await flushPromises();
      expect(sent()).toEqual([]);
      expect(replyState("n3")).toBe("waiting");
      press(document.body, { key: "Enter", ...PRIMARY });
      await flushPromises();
      expect(sent()).toEqual(["n1", "n2", "n3=one more thing"]);
    });

    it("holds the cards that have gone until the rest have, and then the page leaves as one", async () => {
      const first = items.find(item => item.requestId === "n1")!;
      if (first.interaction.type === "ask") first.interaction.request.message.files = [
        { name: "report.txt", path: "/tmp/report.txt", size: 15, isImage: false },
      ];
      await mountInbox();
      await sendPage();
      expect(sent()).toEqual(["n1", "n2", "n3"]);
      expect(cards()).toEqual(["n1", "n2", "n3"]);
      const content = noteContent(shown());
      expect(noteHeads(content).filter(head => head.hasAttribute("data-sent")).map(head => head.dataset.noteMember))
        .toEqual(["n1", "n2", "n3"]);
      expect(noteRoot(content, "n1", ".attachments")!.closest(".note-message[data-sent]")).not.toBeNull();
      expect(content.querySelector("[data-note-member] [data-sent]")).toBeNull();
      for (const id of ["n1", "n2", "n3"]) {
        expect(noteRoots(content, id).every(root => root.hasAttribute("data-sent"))).toBe(true);
      }
      await landed("n1");
      await landed("n3");
      expect(cards()).toEqual(["n1", "n2", "n3"]);
      expect(calls("popup_inbox_idle")).toHaveLength(0);
      await landed("n2");
      expect(cards()).toEqual([]);
      expect(calls("popup_inbox_idle")).toHaveLength(1);
    });

    it("does not send the page twice while it is going, and offers no check on a card meanwhile", async () => {
      await mountInbox();
      expect(document.querySelectorAll(".ng-ack")).toHaveLength(3);
      let release!: () => void;
      held.set("n1", new Promise<void>(resolve => { release = resolve; }));
      mainButton().click();
      await flushPromises();
      // The first note is on its way, the others wait their turn; nobody can take one of them away from under the send.
      expect(sent()).toEqual(["n1"]);
      expect(mainButton().disabled).toBe(true);
      expect(document.querySelectorAll(".ng-ack")).toHaveLength(0);
      mainButton().click();
      release();
      await flushPromises();
      expect(sent()).toEqual(["n1", "n2", "n3"]);
    });

    it("stops at a note that cannot go: the reason under its card, the later notes unsent, and sending again carries on", async () => {
      await mountInbox();
      await type("n2", "reply two");
      await finish("n2");
      await type("n3", "reply three");
      await finish("n3");
      turnedAway.set("n2", "acknowledgement timed out");
      await sendPage();
      expect(sent()).toEqual(["n1", "n2=reply two"]);
      // The note that went leaves the page; the one that did not, and the one after it, stay with what they hold.
      await landed("n1");
      expect(cards()).toEqual(["n2", "n3"]);
      expect(reply("n2").querySelector(".ng-error")?.textContent).toContain("acknowledgement timed out");
      expect(reply("n3").querySelector(".ng-error")).toBeNull();
      expect(states()).toEqual(["n2:waiting", "n3:waiting"]);
      expect(mainButton().disabled).toBe(false);

      turnedAway.clear();
      await sendPage();
      expect(sent()).toEqual(["n1", "n2=reply two", "n2=reply two", "n3=reply three"]);
      expect(reply("n2").querySelector(".ng-error")).toBeNull();
      await landed("n2", "n3");
      expect(cards()).toEqual([]);
    });

    it("does not count a note that was handled elsewhere meanwhile as a failure", async () => {
      await mountInbox();
      turnedAway.set("n2", "popup request is no longer pending");
      await sendPage();
      expect(sent()).toEqual(["n1", "n2", "n3"]);
      expect(document.querySelector(".ng-error")).toBeNull();
      emit("popup-inbox-terminal", { requestId: "n2", winner: "agent" });
      await landed("n1", "n3");
      expect(cards()).toEqual([]);
      expect(calls("popup_inbox_idle")).toHaveLength(1);
    });

    it("stops a retry on an unavailable drafted note until its reply is explicitly removed", async () => {
      await mountInbox();
      await type("n2", "please keep this");
      await finish("n2");
      turnedAway.set("n2", "unavailable");
      await sendPage();
      await landed("n1");
      turnedAway.clear();
      expect(footerText()).toContain(en.popup.send);
      expect(footerText()).not.toContain(en.popup.note.receivedAll);
      await sendPage();
      expect(sent()).toEqual(["n1", "n2=please keep this"]);
      expect(box("n2").value).toBe("please keep this");
      expect(reply("n2").querySelector(".ng-error")?.textContent).toContain(en.popup.note.unavailable);
      reply("n2").querySelector<HTMLButtonElement>(`[aria-label="${en.popup.note.clear}"]`)!.click();
      await flushPromises();
      await sendPage();
      expect(sent()).toEqual(["n1", "n2=please keep this", "n2", "n3"]);
    });

    it("asks once whether to wake, for the whole page, and wakes only the notes that need it", async () => {
      wakeMode("n2");
      await mountInbox();
      await type("n2", "wake it");
      await finish("n2");
      await sendPage();
      expect(wakeDialog()).not.toBeNull();
      expect(shown().querySelectorAll(".note-wake-confirm")).toHaveLength(1);
      expect(sent()).toEqual([]);
      // Esc puts the question away and sends nothing.
      press(window, { key: "Escape" });
      await flushPromises();
      expect(wakeDialog()).toBeNull();
      expect(sent()).toEqual([]);
      await sendPage();
      wakeDialog()!.querySelector<HTMLButtonElement>(".btn-primary")!.click();
      await flushPromises();
      expect(sent()).toEqual(["n1", "n2=wake it!", "n3"]);
      expect(wakeDialog()).toBeNull();
    });

    it("asks again when the Agent's state changes under the page, and carries on from the note that was turned away", async () => {
      await mountInbox();
      await type("n2", "now?");
      await finish("n2");
      turnedAway.set("n2", "needsWake");
      await sendPage();
      // The attempt on n2 was made and turned away; nothing after it was tried.
      expect(sent()).toEqual(["n1", "n2=now?"]);
      expect(wakeDialog()).not.toBeNull();
      await landed("n1");
      expect(cards()).toEqual(["n2", "n3"]);
      expect(wakeDialog()).not.toBeNull();
      turnedAway.clear();
      wakeDialog()!.querySelector<HTMLButtonElement>(".btn-primary")!.click();
      await flushPromises();
      // n1 has gone and is not sent again.
      expect(sent()).toEqual(["n1", "n2=now?", "n2=now?!", "n3"]);
    });
  });

  describe("a note leaves the page, or arrives (P3)", () => {
    it("takes only that card off the page when a note in the middle ends; the others keep their fields, words and focus", async () => {
      await mountInbox();
      const area = await type("n3", "still writing");
      area.setSelectionRange(2, 7);
      await type("n1", "first");
      await finish("n1");
      const bubble = reply("n1");
      await emitEnd("n2");
      expect(cards()).toEqual(["n1", "n3"]);
      expect(reply("n1")).toBe(bubble);
      expect(states()).toEqual(["n1:waiting", "n3:waiting"]);
      expect(box("n3")).toBe(area);
      expect(area.value).toBe("still writing");
    });

    it("says so when a note the user had written a reply on ended elsewhere, and says nothing for a note they had not", async () => {
      await mountInbox();
      await type("n2", "an answer nobody will read");
      emit("popup-inbox-terminal", { requestId: "n1", winner: "agent" });
      await flushPromises();
      expect(cards()).toEqual(["n2", "n3"]);
      expect(document.querySelector(".inbox-hint")).toBeNull();
      emit("popup-inbox-terminal", { requestId: "n2", winner: "agent" });
      await flushPromises();
      expect(cards()).toEqual([]);
      expect(document.querySelector('[data-inbox-request="n3"]')).not.toBeNull();
      expect(document.querySelector(".inbox-hint")).not.toBeNull();
    });

    it("tells the host the new shell and the page's notes when the oldest note ends", async () => {
      await mountInbox();
      await emitEnd("n1");
      expect(cards()).toEqual(["n2", "n3"]);
      const last = calls("popup_inbox_activate").slice(-1)[0];
      expect(last).toEqual({ requestId: "n2", page: ["n2", "n3"] });
      // The page goes on in the next note's window: the footer is the new shell's.
      expect(shown().dataset.inboxRequest).toBe("n2");
    });

    it("goes on as a single note when one is left: its words, focus and caret stay", async () => {
      await mountInbox();
      const area = await type("n3", "hello there");
      area.setSelectionRange(3, 8);
      await emitEnd("n1");
      await emitEnd("n2");
      expect(cards()).toEqual([]);
      const field = shown().querySelector<HTMLTextAreaElement>("textarea.textarea")!;
      expect(field).toBe(area);
      expect(field.value).toBe("hello there");
      expect(document.activeElement).toBe(field);
      expect([field.selectionStart, field.selectionEnd]).toEqual([3, 8]);
    });

    it("forms the page around a reply being written: its field stays open with the caret where it was", async () => {
      items = [noteRequest("n1")];
      await mountInbox();
      expect(cards()).toEqual([]);
      shown().querySelector<HTMLButtonElement>(".ng-ghost")!.click();
      await flushPromises();
      const area = shown().querySelector<HTMLTextAreaElement>("textarea.textarea")!;
      area.focus();
      area.value = "hello there";
      area.dispatchEvent(new Event("input", { bubbles: true }));
      area.setSelectionRange(3, 8);
      await flushPromises();
      await arrive(noteRequest("n2"));
      expect(cards()).toEqual(["n1", "n2"]);
      expect(states()).toEqual(["n1:typing", "n2:quiet"]);
      expect(box("n1")).toBe(area);
      expect(document.activeElement).toBe(box("n1"));
      expect(box("n1").value).toBe("hello there");
      expect([box("n1").selectionStart, box("n1").selectionEnd]).toEqual([3, 8]);
    });

    it("adds a note that arrives at the end of the page, without touching the field being written in", async () => {
      items = [noteRequest("n1"), noteRequest("n2")];
      await mountInbox();
      const area = await type("n2", "abc");
      area.setSelectionRange(1, 2);
      await arrive(noteRequest("n3"));
      expect(cards()).toEqual(["n1", "n2", "n3"]);
      expect(states()).toEqual(["n1:quiet", "n2:typing", "n3:quiet"]);
      expect(box("n2")).toBe(area);
      expect(document.activeElement).toBe(area);
      expect([area.selectionStart, area.selectionEnd, area.value]).toEqual([1, 2, "abc"]);
    });

    it("does not open a new reply on arrival or replace the one being edited", async () => {
      items = [noteRequest("n1"), noteRequest("n2")];
      await mountInbox();
      expect(states()).toEqual(["n1:quiet", "n2:quiet"]);
      await arrive(noteRequest("n3"));
      expect(states()).toEqual(["n1:quiet", "n2:quiet", "n3:quiet"]);
      // The user chose a field: later notes leave it where it is.
      await openField("n1");
      await arrive(noteRequest("n4"));
      expect(states()).toEqual(["n1:typing", "n2:quiet", "n3:quiet", "n4:quiet"]);
    });

    it("counts the page's notes in the close dialog, and 'current' takes the whole page", async () => {
      items.push({
        requestId: "q1", sequence: 50, project: PROJECT, source: "Claude", lang: "en", createdAtMs: 1,
        agentKind: "claude", agentSessionId: "other",
        interaction: { type: "ask", request: { id: "q1", isMarkdown: true, selectOnly: false, single: false, outputFormat: "text",
          message: { text: "", files: [] }, questions: [{ message: "Which fix?", predefinedOptions: [] }] } },
      });
      await mountInbox();
      emit("popup-inbox-close", undefined);
      await flushPromises();
      const dialog = document.querySelector(".inbox-close-dialog")!;
      const choices = Array.from(dialog.querySelectorAll<HTMLButtonElement>("button"));
      const current = choices.find(button => /current/i.test(button.textContent ?? ""))!;
      expect(current.textContent).toContain("3");
      current.click();
      await flushPromises();
      await flushPromises();
      expect(sent()).toEqual(["n1", "n2", "n3"]);
      expect(cards()).toEqual([]);
      expect(document.querySelector('[data-inbox-request="q1"]')).not.toBeNull();
    });
  });
});
