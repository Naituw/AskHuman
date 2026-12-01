import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import { isMac } from "../../lib/platform";
import type { DevVerificationInfo, PopupInboxRequest, PopupInit } from "../../lib/types";
import PopupInboxView from "../PopupInboxView.vue";
import PopupMember from "./PopupMember.vue";
import type { DragPayload } from "./inboxDrop";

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
  const cardIds = (id: string) => pane(id).findAll(".content .ng-head[data-note-member]").map(head => head.attributes("data-note-member"));
  const reply = (representative: string, member: string) =>
    pane(representative).get(`.content [data-note-reply][data-note-member="${member}"]`);
  const editor = (representative: string, member?: string) => (member ? reply(representative, member) : pane(representative)).get<HTMLTextAreaElement>("textarea");
  const core = (id: string) => inbox.findAllComponents(PopupMember).find(member => member.props("scope").requestId === id)!.vm.$.uid;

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
    if (card) {
      const field = reply(representative, card);
      if (field.attributes("data-reply-state") !== "typing") {
        await field.get("[data-reply-primary]").trigger("mousedown", { button: 0 });
        await flushPromises();
      }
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
    expect(segment.dataset.noteMember ?? segment.closest<HTMLElement>("[data-inbox-request]")!.dataset.inboxRequest).toBe(ownerId);
    expect(segment.dataset.findSeg).toBe(grouped ? `${ownerId}:message` : "message");
    expect(Array.from(segment.querySelectorAll("[data-popup-find]")).indexOf(current)).toBe(occurrence);
  }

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
        hit.element.closest<HTMLElement>("[data-find-seg]")!.dataset.noteMember ?? representative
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
    const toggle = pane("n1").get('.msg-tools[data-note-member="n3"] button:last-child');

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

  // Known defect: restoreFocus is followed by focusBack, which puts the caret at the end. Turn this into a plain it after P2c fixes it.
  it.fails("keeps the saved selection when a hidden note's page opens", async () => {
    await mountInbox(note("n1"), note("n9", "other"));
    const field = await type("n1", "half a reply");
    await select("n9");
    editor("n9").element.focus();
    await arrive(note("n2"));
    await select("n1");

    expect([field.selectionStart, field.selectionEnd]).toEqual([2, 5]);
  });

  it("changes the representative regions in place when the oldest note ends", async () => {
    await mountInbox(note("n1"), note("n2"), note("n3"));
    const before = frame("n1");
    const navbar = pane("n1").get(".navbar");
    const footer = pane("n1").get(".footer");
    expect(navbar.text()).toContain("Project n1");
    const n2 = await type("n1", "second draft", "n2");
    const n3 = await type("n1", "third draft", "n3");

    await end("n1");
    expectSameFrame("n2", before);
    expect(paneIds()).toEqual(["n2"]);
    expect(pane("n2").get(".navbar").text()).toContain("Project n2");
    expect(pane("n2").get(".navbar").element).not.toBe(navbar.element);
    expect(pane("n2").get(".footer").element).not.toBe(footer.element);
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
    expect(pane("n2").find("[data-note-reply]").exists()).toBe(false);
    expect(editor("n2").element).toBe(field);
    expectReply(field, "keep this reply");
  });

  it("adds a newcomer to the open visit only when its core can show its card", async () => {
    await mountInbox(note("n1"), note("n2"), note("n3"));
    const before = frame("n1");
    const field = await type("n1", "already typing", "n3");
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
    expect(editor("n1", "n3").element).toBe(field);
    expectReply(field, "already typing");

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

  it("merges two visited notes into the oldest note's visit without replacing either core or losing a draft", async () => {
    const second = note("n2", "other");
    await mountInbox(note("n1"), second);
    const before = frame("n1");
    const firstField = await type("n1", "first draft");
    await select("n2");
    await type("n2", "second draft");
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

    await end("n1");
    expectSameFrame("n2", before);
    expect(editor("n2").element.value).toBe("second draft");
  });

  it("shows one development banner on a page whose notes all carry it", async () => {
    await mountInbox(note("n1", "s1", verification), note("n2", "s1", verification));
    expect(cardIds("n1")).toEqual(["n1", "n2"]);
    expect(pane("n1").findAll('[data-testid="dev-verification-banner"]')).toHaveLength(1);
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
