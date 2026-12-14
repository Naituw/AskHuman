import { flushPromises } from "@vue/test-utils";
import { describe, expect, it, vi } from "vitest";
import { isMac, primaryShortcutLabel } from "../../lib/platform";
import type { PopupInboxRequest } from "../../lib/types";
import { note, question } from "./pageProjection.testkit";
import { useRequestPageInbox } from "./requestPageInbox.testkit";
import PopupRegions from "./PopupRegions.vue";
import ArmedDirectiveBar from "./ArmedDirectiveBar.vue";

function ask(id: string, sequence: number, patch?: Partial<PopupInboxRequest>) {
  const request = question(id, sequence, patch);
  if (request.interaction.type !== "ask") throw new Error("Expected a question");
  request.interaction.request.selectOnly = false;
  return request;
}

function deferred() {
  let release!: () => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<void>((resolve, fail) => { release = resolve; reject = fail; });
  return { promise, release, reject };
}

function shortcut(key: string, target: EventTarget = window) {
  target.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, [isMac ? "metaKey" : "ctrlKey"]: true }));
}

describe("request page visits", () => {
  const rig = useRequestPageInbox(true);
  const { arrive, end, invoke, mountInbox, pane, row, select } = rig;
  const requestRows = () => rig.inbox.findAll(".inbox-row").map(entry => entry.attributes("data-inbox-row"));
  const frame = (id: string) => [pane(id).element, pane(id).get(".content").element];
  function expectFrame(id: string, before: ReturnType<typeof frame>) {
    const [paneElement, contentElement] = frame(id);
    expect(paneElement).toBe(before[0]);
    expect(contentElement).toBe(before[1]);
  }
  const scroller = (id: string) => pane(id).get(".content").element;
  const activation = "popup_inbox_activate";
  const publishedRows = () => invoke.mock.calls.filter(([cmd]) => cmd === "popup_inbox_rows").map(([, args]) => args.rows);

  function verticalAsk(id: string, sequence: number) {
    const request = ask(id, sequence);
    if (request.interaction.type !== "ask") throw new Error("Expected a question fixture");
    request.interaction.request.questions.push({ message: "Second question", predefinedOptions: [] });
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation(async (command, ...args) => {
      const response = await original(command, ...args);
      return command === "popup_init" && args[0].requestId === id ? { ...response, verticalQuestions: true } : response;
    });
    return request;
  }

  function expectDeclarations(...calls: [string, string[]?][]) {
    const ledger = invoke.mock.calls.filter(([command]) => command === activation)
      .map(([command, args], index) => ({ number: index + 1, id: args.requestId, command, args }));
    expect(ledger).toEqual(calls.map(([id, page], index) => ({
      number: index + 1, id, command: activation, args: page ? { requestId: id, page } : { requestId: id },
    })));
    invoke.mockClear();
  }

  it.each([false, true])("keeps every arrival folded as a page forms and dissolves (persistent %s)", async persistent => {
    if (persistent) rig.workspace();
    rig.initialFocus("n1");
    await mountInbox(note("n1", 1));
    const expectQuiet = (count: number) => {
      expect(pane("n1").findAll(".ng-ghost")).toHaveLength(count);
      expect(pane("n1").find("textarea").exists()).toBe(false);
      expect(document.activeElement).not.toBeInstanceOf(HTMLTextAreaElement);
    };
    expectQuiet(1);
    await arrive(note("n2", 2));
    expectQuiet(2);
    await arrive(note("n3", 3));
    expectQuiet(3);
    await end("n3");
    await end("n2");
    expectQuiet(1);
  });

  it("keeps an explicitly folded single draft closed when a new note joins", async () => {
    await mountInbox(note("n1", 1));
    const { field } = await type("n1", "reply draft", "n1");
    field.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await flushPromises();
    const slot = pane("n1").get('[data-note-reply="n1"]');
    expect(slot.attributes("data-reply-state")).toBe("waiting");
    expect(document.activeElement).toBe(slot.get("[data-reply-primary]").element);
    await arrive(note("n2", 2));
    expect(slot.attributes("data-reply-state")).toBe("waiting");
    expect(pane("n1").get('[data-note-reply="n2"]').attributes("data-reply-state")).toBe("quiet");
    await rig.openReply("n1");
    expect(document.activeElement).toBe(field);
    expect(field.value).toBe("reply draft");
  });

  it.each([false, true])("keeps files inside their own note without a count heading or inline todos (persistent %s)", async persistent => {
    if (persistent) rig.workspace();
    const first = note("n1", 1);
    const second = note("n2", 2);
    for (const item of [first, second]) {
      if (item.interaction.type !== "ask") throw new Error("Expected a note");
      const message = item.interaction.request.message;
      message.files = [{ path: "/tmp/photo.png", name: "photo.png", size: 12, isImage: true }];
      if (item === second) message.text = "";
    }
    rig.initialFocus("n1");
    await mountInbox(first);
    const page = pane("n1");
    const file = page.get(".note-message .attachment").element;
    expect(page.find(".note-head .msg-tools").exists()).toBe(true);
    expect(page.find(".att-caption, .content > .msg-tools, .todo-section").exists()).toBe(false);
    await arrive(second);
    expect(page.get('.note-message[data-note-member="n1"] .attachment').element).toBe(file);
    expect(page.get('.note-message[data-note-member="n2"] .attachment').text()).toContain("photo.png");
    expect(page.find('.ng-head[data-note-member="n2"] .msg-tools').exists()).toBe(false);
    expect(page.find(".att-caption, .content > .msg-tools, .todo-section").exists()).toBe(false);
    await arrive(ask("q1", 3));
    expect(pane("q1").find(".todo-section").exists()).toBe(true);
    await end("q1");
    expect(pane("n1").find(".todo-section").exists()).toBe(false);
  });

  async function slowQuestion() {
    await mountInbox(note("n1", 1), note("n2", 2));
    const existing = frame("n1");
    const navbar = pane("n1").get(".navbar").element;
    const typing = await type("n1", "keep the note draft", "n2");
    const init = deferred();
    rig.initGate.set("q1", init.promise);
    invoke.mockClear();
    await arrive(ask("q1", 3));
    expectDeclarations(["n1"], ["n2"], ["q1", ["n1", "n2", "q1"]]);
    return { existing, navbar, typing, init };
  }

  function expectNoQuestionActions(label = "Send") {
    const current = pane("q1");
    const buttons = current.findAll<HTMLButtonElement>(".footer button");
    expect(buttons.map(button => [button.text(), button.element.disabled])).toEqual([[label, true]]);
    expect(current.find(".footer kbd").exists()).toBe(false);
    buttons[0].element.click();
    expect(pane("q1").findComponent(ArmedDirectiveBar).exists()).toBe(false);
    shortcut("Enter", document.activeElement!);
    expect(invoke.mock.calls.filter(([command]) => command === "submit_popup")).toEqual([]);
  }

  async function type(representative: string, message: string, member?: string) {
    const target = member === undefined ? pane(representative) : pane(representative).get(`[data-note-reply="${member}"]`);
    if (member && target.attributes("data-reply-state") !== "typing") await rig.openReply(member);
    const field = target.get<HTMLTextAreaElement>("textarea");
    field.element.focus();
    await field.setValue(message);
    field.element.setSelectionRange(2, 5, "backward");
    const focusLoss = vi.fn();
    field.element.addEventListener("blur", focusLoss);
    field.element.addEventListener("focusout", focusLoss);
    return { field: field.element, parent: field.element.parentElement, focusLoss, message };
  }

  function expectEditing(id: string, before: Awaited<ReturnType<typeof type>>) {
    expect(pane(id).element.contains(before.field)).toBe(true);
    expect(before.field.parentElement).toBe(before.parent);
    expect(document.activeElement).toBe(before.field);
    expect([before.field.value, before.field.selectionStart, before.field.selectionEnd, before.field.selectionDirection])
      .toEqual([before.message, 2, 5, "backward"]);
    expect(before.focusLoss).not.toHaveBeenCalled();
  }

  it("a note visit acquires a question in place", async () => {
    vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    await mountInbox(note("n1", 1), note("n2", 2));
    const existing = frame("n1");
    const typing = await type("n1", "preserve the draft", "n2");
    const setCaret = vi.spyOn(typing.field, "setSelectionRange");
    const recordMotion = vi.fn();
    const observeMotion = new MutationObserver(recordMotion);
    observeMotion.observe(existing[0], { attributes: true, attributeFilter: ["data-answer-phase"] });
    invoke.mockClear();
    try {
      await arrive(ask("q1", 3));
      expectDeclarations(["n1"], ["n2"], ["q1", ["n1", "n2", "q1"]]);
      expect(recordMotion).not.toHaveBeenCalled();
      expectFrame("q1", existing);
      expectEditing("q1", typing);
      expect(requestRows()).toEqual(["q1"]);
      expect(row("q1").attributes("aria-current")).toBe("true");
      expect(setCaret).not.toHaveBeenCalled();
      expect(pane("q1").findAll(".ng-card-enter")).toHaveLength(0);
    } finally { observeMotion.disconnect(); }
  });

  it.each([
    { member: "q1", representative: "n1", notes: [note("n1", 1), note("n2", 2)], calls: [["n2"], ["n1", ["n1", "n2"]]] },
    { member: "q1", representative: "n2", notes: [note("n2", 2)], calls: [["n2"]] },
    { member: "n1", representative: "q1", notes: [note("n1", 1)], calls: [["q1"]] },
  ] satisfies { member: string; representative: string; notes: PopupInboxRequest[]; calls: [string, string[]?][] }[])
    ("a surviving visit drops $member and keeps $representative", async ({ member, representative, notes, calls }) => {
      await mountInbox(...notes);
      await arrive(ask("q1", 3));
      const existing = frame("q1");
      invoke.mockClear();
      await end(member);
      expectDeclarations(...calls);
      expectFrame(representative, existing);
      expect(pane(representative).attributes("data-answer-phase")).toBeUndefined();
    });

  it("leaves a newer note unread in its own row without changing the open question", async () => {
    await mountInbox(ask("q1", 1));
    const existing = frame("q1");
    const typing = await type("q1", "answer in progress");
    scroller("q1").scrollTop = 23;
    invoke.mockClear();
    await arrive(note("n1", 2));
    expectDeclarations();
    expect(requestRows()).toEqual(["q1", "n1"]);
    expect(row("n1").classes()).toContain("unread");
    expect(row("n1").get(".inbox-kind").text()).toBe("Note");
    expectFrame("q1", existing);
    expectEditing("q1", typing);
    expect(scroller("q1").scrollTop).toBe(23);
    expect(scroller("q1").querySelector("[data-note-member]")).toBeNull();
  });

  it("opens the late row independently from a slow and then snoozed question", async () => {
    const { existing, init } = await slowQuestion();
    await arrive(note("n3", 4));
    expect(requestRows()).toEqual(["q1", "n3"]);
    expect(row("n3").get(".inbox-kind").text()).toBe("Note");
    const lateRow = row("n3").element;
    await arrive(note("n4", 5));
    expect(row("n3").element).toBe(lateRow);
    expect(row("n3").get(".inbox-kind").text()).toBe("Notes ×2");
    expect(row("n3").classes()).toContain("unread");
    expect(pane("q1").get(".question-status").text()).toBe("Loading…");
    expect(pane("q1").findAll(".ng-head").map(card => card.attributes("data-note-member"))).toEqual(["n1", "n2"]);
    expectDeclarations();

    init.release();
    await flushPromises();
    await pane("q1").get(".btn-later").trigger("click");
    await flushPromises();
    const late = frame("n3");
    expect(late[0]).not.toBe(existing[0]);
    expect(row("q1").classes()).toContain("secondary");
    expect(row("n3").classes()).not.toContain("secondary");
    expect(row("n3").attributes("aria-current")).toBe("true");
    expectDeclarations(["n4"], ["n3", ["n3", "n4"]]);

    rig.events.get("popup-inbox-focus")!({ payload: "n2" });
    await flushPromises();
    expectFrame("q1", existing);
    expect(row("q1").classes()).toContain("secondary");
    expect(row("q1").attributes("aria-current")).toBe("true");
    expectDeclarations(["n1"], ["n2"], ["q1", ["n1", "n2", "q1"]]);
    rig.events.get("popup-inbox-focus")!({ payload: "n4" });
    await flushPromises();
    expectFrame("n3", late);
    expect(rig.inbox.findAll('.inbox-row[aria-current="true"]').map(entry => entry.attributes("data-inbox-row"))).toEqual(["n3"]);
    expectDeclarations(["n4"], ["n3", ["n3", "n4"]]);
    shortcut("f");
    await flushPromises();
    const find = pane("n3").get(".popup-find-input");
    await find.setValue("Note");
    expect(pane("n3").findAll("[data-popup-find]").map(hit => hit.element.closest("[data-find-seg]")!.getAttribute("data-find-seg")))
      .toEqual(["n3:message", "n4:message"]);
  });

  it("redeclares and anchors an open late visit when an external Q end reunites the notes", async () => {
    await mountInbox(note("n1", 1), note("n2", 2), ask("q1", 3), note("n3", 4), note("n4", 5));
    await select("n3");
    const existing = frame("n3");
    const content = scroller("n3");
    const typing = await type("n3", "typing on the late page", "n4");
    const anchor = pane("n3").get('[data-note-reply="n4"]').element;
    vi.spyOn(content, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 400, 300));
    vi.spyOn(anchor, "getBoundingClientRect").mockImplementation(() => new DOMRect(0, 70 - content.scrollTop
      + (content.querySelector('[data-note-member="n1"]') ? 50 : 0), 400, 100));
    Object.defineProperty(content, "scrollHeight", { value: 800 });
    Object.defineProperty(content, "clientHeight", { value: 300 });
    content.scrollTop = 20;
    invoke.mockClear();
    await end("q1");
    expectDeclarations(["n2"], ["n3"], ["n4"], ["n1", ["n1", "n2", "n3", "n4"]]);
    expect(requestRows()).toEqual(["n1"]);
    expectFrame("n1", existing);
    expectEditing("n1", typing);
    expect(content.scrollTop).toBe(70);
    expect(row("n1").attributes("aria-current")).toBe("true");

    await arrive(ask("q2", 6));
    expectDeclarations(["n1"], ["n2"], ["n3"], ["n4"], ["q2", ["n1", "n2", "n3", "n4", "q2"]]);
    expectFrame("q2", existing);
    expectEditing("q2", typing);
    expect(content.scrollTop).toBe(70);
    expect(row("q2").attributes("aria-current")).toBe("true");

    rig.events.get("popup-inbox-close")!({ payload: undefined });
    await flushPromises();
    expect(document.activeElement).toBe(rig.inbox.get(".inbox-continue").element);
    await rig.inbox.get(".inbox-continue").trigger("click");
    await flushPromises();
    expect(document.activeElement).toBe(typing.field);
    expect([typing.field.selectionStart, typing.field.selectionEnd, typing.field.selectionDirection]).toEqual([2, 5, "backward"]);
  });

  it("keeps the edited side of a notes visit when an older Q splits it", async () => {
    await mountInbox(note("n1", 1), note("n3", 3), note("n4", 4));
    const existing = frame("n1");
    const typing = await type("n1", "keep editing the late note", "n4");
    invoke.mockClear();
    await arrive(ask("q1", 2));
    expectDeclarations(["n4"], ["n3", ["n3", "n4"]]);
    expect(requestRows()).toEqual(["q1", "n3"]);
    expect(row("q1").classes()).toContain("unread");
    expect(row("n3").attributes("aria-current")).toBe("true");
    expectFrame("n3", existing);
    expectEditing("n3", typing);
  });

  it("keeps an unfocused open reply on the same visit when Q absorbs it", async () => {
    await mountInbox(note("n3", 4), note("n4", 5));
    const existing = frame("n3");
    const typing = await type("n3", "open reply", "n3");
    const appBlur = vi.spyOn(document, "hasFocus").mockReturnValue(false);
    try { typing.field.blur(); }
    finally { appBlur.mockRestore(); }
    expect(pane("n3").get('[data-note-reply="n3"]').attributes("data-reply-state")).toBe("typing");
    await arrive(ask("q2", 6));
    expectFrame("q2", existing);
    const reply = pane("q2").get('[data-note-reply="n3"]');
    expect(reply.attributes("data-reply-state")).toBe("typing");
    expect(reply.get("textarea").element).toBe(typing.field);
    expect(document.activeElement).not.toBe(typing.field);
  });

  it("absorbs the late group in the background without taking the foreground visit", async () => {
    await mountInbox(note("n3", 4), note("n4", 5), ask("b", 6, { agentSessionId: "other" }));
    const late = frame("n3");
    const draft = await type("n3", "draft stays on n4", "n4");
    await select("b");
    await rig.inbox.get('.inbox-entry:has([data-inbox-row="n3"]) .flag-archive').trigger("click");
    await flushPromises();
    expect(row("n3").classes()).toContain("secondary");
    const foreground = frame("b");
    const typing = await type("b", "still on B");
    invoke.mockClear();
    await arrive(ask("q2", 7));
    expect(requestRows()).toEqual(["q2", "b"]);
    expect(row("q2").classes()).not.toContain("secondary");
    expectDeclarations();
    expectFrame("b", foreground);
    expectEditing("b", typing);
    expect(row("b").attributes("aria-current")).toBe("true");
    rig.events.get("popup-inbox-focus")!({ payload: "n4" });
    await flushPromises();
    expectFrame("q2", late);
    expect(pane("q2").get('[data-note-reply="n4"] textarea').element).toBe(draft.field);
    expect(draft.field.value).toBe("draft stays on n4");
    expectDeclarations(["n3"], ["n4"], ["q2", ["n3", "n4", "q2"]]);
  });

  it("opens an absorbed remembered member from the mini window after the competing Q ends", async () => {
    await mountInbox(ask("b", 0, { agentSessionId: "other" }), note("n1", 1), ask("q1", 2), ask("q2", 3));
    await select("q1");
    await select("n1");
    for (const id of ["b", "q1", "q2", "n1"]) {
      await rig.inbox.get(`.inbox-entry:has([data-inbox-row="${id}"]) .flag-archive`).trigger("click");
      await flushPromises();
    }
    expect(rig.inbox.get(".inbox-root").attributes("data-view")).toBe("collapsed");
    await end("q2");
    expect(requestRows()).toEqual(["b", "q1"]);
    expect(row("b").classes()).not.toContain("unread");
    expect(row("q1").classes()).not.toContain("unread");
    await rig.inbox.get(".mini-expand").trigger("click");
    await flushPromises();
    expect(row("q1").attributes("aria-current")).toBe("true");
    expect(row("q1").classes()).toContain("secondary");
  });

  it("gives the question its own last card head and time without a receipt control", async () => {
    const q = ask("q1", 3, { createdAtMs: new Date(2026, 11, 2, 14, 31).getTime() });
    await mountInbox(note("n1", 1), note("n2", 2), q);
    const heads = pane("q1").findAll(".ng-head");
    expect(heads.map(head => head.attributes("data-note-member"))).toEqual(["n1", "n2", "q1"]);
    expect(heads[2].get(".ng-time").attributes("title")).toBe(new Date(q.createdAtMs!).toLocaleString());
    expect(heads[2].get(".question-card-tag").text()).toBe("Question");
    expect(heads[2].find(".question-card-tag svg circle").exists()).toBe(true);
    expect(heads[2].findAll("svg")).toHaveLength(1);
    for (const head of heads) expect(head.find("button:not(.msg-tools button)").exists()).toBe(false);
  });

  it("keeps the relative time and the original card shape when only the question remains", async () => {
    await mountInbox(note("n1", 1), ask("q1", 2));
    const original = frame("q1");
    await end("n1");
    expectFrame("q1", original);
    expect(pane("q1").find(".brand-time").exists()).toBe(true);
    expect(pane("q1").find(".ng-head, [data-note-member], .ng-flat").exists()).toBe(false);
  });

  it.each(["ready on arrival", "slow init"])("fades in only the question after %s", async timing => {
    vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    await mountInbox(note("n1", 1), note("n2", 2));
    const init = deferred();
    if (timing === "slow init") rig.initGate.set("q1", init.promise);
    await arrive(ask("q1", 3));
    if (timing === "slow init") {
      expect(pane("q1").find(".ng-question-enter").exists()).toBe(false);
      expect(pane("q1").get(".question-status").text()).toBe("Loading…");
      init.release();
      await flushPromises();
    }
    const roots = pane("q1").findAll('.content > [data-note-member="q1"]');
    expect(roots.length).toBeGreaterThan(0);
    for (const root of roots) expect(root.classes()).toContain("ng-question-enter");
    expect(pane("q1").get(".todo-section").classes()).toContain("ng-question-enter");
    expect(pane("q1").findAll('.ng-question-enter[data-note-member="n1"], .ng-question-enter[data-note-member="n2"], .ng-card-enter').length).toBe(0);
    const finished = new Event("animationend", { bubbles: true });
    Object.defineProperty(finished, "animationName", { value: "ng-card-fade" });
    roots[0].element.dispatchEvent(finished);
    await flushPromises();
    expect(pane("q1").find(".ng-question-enter").exists()).toBe(false);
  });

  it.each(["initial paint", "reduced motion"])("does not animate the question on %s", async mode => {
    vi.stubGlobal("matchMedia", () => ({ matches: mode === "reduced motion", addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    const n1 = note("n1", 1), q = ask("q1", 2);
    if (mode === "initial paint") await mountInbox(n1, q);
    else { await mountInbox(n1); await arrive(q); }
    expect(pane("q1").find(".ng-question-enter").exists()).toBe(false);
  });

  it("does not replay the question fade when a visit regains its flat layout", async () => {
    vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    await mountInbox(note("n1", 1));
    await arrive(ask("q1", 2));
    expect(pane("q1").find(".ng-question-enter").exists()).toBe(true);
    await end("n1");
    await arrive(note("n2", 3));
    expect(pane("q1").find(".ng-question-enter").exists()).toBe(false);
  });

  it("clears the question fade when the user visits another row before it finishes", async () => {
    vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    await mountInbox(note("n1", 1), ask("b", 2, { agentSessionId: "other" }));
    await arrive(ask("q1", 3));
    expect(pane("q1").find(".ng-question-enter").exists()).toBe(true);
    // The body being left fades out for a fixed time on the page's clock. With the clock held, it is there to be looked at however
    // long the machine takes to get here; on the real clock, a stall that long would let it finish before it is looked at.
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      await row("b").trigger("click");
      await flushPromises();
      expect(pane("q1").attributes("data-answer-phase")).toBe("out");
      expect(pane("q1").find(".ng-question-enter").exists()).toBe(false);
    } finally { vi.useRealTimers(); }
  });

  it("does not fade the note footer of the same visit after the question leaves", async () => {
    vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    await mountInbox(note("n1", 1), note("n2", 2));
    await arrive(ask("q1", 3));
    expect(pane("q1").find(".ng-question-enter").exists()).toBe(true);
    await end("q1");
    expect(pane("n1").find(".ng-question-enter").exists()).toBe(false);
  });

  it("does not end a question fade when a delayed older note finishes its fade", async () => {
    vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    await mountInbox(note("n1", 1));
    await arrive(ask("q1", 3));
    await arrive(note("n2", 2));
    const fadeEnded = new Event("animationend", { bubbles: true });
    Object.defineProperty(fadeEnded, "animationName", { value: "ng-card-fade" });
    pane("q1").get('.ng-card-enter[data-note-member="n2"]').element.dispatchEvent(fadeEnded);
    await flushPromises();
    expect(pane("q1").find('.ng-question-enter[data-note-member="q1"]').exists()).toBe(true);
  });

  it("adds the question head only once a second card can actually be shown", async () => {
    const init = deferred();
    rig.initGate.set("n1", init.promise);
    await mountInbox(ask("q1", 2));
    await arrive(note("n1", 1));
    expect(pane("q1").find('.ng-head[data-note-member="q1"]').exists()).toBe(false);
    init.release();
    await flushPromises();
    expect(pane("q1").find('.ng-head[data-note-member="q1"]').exists()).toBe(true);
  });

  it.each(["visible", "out of view"])("opens mixed notes quietly when the question composer is %s", async visibility => {
    const geometry = vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      if (this.matches(".content")) return new DOMRect(0, 0, 400, 300);
      return new DOMRect(0, visibility === "visible" ? 100 : 380, 400, 80);
    });
    try {
      await mountInbox(note("n1", 1), note("n2", 2), ask("q1", 3));
      const body = pane("q1");
      const field = body.get('.question-pane[data-note-member="q1"] textarea').element;
      expect(document.activeElement === field).toBe(visibility === "visible");
      expect(body.findAll("[data-reply-state]").map(reply => reply.attributes("data-reply-state"))).toEqual(["quiet", "quiet"]);
      expect(scroller("q1").scrollTop).toBe(0);
    } finally { geometry.mockRestore(); }
  });

  it.each(["visible", "out of view"])("keeps a lone note folded when its first question joins (%s)", async visibility => {
    const geometry = vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      if (this.matches(".content")) return new DOMRect(0, 0, 400, 300);
      if (this.closest('[data-note-member="q1"]')) return new DOMRect(0, visibility === "visible" ? 100 : 380, 400, 80);
      return new DOMRect(0, 40, 400, 80);
    });
    try {
      await mountInbox(note("n1", 1));
      expect(pane("n1").find("textarea").exists()).toBe(false);
      expect(document.activeElement).toBe(document.body);
      await arrive(ask("q1", 2));
      const current = pane("q1");
      expect(current.get('[data-note-reply="n1"]').attributes("data-reply-state")).toBe("quiet");
      const questionField = current.get('.question-pane[data-note-member="q1"] textarea').element;
      expect(document.activeElement === questionField).toBe(visibility === "visible");
      expect(scroller("q1").scrollTop).toBe(0);
    } finally { geometry.mockRestore(); }
  });

  it("keeps a group of notes folded when a question joins", async () => {
    const geometry = vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      if (this.matches(".content")) return new DOMRect(0, 0, 400, 300);
      return new DOMRect(0, 100, 400, 80);
    });
    try {
      await mountInbox(note("n1", 1), note("n2", 2));
      expect(pane("n1").get('[data-note-reply="n2"]').attributes("data-reply-state")).toBe("quiet");
      await arrive(ask("q1", 3));
      const current = pane("q1");
      expect(current.findAll("[data-reply-state]").map(r => r.attributes("data-reply-state"))).toEqual(["quiet", "quiet"]);
      const questionField = current.get('.question-pane[data-note-member="q1"] textarea').element;
      expect(document.activeElement).toBe(questionField);
    } finally { geometry.mockRestore(); }
  });

  it("keeps a manually activated note editor in place when its first question joins", async () => {
    await mountInbox(note("n1", 1));
    await rig.openReply("n1");
    const field = pane("n1").get("textarea");
    await field.trigger("mousedown");
    field.element.focus();
    const parent = field.element.parentElement;
    await arrive(ask("q1", 2));
    expect(pane("q1").get('[data-note-reply="n1"]').attributes("data-reply-state")).toBe("typing");
    expect(pane("q1").get('[data-note-reply="n1"] textarea').element).toBe(field.element);
    expect(document.activeElement).toBe(field.element);
    expect(field.element.parentElement).toBe(parent);
  });

  it("does not refocus a question when an older note joins it", async () => {
    const geometry = vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      if (this.matches(".content")) return new DOMRect(0, 0, 400, 300);
      return new DOMRect(0, 100, 400, 80);
    });
    try {
      // Case 1: older note joins an already-open unfocused question.
      await mountInbox(ask("q1", 2));
      const qField = pane("q1").get("textarea").element;
      qField.blur();
      expect(document.activeElement).toBe(document.body);
      await arrive(note("n1", 1));
      expect(pane("q1").get('[data-note-reply="n1"]').attributes("data-reply-state")).toBe("quiet");
      expect(document.activeElement).toBe(document.body);
    } finally { geometry.mockRestore(); }
  });

  it("does not hand focus to an arriving question when the note group reply was already closed", async () => {
    const geometry = vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      if (this.matches(".content")) return new DOMRect(0, 0, 400, 300);
      return new DOMRect(0, 100, 400, 80);
    });
    try {
      await mountInbox(note("n1", 1), note("n2", 2));
      await rig.openReply("n2");
      const n2Field = pane("n1").get<HTMLTextAreaElement>('[data-note-reply="n2"] textarea');
      await n2Field.trigger("mousedown");
      n2Field.element.focus();
      await n2Field.trigger("keydown", { key: "Escape" });
      await flushPromises();
      expect(pane("n1").get('[data-note-reply="n2"]').attributes("data-reply-state")).toBe("quiet");
      (document.activeElement as HTMLElement | null)?.blur();
      expect(document.activeElement).toBe(document.body);
      await arrive(ask("q1", 3));
      expect(pane("q1").findAll("[data-reply-state]").map(r => r.attributes("data-reply-state"))).toEqual(["quiet", "quiet"]);
      expect(document.activeElement).toBe(document.body);
    } finally { geometry.mockRestore(); }
  });

  it("keeps the note reply expanded when focus is on an action button inside the composer", async () => {
    await mountInbox(note("n1", 1));
    await rig.openReply("n1");
    const imgBtn = pane("n1").get<HTMLButtonElement>(".answer-composer .img-btn").element;
    imgBtn.focus();
    expect(document.activeElement).toBe(imgBtn);
    await arrive(ask("q1", 2));
    expect(pane("q1").get('[data-note-reply="n1"]').attributes("data-reply-state")).toBe("typing");
    expect(document.activeElement).toBe(imgBtn);
  });

  it("keeps a restored note draft folded in waiting state on first open of a mixed page", async () => {
    const n1 = note("n1", 1);
    const q1 = ask("q1", 2);
    const init = deferred();
    rig.initGate.set("q1", init.promise);
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation(async (command, ...args) => {
      if (command === "popup_draft_claim" && (args[0] as { requestId?: string })?.requestId === "n1") {
        return {
          answers: [{ selectedOptions: [], userInput: "restored note draft", images: [], files: [] }],
          annotations: [],
          missingImages: 0,
        };
      }
      return original(command, ...args);
    });
    await mountInbox(n1, q1);
    init.release();
    await flushPromises();
    expect(pane("q1").get('[data-note-reply="n1"]').attributes("data-reply-state")).toBe("waiting");
  });

  it("keeps the last ready face and editor while a question loads", async () => {
    const { existing, navbar, typing, init } = await slowQuestion();
    expectFrame("q1", existing);
    expectEditing("q1", typing);
    expect(pane("q1").find(".navbar").exists()).toBe(true);
    expect(pane("q1").get(".navbar").element).toBe(navbar);
    expect(scroller("q1").lastElementChild?.textContent).toBe("Loading…");
    expectNoQuestionActions();

    init.release();
    await flushPromises();
    expectDeclarations();
    expectFrame("q1", existing);
    expectEditing("q1", typing);
    expect(pane("q1").find(".question-status").exists()).toBe(false);
    expect(pane("q1").find('.question-pane[data-note-member="q1"]').exists()).toBe(true);
    expect(pane("q1").find(".footer").exists()).toBe(true);
  });

  it.each(["loading", "error"])("keeps the single-note form while the question shows %s", async status => {
    await mountInbox(note("n1", 1));
    const existing = frame("n1");
    const initial = pane("n1");
    const tag = initial.get(".note-tag").element;
    const time = initial.get(".brand-time").element;
    const reply = initial.get(".question-pane").element;
    await rig.openReply("n1");
    const field = initial.get("textarea").element;
    expect(initial.find(".todo-section").exists()).toBe(false);
    const dock = initial.get(".composer-dock-target").element;
    const init = deferred();
    rig.initGate.set("q1", init.promise);
    await arrive(ask("q1", 2));
    if (status === "error") {
      const logged = vi.spyOn(console, "error").mockImplementation(() => {});
      try {
        init.reject(new Error("question form unavailable"));
        await flushPromises();
      } finally { logged.mockRestore(); }
    }
    const current = pane("q1");
    expectFrame("q1", existing);
    expect(current.get(".note-tag").element).toBe(tag);
    expect(current.get(".brand-time").element).toBe(time);
    expect(current.get(".question-pane").element).toBe(reply);
    expect(current.get("textarea").element).toBe(field);
    expect(current.find(".todo-section").exists()).toBe(false);
    expect(current.get(".composer-dock-target").element).toBe(dock);
    expect(current.find(".ng-flat, .ng-head, .is-collapsible, [data-note-member], [data-note-end-row]").exists()).toBe(false);
    const questionStatus = current.get(".question-status");
    expect(questionStatus.attributes("role")).toBe(status === "loading" ? "status" : "alert");
    expect(questionStatus.element.previousElementSibling).toBe(reply);
    expectNoQuestionActions();
  });

  it.each(["quiet", "typing"])("switches the single note and ready question together with the reply %s", async replyState => {
    await mountInbox(note("n1", 1));
    const existing = frame("n1");
    const init = deferred();
    rig.initGate.set("q1", init.promise);
    await arrive(ask("q1", 2));
    const typing = replyState === "typing" ? await type("q1", "written while the question loads", "n1") : null;
    const content = scroller("q1");
    const beforeTodo = content.querySelector(".todo-section");
    const snapshots: boolean[][] = [];
    const observer = new MutationObserver(() => {
      snapshots.push([
        content.classList.contains("ng-flat"),
        !!content.querySelector('.ng-head[data-note-member="n1"]'),
        !!content.querySelector('.question-pane[data-note-member="q1"]'),
        !!content.querySelector(":scope > div.note-tag"),
        !!content.querySelector(".question-status"),
      ]);
    });
    observer.observe(content, { childList: true, subtree: true, attributes: true, attributeFilter: ["class"] });
    try {
      init.release();
      await flushPromises();
      expectFrame("q1", existing);
      const current = pane("q1");
      expect(snapshots.length).toBeGreaterThan(0);
      for (const snapshot of snapshots) expect(snapshot).toEqual([true, true, true, false, false]);
      expect(current.findAll(".ng-head").map(head => head.attributes("data-note-member"))).toEqual(["n1", "q1"]);
      expect(current.get('[data-note-reply="n1"]').attributes("data-reply-state")).toBe(replyState);
      expect(current.get(".todo-section").element).not.toBe(beforeTodo);
      expect(current.find(".brand-time").exists()).toBe(false);
      if (typing) {
        expect(current.get('[data-note-reply="n1"] .answer-composer').classes()).toContain("is-collapsible");
        expectEditing("q1", typing);
      }
    } finally { observer.disconnect(); }
  });

  it("keeps an existing note submission error visible as its question loads", async () => {
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation(async (command, ...args) => {
      if (command === "submit_popup") throw new Error("note submission refused");
      return original(command, ...args);
    });
    await mountInbox(note("n1", 1));
    await type("n1", "reply rejected by host", "n1");
    await pane("n1").get(".footer .note-send").trigger("click");
    await flushPromises();
    const error = pane("n1").get(".popup-submission-error").element;
    expect(error.textContent).toContain("note submission refused");
    rig.initGate.set("q1", deferred().promise);
    await arrive(ask("q1", 2));
    expect(pane("q1").get(".popup-submission-error").element).toBe(error);
    expect(pane("q1").find(".ng-error").exists()).toBe(false);
  });

  it("keeps the focused reply when a ready question leaves just one note", async () => {
    await mountInbox(note("n1", 1), ask("q1", 2));
    const existing = frame("q1");
    const typing = await type("q1", "keep typing after withdrawal", "n1");
    await end("q1");
    expectFrame("n1", existing);
    expectEditing("n1", typing);
    const noteForm = pane("n1");
    expect(noteForm.get("textarea").element).toBe(typing.field);
    expect(noteForm.find(".note-tag").exists()).toBe(true);
    expect(noteForm.find(".ng-flat, .ng-head, .is-collapsible").exists()).toBe(false);
  });

  it("keeps the ready cards when the question's real init fails", async () => {
    const { existing, navbar, typing, init } = await slowQuestion();
    const error = new Error("question form unavailable");
    const logged = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      init.reject(error);
      await flushPromises();
      expect(logged).toHaveBeenCalledWith("popup_init 失败", error);
    } finally { logged.mockRestore(); }
    expectFrame("q1", existing);
    expectEditing("q1", typing);
    expect(pane("q1").get(".navbar").element).toBe(navbar);
    expect(pane("q1").get(".question-status.status-error").text()).toBe("Failed to load: Error: question form unavailable");
    expectNoQuestionActions();
    await end("q1");
    expectDeclarations(["n2"], ["n1", ["n1", "n2"]]);
    expectFrame("n1", existing);
    expectEditing("n1", typing);
  });

  it("shows only a disabled Submit while a multi-question form loads", async () => {
    await mountInbox(note("n1", 1));
    const init = deferred();
    rig.initGate.set("q1", init.promise);
    await arrive(verticalAsk("q1", 2));
    expectNoQuestionActions("Submit");
    init.release();
    await flushPromises();
    expect(pane("q1").findAll(".footer button").map(button => button.text())).toEqual(
      expect.arrayContaining([expect.stringContaining("Next")]),
    );
  });

  it("shows the full loading state when the last ready note leaves", async () => {
    await mountInbox(note("n1", 1));
    const init = deferred();
    rig.initGate.set("q1", init.promise);
    await arrive(ask("q1", 2));
    expect(pane("q1").get(".question-status").text()).toBe("Loading…");
    await end("n1");
    expect(pane("q1").find(".popup-status .status-loading").exists()).toBe(true);
    expect(pane("q1").get(".popup-status .status-loading").text()).toBe("Loading…");
    expect(pane("q1").find(".content").exists()).toBe(false);
    expect(pane("q1").find(".footer").exists()).toBe(false);

    init.release();
    await flushPromises();
    expect(pane("q1").find(".content .question-pane").exists()).toBe(true);
  });

  it("updates the declared row, holds it, and ignores readiness of the retired question", async () => {
    const { existing, navbar, init } = await slowQuestion();
    await arrive(note("n3", 4));
    expectDeclarations();
    await arrive(ask("q2", 5));
    expectDeclarations();
    expect(requestRows()).toEqual(["q1", "n3", "q2"]);
    expect(pane("q1").get(".navbar").element).toBe(navbar);
    await end("q1");
    expectDeclarations(["n1"], ["n2"], ["n3"], ["q2", ["n1", "n2", "n3", "q2"]]);
    expectFrame("q2", existing);
    init.release();
    await flushPromises();
    expectDeclarations();
    expect(requestRows()).toEqual(["q2"]);
    expect(row("q2").attributes("aria-current")).toBe("true");
  });

  it("declares once on return to the foreground and skips an independent question", async () => {
    const { init } = await slowQuestion();
    await arrive(ask("q1", 3, { agentSessionTitle: "enriched title" }));
    expectDeclarations();
    init.release();
    await flushPromises();
    expectDeclarations();

    async function returnToForeground() {
      const event = rig.events.get("popup-app-active")!;
      event({ payload: false });
      event({ payload: true });
      await flushPromises();
    }
    await returnToForeground();
    expectDeclarations(["n1"], ["n2"], ["q1", ["n1", "n2", "q1"]]);
    await end("n1");
    await end("n2");
    expectDeclarations(["n2"], ["q1", ["n2", "q1"]], ["q1"]);
    await returnToForeground();
    expectDeclarations();
  });

  it.each(["n1", "q1"])("reconciles the surviving visit when %s activation completes after the question ends", async held => {
    await mountInbox(note("n1", 1), note("n2", 2));
    const existing = frame("n1");
    const init = deferred();
    rig.initGate.set("q1", init.promise);
    const activate = deferred();
    const trace: [string, unknown][] = [];
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation(async (command, ...args) => {
      if (command === activation) {
        const payload = { command, args: args[0] };
        trace.push(["call", payload]);
        if (args[0].requestId === held) await activate.promise;
        const result = await original(command, ...args);
        trace.push(["completed", payload]);
        return result;
      }
      return original(command, ...args);
    });
    const call = (requestId: string, page?: string[]) => ({ command: activation, args: page ? { requestId, page } : { requestId } });
    const finished = (requestId: string, page?: string[]): [string, unknown][] => [["call", call(requestId, page)], ["completed", call(requestId, page)]];
    const oldPage = ["n1", "n2", "q1"];
    await arrive(ask("q1", 3));
    const beforeTerminal = held === "n1" ? [["call", call("n1")]]
      : [...finished("n1"), ...finished("n2"), ["call", call("q1", oldPage)]];
    expect(trace).toEqual(beforeTerminal);

    const terminal = { requestId: "q1", winner: "agent" };
    trace.push(["terminal", terminal]);
    await end("q1");
    expect(trace).toEqual([...beforeTerminal, ["terminal", terminal]]);
    const representatives: string[] = [];
    const observer = new MutationObserver(records => {
      for (const record of records) representatives.push(record.oldValue!);
    });
    observer.observe(existing[0], { attributeOldValue: true, attributeFilter: ["data-inbox-request"] });
    activate.release();
    await flushPromises();
    observer.disconnect();
    expect(trace).toEqual([
      ...beforeTerminal, ["terminal", terminal], ["completed", held === "n1" ? call("n1") : call("q1", oldPage)],
      ...finished("n2"), ...finished("n1", ["n1", "n2"]),
    ]);
    expectFrame("n1", existing);
    expect(row("n1").attributes("aria-current")).toBe("true");
    expect(rig.inbox.find('[data-inbox-request="q1"]').exists()).toBe(false);
    expect(representatives).toEqual(["q1"]);
    init.release();
    await flushPromises();
    expect(pane("n1").isVisible()).toBe(true);
  });

  it.each([
    { position: "first", existing: [], arrival: note("n1", 2), rejected: "n1", attempted: [["n1"]], surviving: [["q1"]] },
    { position: "middle", existing: [note("n1", 2), note("n2", 3)], arrival: note("n3", 4), rejected: "n2",
      attempted: [["n1"], ["n2"]], surviving: [["n1"], ["n3"], ["q1", ["n1", "n3", "q1"]]] },
  ] satisfies { position: string; existing: PopupInboxRequest[]; arrival: PopupInboxRequest; rejected: string;
    attempted: [string, string[]?][]; surviving: [string, string[]?][] }[])
    ("waits for the terminal event when the $position note activation reports no longer pending",
      async ({ existing, arrival, rejected, attempted, surviving }) => {
        await mountInbox(ask("q1", 5), ...existing);
        const opened = frame("q1");
        const original = invoke.getMockImplementation()!;
        invoke.mockImplementation((command, ...args) => {
          if (command === activation && args[0].requestId === rejected) return Promise.reject("popup request is no longer pending");
          return original(command, ...args);
        });
        invoke.mockClear();

        const rejectedCard = `.ng-head[data-note-member="${rejected}"]`;
        await arrive(arrival);
        expectDeclarations(...attempted);
        const stayedUntilTerminal = pane("q1").find(rejectedCard).exists();

        await end(rejected);
        expectDeclarations(...surviving);
        expect(stayedUntilTerminal).toBe(true);
        expect(pane("q1").find(rejectedCard).exists()).toBe(false);
        expectFrame("q1", opened);
      });

  it("folds a late snapshot into the question already shown by its arrival event", async () => {
    const release = rig.holdSnapshot();
    const q = ask("q1", 2);
    rig.initialFocus(q.requestId);
    await mountInbox();
    await arrive(q);
    expect(invoke.mock.calls.filter(([command]) => command === "popup_show_window")).toEqual([
      ["popup_show_window", { requestId: "q1" }], ["popup_show_window", { requestId: "q1" }],
    ]);
    expectDeclarations(["q1"]);
    const existing = frame("q1");
    const typing = await type("q1", "answer before snapshot");
    const motion = vi.fn();
    const watchMotion = new MutationObserver(motion);
    watchMotion.observe(existing[0], { attributes: true, attributeFilter: ["data-answer-phase"] });
    try {
      await release([note("n1", 1), q]);
      expectDeclarations(["n1"], ["q1", ["n1", "q1"]]);
      expectFrame("q1", existing);
      expectEditing("q1", typing);
      expect(requestRows()).toEqual(["q1"]);
      expect(motion).not.toHaveBeenCalled();
    } finally { watchMotion.disconnect(); }
  });

  it("declares the full mixed row once when the snapshot arrives first", async () => {
    rig.initialFocus("q1");
    await mountInbox(note("n1", 1), ask("q1", 2));
    expect(invoke.mock.calls.filter(([command, args]) => command === "popup_show_window" && args.requestId === "q1"))
      .toEqual([["popup_show_window", { requestId: "q1" }]]);
    expectDeclarations(["n1"], ["q1", ["n1", "q1"]]);
    expect(requestRows()).toEqual(["q1"]);
    expect(row("q1").attributes("aria-current")).toBe("true");
    expect(scroller("q1").querySelector("[data-note-member='n1']")).not.toBeNull();
    expect(pane("q1").attributes("data-answer-phase")).toBeUndefined();
  });

  it("expands from the mini window onto the competing question without keeping the old grouping", async () => {
    await mountInbox(ask("q1", 2), note("n1", 1));
    await pane("q1").get(".btn-later").trigger("click");
    await flushPromises();
    expect(rig.inbox.get(".inbox-root").attributes("data-view")).toBe("collapsed");
    invoke.mockClear();

    await arrive(ask("q2", 3));
    expectDeclarations(["q2"]);
    expect(rig.inbox.get(".inbox-root").attributes("data-view")).toBe("expanded");
    expect(requestRows()).toEqual(["n1", "q1", "q2"]);
    expect(row("q2").attributes("aria-current")).toBe("true");
  });

  it("keeps the question's find bar and logical hit as the note joins its search", async () => {
    const q = ask("q1", 2);
    const n = note("n1", 1);
    if (q.interaction.type !== "ask" || n.interaction.type !== "ask") throw new Error("Expected ask fixtures");
    q.interaction.request.message = { text: "Description", files: [{ path: "/tmp/Orbit.md", name: "Orbit.md", size: 4, isImage: false }] };
    q.interaction.request.questions = [{ message: "Orbit question", predefinedOptions: [{ text: "Orbit option", recommended: false }] }];
    n.interaction.request.message.text = "Orbit note";
    await mountInbox(q);
    expect(pane("q1").find("[data-note-member]").exists()).toBe(false);
    shortcut("f");
    await flushPromises();
    expect(pane("q1").find(".popup-find-input").exists()).toBe(true);
    const bar = pane("q1").get<HTMLInputElement>(".popup-find-input");
    await bar.setValue("Orbit");
    await flushPromises();
    const current = () => pane("q1").get(".popup-find-hit-current").element.closest("[data-find-seg]")!;
    expect(current().getAttribute("data-find-seg")).toBe("att-0");
    shortcut("g", bar.element);
    await flushPromises();
    expect(current().getAttribute("data-find-seg")).toBe("q-0-msg");
    invoke.mockClear();

    await arrive(n);
    expectDeclarations(["n1"], ["q1", ["n1", "q1"]]);
    expect(pane("q1").get(".popup-find-input").element).toBe(bar.element);
    expect(document.activeElement).toBe(bar.element);
    expect(bar.element.value).toBe("Orbit");
    expect(current().getAttribute("data-find-seg")).toBe("q1:q-0-msg");
    const marked = pane("q1").findAll("[data-popup-find]").map(hit => hit.element.closest("[data-find-seg]")!.getAttribute("data-find-seg"));
    expect(marked).toEqual(["n1:message", "q1:att-0", "q1:q-0-msg", "q1:q-0-opt-0"]);
  });

  it("initially focuses the mixed question and sends by key without the note wake confirmation", async () => {
    const geometry = vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 400, 300));
    const sleeping = note("n1", 1);
    if (sleeping.interaction.type !== "ask") throw new Error("Expected a note fixture");
    sleeping.interaction.request.replyMode = "wake";
    try { await mountInbox(sleeping, ask("q1", 2)); }
    finally { geometry.mockRestore(); }
    const field = pane("q1").get<HTMLTextAreaElement>('.question-pane[data-note-member="q1"] textarea');
    expect(document.activeElement).toBe(field.element);
    expect(pane("q1").find(".brand-time").exists()).toBe(false);
    await type("q1", "a note that requires wake", "n1");
    const group = pane("q1").getComponent(PopupRegions).props("members")[0].scope!.group!;
    group.sendPage();
    expect(group.wakeOpen.value).toBe(false);
    await field.setValue("question reply");
    field.element.focus();
    shortcut("Enter", field.element);
    await flushPromises();
    const submissions = invoke.mock.calls.filter(([command]) => command === "submit_popup");
    const reply = (userInput: string) => ({ answers: [{ userInput, selectedOptions: [], images: [], files: [] }], directive: undefined });
    expect(submissions).toStrictEqual([
      ["submit_popup", { requestId: "n1", submission: reply("a note that requires wake") }],
      ["submit_popup", { requestId: "q1", submission: reply("question reply") }],
    ]);
  });

  it.each(["new note", "departing note", "question", "tray focus"])("revokes wake consent on %s", async change => {
    const sleeping = note("n1", 1);
    if (sleeping.interaction.type !== "ask") throw new Error("Expected a note fixture");
    sleeping.interaction.request.replyMode = "wake";
    await mountInbox(sleeping, note("n2", 2), note("n3", 3),
      note("b1", 5, { agentSessionId: "other" }), note("b2", 6, { agentSessionId: "other" }));
    await type("n1", "sleeping agent", "n1");
    await pane("n1").get(".note-send").trigger("click");
    const group = pane("n1").getComponent(PopupRegions).props("members")[0].scope!.group!;
    expect(group.wakeOpen.value).toBe(true);
    if (change === "new note") await arrive(note("n4", 4));
    if (change === "departing note") await end("n2");
    if (change === "question") await arrive(ask("q", 4));
    if (change === "tray focus") {
      rig.events.get("popup-inbox-focus")!({ payload: "b1" });
      await flushPromises();
      expect(row("b1").attributes("aria-current")).toBe("true");
      expect(group.wakeOpen.value).toBe(false);
      rig.events.get("popup-inbox-focus")!({ payload: "n1" });
      await flushPromises();
    }
    expect(group.wakeOpen.value).toBe(false);
    expect(rig.inbox.find(".note-wake-confirm").exists()).toBe(false);
    group.confirmWake();
    expect(invoke.mock.calls.filter(([command]) => command === "submit_popup")).toEqual([]);
  });

  it("releases a singleton note's wake confirmation when a question takes over its footer", async () => {
    const sleeping = note("n1", 1);
    if (sleeping.interaction.type !== "ask") throw new Error("Expected a note fixture");
    sleeping.interaction.request.replyMode = "wake";
    await mountInbox(sleeping);
    await type("n1", "keep this reply", "n1");
    await pane("n1").get(".note-send").trigger("click");
    const ctx = pane("n1").getComponent(PopupRegions).props("members")[0].contexts.ctx;
    expect(ctx.nativePreviewBlocked.value).toBe(true);
    await arrive(ask("q", 2));
    expect(ctx.nativePreviewBlocked.value).toBe(false);
    ctx.confirmWake();
    expect(invoke.mock.calls.filter(([command]) => command === "submit_popup")).toEqual([]);
  });

  function mockQuestionDock() {
    let homeTop = 190;
    const geometry = vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      if (this.matches(".content")) return new DOMRect(0, 0, 400, 300);
      if (this.matches(".composer-anchor, .input-wrap")) return new DOMRect(0, homeTop, 400, 80);
      if (this.matches("textarea")) return new DOMRect(0, homeTop, 400, 60);
      if (this.matches(".composer-dock")) return new DOMRect(0, 240, 400, 60);
      return new DOMRect();
    });
    async function dock(field: HTMLTextAreaElement, content: Element, scrolledBy = 60) {
      content.scrollTop = 60 + scrolledBy;
      field.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
      await flushPromises();
      homeTop = 230 + scrolledBy;
      content.dispatchEvent(new WheelEvent("wheel", { deltaY: -scrolledBy, bubbles: true }));
      content.scrollTop = 60;
      content.dispatchEvent(new Event("scroll"));
      await flushPromises();
    }
    return { dock, restore: () => geometry.mockRestore() };
  }

  it("keeps a docked late editor and its target when an older question splits the visit", async () => {
    const { dock, restore } = mockQuestionDock();
    try {
      await mountInbox(note("n4", 4));
      const field = (await type("n4", "docked late reply", "n4")).field;
      const target = pane("n4").get(".composer-dock-target").element;
      const targetId = target.id;
      await dock(field, scroller("n4"));
      expect(target.contains(field)).toBe(true);
      field.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
      await arrive(note("n1", 1));
      expect(row("n1").attributes("aria-current")).toBe("true");
      expect(pane("n1").get(".composer-dock-target").element).toBe(target);
      expect(target.id).toBe(targetId);
      expect(target.contains(field)).toBe(true);
      await arrive(ask("q1", 2));
      expect(row("n4").attributes("aria-current")).toBe("true");
      expect(pane("n4").get(".composer-dock-target").element).toBe(target);
      expect(target.id).toBe(targetId);
      expect(target.contains(field)).toBe(true);
      expect(document.activeElement).toBe(field);
    } finally { restore(); }
  });

  it("docks the question through the same target before and after a note joins", async () => {
    const { dock, restore } = mockQuestionDock();
    try {
      await mountInbox(ask("q1", 2));
      const field = (await type("q1", "docked question draft")).field;
      const target = pane("q1").get(".composer-dock-target").element;
      await dock(field, scroller("q1"));
      expect(target.contains(field)).toBe(true);

      invoke.mockClear();
      await arrive(note("n1", 1));
      expectDeclarations(["n1"], ["q1", ["n1", "q1"]]);
      expect(pane("q1").get(".composer-dock-target").element).toBe(target);
      expect(target.contains(field)).toBe(true);
      expect(document.activeElement).toBe(field);
    } finally { restore(); }
  });

  it("keeps a composing note in its dock until compositionend when a slow question joins", async () => {
    const { dock, restore } = mockQuestionDock();
    try {
      await mountInbox(note("n1", 1));
      const field = (await type("n1", "draft", "n1")).field;
      await dock(field, scroller("n1"));
      const target = pane("n1").get(".composer-dock-target").element;
      expect(target.contains(field)).toBe(true);
      field.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
      field.value = "draft组词";
      field.dispatchEvent(new InputEvent("input", { bubbles: true, isComposing: true }));
      const init = deferred();
      rig.initGate.set("q1", init.promise);
      await arrive(ask("q1", 2));
      expect(pane("q1").get(".composer-dock-target").element).toBe(target);
      expect(target.contains(field)).toBe(true);
      expect(document.activeElement).toBe(field);
      expect(field.value).toBe("draft组词");
      init.release();
      await flushPromises();
      expect(target.contains(field)).toBe(true);
      field.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "组词" }));
      await flushPromises();
      expect(target.contains(field)).toBe(false);
      expect(pane("q1").get('[data-note-reply="n1"] textarea').element).toBe(field);
      expect(document.activeElement).toBe(field);
      expect(field.value).toBe("draft组词");
    } finally { restore(); }
  });

  it.each(["sequential", "vertical"])("docks an arriving %s question into the note visit's only target", async mode => {
    const { dock, restore } = mockQuestionDock();
    try {
      await mountInbox(note("n1", 1));
      const targetId = pane("n1").get(".composer-dock-target").element.id;
      await arrive(mode === "vertical" ? verticalAsk("q1", 2) : ask("q1", 2));
      const card = mode === "vertical" ? '.q-card[data-note-member="q1"][data-q-index="0"]'
        : '.question-pane[data-note-member="q1"]';
      const field = pane("q1").get<HTMLTextAreaElement>(`${card} textarea`);
      field.element.focus();
      await field.setValue("docked question draft");
      await dock(field.element, scroller("q1"));
      expect(pane("q1").get(`${card} .composer-anchor`).classes()).toContain("is-docked");
      const targets = pane("q1").findAll(".composer-dock-target");
      expect(targets).toHaveLength(1);
      expect(targets[0].element.id).toBe(targetId);
      expect(targets[0].element.contains(field.element)).toBe(true);
    } finally { restore(); }
  });

  it("shows Next and advances from the focused dock of a fully offscreen question", async () => {
    const { dock, restore } = mockQuestionDock();
    try {
      await mountInbox(note("n1", 1), verticalAsk("q1", 2));
      const content = scroller("q1");
      const first = pane("q1").get('.q-card[data-q-index="0"]');
      const second = pane("q1").get('.q-card[data-q-index="1"]');
      const editor = first.get<HTMLTextAreaElement>("textarea");
      const next = () => pane("q1").findAll(".footer > button").find(button => button.text().startsWith("Next"))!;
      Object.defineProperties(content, { clientHeight: { value: 300 }, scrollTo: { value: vi.fn() } });
      Object.defineProperty(first.element, "getBoundingClientRect", {
        value: () => new DOMRect(0, 375 - content.scrollTop, 400, 200),
      });
      editor.element.focus();
      await editor.setValue("Continue to the next question");
      await dock(editor.element, content, 250);
      expect(first.element.getBoundingClientRect().top).toBeGreaterThanOrEqual(content.getBoundingClientRect().bottom);
      expect(pane("q1").get(".composer-dock-target").element.contains(editor.element)).toBe(true);
      expect(document.activeElement).toBe(editor.element);
      const badges = next().findAll("kbd").map(badge => badge.text());

      shortcut("Enter", editor.element);
      await flushPromises();
      expect(document.activeElement).toBe(second.get("textarea").element);
      expect(invoke.mock.calls.filter(([cmd]) => cmd === "submit_popup")).toEqual([]);
      expect(badges).toEqual([primaryShortcutLabel("enter")]);
    } finally { restore(); }
  });

  it("publishes merged rows for all Macs even when the sidebar is filtered, then clears them", async () => {
    const remote = (id: string, sequence: number) => note(id, sequence, {
      project: "mac:office:/work/app",
      origin: {
        kind: "remote", hostId: "office", hostName: "Office", originProjectKey: "/work/app", displayProject: "app",
        originRequestId: id, originSequence: sequence, agentKey: "codex:s1", popupKind: "ask", bodyState: "ready",
      },
    });
    await mountInbox(note("n", 1), ask("q", 2), remote("r1", 3), remote("r2", 4));
    expect(publishedRows()).toEqual([[["n", "q"], ["r1", "r2"]]]);
    expect(rig.inbox.findAll(".inbox-mac-pill-count").map(el => el.text())).toEqual(["2", "1", "1"]);
    expect(rig.inbox.findAll(".inbox-group h2 span").map(el => el.text())).toEqual(["1", "1"]);
    await rig.inbox.findAll(".inbox-mac-pill")[2].trigger("click");
    expect(requestRows()).toEqual(["r1"]);
    expect(rig.inbox.get(".inbox-count").text()).toBe("1");
    expect(rig.inbox.find(".inbox-note-count").exists()).toBe(false);
    expect(publishedRows()).toHaveLength(1);
    await end("n");
    expect(publishedRows().pop()).toEqual([["r1", "r2"]]);
    await end("r2");
    expect(publishedRows().pop()).toEqual([]);
  });

  it.each(["switch", "q1", "q2"])("a second question holds only the visible composition until %s", async release => {
    await mountInbox(note("n1", 1));
    await arrive(ask("q1", 2));
    const existing = frame("q1");
    invoke.mockClear();
    await arrive(ask("q2", 4));
    await arrive(note("n3", 3));
    await arrive(note("n4", 5));
    expectFrame("q1", existing);
    expect(requestRows()).toEqual(["q1", "n3", "q2"]);
    expect(publishedRows().pop()).toEqual([["n1", "q1"], ["n3", "n4"]]);
    expectDeclarations();
    expect(row("n3").get(".inbox-kind").text()).toBe("Notes ×2");
    expect(Array.from(scroller("q1").querySelectorAll('.ng-head[data-note-member^="n"]')).map(card => card.getAttribute("data-note-member"))).toEqual(["n1"]);

    if (release === "switch") {
      await select("q2");
      expect(requestRows()).toEqual(["n1", "q1", "q2"]);
      expect(publishedRows().pop()).toEqual([["n1", "n3", "n4"]]);
      expectDeclarations(["q2"]);
      expect(row("q2").attributes("aria-current")).toBe("true");
    } else if (release === "q1") {
      await end(release);
      expectDeclarations(["n1"], ["n3"], ["q2", ["n1", "n3", "q2"]]);
      expectFrame("q2", existing);
      expect(requestRows()).toEqual(["q2", "n4"]);
    } else {
      await end(release);
      expectDeclarations();
      expectFrame("q1", existing);
      expect(requestRows()).toEqual(["q1", "n3"]);
    }
  });

  async function visitSeparateRows() {
    await mountInbox(ask("q1", 3), ask("q2", 4), note("n1", 1), note("n2", 2), ask("b", 5, { agentSessionId: "other" }));
    await select("n1");
  }

  it.each(["q1", "n1"])("the visible visit wins an already visited merge from %s", async visible => {
    await visitSeparateRows();
    if (visible === "q1") await select("q1");
    const existing = frame(visible);
    invoke.mockClear();
    await end("q2");
    expectDeclarations(["n1"], ["n2"], ["q1", ["n1", "n2", "q1"]]);
    expectFrame("q1", existing);
    expect(row("q1").attributes("aria-current")).toBe("true");
    const region = pane("q1").getComponent(PopupRegions);
    for (const member of region.props("members")) expect(member.contexts.ctx.contentRef.value).toBe(scroller("q1"));
  });

  it("a background merge never activates the foreground again", async () => {
    await visitSeparateRows();
    const hidden = frame("n1");
    await select("b");
    const foreground = frame("b");
    const typing = await type("b", "unrelated foreground");
    invoke.mockClear();
    await end("q2");
    expectDeclarations();
    expectFrame("q1", hidden);
    expectFrame("b", foreground);
    expectEditing("b", typing);
    await select("q1");
    expectDeclarations(["n1"], ["n2"], ["q1", ["n1", "n2", "q1"]]);
  });

  it("moves a vertical question's sentinel observer and navigation to the surviving visit's scroller", async () => {
    const observations: { root: IntersectionObserverInit["root"]; targets: Element[]; disconnect: ReturnType<typeof vi.fn<() => void>> }[] = [];
    vi.stubGlobal("IntersectionObserver", class {
      observation: (typeof observations)[number];
      constructor(_callback: IntersectionObserverCallback, options: IntersectionObserverInit = {}) {
        this.observation = { root: options.root, targets: [], disconnect: vi.fn() };
        observations.push(this.observation);
      }
      observe(element: Element) { this.observation.targets.push(element); }
      disconnect() { this.observation.disconnect(); }
      unobserve() {}
      takeRecords() { return []; }
    });
    await mountInbox(verticalAsk("q1", 3), ask("q2", 4), note("n1", 1), note("n2", 2));
    const oldScroller = scroller("q1");
    const [oldObserver] = observations.filter(record => record.root === oldScroller && !record.disconnect.mock.calls.length);
    expect(oldObserver.targets).toHaveLength(2);
    expect(oldObserver.disconnect).not.toHaveBeenCalled();
    await select("n1");
    const replacement = scroller("n1");

    await end("q2");
    const current = observations.find(record => record.root === replacement && !record.disconnect.mock.calls.length);
    expect(oldObserver.disconnect).toHaveBeenCalledOnce();
    expect(current).toBeDefined();
    expect(current!.targets).toEqual([...replacement.querySelectorAll(".q-sentinel")]);
    expect(current!.targets).toHaveLength(2);

    const first = pane("q1").get('.q-card[data-q-index="0"]');
    const second = pane("q1").get('.q-card[data-q-index="1"]');
    vi.spyOn(first.element, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 20, 400, 100));
    vi.spyOn(second.element, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 450, 400, 100));
    vi.spyOn(replacement, "clientHeight", "get").mockReturnValue(300);
    vi.spyOn(replacement, "scrollHeight", "get").mockReturnValue(900);
    const scrollTo = vi.fn();
    Object.defineProperty(replacement, "scrollTo", { value: scrollTo });
    const next = pane("q1").findAll<HTMLButtonElement>(".footer button").find(button => button.text().startsWith("Next"))!;
    next.element.click();
    expect(second.classes()).toContain("flash");
    await flushPromises();
    expect(scrollTo).toHaveBeenCalledWith({ top: 434, behavior: "auto" });
  });

  it("releases only the old scroller when mounted cards merge across parents", async () => {
    const third = note("n3", 3, { agentSessionId: "other" });
    const fourth = note("n4", 4, { agentSessionId: "other" });
    await mountInbox(note("n1", 1), note("n2", 2), third, fourth);
    await select("n3");
    await select("n1");
    const original = scroller("n3");
    const current = scroller("n1");
    const ctx = pane("n3").getComponent(PopupRegions).props("members").find(member => member.id === "n4")!.contexts.ctx;
    expect(ctx.contentRef.value).toBe(original);
    expect(pane("n3").element.contains(ctx.fileRef.value)).toBe(true);

    await arrive({ ...fourth, agentSessionId: "s1" });
    expect(pane("n1").get('.ng-head[data-note-member="n4"]').element.parentElement).toBe(current);
    expect(ctx.contentRef.value).toBe(current);
    expect(pane("n1").element.contains(ctx.fileRef.value)).toBe(true);
    expect(scroller("n3")).toBe(original);

    await arrive({ ...third, agentSessionId: "s1" });
    expect(original.isConnected).toBe(false);
    expect(ctx.contentRef.value).toBe(current);
  });
});

describe("first presentation of a cold mixed snapshot", () => {
  const rig = useRequestPageInbox(false);

  it("reports the slow question exactly once when its surface is ready", async () => {
    const init = deferred();
    rig.initGate.set("q1", init.promise);
    await rig.mountInbox(note("n1", 1), ask("q1", 2));
    const activations = () => rig.invoke.mock.calls.filter(([command]) => command === "popup_inbox_activate");
    const showsQuestion = () => rig.invoke.mock.calls.filter(([command, args]) => command === "popup_show_window" && args.requestId === "q1");
    expect(rig.invoke.mock.calls).toContainEqual(["popup_init", { requestId: "q1" }]);
    expect(showsQuestion()).toEqual([]);
    init.release();
    await flushPromises();
    expect(activations()).toEqual([
      ["popup_inbox_activate", { requestId: "n1" }],
      ["popup_inbox_activate", { requestId: "q1", page: ["n1", "q1"] }],
    ]);
    expect(showsQuestion()).toEqual([["popup_show_window", { requestId: "q1" }]]);
    expect(rig.pane("q1").find('.question-pane[data-note-member="q1"]').exists()).toBe(true);
  });

  it("opens the focused late group directly from a cold split snapshot with a slow question", async () => {
    const init = deferred();
    rig.initGate.set("q1", init.promise);
    rig.initialFocus("n4");
    await rig.mountInbox(ask("q1", 1), note("n3", 2), note("n4", 3));
    const ipc = (command: string) => rig.invoke.mock.calls.filter(([name]) => name === command).map(([, args]) => args);
    expect(ipc("popup_init")).toEqual([{ requestId: "n3" }, { requestId: "n4" }]);
    expect(ipc("popup_inbox_activate")).toEqual([{ requestId: "n4" }, { requestId: "n3", page: ["n3", "n4"] }]);
    expect(ipc("popup_inbox_finish")).toEqual([{ revision: 1, arrival: false }]);
    expect(rig.row("n3").attributes("aria-current")).toBe("true");
    expect(rig.row("q1").classes()).toContain("unread");
    expect(rig.windowFocus).toHaveBeenCalledTimes(1);
    rig.events.get("popup-inbox-focus")!({ payload: "q1" });
    await flushPromises();
    expect(rig.row("q1").attributes("aria-current")).toBe("true");
    expect(rig.pane("q1").find(".status-loading").exists()).toBe(true);
    init.release();
    await flushPromises();
    expect(rig.pane("q1").find(".question-pane textarea").exists()).toBe(true);
    expect(rig.pane("q1").find("[data-note-member]").exists()).toBe(false);
  });
});
