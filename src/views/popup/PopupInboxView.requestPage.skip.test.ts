import { config, flushPromises } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useRequestPageInbox } from "./requestPageInbox.testkit";
import { askToSend, noteToSend } from "./requestPageSend.testkit";

describe("the mixed page's skip to question button", () => {
  const rig = useRequestPageInbox(true);
  const stubs = config.global.stubs;
  const skip = ".content > button.question-skip";
  const originalScroll = Object.getOwnPropertyDescriptor(Element.prototype, "scrollIntoView");
  const scroll = vi.fn(function (this: Element, _options: ScrollIntoViewOptions) {});
  const other = () => askToSend("b", 4, { agentSessionId: "other" });

  beforeEach(() => {
    config.global.stubs = { ...stubs, transition: false };
    scroll.mockClear();
    Object.defineProperty(Element.prototype, "scrollIntoView", { configurable: true, value: scroll });
  });
  afterEach(() => {
    config.global.stubs = stubs;
    if (originalScroll) Object.defineProperty(Element.prototype, "scrollIntoView", originalScroll);
    else Reflect.deleteProperty(Element.prototype, "scrollIntoView");
  });

  function questionForm(questions: number, verticalQuestions: boolean, selectOnly = true) {
    const q = askToSend("q", 2);
    if (q.interaction.type !== "ask") throw new Error("Expected question");
    q.interaction.request.selectOnly = selectOnly;
    q.interaction.request.questions = Array.from({ length: questions }, (_, i) => ({
      message: `Part ${i + 1}`,
      predefinedOptions: [{ text: `Choice ${i + 1}`, recommended: false }],
    }));
    const original = rig.invoke.getMockImplementation()!;
    rig.invoke.mockImplementation(async (command, ...args) => {
      const value = await original(command, ...args);
      return command === "popup_init" ? { ...value, verticalQuestions } : value;
    });
    return q;
  }

  it("focuses the existing answer without losing its selection or either draft", async () => {
    await rig.mountInbox(noteToSend("n", 1), askToSend("q", 2));
    const pane = rig.pane("q");
    const button = pane.get<HTMLButtonElement>(skip);
    expect(button.element).toBe(pane.get(".content").element.firstElementChild);
    expect(button.text()).toBe("Go to question");
    const answer = pane.get<HTMLTextAreaElement>(".question-pane[data-note-member=q] textarea");
    await pane.get('[data-note-reply="n"] [data-reply-primary]').trigger("click");
    const note = pane.get<HTMLTextAreaElement>('[data-note-reply="n"] textarea');
    await answer.setValue("Keep the answer");
    await note.setValue("Keep the reply");
    answer.element.setSelectionRange(0, 4, "backward");
    button.element.focus();
    await button.trigger("click");
    await flushPromises();
    expect(document.activeElement).toBe(answer.element);
    expect([answer.element.selectionStart, answer.element.selectionEnd, answer.element.selectionDirection]).toEqual([0, 4, "backward"]);
    expect(answer.element.value).toBe("Keep the answer");
    const reply = pane.find<HTMLTextAreaElement>('[data-note-reply="n"] textarea');
    expect(reply.exists() ? reply.element.value : pane.get('[data-note-reply="n"] .ng-bubble-text').text()).toBe("Keep the reply");
    expect(scroll.mock.contexts[scroll.mock.contexts.length - 1]).toBe(answer.element);
    expect(scroll).toHaveBeenLastCalledWith({ block: "nearest" });
    expect(rig.invoke.mock.calls.filter(([cmd]) => cmd === "submit_popup" || cmd === "cancel_popup")).toEqual([]);
  });

  it("focuses the strict answer region without adding a normal Tab stop", async () => {
    await rig.mountInbox(noteToSend("n", 1), questionForm(2, true));
    const pane = rig.pane("q");
    const target = pane.get('.q-card[data-q-index="0"]');
    expect(target.attributes()).toMatchObject({ role: "region", tabindex: "-1" });
    await pane.get(skip).trigger("click");
    await flushPromises();
    expect(document.activeElement).toBe(target.element);
    expect(scroll.mock.contexts[scroll.mock.contexts.length - 1]).toBe(target.element);
  });

  it("focuses the current multipart step instead of the first question", async () => {
    await rig.mountInbox(noteToSend("n", 1), questionForm(2, false));
    const pane = rig.pane("q");
    const next = pane.findAll(".footer button").find(button => button.text().includes("Next"))!;
    await next.trigger("click");
    await flushPromises();
    const target = pane.get('.question-pane[role="region"]');
    expect(target.text()).toContain("Choice 2");
    await pane.get(skip).trigger("click");
    await flushPromises();
    expect(document.activeElement).toBe(target.element);
    expect(scroll.mock.contexts[scroll.mock.contexts.length - 1]).toBe(target.element);
  });

  it("keeps the two navigation arrows independent from the final submit action", async () => {
    rig.workspace();
    await rig.mountInbox(noteToSend("n", 1), questionForm(2, false, false));
    const pane = rig.pane("q");
    const next = pane.get(".nav-primary");
    expect(next.attributes("aria-label")).toBe("Next");
    expect(next.find("kbd").exists()).toBe(false);
    expect(pane.get(".nav-progress").text()).toBe("0 / 2 answered");
    expect(pane.find(".nav-unanswered").exists()).toBe(false);
    expect(pane.find(".nav-submit").exists()).toBe(false);
    await next.trigger("click");
    await flushPromises();
    expect(next.attributes("disabled")).toBeDefined();
    expect(pane.get(".nav-submit").text()).toContain("Submit");
    expect(pane.get(".nav-unanswered").text()).toBe("2 unanswered");
    await pane.get(".nav-previous").trigger("click");
    await flushPromises();
    expect(next.attributes("disabled")).toBeUndefined();
    expect(rig.invoke.mock.calls.some(([cmd]) => cmd === "submit_popup")).toBe(false);
  });

  it.each([true, false])("jumps to the first unanswered question and keeps Submit mounted (vertical: %s)", async vertical => {
    if (!vertical) rig.workspace();
    await rig.mountInbox(questionForm(3, vertical, false));
    const pane = rig.pane("q");
    const field = (i: number) => pane.get<HTMLTextAreaElement>(`[data-composer-index="${i}"] textarea`);
    await field(0).setValue("First answer");
    if (vertical) {
      field(2).element.focus();
      await flushPromises();
    } else {
      await pane.get(".nav-primary").trigger("click");
      await flushPromises();
      await pane.get(".nav-primary").trigger("click");
      await flushPromises();
    }
    const submit = pane.get<HTMLButtonElement>(".nav-submit").element;
    const hint = pane.get<HTMLButtonElement>(".nav-unanswered");
    expect(hint.element.nextElementSibling).toBe(submit);
    expect(hint.attributes("aria-label")).toBe("2 unanswered. Go to the first unanswered question");
    expect(hint.attributes("title")).toBe(hint.attributes("aria-label"));
    expect(submit.disabled).toBe(false);
    hint.element.focus();
    await hint.trigger("click");
    await flushPromises();
    expect(document.activeElement).toBe(field(1).element);
    await field(1).setValue("Second answer");
    expect(hint.text()).toBe("1 unanswered");
    await hint.trigger("click");
    await flushPromises();
    expect(document.activeElement).toBe(field(2).element);
    await field(2).setValue("Third answer");
    expect(pane.find(".nav-unanswered").exists()).toBe(false);
    expect(pane.get(".nav-submit").element).toBe(submit);
    expect(rig.invoke.mock.calls.some(([cmd]) => cmd === "submit_popup")).toBe(false);
  });

  it.each([true, false])("moves focus from the hint to the first unanswered strict-choice region (vertical: %s)", async vertical => {
    await rig.mountStandalone(questionForm(2, vertical));
    const pane = rig.inbox;
    if (vertical) await pane.get('.q-card[data-q-index="1"]').trigger("mousedown");
    else await pane.get(".nav-primary").trigger("click");
    await flushPromises();
    const hint = pane.get<HTMLButtonElement>(".nav-unanswered").element;
    const first = () => pane.get(vertical ? '.q-card[data-q-index="0"]' : ".question-pane");
    // The second activation targets the same question, with no new transition.
    for (let i = 0; i < 2; i++) {
      hint.focus();
      hint.click();
      await flushPromises();
      expect(first().text()).toContain("Choice 1");
      expect(document.activeElement).toBe(first().element);
      expect(first().attributes("tabindex")).toBe("-1");
    }
    expect(pane.get<HTMLButtonElement>(".nav-submit").element.disabled).toBe(true);
    expect(rig.invoke.mock.calls.some(([cmd]) => cmd === "submit_popup")).toBe(false);
  });

  it("focuses the multipart textbox for the current question index", async () => {
    await rig.mountInbox(noteToSend("n", 1), questionForm(2, false, false));
    const pane = rig.pane("q");
    const next = pane.findAll(".footer button").find(button => button.text().includes("Next"))!;
    await next.trigger("click");
    await flushPromises();
    const target = pane.get<HTMLTextAreaElement>('.question-pane [data-composer-index="1"] textarea');
    pane.get<HTMLButtonElement>(skip).element.focus();
    await pane.get(skip).trigger("click");
    await flushPromises();
    expect(document.activeElement).toBe(target.element);
    expect(scroll.mock.contexts[scroll.mock.contexts.length - 1]).toBe(target.element);
  });

  it("keeps a covered visit from reclaiming focus through its skip button", async () => {
    await rig.mountInbox(noteToSend("n", 1), askToSend("q", 2));
    const pane = rig.pane("q");
    await pane.get(".question-pane:not([data-note-reply]) textarea").setValue("Keep this answer");
    await pane.findAll(".footer button").find(button => button.text() === "Cancel")!.trigger("click");
    await flushPromises();
    const focused = document.activeElement;
    expect(focused?.closest('[role="alertdialog"], [role="dialog"]')).not.toBeNull();
    scroll.mockClear();
    await pane.get(skip).trigger("click");
    expect(document.activeElement).toBe(focused);
    expect(scroll).not.toHaveBeenCalled();
  });

  it("does not offer a skip on a singleton, on notes only, or in a hidden mixed visit", async () => {
    await rig.mountInbox(noteToSend("n1", 1), noteToSend("n2", 2), other());
    expect(rig.inbox.find(skip).exists()).toBe(false);
    await rig.arrive(askToSend("q", 3));
    expect(rig.pane("q").find(skip).exists()).toBe(true);
    await rig.select("b");
    expect(rig.inbox.find(skip).exists()).toBe(false);
  });

  it("waits while the first mixed visit finishes its layout", async () => {
    let release!: () => void;
    const finish = new Promise<void>(resolve => { release = resolve; });
    const original = rig.invoke.getMockImplementation()!;
    rig.invoke.mockImplementation(async (command, ...args) => {
      if (command === "popup_inbox_finish") await finish;
      return original(command, ...args);
    });
    await rig.mountInbox(noteToSend("n", 1), askToSend("q", 2));
    const pane = rig.pane("q");
    expect(pane.find(".question-pane[data-note-member=q] textarea").exists()).toBe(true);
    const premature = pane.find(skip).exists();
    release();
    await flushPromises();
    expect(premature).toBe(false);
    expect(pane.find(skip).exists()).toBe(true);
  });

  it("does not offer a skip when the question is the only ready card", async () => {
    await rig.mountInbox(askToSend("q", 2));
    let release!: () => void;
    rig.initGate.set("n", new Promise<void>(resolve => { release = resolve; }));
    await rig.arrive(noteToSend("n", 1));
    const pane = rig.pane("q");
    expect(pane.find(".question-pane:not([data-note-reply]) textarea").exists()).toBe(true);
    const premature = pane.find(skip).exists();
    release();
    await flushPromises();
    expect(premature).toBe(false);
    expect(pane.find(skip).exists()).toBe(true);
  });

  it("waits for a ready question before offering a skip", async () => {
    let release!: () => void;
    rig.initGate.set("q", new Promise<void>(resolve => { release = resolve; }));
    await rig.mountInbox(noteToSend("n0", 0), noteToSend("n", 1), askToSend("q", 2));
    expect(rig.inbox.find(".question-status.status-loading").exists()).toBe(true);
    expect(rig.inbox.find(skip).exists()).toBe(false);
    release();
    await flushPromises();
    expect(rig.pane("q").find(skip).exists()).toBe(true);
    await rig.end("n0");
    await rig.end("n");
    expect(rig.pane("q").find(skip).exists()).toBe(false);
  });
});
