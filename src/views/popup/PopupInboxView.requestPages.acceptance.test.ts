import { config, flushPromises } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { isMac } from "../../lib/platform";
import type { AskRequest, PopupInboxRequest } from "../../lib/types";
import { permission } from "./pageProjection.testkit";
import { useRequestPageInbox } from "./requestPageInbox.testkit";
import PopupRegions from "./PopupRegions.vue";
import { askToSend, holdSubmissions, noteToSend } from "./requestPageSend.testkit";

const answer = (userInput = "", selectedOptions: string[] = []) => ({ userInput, selectedOptions, images: [], files: [] });
const other = (sequence = 8) => askToSend("b", sequence, { agentSessionId: "other" });
const declaration = (requestId: string, page?: string[]) => page ? { requestId, page } : { requestId };
const wire = (serial: number, requestId: string, answers: ReturnType<typeof answer>[], directive?: object) => ({
  serial, command: "submit_popup", args: { requestId, submission: {
    answers, directive,
  } },
});
const receipt = (serial: number, requestId: string) => ({
  serial, command: "submit_popup", args: { requestId, submission: { answers: [answer("", ["Received"])] } },
});

function form(request: PopupInboxRequest): AskRequest {
  if (request.interaction.type !== "ask") throw new Error("Expected a question fixture");
  return request.interaction.request;
}

describe("request pages with the default inbox assembly", () => {
  const rig = useRequestPageInbox(false);
  const { arrive, end, invoke, mountInbox, pane, row, select } = rig;
  const scrollIntoView = Object.getOwnPropertyDescriptor(Element.prototype, "scrollIntoView");
  const stubs = config.global.stubs;
  beforeEach(() => {
    config.global.stubs = { transition: false, "transition-group": false };
    Object.defineProperty(Element.prototype, "scrollIntoView", { configurable: true, value: vi.fn() });
  });
  afterEach(() => {
    config.global.stubs = stubs;
    vi.restoreAllMocks();
    if (scrollIntoView) Object.defineProperty(Element.prototype, "scrollIntoView", scrollIntoView);
    else Reflect.deleteProperty(Element.prototype, "scrollIntoView");
  });
  const rows = () => rig.inbox.findAll(".inbox-row").map(item => item.attributes("data-inbox-row"));
  const current = () => rig.inbox.get('.inbox-request:not([inert="true"])').attributes("data-inbox-request");
  const content = (id: string) => pane(id).get<HTMLElement>(".content").element;
  const cards = (id: string) => pane(id).findAll(".ng-head[data-note-member]").map(head => head.attributes("data-note-member"));
  const ipc = (command: string) => invoke.mock.calls.filter(([name]) => name === command).map(([, args]) => args);
  const declarations = () => ipc("popup_inbox_activate");
  const button = () => pane("q").get<HTMLButtonElement>(".footer .btn-primary").element;
  const qField = () => pane("q").get<HTMLTextAreaElement>(
    ".question-pane[data-note-member=q] textarea, .question-pane:not([data-note-member]) textarea",
  );
  const key = (name: string, target: EventTarget = document.activeElement!) => target.dispatchEvent(
    new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true, [isMac ? "metaKey" : "ctrlKey"]: true }),
  );

  function expectMixed(notes: string[], otherRows: string[] = []) {
    expect(rows()).toEqual(["q", ...otherRows]);
    expect(current()).toBe("q");
    expect(row("q").attributes("aria-current")).toBe("true");
    expect(row("q").find(".inbox-kind").exists()).toBe(false);
    const count = row("q").get('.inbox-row-count[data-kind="note"]');
    expect(count.text()).toBe(String(notes.length));
    expect(count.attributes("title")).toBe(notes.length === 1 ? "+1 note" : `+${notes.length} notes`);
    expect(cards("q")).toEqual([...notes, "q"]);
  }

  async function expectQuestionFindOnce() {
    const owners = pane("q").getComponent(PopupRegions).props("members")
      .filter(member => member.scope!.active.value && member.scope!.windowInput!.value)
      .map(member => member.id);
    expect(owners).toEqual(["q"]);
    expect(key("f")).toBe(false);
    await flushPromises();
    const find = pane("q").get(".popup-find-input").element;
    expect(document.activeElement).toBe(find);
    expect(rig.inbox.findAll(".popup-find-input")).toHaveLength(1);
    find.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await flushPromises();
  }

  async function noteField(face: string, id: string, text: string) {
    const reply = pane(face).get(`[data-note-reply="${id}"]`);
    const open = reply.find("[data-reply-primary]");
    if (open.exists()) await open.trigger("mousedown");
    const field = reply.get<HTMLTextAreaElement>("textarea");
    field.element.focus();
    await field.setValue(text);
    field.element.setSelectionRange(2, 5, "backward");
    return field.element;
  }

  async function seed(...extras: PopupInboxRequest[]) {
    const host = holdSubmissions(rig);
    await mountInbox(noteToSend("n1", 1), noteToSend("n2", 2), askToSend("q", 3), ...extras);
    expectMixed(["n1", "n2"], extras.map(request => request.requestId));
    await qField().setValue("answer to Q");
    return host;
  }

  async function finishNotes(host: ReturnType<typeof holdSubmissions>) {
    for (const id of ["n1", "n2"]) {
      await host.settle(id);
      await host.terminal(id, "popup", "sent");
    }
  }

  function captureCompletion() {
    const seen: (string | null)[] = [];
    const observer = new MutationObserver(records => seen.push(...records.map(record => record.oldValue)));
    observer.observe(rig.inbox.get(".inbox-root").element, { attributeOldValue: true, attributeFilter: ["data-completion-phase"] });
    return { seen, disconnect: () => observer.disconnect() };
  }

  it.each([
    { order: ["n1", "n2", "q"], ledger: [declaration("n1"), declaration("n2"), declaration("n1", ["n1", "n2"]),
      declaration("n1"), declaration("n2"), declaration("q", ["n1", "n2", "q"])] },
    { order: ["q", "n1", "n2"], ledger: [declaration("q"), declaration("n1"), declaration("q", ["n1", "q"]),
      declaration("n1"), declaration("n2"), declaration("q", ["n1", "n2", "q"])] },
    { order: ["n1", "q", "n2"], ledger: [declaration("n1"), declaration("n1"), declaration("q", ["n1", "q"]),
      declaration("n1"), declaration("n2"), declaration("q", ["n1", "n2", "q"])] },
  ] as const)("opens and sends earlier notes delivered in order $order through one visit", async ({ order, ledger }) => {
    const host = holdSubmissions(rig);
    const requests = { n1: noteToSend("n1", 1), n2: noteToSend("n2", 2), q: askToSend("q", 3) };
    await mountInbox();
    await arrive(requests[order[0]]);
    const frame = pane(order[0]).element;
    const scroller = content(order[0]);
    for (const id of order.slice(1)) await arrive(requests[id]);
    expectMixed(["n1", "n2"]);
    expect(declarations()).toEqual(ledger);
    expect(pane("q").element).toBe(frame);
    expect(content("q")).toBe(scroller);
    await expectQuestionFindOnce();
    expect(button().disabled).toBe(true);
    await qField().setValue("release answer");
    expect(button().disabled).toBe(false);

    button().click();
    button().click();
    await flushPromises();
    expect(host.calls).toStrictEqual([receipt(1, "n1")]);
    await finishNotes(host);
    expect(host.calls).toStrictEqual([receipt(1, "n1"), receipt(2, "n2"), wire(3, "q", [answer("release answer")])]);
    const completion = captureCompletion();
    try {
      await host.settle("q");
      expect(rows()).toEqual(["q"]);
      expect(completion.seen).toEqual([]);
      await host.terminal("q", "popup", "sent");
      expect(completion.seen.filter(phase => phase === "waiting")).toHaveLength(1);
    } finally { completion.disconnect(); }
    expect(rows()).toEqual([]);
    expect(ipc("popup_inbox_idle")).toHaveLength(1);
    expect(host.timeline).toEqual([
      ["call", "n1"], ["resolve", "n1"], ["call", "n2"], ["terminal", "n1", "popup", "sent", undefined],
      ["resolve", "n2"], ["call", "q"], ["terminal", "n2", "popup", "sent", undefined],
      ["resolve", "q"], ["terminal", "q", "popup", "sent", undefined],
    ]);
  });

  it.each(["question", "notes"])("keeps the open %s editor, selection and reading anchor when the other kind joins", async opened => {
    const questionFirst = opened === "question";
    const face = questionFirst ? "q" : "n1";
    await mountInbox(...(questionFirst ? [askToSend("q", 3), other()] : [noteToSend("n1", 1), noteToSend("n2", 2), other()]));
    const frame = pane(face).element;
    const scroller = content(face);
    let editor: HTMLTextAreaElement;
    if (questionFirst) {
      await qField().setValue("working answer");
      editor = qField().element;
      editor.focus();
      editor.setSelectionRange(2, 5, "backward");
    } else editor = await noteField(face, "n2", "working reply");
    const before = editor.value;
    const anchor = Array.from(scroller.children).find(child => child.matches(".question-pane, .q-card") && child.contains(editor))!;
    const rect = (top: number, height: number) => new DOMRect(0, top, 400, height);
    vi.spyOn(scroller, "getBoundingClientRect").mockImplementation(() => rect(0, 340));
    vi.spyOn(anchor, "getBoundingClientRect").mockImplementation(() => rect(95 - scroller.scrollTop
      + (questionFirst && scroller.querySelector('.ng-head[data-note-member="n1"]') ? 46 : 0), 120));
    Object.defineProperty(scroller, "scrollHeight", { value: 600 });
    Object.defineProperty(scroller, "clientHeight", { value: 340 });
    scroller.scrollTop = 30;
    const y = anchor.getBoundingClientRect().top;
    invoke.mockClear();
    await arrive(questionFirst ? noteToSend("n1", 1) : askToSend("q", 3));
    const notes = questionFirst ? ["n1"] : ["n1", "n2"];
    expectMixed(notes, ["b"]);
    expect(declarations()).toEqual([...notes.map(id => declaration(id)), declaration("q", [...notes, "q"])]);
    expect(pane("q").element).toBe(frame);
    expect(content("q")).toBe(scroller);
    expect(document.activeElement).toBe(editor);
    expect([editor.value, editor.selectionStart, editor.selectionEnd, editor.selectionDirection]).toEqual([before, 2, 5, "backward"]);
    expect(scroller.scrollTop).toBe(questionFirst ? 76 : 30);
    expect(anchor.getBoundingClientRect().top).toBe(y);
    expect(rig.windowFocus).not.toHaveBeenCalled();
    await expectQuestionFindOnce();
    expect(ipc("submit_popup")).toEqual([]);
  });

  it("holds the visible mixed composition through a second Q and releases it when Q2 leaves", async () => {
    await seed(other());
    const frame = pane("q").element, scroller = content("q");
    const field = qField().element;
    field.focus();
    field.setSelectionRange(2, 5, "backward");
    rig.events.get("popup-inbox-presented")!({ payload: undefined });
    await flushPromises();
    invoke.mockClear();
    await arrive(askToSend("q2", 4));
    await arrive(noteToSend("n3", 5));
    expectMixed(["n1", "n2"], ["q2", "n3", "b"]);
    expect(declarations()).toEqual([]);
    await end("q2");
    expectMixed(["n1", "n2"], ["n3", "b"]);
    expect(declarations()).toEqual([]);
    expect(pane("q").element).toBe(frame);
    expect(content("q")).toBe(scroller);
    expect(document.activeElement).toBe(field);
    expect([field.selectionStart, field.selectionEnd, field.selectionDirection]).toEqual([2, 5, "backward"]);
    await expectQuestionFindOnce();
    expect(ipc("submit_popup")).toEqual([]);
  });

  it.each(["q", "n1"])("removes %s in place and restores the surviving page's input rules", async leaving => {
    const host = holdSubmissions(rig);
    await mountInbox(noteToSend("n1", 1), ...(leaving === "q" ? [noteToSend("n2", 2)] : []), askToSend("q", 3), other());
    expectMixed(leaving === "q" ? ["n1", "n2"] : ["n1"], ["b"]);
    const survivor = leaving === "q" ? "n1" : "q";
    const frame = pane("q").element, scroller = content("q");
    const field = leaving === "q" ? await noteField("q", "n2", "working note") : qField().element;
    scroller.scrollTop = 24;
    invoke.mockClear();
    await end(leaving);
    expect(rows()).toEqual([survivor, "b"]);
    expect(current()).toBe(survivor);
    expect(pane(survivor).element).toBe(frame);
    expect(content(survivor)).toBe(scroller);
    expect(frame.contains(field)).toBe(true);
    expect(scroller.scrollTop).toBe(24);
    expect(declarations()).toEqual(leaving === "q" ? [declaration("n2"), declaration("n1", ["n1", "n2"])] : [declaration("q")]);
    if (leaving === "q") {
      expect(field.value).toBe("working note");
      expect(pane("n1").find(".note-footer").exists()).toBe(true);
    } else {
      expect(pane("q").find("[data-note-member]").exists()).toBe(false);
      expect(button().disabled).toBe(false);
    }
    expect(host.calls).toEqual([]);
  });

  it.each(["notes first", "Q first"])("paints the reversed cold snapshot (%s) as one page without a bystander arrival", async order => {
    const n = noteToSend("n1", 1), q = askToSend("q", 2);
    rig.initialFocus("n1");
    const paint = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(() => new DOMRect(0, 0, 400, 200));
    try { await mountInbox(...(order === "notes first" ? [n, q] : [q, n]), other()); }
    finally { paint.mockRestore(); }
    expectMixed(["n1"], ["b"]);
    expect(declarations()).toEqual([declaration("n1"), declaration("q", ["n1", "q"])]);
    expect(ipc("popup_init")).toEqual((order === "notes first" ? ["n1", "q"] : ["q", "n1"]).map(requestId => ({ requestId })));
    expect(ipc("popup_show_window").map(({ requestId }) => requestId).sort()).toEqual(["b", "n1", "q"]);
    expect(ipc("popup_inbox_finish")).toEqual([{ revision: 1, arrival: false }]);
    expect(row("b").classes()).toContain("unread");
    const navigation = rig.inbox.get(".inbox-navigation").element;
    vi.spyOn(navigation, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 10, 240, 190));
    vi.spyOn(row("b").element, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 300, 240, 80));
    rig.events.get("popup-inbox-presented")!({ payload: undefined });
    await flushPromises();
    expect(navigation.scrollTop).toBe(0);
    expect(rig.inbox.find("[data-arrival-id]").exists()).toBe(false);
    expect(rig.windowFocus).toHaveBeenCalledTimes(1);
    expect(document.activeElement).toBe(qField().element);
    expect(content("q").scrollTop).toBe(0);
    await expectQuestionFindOnce();
    expect(ipc("submit_popup")).toEqual([]);
  });

  it("reports a cold slow Q only after its surface is ready", async () => {
    let ready!: () => void;
    rig.initGate.set("q", new Promise<void>(resolve => { ready = resolve; }));
    await mountInbox(noteToSend("n1", 1), askToSend("q", 2));
    expect(rows()).toEqual([]);
    expect(ipc("popup_init")).toEqual([{ requestId: "n1" }, { requestId: "q" }]);
    expect(ipc("popup_show_window")).toEqual([]);
    expect(declarations()).toEqual([]);
    ready();
    await flushPromises();
    expectMixed(["n1"]);
    expect(declarations()).toEqual([declaration("n1"), declaration("q", ["n1", "q"])]);
    expect(ipc("popup_show_window")).toEqual([{ requestId: "q" }, { requestId: "n1" }]);
    expect(rig.windowFocus).not.toHaveBeenCalled();
  });

  it("keeps an isolated Q's unprefixed find hit when the first note joins", async () => {
    await mountInbox(askToSend("q", 2), other());
    expect(pane("q").find("[data-note-member]").exists()).toBe(false);
    expect(key("f")).toBe(false);
    await flushPromises();
    const find = pane("q").get<HTMLInputElement>(".popup-find-input");
    await find.setValue("Which");
    await flushPromises();
    const hit = () => pane("q").get(".popup-find-hit-current").element.closest("[data-find-seg]")!.getAttribute("data-find-seg");
    expect(hit()).toBe("q-0-msg");
    await arrive(noteToSend("n1", 1));
    expectMixed(["n1"], ["b"]);
    expect(pane("q").get(".popup-find-input").element).toBe(find.element);
    expect(document.activeElement).toBe(find.element);
    expect(find.element.value).toBe("Which");
    expect(hit()).toBe("q:q-0-msg");
  });

  it("folds N into an early Q on snapshot release without a second open or focus", async () => {
    const release = rig.holdSnapshot();
    const q = askToSend("q", 2);
    rig.initialFocus("q");
    await mountInbox();
    await arrive(q);
    expect(declarations()).toEqual([declaration("q")]);
    expect(ipc("popup_show_window")).toEqual([{ requestId: "q" }, { requestId: "q" }]);
    const frame = pane("q").element, scroller = content("q"), field = qField().element;
    field.focus();
    await qField().setValue("typed before snapshot");
    field.setSelectionRange(2, 5, "backward");
    invoke.mockClear();
    await release([noteToSend("n1", 1), q]);
    expectMixed(["n1"]);
    expect(declarations()).toEqual([declaration("n1"), declaration("q", ["n1", "q"])]);
    expect(ipc("popup_show_window")).toEqual([{ requestId: "n1" }]);
    expect(rig.windowFocus).not.toHaveBeenCalled();
    expect(pane("q").element).toBe(frame);
    expect(content("q")).toBe(scroller);
    expect(document.activeElement).toBe(field);
    expect([field.value, field.selectionStart, field.selectionEnd, field.selectionDirection]).toEqual(["typed before snapshot", 2, 5, "backward"]);
    await expectQuestionFindOnce();
  });

  it("keeps B in front when a background session becomes mixed and selects it by a member ID", async () => {
    rig.initialFocus("b");
    await mountInbox(other(0), noteToSend("n1", 1), noteToSend("n2", 2));
    const field = pane("b").get<HTMLTextAreaElement>("textarea");
    field.element.focus();
    await field.setValue("B remains here");
    const frame = pane("b").element;
    invoke.mockClear();
    await arrive(askToSend("q", 3));
    expect(rows()).toEqual(["b", "q"]);
    expect(current()).toBe("b");
    expect(pane("b").element).toBe(frame);
    expect(document.activeElement).toBe(field.element);
    expect(declarations()).toEqual([]);
    rig.events.get("popup-inbox-focus")!({ payload: "n2" });
    await flushPromises();
    expect(current()).toBe("q");
    expect(cards("q")).toEqual(["n1", "n2", "q"]);
    expect(declarations()).toEqual([declaration("n1"), declaration("n2"), declaration("q", ["n1", "n2", "q"])]);
    expect(rig.windowFocus).toHaveBeenCalledTimes(2);
    await expectQuestionFindOnce();
  });

  it("does not hold a mixed page in the mini window as a second Q arrives", async () => {
    await mountInbox(askToSend("q", 2), noteToSend("n1", 1));
    expectMixed(["n1"]);
    await pane("q").get(".btn-later").trigger("click");
    await flushPromises();
    expect(rig.inbox.get(".inbox-root").attributes("data-view")).toBe("collapsed");
    expect(key("Enter", window)).toBe(true);
    invoke.mockClear();
    await arrive(askToSend("q2", 3));
    expect(rows()).toEqual(["n1", "q", "q2"]);
    expect(current()).toBe("q2");
    expect(declarations()).toEqual([declaration("q2")]);
    expect(ipc("submit_popup")).toEqual([]);
  });

  it("leaves permission, Stop, and a question without a session out of the mixed row", async () => {
    const stop = askToSend("stop", 4, { kind: "stop" });
    form(stop).todoQueue = true;
    await mountInbox(noteToSend("n1", 1), askToSend("q", 2), permission("permission", 3), stop,
      askToSend("unkeyed", 5, { agentSessionId: null }));
    expectMixed(["n1"], ["permission", "stop", "unkeyed"]);
    expect(declarations()).toEqual([declaration("n1"), declaration("q", ["n1", "q"])]);
    await expectQuestionFindOnce();
  });

  it("keeps the ready note and shows the failed Q with only a disabled send action", async () => {
    await mountInbox(noteToSend("n1", 1), noteToSend("n2", 2));
    const field = await noteField("n1", "n2", "draft while Q loads");
    const frame = pane("n1").element;
    let fail!: (error: Error) => void;
    rig.initGate.set("q", new Promise<void>((_, reject) => { fail = reject; }));
    invoke.mockClear();
    await arrive(askToSend("q", 3));
    expect(current()).toBe("q");
    expect(declarations()).toEqual([declaration("n1"), declaration("n2"), declaration("q", ["n1", "n2", "q"])]);
    expect(pane("q").get(".question-status[role=status]").text()).toBe("Loading…");
    expect(button().disabled).toBe(true);
    key("Enter", field);
    const logged = vi.spyOn(console, "error").mockImplementation(() => {});
    const error = new Error("form did not load");
    fail(error);
    await flushPromises();
    expect(logged).toHaveBeenCalledWith("popup_init 失败", error);
    expect(pane("q").get(".question-status[role=alert]").text()).toContain("form did not load");
    expect(pane("q").findAll(".footer button").map(item => item.text())).toEqual(["Send"]);
    expect(button().disabled).toBe(true);
    expect(pane("q").element).toBe(frame);
    expect(document.activeElement).toBe(field);
    expect(field.value).toBe("draft while Q loads");
    expect(declarations()).toHaveLength(3);
    expect(ipc("submit_popup")).toEqual([]);
    rig.events.get("popup-inbox-close")!({ payload: undefined });
    await flushPromises();
    expect(rig.inbox.find(".inbox-close-dialog").exists()).toBe(true);
  });

  it("sends the default preset and armed directive with the question last", async () => {
    const host = holdSubmissions(rig);
    const q = askToSend("q", 2);
    form(q).quickReplies = ["A prepared answer"];
    await mountInbox(noteToSend("n1", 1), q);
    expectMixed(["n1"]);
    const open = () => pane("q").get(".qr-trigger").trigger("click");
    await open();
    await pane("q").get('[data-item="mute"]').trigger("click");
    expect(host.calls).toEqual([]);
    await open();
    await pane("q").get('[data-item="preset-0"]').trigger("click");
    await host.settle("n1");
    expect(host.calls).toStrictEqual([receipt(1, "n1"), wire(2, "q", [answer("A prepared answer")], { kind: "mute", scope: "session" })]);
    await host.terminal("n1", "popup", "sent");
    await host.settle("q");
    await host.terminal("q", "popup", "sent");
    expect(rows()).toEqual([]);
  });

  it.each([false, true])("submits both questions by their own indices (strict and vertical: %s)", async strict => {
    const q = askToSend("q", 2);
    form(q).selectOnly = strict;
    form(q).questions = ["First", "Second"].map(message => ({ message, predefinedOptions: [{ text: message, recommended: false }] }));
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation(async (command, ...args) => {
      const result = await original(command, ...args);
      return command === "popup_init" && args[0].requestId === "q" ? { ...result, verticalQuestions: strict, popupSubmitKey: "cmdEnter" } : result;
    });
    const host = holdSubmissions(rig);
    await mountInbox(noteToSend("n1", 1), q);
    expectMixed(["n1"]);
    const submit = () => pane("q").findAll<HTMLButtonElement>(".footer button").find(item => item.text().startsWith("Submit"))!.element;
    if (strict) {
      await pane("q").get('.q-card[data-q-index="1"]').trigger("mousedown");
      await pane("q").get('.q-card[data-q-index="0"] .option').trigger("click");
      expect(submit().disabled).toBe(true);
      await pane("q").get('.q-card[data-q-index="1"] .option').trigger("click");
    } else {
      await qField().setValue("first answer");
      key("Enter", qField().element);
      await flushPromises();
      expect(host.calls).toEqual([]);
      expect(pane("q").get(".q-label").text()).toContain("2/2");
      await qField().setValue("second answer");
    }
    submit().click();
    await flushPromises();
    await host.settle("n1");
    expect(host.calls).toStrictEqual([receipt(1, "n1"), wire(2, "q", strict
      ? [answer("", ["First"]), answer("", ["Second"])] : [answer("first answer"), answer("second answer")])]);
    await host.terminal("n1", "popup", "sent");
    await host.settle("q");
    await host.terminal("q", "popup", "sent");
    expect(rows()).toEqual([]);
  });

  it.each(["n2", "q"])("keeps unsent content and attaches a refusal to %s", async failed => {
    const host = await seed();
    const draft = await noteField("q", "n2", "reply to keep");
    button().click();
    await flushPromises();
    await host.settle("n1");
    await host.terminal("n1", "popup", "sent");
    if (failed === "q") {
      await host.settle("n2");
      await host.terminal("n2", "popup", "sent");
    }
    await host.settle(failed, "refused by the host");
    expect(host.calls).toStrictEqual([receipt(1, "n1"), wire(2, "n2", [answer("reply to keep")]),
      ...(failed === "q" ? [wire(3, "q", [answer("answer to Q")])] : [])]);
    expect(qField().element.value).toBe("answer to Q");
    expect(pane("q").get(failed === "q" ? ".popup-submission-error" : '[data-note-reply="n2"] .ng-error').text()).toContain("refused by the host");
    if (failed === "n2") expect(draft.value).toBe("reply to keep");
    expect(rig.inbox.find("[data-completion-phase]").exists()).toBe(false);
  });

  it("does not use a note receipt when the Q is answered on the phone during N2", async () => {
    const host = await seed(other());
    button().click();
    await flushPromises();
    await host.settle("n1");
    await host.terminal("n1", "popup", "sent");
    const completion = captureCompletion();
    try {
      await host.terminal("q", "phone");
      await host.settle("n2");
      await host.terminal("n2", "popup", "sent");
      expect(host.calls).toStrictEqual([receipt(1, "n1"), receipt(2, "n2")]);
      expect(current()).toBe("b");
      expect(completion.seen).not.toContain("out");
      expect(rig.inbox.get(".inbox-root").attributes("data-completion-phase")).toBeUndefined();
    } finally { completion.disconnect(); }
  });

  it("does not animate an accepted Q invoke using only the notes' sent receipts", async () => {
    const host = await seed(other());
    button().click();
    await flushPromises();
    await finishNotes(host);
    const completion = captureCompletion();
    try {
      await host.settle("q");
      await host.terminal("q", "popup");
      expect(host.calls).toStrictEqual([receipt(1, "n1"), receipt(2, "n2"), wire(3, "q", [answer("answer to Q")])]);
      expect(current()).toBe("b");
      expect(completion.seen).toEqual([]);
    } finally { completion.disconnect(); }
  });

  it("finishes the question batch while the late note is open in its own visit", async () => {
    const host = await seed();
    const frame = pane("q").element;
    button().click();
    await flushPromises();
    await host.settle("n1");
    await host.terminal("n1", "popup", "sent");
    await arrive(noteToSend("n3", 4));
    await select("n3");
    const lateFrame = pane("n3").element;
    expect(lateFrame).not.toBe(frame);
    await rig.openReply("n3");
    const field = pane("n3").get<HTMLTextAreaElement>("textarea");
    field.element.focus();
    await field.setValue("later reply");
    await host.settle("n2");
    await host.terminal("n2", "popup", "sent");
    expect(host.ids()).toEqual(["n1", "n2", "q"]);
    await host.settle("q");
    await host.terminal("q", "popup", "sent");
    expect(host.calls).toStrictEqual([receipt(1, "n1"), receipt(2, "n2"), wire(3, "q", [answer("answer to Q")])]);
    expect(rows()).toEqual(["n3"]);
    expect(pane("n3").element).toBe(lateFrame);
    expect(pane("n3").get("textarea").element).toBe(field.element);
    expect(document.activeElement).toBe(field.element);
    expect(field.element.value).toBe("later reply");
    expect(rig.inbox.find("[data-completion-phase]").exists()).toBe(false);
  });

  it("keeps B's frame, focus and content when the source batch ends", async () => {
    const host = await seed(other());
    button().click();
    await flushPromises();
    await host.settle("n1");
    await host.terminal("n1", "popup", "sent");
    await select("b");
    const frame = pane("b").element, field = pane("b").get<HTMLTextAreaElement>("textarea");
    field.element.focus();
    await field.setValue("B's own draft");
    invoke.mockClear();
    const completion = captureCompletion();
    try {
      await host.settle("n2");
      await host.terminal("n2", "popup", "sent");
      await host.settle("q");
      await host.terminal("q", "popup", "sent");
      expect(rows()).toEqual(["b"]);
      expect(pane("b").element).toBe(frame);
      expect(document.activeElement).toBe(field.element);
      expect(field.element.value).toBe("B's own draft");
      expect(completion.seen).toEqual([]);
      expect(declarations()).toEqual([]);
    } finally { completion.disconnect(); }
  });

  it("freezes the cancel confirmation before N3 arrives and never borrows its notes' receipt", async () => {
    const host = await seed();
    const frame = pane("q").element;
    await pane("q").get(".footer > button:first-child").trigger("click");
    expect(rig.inbox.get(".page-cancel-dialog").text()).toContain("2 notes");
    await arrive(noteToSend("n3", 4));
    expect(rig.inbox.get(".page-cancel-dialog").text()).toContain("2 notes");
    await rig.inbox.get(".page-cancel-apply").trigger("click");
    await finishNotes(host);
    expect(host.calls).toStrictEqual([receipt(1, "n1"), receipt(2, "n2")]);
    expect(ipc("cancel_popup")).toEqual([{ requestId: "q" }]);
    expect(cards("q")).toEqual(["n1", "n2", "q"]);
    expect(row("n3").classes()).toContain("unread");
    await host.terminal("q", "popup");
    expect(rows()).toEqual(["n3"]);
    expect(pane("n3").element).not.toBe(frame);
    expect(rig.inbox.find("[data-completion-phase]").exists()).toBe(false);
  });
});
