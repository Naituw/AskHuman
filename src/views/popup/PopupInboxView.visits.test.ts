import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import { isMac } from "../../lib/platform";
import type { DevVerificationInfo, PopupInboxRequest, PopupInit } from "../../lib/types";
import PopupInboxView from "../PopupInboxView.vue";
import PopupMember from "./PopupMember.vue";
import AnswerComposer from "./AnswerComposer.vue";
import ComposerDock from "./ComposerDock.vue";
import type { DragPayload } from "./inboxDrop";
import { noteContent, noteHeads, noteRoot, noteRoots } from "./noteVisit.testkit";

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  events: new Map<string, (event: { payload: unknown }) => void>(),
  drop: vi.fn<(event: { payload: DragPayload }) => void>(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async (name: string, handler: (event: { payload: unknown }) => void) => {
  mocks.events.set(name, handler);
  return () => mocks.events.delete(name);
} }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setAlwaysOnTop: vi.fn(), setFocus: vi.fn() }) }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: async (handler: (event: { payload: DragPayload }) => void) => {
  mocks.drop.mockImplementation(handler);
  return () => {};
} }) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn() }));

const verification: DevVerificationInfo = { id: "v1", worktree: "/work/tree", delivery: "local", relay: false,
  build: { version: 1, worktree: "/work/tree", binary: "/work/tree/AskHuman", sourceFingerprint: "source", binaryFingerprint: "binary",
    gitCommit: null, createdAtMs: 1 } };

function note(id: string, session = "s1", development?: DevVerificationInfo): PopupInboxRequest {
  return { requestId: id, sequence: Number(id.slice(1)), project: "/project", source: "Codex", lang: "en", createdAtMs: 1,
    agentKind: "codex", agentSessionId: session, interaction: { type: "ask", request: {
      id, isMarkdown: true, async: true, replyMode: "interject", selectOnly: true, single: true, outputFormat: "json",
      message: { text: `Note ${id}`, files: [], development }, questions: [{ message: "", predefinedOptions: [{ text: "Received", recommended: false }] }],
    } } };
}

function searchableNote(id: string, session = "s1") {
  const request = note(id, session);
  if (request.interaction.type === "ask") request.interaction.request.message.text = "**Find** find Find";
  return request;
}

describe("inbox visits", () => {
  let inbox: VueWrapper;
  let requests: Map<string, PopupInboxRequest>;
  let initGate: Map<string, Promise<void>>;

  beforeEach(() => {
    vi.clearAllMocks();
    mocks.events.clear();
    initGate = new Map();
    vi.stubGlobal("CSS", { escape: (id: string) => id });
    vi.stubGlobal("matchMedia", () => ({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    vi.stubGlobal("requestAnimationFrame", (run: FrameRequestCallback) => { queueMicrotask(() => run(0)); return 1; });
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    vi.stubGlobal("IntersectionObserver", class {
      observe() {}
      unobserve() {}
      disconnect() {}
      takeRecords() { return []; }
    });
    mocks.invoke.mockImplementation(async (command: string, args?: { requestId?: string }) => {
      switch (command) {
        case "popup_inbox_init": return { recovered: false, presented: true, requests: [...requests.values()] };
        case "popup_inbox_layout": return { revision: 1, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0,
          frame: { width: 806, height: 620 } };
        case "popup_init": {
          const id = args!.requestId!;
          await initGate.get(id);
          return { ...requests.get(id)!, theme: "light", alwaysOnTop: false, sourceName: "Codex", projectName: `Project ${id}`,
            language: "en", warm: true } satisfies Partial<PopupInit>;
        }
        case "popup_agent_resolved": return {};
        case "popup_update_state": return { available: false, pending: false };
        case "todos_list": return [];
        default: return false;
      }
    });
  });

  afterEach(() => {
    inbox.unmount();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  async function mountInbox(...items: PopupInboxRequest[]) {
    requests = new Map(items.map(request => [request.requestId, request]));
    inbox = mount(PopupInboxView, { attachTo: document.body,
      global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] } });
    await flushPromises();
  }

  const pane = (id: string) => inbox.get(`[data-inbox-request="${id}"]`);
  const paneIds = () => inbox.findAll(".inbox-request").map(pane => pane.attributes("data-inbox-request"));
  const contentOf = (representative: string) => noteContent(pane(representative).element);
  const cardIds = (representative: string) => noteHeads(contentOf(representative)).map(head => head.dataset.noteMember);
  const reply = (representative: string, member: string) =>
    pane(representative).get(`.content > .question-pane[data-note-reply="${member}"]`);
  const editor = (representative: string, member?: string) => (member ? reply(representative, member) : pane(representative)).get<HTMLTextAreaElement>("textarea");
  const member = (id: string) => inbox.findAllComponents(PopupMember).find(entry => entry.props("scope").requestId === id)!;
  const core = (id: string) => member(id).vm.$.uid;

  function frame(id: string) {
    return { pane: pane(id).element, content: pane(id).get(".content").element };
  }

  function expectSameFrame(id: string, before: ReturnType<typeof frame>) {
    expect(pane(id).element).toBe(before.pane);
    expect(pane(id).get(".content").element).toBe(before.content);
  }

  async function select(id: string) {
    await inbox.get(`[data-inbox-row="${id}"]`).trigger("click");
    await flushPromises();
  }

  async function arrive(request: PopupInboxRequest) {
    requests.set(request.requestId, request);
    mocks.events.get("popup-inbox-show")!({ payload: request });
    await flushPromises();
  }

  async function end(requestId: string) {
    mocks.events.get("popup-inbox-terminal")!({ payload: { requestId, winner: "agent" } });
    await flushPromises();
  }

  async function type(representative: string, words: string, card?: string) {
    const slot = reply(representative, card ?? representative);
    if (slot.attributes("data-reply-state") !== "typing") {
      await slot.get("[data-reply-primary]").trigger("mousedown", { button: 0 });
      await flushPromises();
    }
    const field = editor(representative, card);
    field.element.focus();
    await field.setValue(words);
    field.element.setSelectionRange(2, 5);
    return field.element;
  }

  function expectReply(field: HTMLTextAreaElement, words: string) {
    expect(field.value).toBe(words);
    expect([field.selectionStart, field.selectionEnd]).toEqual([2, 5]);
  }

  const searchInput = (representative: string) => pane(representative).get<HTMLInputElement>(".popup-find-input");
  const findCount = (representative: string) => pane(representative).get(".popup-find-count").text();
  const findMarks = (representative: string) => pane(representative).findAll("[data-popup-find]");

  async function findKey(key: string, target: EventTarget = window) {
    target.dispatchEvent(new KeyboardEvent("keydown", {
      key, bubbles: true, cancelable: true,
      [isMac ? "metaKey" : "ctrlKey"]: key === "f" || key === "g",
    }));
    await flushPromises();
  }

  async function search(representative: string) {
    await findKey("f");
    const input = searchInput(representative);
    await input.setValue("Find");
    await pane(representative).get(".popup-find-case").trigger("click");
    await flushPromises();
    return input.element;
  }

  function expectCurrent(representative: string, ownerId: string, occurrence: number, grouped = true) {
    const current = pane(representative).get(".popup-find-hit-current").element;
    const segment = current.closest<HTMLElement>("[data-find-seg]")!;
    expect(segment.closest<HTMLElement>("[data-note-member]")?.dataset.noteMember ?? segment.closest<HTMLElement>("[data-inbox-request]")!.dataset.inboxRequest).toBe(ownerId);
    expect(segment.dataset.findSeg).toBe(grouped ? `${ownerId}:message` : "message");
    expect(Array.from(segment.querySelectorAll("[data-popup-find]")).indexOf(current)).toBe(occurrence);
  }

  function bodyRoots(representative: string, id: string) {
    const content = contentOf(representative);
    const root = (selector: string) => content.classList.contains("ng-flat")
      ? noteRoot(content, id, selector)! : content.querySelector<HTMLElement>(`:scope > ${selector}`)!;
    return { message: root(".note-message"), reply: root(".question-pane") };
  }

  function editingSurface(representative: string, id: string) {
    const roots = bodyRoots(representative, id);
    const field = roots.reply.querySelector<HTMLTextAreaElement>("textarea")!;
    const anchor = roots.reply.querySelector(".composer-anchor")!;
    const composer = inbox.findAllComponents(AnswerComposer).find(wrapper => wrapper.element === anchor)!.vm.$;
    return { ...roots, field, parent: field.parentElement, anchor, composer };
  }

  function noFocusLoss(field: HTMLTextAreaElement) {
    const lostFocus = vi.fn();
    field.addEventListener("blur", lostFocus);
    field.addEventListener("focusout", lostFocus);
    return lostFocus;
  }

  function expectSameRoots(representative: string, id: string, before: ReturnType<typeof bodyRoots>) {
    const after = bodyRoots(representative, id);
    expect(after.message).toBe(before.message);
    expect(after.reply).toBe(before.reply);
  }

  function expectSameEditing(representative: string, id: string, before: ReturnType<typeof editingSurface>, words: string) {
    expectSameRoots(representative, id, before);
    const after = editingSurface(representative, id);
    for (const key of ["field", "parent", "anchor", "composer"] as const) expect(after[key], key).toBe(before[key]);
    expect(document.activeElement).toBe(after.field);
    expect(after.field.value).toBe(words);
    expect([after.field.selectionStart, after.field.selectionEnd, after.field.selectionDirection]).toEqual([2, 5, "backward"]);
  }

  it("preserves continuously rendered roots and the edited textarea through 1→2→3→2→1", async () => {
    await mountInbox(note("n2"));
    const field = await type("n2", "keep this draft");
    field.setSelectionRange(2, 5, "backward");
    const lostFocus = noFocusLoss(field);
    const before = frame("n2");
    const editing = editingSurface("n2", "n2");

    function survives(representative: string, ids: string[]) {
      expectSameFrame(representative, before);
      expectSameEditing(representative, "n2", editing, "keep this draft");
      expect(cardIds(representative)).toEqual(ids);
      for (const id of ids) {
        const roots = noteRoots(contentOf(representative), id);
        expect(roots).toHaveLength(3);
        expect(roots[0].querySelector(".msg-tools")).not.toBeNull();
        expect(roots[1].matches(".note-message")).toBe(true);
        expect(roots[2].matches(".question-pane")).toBe(true);
        for (const root of roots) expect(root.parentElement).toBe(before.content);
      }
      expect(lostFocus).not.toHaveBeenCalled();
    }

    await arrive(note("n3"));
    survives("n2", ["n2", "n3"]);
    const n3 = bodyRoots("n2", "n3");

    let release!: () => void;
    initGate.set("n1", new Promise<void>(resolve => { release = resolve; }));
    await arrive(note("n1"));
    survives("n2", ["n2", "n3"]);
    release();
    await flushPromises();
    survives("n1", ["n1", "n2", "n3"]);
    expectSameRoots("n1", "n3", n3);

    await end("n1");
    survives("n2", ["n2", "n3"]);
    expectSameRoots("n2", "n3", n3);

    await end("n3");
    survives("n2", []);
  });

  it("keeps surviving roots and a backward selection when the middle and then the oldest note leave", async () => {
    await mountInbox(note("n1"), note("n2"), note("n3"));
    const field = await type("n1", "third note draft", "n3");
    field.setSelectionRange(2, 5, "backward");
    const lostFocus = noFocusLoss(field);
    const before = frame("n1");
    const n1 = bodyRoots("n1", "n1");
    const n3 = editingSurface("n1", "n3");

    await end("n2");
    expect(cardIds("n1")).toEqual(["n1", "n3"]);
    expectSameFrame("n1", before);
    expectSameRoots("n1", "n1", n1);
    expectSameEditing("n1", "n3", n3, "third note draft");

    await end("n1");
    expect(cardIds("n3")).toEqual([]);
    expectSameFrame("n3", before);
    expectSameEditing("n3", "n3", n3, "third note draft");
    expect(lostFocus).not.toHaveBeenCalled();
  });

  it.each(["pointer editing", "composition"] as const)("holds the empty model during %s as notes join", async activity => {
    await mountInbox(note("n2"));
    await pane("n2").get(".ng-ghost").trigger("click");
    const field = editor("n2").element;
    field.focus();
    if (activity === "pointer editing") field.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    else {
      field.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
      field.value = "未提交中文内容";
      field.dispatchEvent(new InputEvent("input", { bubbles: true, isComposing: true }));
      field.setSelectionRange(2, 5, "backward");
    }
    const lostFocus = noFocusLoss(field);
    const focus = vi.spyOn(field, "focus");
    const selection = vi.spyOn(field, "setSelectionRange");
    const { parent, composer } = editingSurface("n2", "n2");

    for (const id of ["n3", "n4"]) {
      await arrive(note(id));
      const editing = editingSurface("n2", "n2");
      expect(editing.field).toBe(field);
      expect(editing.parent).toBe(parent);
      expect(editing.composer).toBe(composer);
      expect(document.activeElement).toBe(field);
      expect(reply("n2", "n2").attributes("data-reply-state")).toBe("typing");
      expect(pane("n2").find(".ng-finish").exists()).toBe(false);
      expect(field.value).toBe(activity === "composition" ? "未提交中文内容" : "");
      if (activity === "composition") {
        expect([field.selectionStart, field.selectionEnd, field.selectionDirection]).toEqual([2, 5, "backward"]);
      }
    }
    expect(lostFocus).not.toHaveBeenCalled();
    expect(focus).not.toHaveBeenCalled();
    expect(selection).not.toHaveBeenCalled();
  });

  it("keeps every reply folded when a new note arrives while focus is elsewhere", async () => {
    await mountInbox(note("n1"), note("n2"));
    expect(pane("n1").find("textarea").exists()).toBe(false);
    const source = pane("n1").get<HTMLButtonElement>('.content > .ng-head[data-note-member="n1"] .msg-tools button:last-child').element;
    source.focus();
    expect(document.activeElement).toBe(source);

    await arrive(note("n3"));
    expect(reply("n1", "n2").attributes("data-reply-state")).toBe("quiet");
    expect(reply("n1", "n3").attributes("data-reply-state")).toBe("quiet");
    expect(pane("n1").find("textarea").exists()).toBe(false);
    expect(document.activeElement).toBe(source);
  });

  it("protects composition in an explicitly opened group reply", async () => {
    await mountInbox(note("n1"), note("n2"));
    await reply("n1", "n2").get(".ng-ghost").trigger("click");
    const field = editor("n1", "n2").element;
    field.focus();
    field.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
    field.value = "ni";
    field.setSelectionRange(0, 2, "backward");
    const selection = vi.spyOn(field, "setSelectionRange");
    const lostFocus = noFocusLoss(field);

    await arrive(note("n3"));
    expect(editor("n1", "n2").element).toBe(field);
    expect(document.activeElement).toBe(field);
    expect(field.value).toBe("ni");
    expect(reply("n1", "n3").attributes("data-reply-state")).toBe("quiet");
    expect(selection).not.toHaveBeenCalled();
    expect(lostFocus).not.toHaveBeenCalled();
  });

  it.each([false, true])("animates only a newly rendered member when reduced motion is %s", async reduce => {
    vi.stubGlobal("matchMedia", () => ({ matches: reduce, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    await mountInbox(note("n1"));
    const content = contentOf("n1");
    const entered = () => Array.from(content.querySelectorAll(":scope > .ng-card-enter"));
    expect(entered()).toEqual([]);

    let release!: () => void;
    initGate.set("n2", new Promise<void>(resolve => { release = resolve; }));
    await arrive(note("n2"));
    expect(entered()).toEqual([]);
    release();
    await flushPromises();
    expect(entered()).toEqual(reduce ? [] : noteRoots(content, "n2"));

    for (const [index, root] of entered().entries()) {
      const finish = new Event(index % 2 ? "animationcancel" : "animationend", { bubbles: true });
      Object.defineProperty(finish, "animationName", { value: "ng-card-slide" });
      root.dispatchEvent(finish);
    }
    expect(entered()).toEqual([]);
    await pane("n1").get('.content > .ng-head[data-note-member="n2"] .msg-tools button:last-child').trigger("click");
    expect(entered()).toEqual([]);
  });

  it("routes window find, Escape, send and paste once through the representative", async () => {
    await mountInbox(note("n1"), note("n2"), note("n3"));
    const scopes = ["n1", "n2", "n3"].map(id => member(id).props("scope"));
    const keys = scopes.map(scope => vi.spyOn(scope.group!, "routeKey"));
    const paste = scopes.map(scope => vi.spyOn(scope.group!, "routePaste"));
    expect(scopes.map(scope => scope.active.value)).toEqual([true, true, true]);
    expect(scopes.map(scope => scope.windowInput!.value)).toEqual([true, false, false]);

    await findKey("f");
    expect(pane("n1").findAll(".popup-find-input")).toHaveLength(1);
    await findKey("Escape", searchInput("n1").element);
    expect(pane("n1").find(".popup-find-input").exists()).toBe(false);
    const field = await type("n1", "only finish this reply", "n3");
    field.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true,
      [isMac ? "metaKey" : "ctrlKey"]: true }));
    await flushPromises();
    expect(reply("n1", "n3").attributes("data-reply-state")).toBe("waiting");
    expect(mocks.invoke.mock.calls.filter(([name]) => name === "submit_popup")).toHaveLength(0);
    window.dispatchEvent(new Event("paste", { bubbles: true, cancelable: true }));
    await flushPromises();
    expect(keys.map(key => key.mock.calls.map(([event]) => event.key))).toEqual([["f", "Escape", "Enter"], [], []]);
    expect(paste.map(route => route.mock.calls.length)).toEqual([1, 0, 0]);
  });

  it("keeps the original dock target and delivers the surviving editor into it after handover", async () => {
    let homeTop = 190;
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      if (this.matches(".content")) return new DOMRect(0, 0, 400, 300);
      if (this.matches(".composer-anchor, .input-wrap")) return new DOMRect(0, homeTop, 400, 80);
      if (this.matches("textarea")) return new DOMRect(0, homeTop, 400, 60);
      if (this.matches(".composer-dock")) return new DOMRect(0, 240, 400, 60);
      return new DOMRect();
    });

    await mountInbox(note("n1"));
    const dock = inbox.getComponent(ComposerDock);
    const section = dock.element;
    const target = dock.get(".composer-dock-target").element;
    const oldOwner = dock.props("owner");
    const clearOld = vi.spyOn(oldOwner, "setComposerDockRef");

    await arrive(note("n2"));
    const field = await type("n1", "draft for n2", "n2");
    await end("n1");
    expect(inbox.getComponent(ComposerDock).element).toBe(section);
    expect(inbox.get(".composer-dock-target").element).toBe(target);
    expect(dock.props("owner")).not.toBe(oldOwner);
    expect(clearOld).toHaveBeenCalledWith(null);

    const content = contentOf("n2");
    content.scrollTop = 120;
    field.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    await flushPromises();
    homeTop = 290;
    content.dispatchEvent(new WheelEvent("wheel", { deltaY: -60, bubbles: true }));
    content.scrollTop = 60;
    content.dispatchEvent(new Event("scroll"));
    await flushPromises();

    // A failed composerLanded check moves the textarea back inline and hides the dock.
    expect(dock.isVisible()).toBe(true);
    expect(dock.get("textarea").element).toBe(field);
    expect(target.contains(field)).toBe(true);
  });

  it("keeps the same find input and logical hit through a representative change and both note shapes", async () => {
    await mountInbox(searchableNote("n1"), searchableNote("n2"), searchableNote("n3"));
    const input = await search("n1");
    for (let i = 0; i < 3; i++) await findKey("g", input);
    input.setSelectionRange(1, 3);

    function expectSearch(representative: string, owners: string[], label: string) {
      expect(searchInput(representative).element).toBe(input);
      expect(document.activeElement).toBe(input);
      expect(input.value).toBe("Find");
      expect([input.selectionStart, input.selectionEnd]).toEqual([1, 3]);
      expect(pane(representative).get(".popup-find-case").attributes("aria-pressed")).toBe("true");
      expectCurrent(representative, "n2", 1, owners.length > 1);
      expect(findCount(representative)).toBe(label);
      expect(findMarks(representative).map(hit =>
        hit.element.closest<HTMLElement>("[data-note-member]")?.dataset.noteMember ?? representative
      )).toEqual(owners.flatMap(id => [id, id]));
    }

    expectSearch("n1", ["n1", "n2", "n3"], "4/6");
    await end("n1");
    expectSearch("n2", ["n2", "n3"], "2/4");
    await end("n3");
    expectSearch("n2", ["n2"], "2/2");
    await arrive(searchableNote("n4"));
    expectSearch("n2", ["n2", "n4"], "2/4");
  });

  it("passively repaints another member's source changes and falls back when the current member leaves", async () => {
    await mountInbox(searchableNote("n1"), searchableNote("n2"), searchableNote("n3"));
    const input = await search("n1");
    for (let i = 0; i < 3; i++) await findKey("g", input);
    const content = pane("n1").get<HTMLElement>(".content").element;
    vi.spyOn(content, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 500, 400));
    content.scrollTop = 193;
    const toggle = pane("n1").get('.ng-head[data-note-member="n3"] .msg-tools button:last-child');

    for (const tag of ["PRE", "DIV"]) {
      await toggle.trigger("click");
      await flushPromises();
      expect(pane("n1").get('[data-find-seg="n3:message"]').element.tagName).toBe(tag);
      expect(pane("n1").get('[data-find-seg="n3:message"]').findAll("[data-popup-find]")).toHaveLength(2);
      expectCurrent("n1", "n2", 1);
      expect(findCount("n1")).toBe("4/6");
      expect(content.scrollTop).toBe(193);
    }

    await end("n2");
    expectCurrent("n1", "n1", 0);
    expect(findCount("n1")).toBe("1/4");
  });

  it("keeps a hidden visit's search dormant while the visible visit handles find keys", async () => {
    await mountInbox(searchableNote("n1"), searchableNote("n9", "other"));
    const hiddenInput = await search("n1");
    await findKey("g", hiddenInput);
    await select("n9");
    expect(pane("n1").isVisible()).toBe(false);
    expect(findMarks("n1")).toHaveLength(0);

    const focusHidden = vi.spyOn(hiddenInput, "focus");
    const activeInput = await search("n9");
    expect(focusHidden).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(activeInput);
    expect(findCount("n9")).toBe("1/2");
    expect(findMarks("n1")).toHaveLength(0);
    await findKey("g", activeInput);
    expect(findCount("n9")).toBe("2/2");
    expect(findCount("n1")).toBe("2/2");
    expect(findMarks("n1")).toHaveLength(0);
    await findKey("Escape", activeInput);
    expect(pane("n9").find(".popup-find-bar").exists()).toBe(false);
    expect(searchInput("n1").element).toBe(hiddenInput);
    expect(hiddenInput.value).toBe("Find");
    expect(findMarks("n1")).toHaveLength(0);

    await select("n1");
    expectCurrent("n1", "n1", 1, false);
    expect(findMarks("n1")).toHaveLength(2);
  });

  it("cleans up a visit's marks and window key listener when the last note leaves", async () => {
    const add = vi.spyOn(window, "addEventListener");
    const remove = vi.spyOn(window, "removeEventListener");
    await mountInbox(searchableNote("n1"));
    await search("n1");
    const segment = pane("n1").get('[data-find-seg="message"]').element;
    expect(segment.querySelectorAll("[data-popup-find]")).toHaveLength(2);
    const dispatchers = add.mock.calls.filter(([event, , options]) => event === "keydown" && options === undefined);
    expect(dispatchers).toHaveLength(1);

    await end("n1");
    expect(paneIds()).toEqual([]);
    expect(segment.querySelectorAll("[data-popup-find]")).toHaveLength(0);
    expect(remove).toHaveBeenCalledWith("keydown", dispatchers[0][1]);
    await findKey("f");
    expect(inbox.find(".popup-find-bar").exists()).toBe(false);
  });

  it("keeps a hidden singleton's frame and draft editor when a second note joins it", async () => {
    await mountInbox(note("n1"), note("n9", "other"));
    const before = frame("n1");
    const field = await type("n1", "half a reply");
    await select("n9");
    await pane("n9").get(".ng-ghost").trigger("click");
    editor("n9").element.focus();
    expect(pane("n1").isVisible()).toBe(false);
    expect(document.activeElement).not.toBe(field);

    await arrive(note("n2"));
    await select("n1");
    expectSameFrame("n1", before);
    expect(editor("n1", "n1").element).toBe(field);
    expect(field.value).toBe("half a reply");
    expect(document.activeElement).toBe(field);
    expect(cardIds("n1")).toEqual(["n1", "n2"]);
    expect(paneIds()).toEqual(["n1", "n9"]);

    await end("n1");
    expectSameFrame("n2", before);
  });

  it("keeps the saved selection when a hidden note's page opens", async () => {
    await mountInbox(note("n1"), note("n9", "other"));
    const field = await type("n1", "half a reply");
    await select("n9");
    await pane("n9").get(".ng-ghost").trigger("click");
    editor("n9").element.focus();
    await arrive(note("n2"));
    await select("n1");

    expect([field.selectionStart, field.selectionEnd]).toEqual([2, 5]);
  });

  it("keeps the footer while switching representatives after the oldest note ends", async () => {
    await mountInbox(note("n1"), note("n2"), note("n3"));
    const before = frame("n1");
    const navbar = pane("n1").get(".navbar");
    const footer = pane("n1").get(".footer");
    const footerAction = footer.get(".note-send");
    expect(navbar.text()).toContain("Project n1");
    const n2 = await type("n1", "second draft", "n2");
    const n3 = await type("n1", "third draft", "n3");

    await end("n1");
    expectSameFrame("n2", before);
    expect(paneIds()).toEqual(["n2"]);
    expect(pane("n2").get(".navbar").text()).toContain("Project n2");
    expect(pane("n2").get(".navbar").element).not.toBe(navbar.element);
    expect(pane("n2").get(".footer").element).toBe(footer.element);
    expect(pane("n2").get(".footer .note-send").element).toBe(footerAction.element);
    expect(cardIds("n2")).toEqual(["n2", "n3"]);
    expect(editor("n2", "n2").element).toBe(n2);
    expect(editor("n2", "n3").element).toBe(n3);
    expectReply(n2, "second draft");
    expectReply(n3, "third draft");
    expect(document.activeElement).toBe(n3);
  });

  it("keeps the visit and its editor when a group becomes a single note", async () => {
    await mountInbox(note("n1"), note("n2"));
    const before = frame("n1");
    const field = await type("n1", "keep this reply", "n2");

    await end("n1");
    expectSameFrame("n2", before);
    expect(paneIds()).toEqual(["n2"]);
    expect(cardIds("n2")).toEqual([]);
    expect(pane("n2").get('[data-note-reply="n2"]').attributes("data-reply-state")).toBe("typing");
    expect(editor("n2").element).toBe(field);
    expectReply(field, "keep this reply");
  });

  it("adds a newcomer to the open visit only when its core can show its card", async () => {
    await mountInbox(note("n1"), note("n2"), note("n3"));
    const before = frame("n1");
    const field = await type("n1", "already typing", "n3");
    field.setSelectionRange(2, 5, "backward");
    const lostFocus = noFocusLoss(field);
    const n1 = bodyRoots("n1", "n1");
    const n2 = bodyRoots("n1", "n2");
    const n3 = editingSurface("n1", "n3");
    let ready!: () => void;
    initGate.set("n4", new Promise<void>(resolve => { ready = resolve; }));

    await arrive(note("n4"));
    expect(core("n4")).toBeDefined();
    expect(cardIds("n1")).toEqual(["n1", "n2", "n3"]);
    expect(paneIds()).toEqual(["n1"]);
    expect(pane("n1").find(".popup-status").exists()).toBe(false);
    ready();
    await flushPromises();
    expectSameFrame("n1", before);
    expect(cardIds("n1")).toEqual(["n1", "n2", "n3", "n4"]);
    expect(paneIds()).toEqual(["n1"]);
    expectSameRoots("n1", "n1", n1);
    expectSameRoots("n1", "n2", n2);
    expectSameEditing("n1", "n3", n3, "already typing");
    expect(lostFocus).not.toHaveBeenCalled();

    await end("n1");
    expectSameFrame("n2", before);
  });

  it("keeps different sessions in independent visits when switching and changing representatives", async () => {
    await mountInbox(note("n1"), note("n2"), note("n9", "other"));
    const group = frame("n1");
    const field = await type("n1", "first session", "n2");
    await select("n9");
    const single = frame("n9");
    const otherField = await type("n9", "other session");
    expect(paneIds()).toEqual(["n1", "n9"]);
    expect(pane("n1").isVisible()).toBe(false);
    expect(pane("n1").attributes("inert")).toBe("true");
    expect(pane("n9").isVisible()).toBe(true);
    expect(pane("n9").attributes("inert")).toBe("false");

    await select("n1");
    expectSameFrame("n1", group);
    expectSameFrame("n9", single);
    expect(pane("n1").isVisible()).toBe(true);
    expect(pane("n1").attributes("inert")).toBe("false");
    expect(pane("n9").isVisible()).toBe(false);
    expect(pane("n9").attributes("inert")).toBe("true");
    expect(inbox.findAll(".inbox-request[data-answer-phase]")).toHaveLength(0);
    expect(editor("n1", "n2").element).toBe(field);
    expect(editor("n9").element).toBe(otherField);
    expectReply(otherField, "other session");

    await end("n1");
    expectSameFrame("n2", group);
    expectSameFrame("n9", single);
  });

  it("restores a backward selection after switching away and back", async () => {
    await mountInbox(note("n1"), note("n9", "other"));
    const field = await type("n1", "a saved selection");
    field.setSelectionRange(2, 5, "backward");

    await select("n9");
    const other = await type("n9", "a separate draft");
    expect(document.activeElement).toBe(other);
    field.setSelectionRange(0, 0);

    await select("n1");
    expect(document.activeElement).toBe(field);
    expect([field.selectionStart, field.selectionEnd, field.selectionDirection]).toEqual([2, 5, "backward"]);
  });

  it("merges two visited notes into the oldest note's visit without replacing either core or losing a draft", async () => {
    const second = note("n2", "other");
    await mountInbox(note("n1"), second);
    const before = frame("n1");
    const firstField = await type("n1", "first draft");
    await select("n2");
    const secondField = await type("n2", "second draft");
    const firstCore = core("n1");
    const secondCore = core("n2");
    await select("n1");

    await arrive({ ...second, agentSessionId: "s1" });
    expectSameFrame("n1", before);
    expect(paneIds()).toEqual(["n1"]);
    expect(cardIds("n1")).toEqual(["n1", "n2"]);
    expect(core("n1")).toBe(firstCore);
    expect(core("n2")).toBe(secondCore);
    expect(editor("n1", "n1").element).toBe(firstField);
    expect(editor("n1", "n2").element.value).toBe("second draft");
    expect(editor("n1", "n2").element).not.toBe(secondField);

    await end("n1");
    expectSameFrame("n2", before);
    expect(editor("n2").element.value).toBe("second draft");
  });

  it("keeps the newer note's visible visit when two visited notes merge", async () => {
    const second = note("n2", "other");
    await mountInbox(note("n1"), second);
    await select("n2");
    const before = frame("n2");
    const field = await type("n2", "keep the visible draft");
    field.setSelectionRange(2, 5, "backward");
    const lostFocus = noFocusLoss(field);
    const editing = editingSurface("n2", "n2");
    mocks.invoke.mockClear();

    await arrive({ ...second, agentSessionId: "s1" });

    expect(paneIds()).toHaveLength(1);
    const representative = paneIds()[0]!;
    expectSameFrame(representative, before);
    expectSameEditing(representative, "n2", editing, "keep the visible draft");
    expect(cardIds(representative)).toEqual(["n1", "n2"]);
    expect(lostFocus).not.toHaveBeenCalled();
    expect(mocks.invoke.mock.calls.filter(([command]) => command === "popup_inbox_activate")).toEqual([]);
  });

  it("keeps the representative banner and opens project todos outside a note-only page", async () => {
    const other = { ...verification, worktree: "/work/second", testProfile: "profile" };
    await mountInbox(note("n1", "s1", { ...verification, testProfile: "profile" }), note("n2", "s1", other), note("n3"));
    const content = contentOf("n1");
    const banner = () => content.querySelector('[data-testid="dev-verification-banner"]')!;
    const sendTodoKey = async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "t", bubbles: true, cancelable: true,
        [isMac ? "metaKey" : "ctrlKey"]: true }));
      await flushPromises();
    };

    expect(cardIds("n1")).toEqual(["n1", "n2", "n3"]);
    expect(content.querySelectorAll('[data-testid="dev-verification-banner"]')).toHaveLength(1);
    expect(content.firstElementChild).toBe(banner());
    expect(banner().querySelector(".dev-worktree")!.textContent).toBe("tree");
    expect(content.querySelector(".todo-section")).toBeNull();
    await sendTodoKey();
    expect(mocks.invoke.mock.calls.filter(([cmd]) => cmd === "open_todos")).toHaveLength(1);

    await end("n1");
    expect(contentOf("n2")).toBe(content);
    expect(content.firstElementChild).toBe(banner());
    expect(banner().querySelector(".dev-worktree")!.textContent).toBe("second");
    expect(content.querySelector(".todo-section")).toBeNull();
    await sendTodoKey();
    expect(mocks.invoke.mock.calls.filter(([cmd]) => cmd === "open_todos")).toHaveLength(2);
  });

  it("prepares a never-opened group's representative when a drop targets its newest note", async () => {
    let ready!: () => void;
    initGate.set("n2", new Promise<void>(resolve => { ready = resolve; }));
    await mountInbox(note("n9", "other"), note("n1"), note("n2"));
    expect(paneIds()).toEqual(["n9"]);

    const row = inbox.get('[data-inbox-row="n1"]').element;
    document.elementFromPoint = () => row;
    try {
      mocks.drop({ payload: { type: "drop", position: { x: 50, y: 80 }, paths: ["/tmp/reply.txt"] } });
      await flushPromises();
    } finally {
      Reflect.deleteProperty(document, "elementFromPoint");
    }
    const representative = core("n1");
    const before = frame("n1");
    expect(paneIds()).toEqual(["n9", "n1"]);
    expect(pane("n1").isVisible()).toBe(false);

    ready();
    await flushPromises();
    expect(pane("n1").isVisible()).toBe(true);
    expect(paneIds()).toEqual(["n9", "n1"]);
    expectSameFrame("n1", before);
    expect(core("n1")).toBe(representative);
    expect(cardIds("n1")).toEqual(["n1", "n2"]);
    expect(pane("n1").get('[data-note-reply="n2"]').text()).toContain("reply.txt");
    expect(pane("n1").get('[data-note-reply="n1"]').text()).not.toContain("reply.txt");
    expect(inbox.find(".inbox-error").exists()).toBe(false);

    await end("n1");
    expectSameFrame("n2", before);
  });
});
