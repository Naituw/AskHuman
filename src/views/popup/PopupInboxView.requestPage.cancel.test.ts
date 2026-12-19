import { flushPromises } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { isMac } from "../../lib/platform";
import type { AskRequest, PopupInboxRequest } from "../../lib/types";
import { useRequestPageInbox } from "./requestPageInbox.testkit";
import { askToSend, noteToSend } from "./requestPageSend.testkit";

vi.mock("../../lib/platform", async original => ({
  ...(await original<typeof import("../../lib/platform")>()),
  isMac: true, desktopPlatform: "mac", primaryModifierPressed: (event: KeyboardEvent) => event.metaKey,
}));

function form(item: PopupInboxRequest): AskRequest {
  if (item.interaction.type !== "ask") throw new Error("Expected an ask fixture");
  return item.interaction.request;
}

function gate() {
  let release!: (value?: unknown) => void;
  const promise = new Promise(resolve => { release = resolve; });
  return { promise, release };
}

const answer = (userInput = "", selectedOptions: string[] = []) => ({ userInput, selectedOptions, images: [], files: [] });
const noteCall = (requestId: string, receipt = "Received") => ["submit_popup", { requestId, submission: { answers: [answer("", [receipt])] } }];
const cancelCall = (requestId = "q") => ["cancel_popup", { requestId }];

describe("canceling a real mixed request page", () => {
  const rig = useRequestPageInbox(true);
  const scrollIntoView = Object.getOwnPropertyDescriptor(Element.prototype, "scrollIntoView");
  beforeEach(() => Object.defineProperty(Element.prototype, "scrollIntoView", { configurable: true, value: vi.fn() }));
  afterEach(() => {
    if (scrollIntoView) Object.defineProperty(Element.prototype, "scrollIntoView", scrollIntoView);
    else Reflect.deleteProperty(Element.prototype, "scrollIntoView");
  });
  const ask = () => askToSend("q", 3);
  const rows = () => rig.inbox.findAll(".inbox-row").map(row => row.attributes("data-inbox-row"));
  const visible = () => rig.inbox.get('.inbox-request[inert="false"]');
  const dialog = () => rig.inbox.find(".page-cancel-dialog");
  const button = () => rig.pane("q").get<HTMLButtonElement>(".footer > button:first-child").element;
  const qField = () => rig.pane("q").get<HTMLTextAreaElement>('.question-pane[data-note-member="q"] textarea');
  const keyboard = (target: EventTarget, key: string, options: KeyboardEventInit = {}) => {
    const event = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, key, ...options });
    target.dispatchEvent(event);
    return event;
  };
  const primary = { [isMac ? "metaKey" : "ctrlKey"]: true };
  const emit = (name: string, payload?: unknown) => rig.events.get(name)!({ payload });
  const losses = () => dialog().findAll("[data-discard]").map(item => [item.attributes("data-discard"), item.text()]);

  function host() {
    const calls: unknown[][] = [];
    const pending = new Map<string, { resolve: () => void; reject: (error: string) => void }>();
    const original = rig.invoke.getMockImplementation()!;
    rig.invoke.mockImplementation((command, ...args) => {
      if (command !== "submit_popup" && command !== "cancel_popup") return original(command, ...args);
      const { requestId } = args[0];
      calls.push([command, ...args]);
      expect(pending.has(requestId)).toBe(false);
      return new Promise<void>((resolve, reject) => { pending.set(requestId, { resolve, reject }); });
    });
    async function settle(id: string, error?: string) {
      const step = pending.get(id);
      expect(step).toBeDefined();
      pending.delete(id);
      if (error) step!.reject(error);
      else step!.resolve();
      await flushPromises();
    }
    async function terminal(requestId: string, winner = "popup", completion?: "sent" | "cancelled", keepDraft?: boolean) {
      emit("popup-inbox-terminal", { requestId, winner, completion, keepDraft });
      await flushPromises();
    }
    return { calls, settle, terminal };
  }

  async function seed(q = ask(), ...more: PopupInboxRequest[]) {
    await rig.mountInbox(noteToSend("n1", 1, "First receipt"), noteToSend("n2", 2, "Second receipt"), q, ...more);
  }

  async function clickCancel() { button().click(); await flushPromises(); }
  async function apply() { await dialog().get(".page-cancel-apply").trigger("click"); await flushPromises(); }
  async function keep() { await dialog().get(".page-cancel-keep").trigger("click"); await flushPromises(); }

  async function noteField(id: string, text = "") {
    const reply = () => visible().get(`[data-note-reply="${id}"]`);
    if (reply().attributes("data-reply-state") !== "typing") await reply().get("[data-reply-primary]").trigger("mousedown");
    const field = reply().get<HTMLTextAreaElement>("textarea");
    field.element.focus();
    if (text) await field.setValue(text);
    return field;
  }

  async function openAnnotation() {
    const body = rig.pane("q").get('[data-annotation-root][data-note-member="q"]').element;
    const text = document.createTreeWalker(body, NodeFilter.SHOW_TEXT).nextNode()!;
    const range = document.createRange();
    range.selectNodeContents(text);
    const rect = Object.getOwnPropertyDescriptor(Range.prototype, "getBoundingClientRect");
    Object.defineProperty(Range.prototype, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(100, 120, 120, 20) });
    try {
      body.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
      window.getSelection()!.removeAllRanges();
      window.getSelection()!.addRange(range);
      document.dispatchEvent(new MouseEvent("pointerup", { bubbles: true }));
      await new Promise(resolve => setTimeout(resolve, 10));
      await visible().get(".an-fab").trigger("click");
      await flushPromises();
    } finally {
      if (rect) Object.defineProperty(Range.prototype, "getBoundingClientRect", rect);
      else Reflect.deleteProperty(Range.prototype, "getBoundingClientRect");
    }
    return visible().get<HTMLTextAreaElement>(".an-editor textarea");
  }

  async function drop(field: HTMLTextAreaElement, path: string) {
    const previous = Object.getOwnPropertyDescriptor(document, "elementFromPoint");
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: () => field });
    try { rig.drop([path]); await flushPromises(); }
    finally {
      if (previous) Object.defineProperty(document, "elementFromPoint", previous);
      else Reflect.deleteProperty(document, "elementFromPoint");
    }
  }

  it.each(["notes first", "question first"])("starts an empty %s page without a confirmation and waits for each real terminal", async order => {
    const wire = host();
    const n1 = noteToSend("n1", 1, "First receipt"), n2 = noteToSend("n2", 2, "Second receipt");
    if (order === "notes first") { await rig.mountInbox(n1, n2); await rig.arrive(ask()); }
    else { await rig.mountInbox(ask()); await rig.arrive(n1); await rig.arrive(n2); }
    await clickCancel();
    expect(dialog().find(".page-cancel-apply").exists()).toBe(false);
    expect(visible().get(".footer > .btn-primary:last-child").text()).toBe("Send");
    expect(visible().get<HTMLButtonElement>(".btn-later").element.disabled).toBe(false);
    expect(wire.calls).toEqual([noteCall("n1", "First receipt")]);
    await wire.settle("n1");
    await wire.terminal("n1", "popup", "sent");
    await wire.terminal("n2", "popup", "sent");
    expect(visible().findAll('.ng-head[data-note-member^="n"]')).toHaveLength(2);
    await wire.settle("n2");
    expect(wire.calls).toEqual([noteCall("n1", "First receipt"), noteCall("n2", "Second receipt"), cancelCall()]);
    await wire.settle("q");
    expect(rows()).toEqual(["q"]);
    expect(dialog().exists()).toBe(true);
    expect(dialog().attributes("aria-busy")).toBe("true");
    expect(visible().findAll('.ng-head[data-note-member^="n"]')).toHaveLength(2);
    await wire.terminal("q");
    expect(rows()).toEqual([]);
    expect(dialog().exists()).toBe(false);
    expect(rig.invoke.mock.calls.filter(([name]) => name === "popup_inbox_idle")).toEqual([["popup_inbox_idle"]]);
  });

  it.each(["notes first", "question first"])("freezes the %s confirmation when a delayed older note joins", async order => {
    const wire = host();
    const n1 = noteToSend("n1", 1), n2 = noteToSend("n2", 2);
    if (order === "notes first") { await rig.mountInbox(n1, n2); await rig.arrive(ask()); }
    else { await rig.mountInbox(ask()); await rig.arrive(n1); await rig.arrive(n2); }
    await qField().setValue("discard this answer");
    await noteField("n2", "discard this reply");
    const before = visible().element;
    const content = visible().get(".content").element;
    await clickCancel();
    expect(losses()).toEqual([["noteReplies", "1 note reply"], ["answers", "1 question answer"]]);
    expect(wire.calls).toEqual([]);
    await rig.arrive(noteToSend("n3", 2));
    expect(dialog().text()).toContain("2 notes");
    await apply();
    for (const id of ["n1", "n2"]) { await wire.terminal(id, "popup", "sent"); await wire.settle(id); }
    await wire.terminal("q");
    expect(visible().findAll('.ng-head[data-note-member^="n"]')).toHaveLength(3);
    await wire.settle("q");
    expect(wire.calls).toEqual([noteCall("n1"), noteCall("n2"), cancelCall()]);
    expect(rows()).toEqual(["n3"]);
    expect(visible().element).toBe(before);
    expect(visible().get(".content").element).toBe(content);
    expect(rig.inbox.find("[data-completion-phase]").exists()).toBe(false);
  });

  it("updates the confirmation count and losses when a frozen note ends remotely", async () => {
    const wire = host();
    await seed();
    await noteField("n1", "reply now handled elsewhere");
    await qField().setValue("still to discard");
    await clickCancel();
    expect(dialog().text()).toContain("2 notes will be marked as read");
    expect(losses()).toEqual([["noteReplies", "1 note reply"], ["answers", "1 question answer"]]);
    await wire.terminal("n1", "agent");
    expect(dialog().text()).toContain("1 note will be marked as read");
    expect(losses()).toEqual([["answers", "1 question answer"]]);
    await apply();
    await wire.settle("n2");
    await wire.terminal("n2", "popup", "sent");
    await wire.settle("q");
    await wire.terminal("q");
    expect(wire.calls).toEqual([noteCall("n2", "Second receipt"), cancelCall()]);
  });

  it("keeps an unfinished annotation in the same editor with its selection", async () => {
    const wire = host();
    const q = ask();
    form(q).annotatable = true;
    await seed(q);
    const input = await openAnnotation();
    await input.setValue("partly written");
    input.element.setSelectionRange(1, 6, "backward");
    const quote = visible().get(".an-quote").text();
    await clickCancel();
    expect(losses()).toEqual([["annotations", "1 annotation"]]);
    expect(visible().find(".an-chip").exists()).toBe(false);
    await rig.arrive(noteToSend("n3", 4));
    await keep();
    expect(wire.calls).toEqual([]);
    expect(visible().find(".an-chip").exists()).toBe(false);
    expect(visible().find("mark[data-annotation-id]").exists()).toBe(false);
    expect(visible().get(".an-editor textarea").element).toBe(input.element);
    expect(visible().get(".an-quote").text()).toBe(quote);
    expect(document.activeElement).toBe(input.element);
    expect([input.element.value, input.element.selectionStart, input.element.selectionEnd, input.element.selectionDirection])
      .toEqual(["partly written", 1, 6, "backward"]);
    await input.setValue("partly written, now complete");
    await visible().get(".an-editor .btn-primary").trigger("click");
    expect(visible().get("mark[data-annotation-id]").attributes("data-annotation-n")).toBe("1");
    expect(visible().get(".an-chip .an-count").text()).toBe("1");
  });

  it("includes an unadded annotation only when the user sends after Keep", async () => {
    const wire = host();
    const q = ask();
    form(q).annotatable = true;
    await seed(q);
    await qField().setValue("answer to Q");
    const editor = await openAnnotation();
    await editor.setValue("kept but not added");
    await clickCancel();
    await keep();
    expect(wire.calls).toEqual([]);
    expect(visible().get(".an-editor textarea").element).toBe(editor.element);
    expect(editor.element.value).toBe("kept but not added");
    expect(visible().find(".an-chip").exists()).toBe(false);
    expect(visible().find("mark[data-annotation-id]").exists()).toBe(false);

    visible().get<HTMLButtonElement>(".footer > .btn-primary:last-child").element.click();
    await flushPromises();
    expect(wire.calls).toEqual([noteCall("n1", "First receipt")]);
    await wire.settle("n1");
    expect(wire.calls).toEqual([noteCall("n1", "First receipt"), noteCall("n2", "Second receipt")]);
    await wire.settle("n2");
    expect(wire.calls).toStrictEqual([
      noteCall("n1", "First receipt"),
      noteCall("n2", "Second receipt"),
      ["submit_popup", {
        requestId: "q",
        submission: {
          answers: [answer("answer to Q")],
          directive: undefined,
          annotations: [{ quote: "Note q", note: "kept but not added" }],
        },
      }],
    ]);
    await wire.settle("q");
    for (const id of ["n1", "n2", "q"]) await wire.terminal(id, "popup", "sent");
  });

  it("keeps an unfinished annotation through execution and a failed question cancellation", async () => {
    const wire = host();
    const q = ask();
    form(q).annotatable = true;
    await seed(q);
    const input = await openAnnotation();
    await input.setValue("partly written");
    input.element.setSelectionRange(1, 6, "backward");
    await clickCancel();
    await apply();
    for (const id of ["n1", "n2"]) { await wire.settle(id); await wire.terminal(id, "popup", "sent"); }
    await wire.settle("q", "question refused");
    expect(dialog().get(".page-cancel-apply").text()).toBe("Retry failed items");
    await keep();
    expect(visible().get(".an-editor textarea").element).toBe(input.element);
    expect(document.activeElement).toBe(input.element);
    expect([input.element.value, input.element.selectionStart, input.element.selectionEnd, input.element.selectionDirection])
      .toEqual(["partly written", 1, 6, "backward"]);
  });

  it.each(["Cancel", "Keep"])("keeps an empty annotation editor through the %s pointer press for another card's draft", async press => {
    const wire = host();
    const q = ask();
    form(q).annotatable = true;
    await seed(q);
    await noteField("n2", "retained reply");
    const input = await openAnnotation();
    expect(input.element.value).toBe("");
    if (press === "Cancel") button().dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 0 }));
    await clickCancel();
    expect(losses()).toEqual([["noteReplies", "1 note reply"]]);
    if (press === "Keep") dialog().get(".page-cancel-keep").element.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 0 }));
    await keep();
    expect(visible().get(".an-editor textarea").element).toBe(input.element);
    expect(wire.calls).toEqual([]);
  });

  it("keeps an open note reply expanded while the confirmation takes its focus", async () => {
    const wire = host();
    await seed();
    const field = await noteField("n2", "continue this reply");
    field.element.setSelectionRange(1, 4, "backward");
    await clickCancel();
    expect(document.activeElement).toBe(dialog().get(".page-cancel-keep").element);
    expect(visible().get('[data-note-reply="n2"]').attributes("data-reply-state")).toBe("typing");
    await keep();
    expect(document.activeElement).toBe(field.element);
    expect(field.element.selectionDirection).toBe("backward");
    expect(wire.calls).toEqual([]);
  });

  it("retries only a failed acknowledgement after the question has left", async () => {
    const wire = host();
    await seed();
    await noteField("n2", "untouched draft");
    await qField().setValue("discarded question answer");
    await clickCancel();
    await rig.arrive(noteToSend("n3", 4));
    await apply();
    await wire.settle("n1");
    await wire.terminal("n1", "popup", "sent");
    await wire.settle("n2", "ack rejected");
    await wire.settle("q");
    await wire.terminal("q");
    expect(rows()).toEqual(["n2"]);
    expect(visible().find('[data-note-member="q"]').exists()).toBe(false);
    expect(visible().get('[data-cancel-error="n2"]').text()).toContain("ack rejected");
    expect(dialog().get('[data-cancel-failure="n2"] .page-cancel-failure-label').text()).toBe("Note · Note n2");
    expect(visible().get<HTMLTextAreaElement>('[data-note-reply="n2"] textarea').element.value).toBe("untouched draft");
    expect(dialog().get(".page-cancel-apply").text()).toBe("Retry failed items");
    await apply();
    expect(wire.calls).toEqual([noteCall("n1", "First receipt"), noteCall("n2", "Second receipt"), cancelCall(), noteCall("n2", "Second receipt")]);
    await wire.terminal("n2", "popup", "sent");
    await wire.settle("n2");
    expect(rows()).toEqual(["n3"]);
    expect(dialog().exists()).toBe(false);
  });

  it("continues after the first acknowledgement fails and keeps an unsuccessful question", async () => {
    const wire = host();
    const n1 = noteToSend("n1", 1, "First receipt");
    form(n1).message.text = "**Review** payroll before sending this update.";
    await rig.mountInbox(n1, noteToSend("n2", 2, "Second receipt"), ask());
    await qField().setValue("keep after refusal");
    await clickCancel();
    await apply();
    await wire.settle("n1", "first refused");
    await wire.settle("n2");
    await wire.terminal("n2", "popup", "sent");
    await wire.settle("q", "question refused");
    expect(wire.calls).toEqual([noteCall("n1", "First receipt"), noteCall("n2", "Second receipt"), cancelCall()]);
    const noteError = "Could not mark this note as received. first refused";
    const questionError = "Could not cancel this question. question refused";
    expect(visible().get('[data-cancel-error="n1"]').text()).toBe(noteError);
    expect(visible().get('[data-cancel-error="q"]').text()).toBe(questionError);
    expect(dialog().get('[data-cancel-failure="n1"] .page-cancel-failure-label').text()).toBe("Note · Review payroll before sendin…");
    expect(dialog().get('[data-cancel-failure="q"] .page-cancel-failure-label').text()).toBe("Question");
    expect(dialog().findAll(".page-cancel-failure-reason").map(item => item.text())).toEqual([noteError, questionError]);
    await keep();
    expect(dialog().exists()).toBe(false);
    expect(visible().find("[data-cancel-error]").exists()).toBe(false);
    expect(qField().element.value).toBe("keep after refusal");
  });

  it("omits an acknowledgement failure that ended remotely before Q settled", async () => {
    const wire = host();
    await seed();
    await clickCancel();
    await wire.settle("n1", "first refused");
    await wire.terminal("n1", "agent");
    await wire.settle("n2");
    await wire.terminal("n2", "popup", "sent");
    await wire.settle("q");
    await wire.terminal("q");
    expect(rows()).toEqual([]);
    expect(dialog().exists()).toBe(false);
  });

  it("updates the failure list when one of two failed items ends remotely", async () => {
    const wire = host();
    await seed();
    await clickCancel();
    await wire.settle("n1", "first refused");
    await wire.settle("n2");
    await wire.terminal("n2", "popup", "sent");
    await wire.settle("q", "question refused");
    expect(dialog().get(".page-cancel-failed").text()).toBe("2 items remain:");
    await wire.terminal("n1", "agent");
    expect(dialog().get(".page-cancel-failed").text()).toBe("1 item remains:");
    expect(dialog().findAll("[data-cancel-failure]").map(item => item.attributes("data-cancel-failure"))).toEqual(["q"]);
    expect(dialog().get(".page-cancel-failure-reason").text()).toBe("Could not cancel this question. question refused");
  });

  it("retries only Q from a failed attempt that left a single question", async () => {
    const wire = host();
    await seed();
    await qField().setValue("keep until the host cancels it");
    await clickCancel();
    await apply();
    for (const id of ["n1", "n2"]) { await wire.settle(id); await wire.terminal(id, "popup", "sent"); }
    await wire.settle("q", "question refused");
    expect(visible().findAll(".ng-head")).toHaveLength(0);
    expect(visible().get('[data-cancel-error="q"]').text()).toContain("question refused");
    expect(visible().get<HTMLTextAreaElement>(".question-pane textarea").element.value).toBe("keep until the host cancels it");
    await apply();
    expect(wire.calls).toEqual([noteCall("n1", "First receipt"), noteCall("n2", "Second receipt"), cancelCall(), cancelCall()]);
    await wire.settle("q");
    await wire.terminal("q");
    expect(rows()).toEqual([]);
  });

  it("leaves silently when a failed cancellation acknowledgement lands after its timeout", async () => {
    const wire = host();
    await seed(ask(), askToSend("b", 4, { agentSessionId: "other" }));
    await clickCancel();
    await wire.settle("n1");
    await wire.terminal("n1", "popup", "sent");
    await wire.settle("n2", "popup answer acknowledgement timed out");
    await wire.settle("q");
    await wire.terminal("q");
    expect(visible().attributes("data-inbox-request")).toBe("n2");
    expect(dialog().get(".page-cancel-apply").text()).toBe("Retry failed items");
    const phases: string[] = [];
    const observer = new MutationObserver(records => {
      for (const record of records) if (record.oldValue) phases.push(record.oldValue);
    });
    observer.observe(rig.inbox.get(".inbox-root").element, { attributeFilter: ["data-completion-phase"], attributeOldValue: true });
    try { await wire.terminal("n2", "popup", "sent"); }
    finally { observer.disconnect(); }
    expect(phases).toEqual([]);
    expect(dialog().exists()).toBe(false);
    expect(visible().attributes("data-inbox-request")).toBe("b");
  });

  it.each(["popup request is no longer pending", "Cancel rejected: request is no longer pending (host)"])
  ("waits for a real Q terminal after no longer pending without a local success (%s)", async message => {
    const wire = host();
    await seed();
    await clickCancel();
    for (const id of ["n1", "n2"]) { await wire.settle(id); await wire.terminal(id, "popup", "sent"); }
    await wire.settle("q", message);
    expect(rows()).toEqual(["q"]);
    expect(dialog().attributes("aria-busy")).toBe("true");
    await wire.terminal("q", "agent");
    expect(rows()).toEqual([]);
    expect(dialog().exists()).toBe(false);
  });

  it("treats remote Q during confirmation as Keep and handles its real draft separately", async () => {
    const wire = host();
    await seed();
    await qField().setValue("draft stays with Q's caller");
    const field = await noteField("n2", "note stays on the page");
    field.element.setSelectionRange(0, 4, "backward");
    await clickCancel();
    await wire.terminal("q", "caller", undefined, true);
    expect(dialog().exists()).toBe(false);
    expect(wire.calls).toEqual([]);
    expect(rows()).toEqual(["n1"]);
    expect(visible().get<HTMLTextAreaElement>('[data-note-reply="n2"] textarea').element.value).toBe("note stays on the page");
    expect(document.activeElement).toBe(field.element);
    expect([field.element.selectionStart, field.element.selectionEnd, field.element.selectionDirection]).toEqual([0, 4, "backward"]);
    expect(rig.invoke.mock.calls).toContainEqual(["popup_inbox_draft", { requestId: "q", draft: { answers: [answer("draft stays with Q's caller")] } }]);
  });

  it("continues the approved note acknowledgements when Q ends during execution", async () => {
    const wire = host();
    await seed();
    await clickCancel();
    await wire.terminal("q", "agent");
    await wire.settle("n1");
    await wire.terminal("n1", "popup", "sent");
    await wire.settle("n2");
    await wire.terminal("n2", "popup", "sent");
    expect(wire.calls).toEqual([noteCall("n1", "First receipt"), noteCall("n2", "Second receipt")]);
    expect(rows()).toEqual([]);
  });

  it("retains the frame after Q is terminal while its invoke and another arrival are still in flight", async () => {
    const wire = host();
    await seed();
    await clickCancel();
    for (const id of ["n1", "n2"]) { await wire.terminal(id, "popup", "sent"); await wire.settle(id); }
    await wire.terminal("q");
    await rig.arrive(noteToSend("n3", 4));
    expect(getComputedStyle(visible().element).display).not.toBe("none");
    expect(visible().findAll('.ng-head[data-note-member^="n"]')).toHaveLength(2);
    expect(rig.row("n3").classes()).toContain("unread");
    await wire.settle("q");
    expect(rows()).toEqual(["n3"]);
  });

  it("cancels an empty question page without counting or clearing another row's draft and unread note", async () => {
    const wire = host();
    await seed(ask(), askToSend("b", 4, { agentSessionId: "other" }), noteToSend("n3", 5));
    await rig.select("n3");
    await rig.openReply("n3");
    const field = rig.pane("n3").get<HTMLTextAreaElement>("textarea");
    await field.setValue("keep this out of Q's cancellation");
    await rig.select("q");
    await rig.arrive(noteToSend("n4", 6));
    const late = rig.row("n3");
    expect(late.classes()).toContain("unread");
    expect(late.get("em").text()).toBe("Draft");
    await clickCancel();
    expect(dialog().find(".page-cancel-apply").exists()).toBe(false);
    for (const id of ["n1", "n2"]) { await wire.terminal(id, "popup", "sent"); await wire.settle(id); }
    await wire.settle("q");
    await wire.terminal("q");
    expect(wire.calls).toEqual([noteCall("n1", "First receipt"), noteCall("n2", "Second receipt"), cancelCall()]);
    expect(rows()).toEqual(["b", "n3"]);
    expect(visible().attributes("data-inbox-request")).toBe("b");
    expect(late.classes()).toContain("unread");
    expect(late.get("em").text()).toBe("Draft");
    await rig.select("n3");
    expect(visible().get<HTMLTextAreaElement>('[data-note-reply="n3"] textarea').element.value).toBe("keep this out of Q's cancellation");
  });

  it("waits for restored draft facts even after the card is ready", async () => {
    const draft = gate();
    const original = rig.invoke.getMockImplementation()!;
    rig.invoke.mockImplementation((name, ...args) => name === "popup_draft_claim" && args[0].requestId === "n2"
      ? draft.promise : original(name, ...args));
    const wire = host();
    await seed();
    expect(button().disabled).toBe(true);
    await clickCancel();
    expect(wire.calls).toEqual([]);
    draft.release({ annotations: [], answers: [answer("old restored reply")], missingImages: 0 });
    await flushPromises();
    expect(button().disabled).toBe(false);
    await clickCancel();
    expect(losses()).toEqual([["noteReplies", "1 note reply"]]);
    expect(wire.calls).toEqual([]);
  });

  it.each(["image", "file"])("counts a reply that contains only a %s", async kind => {
    const original = rig.invoke.getMockImplementation()!;
    rig.invoke.mockImplementation((name, ...args) => name === "popup_drop_read_image"
      ? Promise.resolve("data:image/png;base64,QUJD") : original(name, ...args));
    const wire = host();
    await seed();
    await drop((await noteField("n2")).element, kind === "image" ? "/tmp/note.png" : "/tmp/note.txt");
    await clickCancel();
    expect(losses()).toEqual(kind === "image" ? [["images", "1 image"]] : [["files", "1 file"]]);
    expect(wire.calls).toEqual([]);
  });

  it.each(["ordinary", "What's next"])("counts only the selection of a %s todo", async kind => {
    const q = ask();
    form(q).whatsNext = kind === "What's next";
    if (kind === "What's next") form(q).questions[0].predefinedOptions = [{ text: "End this turn", recommended: false }];
    const original = rig.invoke.getMockImplementation()!;
    rig.invoke.mockImplementation((name, ...args) => name === "todos_list"
      ? Promise.resolve([{ id: "task", text: "Read the ledger", createdAtMs: 1 }]) : original(name, ...args));
    const wire = host();
    await seed(q);
    if (kind === "ordinary") await visible().get(".todo-toggle").trigger("click");
    await visible().get('.option[data-todo-id="task"]').trigger("click");
    await clickCancel();
    expect(losses()).toEqual([["selectedTodos", "1 to-do selection"]]);
    expect(wire.calls).toEqual([]);
    expect(rig.invoke.mock.calls.some(([name]) => name === "todos_complete")).toBe(false);
  });

  it.each([true, false])("counts only a directive on a mixed page, mixed=%s", async mixed => {
    const wire = host();
    if (mixed) await seed();
    else await rig.mountInbox(ask());
    await visible().get(".qr-trigger").trigger("click");
    await visible().get('[data-item="away"]').trigger("click");
    await visible().get(".qr-note").setValue("Away from the desk");
    await clickCancel();
    if (mixed) {
      expect(losses()).toEqual([["armedDirectives", "1 armed directive"]]);
      expect(wire.calls).toEqual([]);
    } else {
      expect(dialog().exists()).toBe(false);
      expect(wire.calls).toEqual([cancelCall()]);
      await wire.settle("q");
      await wire.terminal("q");
    }
  });

  it("counts unsubmitted to-do text in the sidebar and discard dialog, including after the add row closes", async () => {
    const wire = host();
    await seed();
    await visible().get(".todo-entry").trigger("click");
    const field = visible().get<HTMLTextAreaElement>(".todo-add-input");
    await field.setValue("   ");
    expect(rig.row("q").find("em").exists()).toBe(false);
    await field.setValue("Follow up tomorrow");
    keyboard(field.element, "Escape");
    await flushPromises();
    expect(rig.row("q").get("em").text()).toBe("Draft");
    await clickCancel();
    expect(losses()).toEqual([["selectedTodos", "1 to-do selection"]]);
    expect(wire.calls).toEqual([]);
    await keep();
    await visible().get(".todo-entry").trigger("click");
    expect(visible().get<HTMLTextAreaElement>(".todo-add-input").element.value).toBe("Follow up tomorrow");
  });

  it.each(["mute", "away"])("marks the row as drafted only while %s is armed", async kind => {
    await seed();
    await visible().get(".qr-trigger").trigger("click");
    await visible().get(`[data-item="${kind}"]`).trigger("click");
    expect(rig.row("q").get("em").text()).toBe("Draft");
    await visible().get(".qr-bar-close").trigger("click");
    expect(rig.row("q").find("em").exists()).toBe(false);
  });

  it("counts the saved annotation and its unfinished edit only once", async () => {
    const wire = host();
    const q = ask();
    form(q).annotatable = true;
    await seed(q);
    const editor = await openAnnotation();
    await editor.setValue("original annotation");
    await visible().get(".an-editor .btn-primary").trigger("click");
    await visible().get("mark[data-annotation-id]").trigger("click");
    const editing = visible().get<HTMLTextAreaElement>(".an-editor textarea");
    await editing.setValue("edited annotation not saved");
    await clickCancel();
    expect(losses()).toEqual([["annotations", "1 annotation"]]);
    await keep();
    expect(visible().get(".an-editor textarea").element).toBe(editing.element);
    expect(editing.element.value).toBe("edited annotation not saved");
    expect(wire.calls).toEqual([]);
  });

  it("uses a single reservation when the original confirm and a send are attempted in one event turn", async () => {
    const wire = host();
    await seed();
    await qField().setValue("do not submit this answer");
    const send = visible().get<HTMLButtonElement>(".footer .btn-primary").element;
    button().click();
    send.click();
    await flushPromises();
    expect(dialog().find(".page-cancel-apply").exists()).toBe(true);
    expect(wire.calls).toEqual([]);
    await keep();
    send.click();
    await flushPromises();
    expect(button().disabled).toBe(true);
    await clickCancel();
    expect(dialog().exists()).toBe(false);
    expect(wire.calls).toEqual([noteCall("n1", "First receipt")]);
    await wire.settle("n1", "stop test");
  });

  it("does not permit page cancellation while a note initializes or a reply image is being read", async () => {
    const loading = gate(), picture = gate();
    rig.initGate.set("n2", loading.promise as Promise<void>);
    const original = rig.invoke.getMockImplementation()!;
    rig.invoke.mockImplementation((name, ...args) => name === "popup_drop_read_image"
      ? picture.promise.then(() => "data:image/png;base64,QUJD") : original(name, ...args));
    const wire = host();
    await rig.mountInbox(ask());
    await rig.arrive(noteToSend("n1", 1));
    await rig.arrive(noteToSend("n2", 2));
    expect(button().disabled).toBe(true);
    loading.release();
    await flushPromises();
    expect(button().disabled).toBe(false);
    await drop((await noteField("n2")).element, "/tmp/pending.png");
    expect(button().disabled).toBe(true);
    picture.release();
    await flushPromises();
    await clickCancel();
    expect(losses()).toEqual([["images", "1 image"]]);
    expect(wire.calls).toEqual([]);
  });

  it("gates the multi-question Cancel button and preserves the focused field on mouse press", async () => {
    const loading = gate();
    rig.initGate.set("n2", loading.promise as Promise<void>);
    const wire = host();
    const q = ask();
    form(q).questions.push({ message: "Second question", predefinedOptions: [] });
    await rig.mountInbox(q);
    await rig.arrive(noteToSend("n1", 1));
    await rig.arrive(noteToSend("n2", 2));
    expect(button().disabled).toBe(true);
    loading.release();
    await flushPromises();
    expect(button().disabled).toBe(false);
    const field = visible().get<HTMLTextAreaElement>('[data-note-member="q"] textarea');
    field.element.focus();
    await field.setValue("first answer");
    const press = new MouseEvent("mousedown", { bubbles: true, cancelable: true, button: 0 });
    button().dispatchEvent(press);
    expect(press.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(field.element);
    await clickCancel();
    expect(losses()).toEqual([["answers", "1 question answer"]]);
    await keep();
    expect(document.activeElement).toBe(field.element);
    expect(wire.calls).toEqual([]);
  });

  it("does not treat a failed member initialization as an empty card", async () => {
    rig.initGate.set("n2", Promise.reject("could not load the note"));
    const logged = vi.spyOn(console, "error").mockImplementation(() => {});
    const wire = host();
    try { await seed(); }
    finally { logged.mockRestore(); }
    expect(button().disabled).toBe(true);
    await clickCancel();
    expect(wire.calls).toEqual([]);
    emit("popup-inbox-close");
    await flushPromises();
    expect(rig.inbox.find(".inbox-close-dialog").exists()).toBe(true);
  });

  it("rejects cancellation when a member is still submitting after the send runner releases its lock", async () => {
    const wire = host();
    await seed();
    await qField().setValue("answer to send");
    await visible().get(".footer .btn-primary").trigger("click");
    await wire.settle("n1");
    await wire.settle("n2", "stop before Q");
    expect(button().disabled).toBe(true);
    await clickCancel();
    expect(wire.calls).toEqual([noteCall("n1", "First receipt"), noteCall("n2", "Second receipt")]);
    await wire.terminal("n1", "popup", "sent");
    expect(button().disabled).toBe(false);
  });

  it.each(["question", "last notes"])("refuses a stale Cancel click when the %s just became terminal", async ended => {
    const wire = host();
    await seed();
    if (ended === "question") emit("popup-inbox-terminal", { requestId: "q", winner: "agent" });
    else for (const requestId of ["n1", "n2"]) emit("popup-inbox-terminal", { requestId, winner: "agent" });
    await clickCancel();
    expect(wire.calls).toEqual([]);
    expect(dialog().exists()).toBe(false);
  });

  it("hides a native preview under confirmation and restores the same owner on Keep", async () => {
    vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
    const geometry = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      return this.matches(".attachment-preview-native") ? new DOMRect(570, 48, 320, 570) : new DOMRect();
    });
    const original = rig.invoke.getMockImplementation()!;
    rig.invoke.mockImplementation(async (command, ...args) => {
      if (command === "popup_inbox_layout" && args[0].preview) {
        return { ...await original(command, ...args), previewWidth: 320, frame: { width: 1132, height: 620 } };
      }
      if (command === "popup_preview_read") return { ...args[0], content: { kind: "native" } };
      return original(command, ...args);
    });
    const wire = host();
    const q = ask();
    form(q).message.files = [{ path: "/tmp/reference.pdf", name: "reference.pdf", isImage: false, size: 1024 }];
    const previews = () => rig.invoke.mock.calls.filter(([name]) => name === "popup_preview_native").map(([, args]) => args);
    try {
      await seed(q);
      await qField().setValue("keep my answer");
      await visible().get(".attachment").trigger("click");
      await vi.dynamicImportSettled();
      await flushPromises();
      expect(previews().slice(-1)[0]).toMatchObject({ requestId: "q", index: 0 });
      await clickCancel();
      expect(previews().slice(-1)[0]).toMatchObject({ requestId: "q", index: null });
      emit("popup-preview-native-key", { requestId: "q", index: 0, key: "Enter", ...primary });
      await flushPromises();
      expect(wire.calls).toEqual([]);
      emit("popup-preview-native-key", { requestId: "q", index: 0, key: "Escape" });
      await flushPromises();
      await keep();
      expect(previews().slice(-1)[0]).toMatchObject({ requestId: "q", index: 0 });
      expect(visible().get(".attachment-preview-name").text()).toBe("reference.pdf");
    } finally { geometry.mockRestore(); }
  });

  it("keeps a deferred-page confirmation open across app blur and the peek-collapse timer", async () => {
    const wire = host();
    await seed();
    await qField().setValue("retain after blur");
    await visible().get(".btn-later").trigger("click");
    await flushPromises();
    emit("popup-inbox-focus", "q");
    await flushPromises();
    await clickCancel();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      emit("popup-app-active", false);
      await vi.advanceTimersByTimeAsync(250);
      expect(rig.inbox.get(".inbox-root").attributes("data-view")).toBe("expanded");
      expect(dialog().exists()).toBe(true);
      expect(wire.calls).toEqual([]);
    } finally { vi.useRealTimers(); }
  });

  it("keeps the old close-current ordering and legacy acknowledgement timing when Q arrived first", async () => {
    const wire = host();
    await rig.mountInbox(ask(), noteToSend("n1", 1), noteToSend("n2", 2));
    emit("popup-inbox-close");
    await flushPromises();
    const close = rig.inbox.get(".inbox-close-dialog");
    await close.findAll("button")[1].trigger("click");
    await flushPromises();
    expect(wire.calls).toEqual([cancelCall()]);
    await wire.settle("q");
    await wire.settle("n1");
    await wire.settle("n2");
    expect(dialog().exists()).toBe(false);
    expect(wire.calls).toEqual([cancelCall(), noteCall("n1"), noteCall("n2")]);
    expect(visible().findAll(".ng-head")).toHaveLength(0);
    await wire.terminal("n1", "popup", "sent");
    await wire.terminal("n2", "popup", "sent");
    await wire.terminal("q");
    expect(rows()).toEqual([]);
  });

  it("acknowledges the whole row without waiting for terminal events", async () => {
    const wire = host();
    await rig.mountInbox(noteToSend("n1", 1), noteToSend("n2", 2));
    await rig.inbox.get('.inbox-entry:has([data-inbox-row="n1"]) .flag-ack').trigger("click");
    await flushPromises();
    expect(wire.calls).toEqual([noteCall("n1")]);
    await wire.settle("n1");
    expect(wire.calls).toEqual([noteCall("n1"), noteCall("n2")]);
    await wire.settle("n2");
    expect(rows()).toEqual([]);
  });

  it("traps dialog keys and opens the original close dialog through the window shortcut", async () => {
    const wire = host();
    await seed();
    await qField().setValue("draft");
    await clickCancel();
    expect(document.activeElement).toBe(dialog().get(".page-cancel-keep").element);
    keyboard(document.activeElement!, "Tab", { shiftKey: true });
    expect(document.activeElement).toBe(dialog().get(".page-cancel-apply").element);
    keyboard(document.activeElement!, "Tab");
    expect(document.activeElement).toBe(dialog().get(".page-cancel-keep").element);
    expect(keyboard(document.activeElement!, "Enter", primary).defaultPrevented).toBe(true);
    keyboard(document.activeElement!, "w", primary);
    await flushPromises();
    expect(dialog().exists()).toBe(false);
    expect(rig.inbox.find(".inbox-close-dialog").exists()).toBe(true);
    expect(wire.calls).toEqual([]);
  });

  it("moves focus from confirmation to the working dialog, then to Keep after failure", async () => {
    const wire = host();
    await seed();
    await qField().setValue("draft to discard");
    await clickCancel();
    const confirmation = dialog().get<HTMLButtonElement>(".page-cancel-apply");
    confirmation.element.focus();
    await apply();
    expect(document.activeElement).toBe(dialog().element);
    expect(dialog().get("#page-cancel-title").text()).toBe("Canceling this page…");
    expect(dialog().text()).toBe("Canceling this page…");
    expect(dialog().findAll("button")).toHaveLength(0);
    expect(losses()).toEqual([]);
    for (const id of ["n1", "n2"]) { await wire.settle(id); await wire.terminal(id, "popup", "sent"); }
    await wire.settle("q", "question refused");
    expect(document.activeElement).toBe(dialog().get(".page-cancel-keep").element);
  });

  it.each(["Escape", "backdrop"])("keeps drafts and returns focus when dismissed using %s", async dismissal => {
    const wire = host();
    await seed();
    const field = qField();
    field.element.focus();
    await field.setValue("keep this answer");
    await clickCancel();
    if (dismissal === "Escape") keyboard(document.activeElement!, "Escape");
    else await rig.inbox.get(".page-cancel-backdrop").trigger("click");
    await flushPromises();
    expect(dialog().exists()).toBe(false);
    expect(wire.calls).toEqual([]);
    expect(document.activeElement).toBe(field.element);
    expect(field.element.value).toBe("keep this answer");
  });

  it("uses Escape to keep the failed items, clears the errors, and releases the reservation", async () => {
    const wire = host();
    await seed();
    const field = qField();
    field.element.focus();
    await field.setValue("retained answer");
    await clickCancel();
    await apply();
    await wire.settle("n1");
    await wire.terminal("n1", "popup", "sent");
    await wire.settle("n2", "note refused");
    await wire.settle("q", "question refused");
    keyboard(document.activeElement!, "Escape");
    await flushPromises();
    expect(dialog().exists()).toBe(false);
    expect(visible().find("[data-cancel-error]").exists()).toBe(false);
    expect(document.activeElement).toBe(field.element);
    expect(field.element.value).toBe("retained answer");
    expect(button().disabled).toBe(false);
    await clickCancel();
    expect(dialog().get("#page-cancel-title").text()).toBe("Cancel this page?");
    expect(wire.calls).toEqual([noteCall("n1", "First receipt"), noteCall("n2", "Second receipt"), cancelCall()]);
  });

  it("keeps the unapplied cancellation before opening the original native window-close dialog", async () => {
    const wire = host();
    await seed();
    await qField().setValue("keep through the window close prompt");
    await clickCancel();
    emit("popup-inbox-close");
    await flushPromises();
    expect(dialog().exists()).toBe(false);
    expect(rig.inbox.find(".inbox-close-dialog").exists()).toBe(true);
    expect(qField().element.value).toBe("keep through the window close prompt");
    expect(wire.calls).toEqual([]);
  });

  it("does not restore the canceled page's focus into the successor visit", async () => {
    const wire = host();
    const rect = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 500, 500));
    try {
      await seed(ask(), askToSend("b", 4, { agentSessionId: "other" }));
      const field = qField();
      field.element.focus();
      await field.setValue("discard this answer before leaving");
      await clickCancel();
      await apply();
      for (const id of ["n1", "n2"]) { await wire.settle(id); await wire.terminal(id, "popup", "sent"); }
      await wire.settle("q");
      await wire.terminal("q");
      expect(visible().attributes("data-inbox-request")).toBe("b");
      expect(document.activeElement).toBe(document.body);
    } finally { rect.mockRestore(); }
  });

  it.each([false, true])("defers external focus until the cancellation settles (workspace %s)", async persistent => {
    if (persistent) rig.workspace();
    const wire = host();
    await seed(ask(), askToSend("b", 4, { agentSessionId: "other" }));
    await clickCancel();
    emit("popup-inbox-focus", "b");
    await flushPromises();
    expect(visible().attributes("data-inbox-request")).toBe("q");
    for (const id of ["n1", "n2"]) { await wire.settle(id, "refused"); }
    await wire.settle("q", "refused");
    expect(dialog().exists()).toBe(false);
    expect(visible().attributes("data-inbox-request")).toBe("b");
  });

  it("leaves an unapplied confirmation open for same-visit host focus and keeps it on a switch", async () => {
    const wire = host();
    await seed(ask(), askToSend("b", 4, { agentSessionId: "other" }));
    await qField().setValue("retain the answer on A");
    await clickCancel();
    emit("popup-inbox-focus", "n1");
    await flushPromises();
    expect(dialog().exists()).toBe(true);
    expect(document.activeElement).toBe(dialog().get(".page-cancel-keep").element);
    emit("popup-inbox-focus", "b");
    await flushPromises();
    expect(dialog().exists()).toBe(false);
    expect(visible().attributes("data-inbox-request")).toBe("b");
    expect(wire.calls).toEqual([]);
    await rig.select("q");
    expect(qField().element.value).toBe("retain the answer on A");
  });

  it("does not let Escape or native close take over an executing cancellation", async () => {
    const wire = host();
    await seed();
    await clickCancel();
    expect(dialog().attributes("aria-busy")).toBe("true");
    keyboard(dialog().element, "Escape");
    emit("popup-inbox-close");
    await flushPromises();
    expect(rig.inbox.find(".inbox-close-dialog").exists()).toBe(false);
    expect(dialog().exists()).toBe(true);
    expect(dialog().attributes("aria-busy")).toBe("true");
    expect(wire.calls).toEqual([noteCall("n1", "First receipt")]);
  });

  it("ignores backdrop clicks while the authorized cancellation is executing", async () => {
    const wire = host();
    await seed();
    await clickCancel();
    await rig.inbox.get(".page-cancel-backdrop").trigger("click");
    expect(dialog().exists()).toBe(true);
    expect(dialog().attributes("aria-busy")).toBe("true");
    expect(wire.calls).toEqual([noteCall("n1", "First receipt")]);
  });

  it("does not start a second dialog from a stale footer click after window close", async () => {
    const wire = host();
    await seed();
    await qField().setValue("do not discard this answer");
    emit("popup-inbox-close");
    await clickCancel();
    expect(rig.inbox.find(".inbox-close-dialog").exists()).toBe(true);
    expect(dialog().exists()).toBe(false);
    expect(wire.calls).toEqual([]);
  });

  it("lifts the executing dialog and animates a full mixed-page cancellation into the successor", async () => {
    vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    const wire = host();
    await seed(ask(), askToSend("b", 4, { agentSessionId: "other" }));
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      await clickCancel();
      for (const id of ["n1", "n2"]) { await wire.settle(id); await wire.terminal(id, "popup", "sent"); }
      await wire.settle("q");
      await wire.terminal("q", "popup", "cancelled");
      expect(dialog().exists()).toBe(false);
      expect(rig.pane("q").attributes("data-answer-phase")).toBe("out");
      expect(rig.inbox.get('.inbox-entry:has([data-inbox-row="q"])').classes()).toContain("inbox-entry-collapse");
      await vi.advanceTimersByTimeAsync(126);
      await flushPromises();
      expect(rig.pane("b").attributes("data-answer-phase")).toBe("in");
      await vi.advanceTimersByTimeAsync(174);
      await flushPromises();
      expect(rows()).toEqual(["b"]);
      expect(rig.inbox.find("[data-completion-phase]").exists()).toBe(false);
    } finally { vi.useRealTimers(); }
  });

  it("animates active folded-row All received and keeps background All received silent", async () => {
    vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    const wire = host();
    await rig.mountInbox(
      noteToSend("n1", 1), noteToSend("n2", 2),
      { ...noteToSend("m1", 3, "Other"), agentSessionId: "other" },
      { ...noteToSend("m2", 4, "Other"), agentSessionId: "other" },
    );
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      // Background folded row clears without animating the active page.
      await rig.inbox.get('.inbox-entry:has([data-inbox-row="m1"]) .flag-ack').trigger("click");
      await flushPromises();
      await wire.settle("m1");
      await wire.settle("m2");
      expect(rig.inbox.find("[data-completion-phase]").exists()).toBe(false);
      expect(rows()).toEqual(["n1"]);

      // Active folded row animates out into the successor and collapses its row.
      await rig.arrive(askToSend("b", 5, { agentSessionId: "third" }));
      await rig.inbox.get('.inbox-entry:has([data-inbox-row="n1"]) .flag-ack').trigger("click");
      await flushPromises();
      await wire.settle("n1");
      await wire.settle("n2");
      expect(rig.pane("n1").attributes("data-answer-phase")).toBe("out");
      expect(rig.inbox.get('.inbox-entry:has([data-inbox-row="n1"])').classes()).toContain("inbox-entry-collapse");
      await vi.advanceTimersByTimeAsync(126);
      await flushPromises();
      expect(rig.pane("b").attributes("data-answer-phase")).toBe("in");
      await vi.advanceTimersByTimeAsync(174);
      await flushPromises();
      expect(rows()).toEqual(["b"]);
      expect(rig.inbox.find("[data-completion-phase]").exists()).toBe(false);
    } finally { vi.useRealTimers(); }
  });
});
