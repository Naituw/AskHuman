import { flushPromises } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { isMac, primaryShortcutLabel } from "../../lib/platform";
import type { AskRequest, PopupInboxRequest, PopupInit } from "../../lib/types";
import { permission } from "./pageProjection.testkit";
import { useRequestPageInbox } from "./requestPageInbox.testkit";
import { askToSend, holdSubmissions, noteToSend } from "./requestPageSend.testkit";
import PopupRegions from "./PopupRegions.vue";

function form(item: PopupInboxRequest): AskRequest {
  if (item.interaction.type !== "ask") throw new Error("Expected an ask");
  return item.interaction.request;
}
const primary = { [isMac ? "metaKey" : "ctrlKey"]: true };
const sendHint = primaryShortcutLabel("enter");
function press(target: EventTarget, init: KeyboardEventInit) {
  const event = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });
  target.dispatchEvent(event);
  return event;
}
const key = (target: EventTarget, value: string) => press(target, { key: value, ...primary });
function gate() {
  let release!: () => void;
  let reject!: (reason: string) => void;
  const promise = new Promise<void>((resolve, fail) => { release = resolve; reject = fail; });
  return { promise, release, reject };
}
const answer = (userInput = "", selectedOptions: string[] = []) => ({ userInput, selectedOptions, images: [], files: [] });
const ipc = (serial: number, requestId: string, submission: object) => ({ serial, command: "submit_popup", args: { requestId, submission } });
const received = (serial: number, id: string) => ipc(serial, id, { answers: [answer("", ["Received"])] });
const questionReply = (serial: number, ...texts: string[]) => ipc(serial, "q", { answers: texts.map(text => answer(text)), directive: undefined });
const pic = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGOQm/AfAAJ9Aa5x8yHNAAAAAElFTkSuQmCC";

describe("mixed page sends from the real footer", () => {
  const rig = useRequestPageInbox(true);
  const scrollIntoView = Object.getOwnPropertyDescriptor(Element.prototype, "scrollIntoView");
  beforeEach(() => Object.defineProperty(Element.prototype, "scrollIntoView", { configurable: true, value: vi.fn() }));
  afterEach(() => {
    if (scrollIntoView) Object.defineProperty(Element.prototype, "scrollIntoView", scrollIntoView);
    else Reflect.deleteProperty(Element.prototype, "scrollIntoView");
  });
  const { invoke, pane, arrive } = rig;
  const rows = () => rig.inbox.findAll(".inbox-row").map(row => row.attributes("data-inbox-row"));
  const button = (id = "q") => pane(id).get<HTMLButtonElement>(".footer button.btn-primary:last-child");
  const qField = (id = "q") => pane(id).get<HTMLTextAreaElement>(`.question-pane[data-note-member="${id}"] textarea`);
  async function send(id = "q") { button(id).element.click(); await flushPromises(); }
  function completionPhases() {
    const phases: (string | null)[] = [];
    const observer = new MutationObserver(records => { for (const record of records) phases.push(record.oldValue); });
    observer.observe(rig.inbox.get(".inbox-root").element, { attributeOldValue: true, attributeFilter: ["data-completion-phase"] });
    return { phases, disconnect: () => observer.disconnect() };
  }
  async function fill(id: string, value: string) {
    const opening = pane("q").find(`[data-note-reply="${id}"] [data-reply-primary]`);
    if (opening.exists()) await opening.trigger("mousedown");
    const field = pane("q").get<HTMLTextAreaElement>(`[data-note-reply="${id}"] textarea`);
    await field.setValue(value);
    return field;
  }
  async function dropOnReply(field: HTMLTextAreaElement, path: string) {
    const atPoint = Object.getOwnPropertyDescriptor(document, "elementFromPoint");
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: () => field });
    try {
      rig.drop([path]);
      await flushPromises();
    } finally {
      if (atPoint) Object.defineProperty(document, "elementFromPoint", atPoint);
      else Reflect.deleteProperty(document, "elementFromPoint");
    }
  }
  async function seed(...extra: PopupInboxRequest[]) {
    await rig.mountInbox(noteToSend("n1", 1), noteToSend("n2", 2), askToSend("q", 3), ...extra);
    await qField().setValue("answer to Q");
  }
  async function finishNotes(host: ReturnType<typeof holdSubmissions>) {
    for (const id of ["n1", "n2"]) {
      await host.terminal(id, "popup", "sent");
      await host.settle(id);
    }
  }

  async function expectBatch(host: ReturnType<typeof holdSubmissions>, ...expected: ReturnType<typeof ipc>[]) {
    await flushPromises();
    for (const [index, { args }] of expected.entries()) {
      expect(host.calls).toStrictEqual(expected.slice(0, index + 1));
      await host.settle(args.requestId);
    }
    for (const { args } of expected) await host.terminal(args.requestId, "popup", "sent");
    expect(host.calls).toStrictEqual(expected);
  }

  function configureQuestion(options: Pick<PopupInit, "verticalQuestions" | "popupSubmitKey">) {
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation(async (command, ...args) => {
      const result = await original(command, ...args);
      return command === "popup_init" && args[0].requestId === "q" ? { ...result, ...options } : result;
    });
  }

  function threeQuestions() {
    const q = askToSend("q", 3);
    form(q).questions = ["First", "Second", "Third"].map(message => ({ message, predefinedOptions: [] }));
    return q;
  }

  const openPresets = () => pane("q").get(".qr-trigger").trigger("click");
  const preset = (index = 0) => pane("q").get<HTMLButtonElement>(`[data-item="preset-${index}"]`);

  it("requires fresh consent when a later reply changes to wake during a notes-only send", async () => {
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), noteToSend("n2", 2), noteToSend("n3", 3));
    await pane("n1").get('[data-note-reply="n2"] [data-reply-primary]').trigger("mousedown");
    await pane("n1").get('[data-note-reply="n2"] textarea').setValue("reply two");
    await pane("n1").get(".note-send").trigger("click");
    rig.events.get("agent-resolved")!({ payload: { requestId: "n2", replyMode: "wake" } });
    await host.settle("n1");
    expect(host.calls[1].args).not.toHaveProperty("wake");
    await host.settle("n2", "needsWake");
    expect(host.ids()).toEqual(["n1", "n2"]);
    await pane("n1").get(".note-wake-confirm .btn-primary").trigger("click");
    expect(host.calls[2].args).toEqual({ ...host.calls[1].args, wake: true });
    await host.terminal("n1", "popup", "sent");
    await host.settle("n2");
    expect(host.calls[3]).toEqual(received(4, "n3"));
    await host.settle("n3");
    await host.terminal("n2", "popup", "sent");
    await host.terminal("n3", "popup", "sent");
    expect(invoke.mock.calls.filter(([command]) => command === "popup_inbox_idle")).toHaveLength(1);
  });

  it("releases a notes-only batch when a later note is still reading a picture", async () => {
    const read = gate();
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation((name, ...args) => name === "popup_drop_read_image"
      ? read.promise.then(() => pic) : original(name, ...args));
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), noteToSend("n2", 2), noteToSend("n3", 3));
    await pane("n1").get(".note-send").trigger("click");
    await pane("n1").get('[data-note-reply="n2"] [data-reply-primary]').trigger("mousedown");
    await dropOnReply(pane("n1").get<HTMLTextAreaElement>('[data-note-reply="n2"] textarea').element, "/tmp/image.png");
    await host.settle("n1");
    expect(host.ids()).toEqual(["n1"]);
    await host.terminal("n1", "popup", "sent");
    read.release();
    await flushPromises();
    await pane("n2").get(".note-send").trigger("click");
    expect(host.ids()).toEqual(["n1", "n2"]);
  });

  it("sends only the surviving confirmed notes when another note arrives mid-batch", async () => {
    const host = holdSubmissions(rig);
    const first = noteToSend("n1", 1);
    form(first).replyMode = "wake";
    await rig.mountInbox(first, noteToSend("n2", 2), noteToSend("n3", 3));
    await pane("n1").get('[data-note-reply="n1"] [data-reply-primary]').trigger("mousedown");
    await pane("n1").get('[data-note-reply="n1"] textarea').setValue("wake up");
    await pane("n1").get(".note-send").trigger("click");
    await pane("n1").get(".note-wake-confirm .btn-primary").trigger("click");
    expect(host.calls[0].args.wake).toBe(true);
    await arrive(noteToSend("n4", 4));
    await host.terminal("n2", "agent");
    await host.settle("n1");
    await host.settle("n3");
    await host.terminal("n1", "popup", "sent");
    await host.terminal("n3", "popup", "sent");
    expect(host.ids()).toEqual(["n1", "n3"]);
    expect(rows()).toEqual(["n4"]);
  });

  async function annotate(id: string, text: string) {
    const member = `[data-note-member="${id}"]`;
    const body = pane("q").get(`${member}[data-annotation-root], ${member} [data-annotation-root]`).element;
    const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
    const textNode = walker.nextNode()!;
    const range = document.createRange();
    range.selectNodeContents(textNode);
    const prior = Object.getOwnPropertyDescriptor(Range.prototype, "getBoundingClientRect");
    Object.defineProperty(Range.prototype, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(100, 120, 120, 20) });
    try {
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      try {
        body.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
        const selection = window.getSelection()!;
        selection.removeAllRanges();
        selection.addRange(range);
        document.dispatchEvent(new MouseEvent("pointerup", { bubbles: true }));
        await vi.advanceTimersByTimeAsync(0);
      } finally { vi.useRealTimers(); }
      await flushPromises();
      await pane("q").get(".an-fab").trigger("click");
      await pane("q").get(".an-editor textarea").setValue(text);
      await pane("q").get(".an-editor .btn-primary").trigger("click");
    } finally {
      if (prior) Object.defineProperty(Range.prototype, "getBoundingClientRect", prior);
      else Reflect.deleteProperty(Range.prototype, "getBoundingClientRect");
      window.getSelection()!.removeAllRanges();
    }
  }

  it.each(["single", "multi", "armed", "multi armed"])("shows one visit's %s sending state throughout the batch", async kind => {
    const host = holdSubmissions(rig);
    const q = kind.startsWith("multi") ? threeQuestions() : askToSend("q", 3);
    const otherNote = noteToSend("b1", 4);
    otherNote.agentSessionId = "other";
    const other = askToSend("b", 5, { agentSessionId: "other" });
    await rig.mountInbox(noteToSend("n1", 1), noteToSend("n2", 2), q, otherNote, other);
    if (kind.startsWith("multi")) {
      const last = pane("q").get('.q-card[data-q-index="2"]');
      await last.trigger("mousedown");
      await last.get("textarea").setValue("answer to Q");
    } else await qField().setValue("answer to Q");
    if (kind.endsWith("armed")) {
      await pane("q").get(".qr-trigger:not(.an-chip)").trigger("click");
      await pane("q").get('[data-item="mute"]').trigger("click");
    }
    await send();
    expect(host.calls).toEqual([received(1, "n1")]);
    expect(button().text()).toBe("Sending…");
    expect(button().element.disabled).toBe(true);
    expect(pane("q").get<HTMLButtonElement>(".btn-later").element.disabled).toBe(true);
    await rig.select("b");
    expect(button("b").text()).toMatch(/^Send/);
    expect(pane("b").get<HTMLButtonElement>(".btn-later").element.disabled).toBe(false);

    await host.settle("n1");
    await host.settle("n2");
    await host.settle("q");
    expect(host.ids()).toEqual(["n1", "n2", "q"]);
    await rig.select("q");
    expect(button().text()).toBe("Sending…");
    expect(pane("q").get<HTMLButtonElement>(".btn-later").element.disabled).toBe(true);
    await host.terminal("n1", "popup", "sent");
    await host.terminal("n2", "popup", "sent");
    await host.terminal("q", "popup", "sent");
  });

  it.each(["single", "multi", "armed"])("locks %s quick reply only on the sending visit and releases it on failure", async kind => {
    const host = holdSubmissions(rig);
    const q = kind === "multi" ? threeQuestions() : askToSend("q", 3);
    const otherNote = noteToSend("b1", 4);
    otherNote.agentSessionId = "other";
    const other = askToSend("b", 5, { agentSessionId: "other" });
    await rig.mountInbox(noteToSend("n1", 1), noteToSend("n2", 2), q, otherNote, other);
    if (kind === "multi") {
      const last = pane("q").get('.q-card[data-q-index="2"]');
      await last.trigger("mousedown");
      await last.get("textarea").setValue("answer to Q");
    } else await qField().setValue("answer to Q");
    if (kind === "armed") {
      await openPresets();
      await pane("q").get('[data-item="mute"]').trigger("click");
    }
    const trigger = (id: string) => pane(id).get<HTMLButtonElement>(".qr-trigger");
    const menuOpen = (id: string) => pane(id).find(".qr-menu").exists();
    await send();
    expect(host.calls).toEqual([received(1, "n1")]);
    key(document.activeElement!, "k");
    await flushPromises();
    expect({ disabled: trigger("q").element.disabled, menuOpen: menuOpen("q") }).toEqual({ disabled: true, menuOpen: false });

    await rig.select("b");
    expect(trigger("b").element.disabled).toBe(false);
    key(document.activeElement!, "k");
    await flushPromises();
    expect(menuOpen("b")).toBe(true);
    await rig.select("q");
    expect(trigger("q").element.disabled).toBe(true);
    await host.settle("n1", "note delivery refused");
    expect(trigger("q").element.disabled).toBe(false);
    key(document.activeElement!, "k");
    await flushPromises();
    expect(menuOpen("q")).toBe(true);
    expect(host.calls).toEqual([received(1, "n1")]);
  });

  it("shows the send key only when the question can be sent and a note does not own it", async () => {
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), askToSend("q", 2));
    expect(button().element.disabled).toBe(true);
    expect(button().find("kbd").exists()).toBe(false);
    await qField().setValue("Q can send");
    expect(button().get("kbd").text()).toBe(sendHint);
    const field = (await fill("n1", "")).element;
    field.focus();
    await flushPromises();
    expect(button().find("kbd").exists()).toBe(true);
    await fill("n1", "N can finish");
    expect(button().find("kbd").exists()).toBe(false);
    expect(pane("q").get(".ng-finish kbd").text()).toBe(sendHint);
    qField().element.focus();
    await flushPromises();
    expect(button().find("kbd").exists()).toBe(true);
    expect(pane("q").find(".ng-finish kbd").exists()).toBe(false);
    expect(host.calls).toEqual([]);
  });

  it.each(["single", "multi"])("lists both cards' numbered annotations in the %s footer and routes by card", async kind => {
    const host = holdSubmissions(rig);
    const q = kind === "single" ? askToSend("q", 3) : threeQuestions();
    form(q).annotatable = true;
    form(q).message = { text: kind === "single" ? "" : "Question message for the list", files: [] };
    await rig.mountInbox(noteToSend("n1", 1), q);
    await pane("q").get(`[data-note-member="q"] textarea`).setValue("answer to Q");
    await annotate("n1", "note annotation");
    await annotate("q", "question annotation");
    const chip = () => pane("q").get(".an-chip");
    const listRows = () => pane("q").findAll(".an-list .an-row");
    expect(chip().get(".an-count").text()).toBe("2");
    await chip().trigger("click");
    const groups = pane("q").findAll(".an-list [data-annotation-card]");
    expect(groups.map(group => group.attributes("data-annotation-card"))).toEqual(["n1", "q"]);
    expect(groups.map(group => group.get(".an-card-excerpt").text())).toEqual([
      "Note n1", kind === "single" ? "Which?" : "Question message for the list",
    ]);
    expect(listRows().map(row => row.get(".an-num").text())).toEqual(["1", "1"]);

    const marks = pane("q").findAll(".an-mark");
    expect(marks.map(mark => mark.attributes("data-annotation-id"))).toEqual(["1", "1"]);
    const located = vi.mocked(Element.prototype.scrollIntoView);
    located.mockClear();
    await listRows()[1].trigger("click");
    expect(located.mock.contexts).toContain(marks[1].element);
    expect(located.mock.contexts).not.toContain(marks[0].element);
    await listRows()[1].findAll("button")[0].trigger("click");
    const editor = pane("q").get<HTMLTextAreaElement>(".an-editor textarea");
    expect(editor.element.value).toBe("question annotation");
    await chip().trigger("click");
    expect(listRows()).toHaveLength(0);
    await editor.setValue("edited question annotation");
    key(editor.element, "Enter");
    await flushPromises();
    expect(pane("q").find(".an-editor").exists()).toBe(false);
    expect(host.calls).toEqual([]);
    await chip().trigger("click");
    expect(listRows().map(row => row.get(".an-row-text").text())).toEqual(["note annotation", "edited question annotation"]);
    key(listRows()[1].element, "Enter");
    await flushPromises();
    expect(host.calls).toEqual([]);
    press(listRows()[1].element, { key: "Escape" });
    await flushPromises();
    expect(listRows()).toHaveLength(0);
    await chip().trigger("click");
    await listRows()[1].findAll("button")[1].trigger("click");
    expect(listRows().map(row => row.get(".an-row-text").text())).toEqual(["note annotation"]);
    await listRows()[0].findAll("button")[0].trigger("click");
    const noteEditor = pane("q").get<HTMLTextAreaElement>(".an-editor textarea");
    await noteEditor.setValue("unfinished text from a note");
    press(noteEditor.element, { key: "Escape" });
    await flushPromises();
    expect(pane("q").find(".an-editor").exists()).toBe(false);
    await chip().trigger("click");
    expect(listRows()[0].get(".an-row-text").text()).toBe("note annotation");
    const clock = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 1000);
    key(listRows()[0].element, "w");
    clock.mockRestore();
    await flushPromises();
    expect(rig.inbox.find(".inbox-close-dialog").exists()).toBe(true);
    expect(host.calls).toEqual([]);
  });

  it.each(["note first", "question first"])("sends each card's own wire payload once, %s", async order => {
    const q = askToSend("q", 5);
    form(q).annotatable = true;
    form(q).questions[0].predefinedOptions = [{ text: "Use B", recommended: false }];
    const n1 = noteToSend("n1", 1, "Seen by N1");
    const n2 = noteToSend("n2", 3);
    const b = askToSend("b", 2, { agentSessionId: "other" });
    const c = askToSend("c", 6, { agentSessionId: "third" });
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation((command, ...args) => command === "popup_drop_read_image" ? Promise.resolve(pic) : original(command, ...args));
    const host = holdSubmissions(rig);
    if (order === "note first") {
      await rig.mountInbox(n1, n2);
      await arrive(q);
    } else {
      await rig.mountInbox(q);
      await arrive(n1);
      await arrive(n2);
    }
    await arrive(b);
    await arrive(c);
    await qField().setValue("Q's draft");
    await pane("q").get('.question-pane[data-note-member="q"] .option').trigger("click");
    await annotate("q", "Q's annotation");
    await annotate("n2", "N2's annotation");
    const field = await fill("n2", "N2's reply");
    field.element.focus();
    const atPoint = Object.getOwnPropertyDescriptor(document, "elementFromPoint");
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: () => field.element });
    try {
      rig.drop(["/tmp/n.png", "/tmp/n2.txt"]);
      await flushPromises();
    } finally {
      if (atPoint) Object.defineProperty(document, "elementFromPoint", atPoint);
      else Reflect.deleteProperty(document, "elementFromPoint");
    }
    expect(pane("q").find('[data-note-reply="n2"] .reply-file').exists()).toBe(true);
    invoke.mockClear();
    button().element.click();
    button().element.click();
    await flushPromises();
    expect(button().element.disabled).toBe(true);
    key(qField().element, "Enter");
    expect(host.ids()).toEqual(["n1"]);
    await host.settle("n1");
    expect(host.ids()).toEqual(["n1", "n2"]);
    expect(invoke.mock.calls.filter(([command]) => command === "popup_init")).toEqual([]);
    await host.settle("n2");
    expect(host.ids()).toEqual(["n1", "n2", "q"]);
    expect(pane("q").find('[data-note-member="q"][data-sent]').exists()).toBe(false);
    expect(host.calls.every(call => !("wake" in call.args))).toBe(true);
    expect(JSON.parse(JSON.stringify(host.calls))).toEqual([
      ipc(1, "n1", { answers: [answer("", ["Seen by N1"])] }),
      ipc(2, "n2", {
        answers: [{ ...answer("N2's reply"), images: [{ data: pic, mediaType: "image/png", filename: "n.png" }], files: ["/tmp/n2.txt"] }],
        annotations: [{ quote: "Note n2", note: "N2's annotation" }],
      }),
      ipc(3, "q", { answers: [answer("Q's draft", ["Use B"])], annotations: [{ quote: "Note q", note: "Q's annotation" }] }),
    ]);
    const { phases, disconnect } = completionPhases();
    await host.settle("q");
    expect(rows()).toEqual(["q", "b", "c"]);
    await host.terminal("q", "popup", "sent");
    expect(rows()).toEqual(["q", "b", "c"]);
    await host.terminal("n2", "popup", "sent");
    expect(rows()).toEqual(["q", "b", "c"]);
    expect(phases).toEqual([]);
    await host.terminal("n1", "popup", "sent");
    disconnect();
    expect(phases.filter(phase => phase === "waiting")).toHaveLength(1);
    expect(host.timeline).toEqual([
      ["call", "n1"], ["resolve", "n1"], ["call", "n2"], ["resolve", "n2"], ["call", "q"], ["resolve", "q"],
      ["terminal", "q", "popup", "sent", undefined], ["terminal", "n2", "popup", "sent", undefined],
      ["terminal", "n1", "popup", "sent", undefined],
    ]);
    expect(rows()).toEqual(["b", "c"]);
    expect(rig.row("b").attributes("aria-current")).toBe("true");
    expect(invoke.mock.calls.filter(([command]) => command === "popup_init")).toEqual([["popup_init", { requestId: "b" }]]);
  });

  it.each(["loading", "failed"])("keeps the whole send disabled when a member is %s", async state => {
    const wait = gate();
    rig.initGate.set("n2", wait.promise);
    const host = holdSubmissions(rig);
    await rig.mountInbox(askToSend("q", 3));
    await arrive(noteToSend("n1", 1));
    await arrive(noteToSend("n2", 2));
    await qField().setValue("answer to Q");
    expect(button().element.disabled).toBe(true);
    await send();
    expect(host.ids()).toEqual([]);
    if (state === "failed") {
      const logged = vi.spyOn(console, "error").mockImplementation(() => {});
      wait.reject("broken note init");
      await flushPromises();
      logged.mockRestore();
      expect(button().element.disabled).toBe(true);
      expect(host.ids()).toEqual([]);
    } else {
      wait.release();
      await flushPromises();
      expect(button().element.disabled).toBe(false);
      await send();
      expect(host.ids()).toEqual(["n1"]);
      await host.settle("n1", "test stop");
    }
  });

  it.each(["button", "primary Enter", "bare Enter"])("uses the same single-question batch from %s", async entrance => {
    if (entrance === "bare Enter") configureQuestion({ popupSubmitKey: "enter" });
    const host = holdSubmissions(rig);
    await seed();
    qField().element.focus();
    if (entrance === "button") button().element.click();
    else if (entrance === "bare Enter") press(qField().element, { key: "Enter" });
    else {
      key(qField().element, "Enter");
      key(qField().element, "Enter");
    }
    await expectBatch(host, received(1, "n1"), received(2, "n2"), questionReply(3, "answer to Q"));
    expect(rows()).toEqual([]);
  });

  it.each(["primary Enter", "bare Enter"])("leaves IME and Shift/Alt newline handling intact for %s", async entrance => {
    const bare = entrance === "bare Enter";
    if (bare) configureQuestion({ popupSubmitKey: "enter" });
    const host = holdSubmissions(rig);
    await seed();
    const field = qField().element;
    field.focus();
    field.setSelectionRange(field.value.length, field.value.length);
    const submitKey = { key: "Enter", ...(bare ? {} : primary) };
    expect(press(field, { ...submitKey, isComposing: true }).defaultPrevented).toBe(false);
    expect(press(field, { ...submitKey, keyCode: 229 } as KeyboardEventInit).defaultPrevented).toBe(false);
    expect(field.value).toBe("answer to Q");
    expect(press(field, { key: "Enter", shiftKey: true }).defaultPrevented).toBe(true);
    expect(field.value).toBe("answer to Q\n");
    expect(press(field, { key: "Enter", altKey: true }).defaultPrevented).toBe(true);
    expect(field.value).toBe("answer to Q\n\n");
    await flushPromises();
    expect(host.calls).toEqual([]);
  });

  it("rejects a submission key when Q has no S8 answer", async () => {
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), askToSend("q", 2));
    await fill("n1", "content on the note is not an answer to Q");
    qField().element.focus();
    key(qField().element, "Enter");
    await flushPromises();
    expect(host.calls).toEqual([]);
  });

  it("sends the directive frozen by the key and never sends while editing or disarming it", async () => {
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), askToSend("q", 2));
    await openPresets();
    press(window, { key: "Enter" });
    await flushPromises();
    await pane("q").get(".qr-bar-close").trigger("click");
    await openPresets();
    await pane("q").get('[data-item="away"]').trigger("click");
    const scope = pane("q").get(".qr-scope");
    const note = pane("q").get(".qr-note");
    await scope.setValue("session");
    await note.setValue("  frozen reason  ");
    expect(host.calls).toEqual([]);
    key(qField().element, "Enter");
    expect(host.ids()).toEqual(["n1"]);
    await scope.setValue("global");
    await note.setValue("changed after the key");
    await pane("q").get(".qr-bar-close").trigger("click");
    await expectBatch(host, received(1, "n1"), ipc(2, "q", {
      answers: [answer()], directive: { kind: "away", scope: "session", note: "frozen reason" },
    }));
  });

  it.each(["click", "menu Enter", "menu digit", "armed click"])("sends a preset through the same batch by %s", async entrance => {
    const q = threeQuestions();
    form(q).quickReplies = ["A preset", "Second preset"];
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), noteToSend("n2", 2), q);
    await pane("q").get('.q-card[data-q-index="0"] textarea').setValue("keep my answer");
    const group = pane("q").getComponent(PopupRegions).props("members").find(member => member.id === "q")!.scope!.group!;
    expect(group.canSendPage({ kind: "preset", text: "A preset" })).toBe(true);
    expect(group.canSendPage({ kind: "preset", text: "   " })).toBe(false);
    const armed = entrance === "armed click";
    if (armed) {
      await openPresets();
      await pane("q").get('[data-item="mute"]').trigger("click");
      expect(host.calls).toEqual([]);
    }
    await openPresets();
    if (entrance === "menu Enter") {
      press(window, { key: "ArrowDown" });
      press(window, { key: "Enter" });
    } else if (entrance === "menu digit") press(window, { key: "2" });
    else preset().element.click();
    if (armed) {
      expect(host.ids()).toEqual(["n1"]);
      await pane("q").get(".qr-bar-close").trigger("click");
    }
    const text = entrance === "menu Enter" || entrance === "menu digit" ? "Second preset" : "A preset";
    await expectBatch(host, received(1, "n1"), received(2, "n2"), ipc(3, "q", {
      answers: [answer("keep my answer"), answer(text), answer(text)],
      directive: armed ? { kind: "mute", scope: "session" } : undefined,
    }));
  });

  it.each(["strict choice", "What's next", "no empty questions"])("rejects a preset with no target on %s", async state => {
    const q = askToSend("q", 2);
    form(q).quickReplies = ["A preset"];
    form(q).selectOnly = state === "strict choice";
    form(q).whatsNext = state === "What's next";
    if (state === "strict choice") form(q).questions[0].predefinedOptions = [{ text: "Choose this", recommended: false }];
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), q);
    if (state === "no empty questions") await qField().setValue("existing answer");
    if (state === "strict choice") await pane("q").get('.question-pane[data-note-member="q"] .option').trigger("click");
    const group = pane("q").getComponent(PopupRegions).props("members").find(member => member.id === "q")!.scope!.group!;
    expect(group.canSendPage({ kind: "preset", text: "A preset" })).toBe(false);
    await openPresets();
    if (state === "no empty questions") {
      expect(preset().attributes("aria-disabled")).toBe("true");
      preset().element.click();
    } else expect(pane("q").find(".qr-preset").exists()).toBe(false);
    press(window, { key: "1" });
    press(window, { key: "Enter" });
    await flushPromises();
    expect(host.calls).toEqual([]);
  });

  it("keeps the preset available in its menu while the batch waits for a member", async () => {
    const wait = gate();
    const q = askToSend("q", 3);
    form(q).quickReplies = ["A preset"];
    rig.initGate.set("n2", wait.promise);
    const host = holdSubmissions(rig);
    await rig.mountInbox(q);
    await arrive(noteToSend("n1", 1));
    await arrive(noteToSend("n2", 2));
    await openPresets();
    expect(preset().attributes("aria-disabled")).toBe("false");
    preset().element.click();
    await flushPromises();
    expect(host.calls).toEqual([]);
    wait.release();
    await flushPromises();
    await openPresets();
    preset().element.click();
    expect(host.calls).toEqual([received(1, "n1")]);
    await flushPromises();
    expect(pane("q").find(".qr-menu").exists()).toBe(false);
    await expectBatch(host, received(1, "n1"), received(2, "n2"), questionReply(3, "A preset"));
  });

  it("rejects the armed submission key when a strict choice is still missing", async () => {
    const q = askToSend("q", 2);
    form(q).selectOnly = true;
    form(q).questions[0].predefinedOptions = [{ text: "Choose this", recommended: false }];
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), q);
    await openPresets();
    await pane("q").get('[data-item="mute"]').trigger("click");
    key(pane("q").get(".qr-send").element, "Enter");
    await flushPromises();
    expect(host.calls).toEqual([]);
    await pane("q").get('.question-pane[data-note-member="q"] .option').trigger("click");
    key(pane("q").get(".qr-send").element, "Enter");
    await expectBatch(host, received(1, "n1"), ipc(2, "q", {
      answers: [answer("", ["Choose this"])], directive: { kind: "mute", scope: "session" },
    }));
  });

  it.each([
    ["primary Enter", false], ["bare Enter", false], ["primary Enter", true], ["bare Enter", true],
  ] as const)("advances sequential questions before sending on the last one with %s (workspace %s)", async (entrance, persistent) => {
    if (persistent) rig.workspace();
    const bare = entrance === "bare Enter";
    configureQuestion({ verticalQuestions: false, popupSubmitKey: bare ? "enter" : "cmdEnter" });
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), threeQuestions());
    for (const [index, text] of ["first answer", "second answer", "third answer"].entries()) {
      expect(pane("q").get(".q-label").text()).toContain(`${index + 1}/3`);
      await qField().setValue(text);
      const keyCaps = pane("q").findAll(".footer button")
        .filter(button => button.findAll("kbd").some(badge => badge.text() === (bare ? "↵" : sendHint)));
      expect(keyCaps.map(button => button.text().replace(bare ? "↵" : sendHint, "").trim()))
        .toEqual(index === 2 ? ["Submit"] : persistent ? [] : ["Next"]);
      press(qField().element, { key: "Enter", ...(bare ? {} : primary) });
      await flushPromises();
      if (index < 2) expect(host.calls).toEqual([]);
    }
    await expectBatch(host, received(1, "n1"), questionReply(2, "first answer", "second answer", "third answer"));
  });

  it("reveals the offscreen question, then advances to the unanswered and unseen questions before sending", async () => {
    const host = holdSubmissions(rig);
    const q = threeQuestions();
    form(q).questions.push({ message: "Fourth", predefinedOptions: [] });
    await rig.mountInbox(noteToSend("n1", 1), q);
    const scroller = pane("q").get<HTMLElement>(".content").element;
    const card = (i: number) => pane("q").get(`.q-card[data-q-index="${i}"]`);
    const field = (i: number) => card(i).get<HTMLTextAreaElement>("textarea");
    const scrollTo = vi.fn(({ top }: { top: number }) => { scroller.scrollTop = top; });
    Object.defineProperties(scroller, { clientHeight: { value: 300 }, scrollHeight: { value: 1750 }, scrollTo: { value: scrollTo } });
    vi.spyOn(scroller, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 400, 300));
    for (const [index, top] of [450, 775, 1100, 1425].entries()) {
      vi.spyOn(card(index).element, "getBoundingClientRect").mockImplementation(() => new DOMRect(0, top - scroller.scrollTop, 400, 100));
    }
    await field(0).setValue("first answer");
    await field(1).setValue("answered and never shown");
    await field(3).setValue("already answered but unseen");

    key(scroller, "Enter");
    await flushPromises();
    expect(document.activeElement).toBe(field(0).element);
    expect(scrollTo).toHaveBeenLastCalledWith({ top: 434, behavior: "auto" });
    expect(host.calls).toEqual([]);

    key(field(0).element, "Enter");
    await flushPromises();
    expect(document.activeElement).toBe(field(2).element);
    expect(scrollTo).toHaveBeenLastCalledWith({ top: 1084, behavior: "auto" });
    expect(host.calls).toEqual([]);
    await field(2).setValue("new answer");

    key(field(2).element, "Enter");
    await flushPromises();
    expect(document.activeElement).toBe(field(3).element);
    expect(scrollTo).toHaveBeenLastCalledWith({ top: 1409, behavior: "auto" });
    expect(host.calls).toEqual([]);

    scroller.scrollTop = 434;
    field(0).element.focus();
    key(field(0).element, "Enter");
    await expectBatch(host, received(1, "n1"), questionReply(2, "first answer", "answered and never shown", "new answer", "already answered but unseen"));
    expect(scrollTo).toHaveBeenCalledTimes(3);
  });

  it("updates a vertical footer's send key from the real viewport and next target", async () => {
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), threeQuestions());
    const scroller = pane("q").get<HTMLElement>(".content").element;
    const card = (i: number) => pane("q").get(`.q-card[data-q-index="${i}"]`);
    const hints = () => pane("q").findAll(".footer button")
      .filter(button => button.findAll("kbd").some(badge => badge.text() === sendHint))
      .map(button => button.text().replace(sendHint, "").trim());
    const scrollTo = vi.fn(({ top }: { top: number }) => { scroller.scrollTop = top; });
    Object.defineProperties(scroller, { clientHeight: { value: 300 }, scrollHeight: { value: 1800 }, scrollTo: { value: scrollTo } });
    vi.spyOn(scroller, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 400, 300));
    for (const [index, top] of [450, 775, 1100].entries()) {
      vi.spyOn(card(index).element, "getBoundingClientRect")
        .mockImplementation(() => new DOMRect(0, top - scroller.scrollTop, 400, 100));
    }
    async function scroll(top: number) {
      scroller.scrollTop = top;
      scroller.dispatchEvent(new Event("scroll"));
      await flushPromises();
    }

    await scroll(30);
    expect(hints()).toEqual([]);
    await scroll(434);
    expect(hints()).toEqual(["Next"]);
    await card(1).trigger("mousedown");
    expect(hints()).toEqual([]);
    await card(0).trigger("mousedown");
    expect(hints()).toEqual(["Next"]);
    await card(1).get("textarea").setValue("second answered");
    expect(hints()).toEqual([]);
    await card(2).trigger("mousedown");
    await card(2).get("textarea").setValue("third answered");
    await scroll(1084);
    expect(hints()).toEqual(["Submit"]);
    await scroll(20);
    expect(hints()).toEqual([]);
    expect(host.calls).toEqual([]);
  });

  it("does not draw a submit key on an armed button until the last sequential question", async () => {
    configureQuestion({ verticalQuestions: false });
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), threeQuestions());
    await openPresets();
    await pane("q").get('[data-item="mute"]').trigger("click");
    for (const step of [1, 2]) {
      expect(pane("q").get(".q-label").text()).toContain(`${step}/3`);
      expect(pane("q").find(".qr-send kbd").exists()).toBe(false);
      key(qField().element, "Enter");
      await flushPromises();
      expect(host.calls).toEqual([]);
    }
    expect(pane("q").get(".qr-send kbd").text()).toBe(sendHint);
    key(qField().element, "Enter");
    await expectBatch(host, received(1, "n1"), ipc(2, "q", {
      answers: [answer(), answer(), answer()], directive: { kind: "mute", scope: "session" },
    }));
  });

  it("removes the Next key when its button becomes disabled in the question step", async () => {
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), threeQuestions());
    const scroller = pane("q").get<HTMLElement>(".content").element;
    Object.defineProperty(scroller, "clientHeight", { value: 300 });
    vi.spyOn(scroller, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 400, 300));
    const first = pane("q").get('.q-card[data-q-index="0"]');
    const last = pane("q").get('.q-card[data-q-index="2"]');
    vi.spyOn(first.element, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 10, 400, 100));
    await last.trigger("mousedown");
    await last.get("textarea").setValue("answer");
    await first.trigger("mousedown");
    const next = () => pane("q").findAll<HTMLButtonElement>(".footer > button").find(control => control.text().startsWith("Next"))!;
    const submit = () => pane("q").findAll<HTMLButtonElement>(".footer > button").find(control => control.text().startsWith("Submit"))!;
    expect(next().get("kbd").text()).toBe(sendHint);
    expect(submit().find("kbd").exists()).toBe(false);
    submit().element.click();
    await flushPromises();
    expect(next().get("kbd").text()).toBe(sendHint);
    await host.settle("n1");
    expect(next().element.disabled).toBe(true);
    expect(next().find("kbd").exists()).toBe(false);
    await host.settle("q", "test stop");
  });

  it.each(["text", "only an image", "only a file"])("finishes the focused note reply with %s without sending", async content => {
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation((command, ...args) => command === "popup_drop_read_image" ? Promise.resolve(pic) : original(command, ...args));
    const host = holdSubmissions(rig);
    await seed();
    const field = (await fill("n1", content === "text" ? "finish this reply" : "")).element;
    field.focus();
    const reply = () => pane("q").get('[data-note-reply="n1"]');
    const attachment = content === "only an image" ? ".thumb-preview" : ".reply-file";
    if (content !== "text") {
      await dropOnReply(field, content === "only an image" ? "/tmp/only.png" : "/tmp/only.txt");
      expect(field.value).toBe("");
      expect(reply().find(attachment).exists()).toBe(true);
    }
    expect(document.activeElement).toBe(field);
    expect(reply().attributes("data-reply-state")).toBe("typing");
    expect(reply().find(".ng-finish kbd").exists()).toBe(true);
    expect(button().find("kbd").exists()).toBe(false);
    key(field, "Enter");
    await flushPromises();
    expect(host.calls).toEqual([]);
    expect(reply().attributes("data-reply-state")).toBe("waiting");
    expect(document.activeElement).toBe(reply().get("[data-reply-primary]").element);
    if (content === "text") expect(reply().get(".ng-bubble-text").text()).toBe("finish this reply");
    else expect(reply().find(attachment).exists()).toBe(true);
  });

  it.each(["image", "file"])("finishes the opened note reply with only an attached %s without sending", async content => {
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation(async (command, ...args) => {
      if (command === "popup_drop_read_image") return pic;
      if (command === "popup_preview_read") return { ...args[0], content: { kind: "native" } };
      if (command === "popup_inbox_layout" && args[0].preview) {
        return { ...await original(command, ...args), previewWidth: 320, frame: { width: 1132, height: 620 } };
      }
      return original(command, ...args);
    });
    const host = holdSubmissions(rig);
    const q = askToSend("q", 3);
    form(q).message = { text: "", files: [{ name: "context.pdf", path: "/tmp/context.pdf", size: 1024, isImage: false }] };
    await rig.mountInbox(noteToSend("n1", 1), noteToSend("n2", 2));
    await rig.openReply("n2");
    const n2Field = pane("n1").get<HTMLTextAreaElement>('[data-note-reply="n2"] textarea');
    await n2Field.trigger("mousedown");
    n2Field.element.focus();
    await arrive(q);
    await qField().setValue("answer to Q");
    await pane("q").get(".attachment").trigger("click");
    await vi.dynamicImportSettled();
    await flushPromises();
    expect(pane("q").find(".attachment-preview-native").exists()).toBe(true);

    const reply = () => pane("q").get('[data-note-reply="n2"]');
    expect(reply().attributes("data-reply-state")).toBe("typing");
    const field = reply().get<HTMLTextAreaElement>("textarea").element;
    field.focus();
    const attachment = content === "image" ? ".thumb-preview" : ".reply-file";
    await dropOnReply(field, content === "image" ? "/tmp/only.png" : "/tmp/only.txt");
    expect(field.value).toBe("");
    expect(document.activeElement).toBe(field);
    expect(reply().find(attachment).exists()).toBe(true);

    // The native preview forwards the shortcut without the textarea's keydown activation.
    rig.events.get("popup-preview-native-key")!({ payload: { requestId: "q", index: 0, key: "Enter", ...primary } });
    await flushPromises();
    expect(host.calls).toEqual([]);
    expect(reply().attributes("data-reply-state")).toBe("waiting");
    expect(reply().find(".ng-bubble-row").exists()).toBe(true);
    expect(reply().find(attachment).exists()).toBe(true);
    expect(document.activeElement).toBe(reply().get("[data-reply-primary]").element);
  });

  it.each(["empty note field", "question field", "another control in the open reply"])("sends when focus is in %s", async where => {
    const host = holdSubmissions(rig);
    await seed();
    const empty = where === "empty note field";
    const reply = (await fill("n1", empty ? "" : "send this reply")).element;
    reply.focus();
    const focused = empty ? reply : where === "question field" ? qField().element
      : pane("q").get<HTMLElement>('[data-note-reply="n1"] .ng-finish').element;
    focused.focus();
    expect(document.activeElement).toBe(focused);
    if (where === "another control in the open reply") {
      expect(pane("q").get('[data-note-reply="n1"]').attributes("data-reply-state")).toBe("typing");
    }
    key(focused, "Enter");
    const first = empty ? received(1, "n1") : ipc(1, "n1", { answers: [answer("send this reply")], directive: undefined });
    await expectBatch(host, first, received(2, "n2"), questionReply(3, "answer to Q"));
  });

  it("sends a question body annotation alone after acknowledging the note", async () => {
    const host = holdSubmissions(rig);
    const q = askToSend("q", 2);
    form(q).annotatable = true;
    await rig.mountInbox(noteToSend("n1", 1), q);
    await annotate("q", "Why?");
    expect(button().element.disabled).toBe(false);
    await send();
    await expectBatch(host, received(1, "n1"), ipc(2, "q", {
      answers: [answer()], directive: undefined, annotations: [{ quote: "Note q", note: "Why?" }],
    }));
  });

  it("disables sending after removing the last question annotation even with an annotated note", async () => {
    const q = askToSend("q", 2);
    form(q).annotatable = true;
    await rig.mountInbox(noteToSend("n1", 1), q);
    await annotate("n1", "On the note");
    expect(button().element.disabled).toBe(true);
    await annotate("q", "On the question");
    expect(button().element.disabled).toBe(false);
    await pane("q").get('[data-note-member="q"] .an-mark').trigger("click");
    await pane("q").get(".an-delete").trigger("click");
    expect(button().element.disabled).toBe(true);
  });

  it.each(["design.md", "shot.png", "page.html"])("sends only the question's annotation on %s after the note receipt", async name => {
    const host = holdSubmissions(rig);
    const q = askToSend("q", 2);
    const target = { kind: "attachment" as const, index: 0, path: `/tmp/${name}`, name };
    form(q).annotatable = true;
    form(q).message.files = [{ path: target.path, name, size: 100, isImage: name === "shot.png" }];
    await rig.mountInbox(noteToSend("n1", 1), q);
    const member = pane("q").getComponent(PopupRegions).props("members").find(m => m.id === "q")!;
    const annotations = member.contexts.ctx.attachmentAnnotations;
    expect(button().element.disabled).toBe(true);
    if (name === "shot.png") {
      const mark = annotations.addImageMark(target, { kind: "pin", x: 0.5, y: 0.5 })!;
      await flushPromises();
      expect(button().element.disabled).toBe(false);
      annotations.removeImageMark(target, mark.id);
      await flushPromises();
      expect(button().element.disabled).toBe(true);
      expect(annotations.undoImageMark(target)).toBe(true);
    } else if (name === "page.html") {
      annotations.addHtmlEntry(target, {
        kind: "element", label: "Save", selector: "#save", htmlSnippet: "<button>Save</button>",
        bbox: { x: 0, y: 0, w: 60, h: 32 },
      }, { width: 390, height: 640 });
    } else {
      annotations.addTextNote({ target, viewMode: "raw", quote: "Draft", note: "Why?" });
    }
    await flushPromises();
    const attachmentAnnotations = annotations.serialize();
    expect(attachmentAnnotations).toHaveLength(1);
    expect(button().element.disabled).toBe(false);
    await send();
    await expectBatch(host, received(1, "n1"), ipc(2, "q", { answers: [answer()], directive: undefined, attachmentAnnotations }));
  });

  it("counts Q options, but neither blank text nor a note's reply", async () => {
    const host = holdSubmissions(rig);
    const q = askToSend("q", 2);
    form(q).questions[0].predefinedOptions = [{ text: "Option", recommended: false }];
    await rig.mountInbox(noteToSend("n1", 1), q);
    await fill("n1", "note only");
    await qField().setValue("  ");
    expect(button().element.disabled).toBe(true);
    await send();
    expect(host.ids()).toEqual([]);
    await pane("q").get('.question-pane[data-note-member="q"] .option').trigger("click");
    expect(button().element.disabled).toBe(false);
    await send();
    await host.settle("n1");
    expect(host.calls[1].args.submission.answers[0]).toEqual(answer("  ", ["Option"]));
    await host.settle("q", "test stop");
  });

  it("requires every strict choice, including for an armed directive, then sends the frozen directive", async () => {
    const host = holdSubmissions(rig);
    const q = askToSend("q", 2);
    form(q).selectOnly = true;
    form(q).questions = ["First", "Second"].map(message => ({ message,
      predefinedOptions: [{ text: message, recommended: false }],
    }));
    await rig.mountInbox(noteToSend("n1", 1), q);
    await pane("q").get(".qr-trigger").trigger("click");
    await pane("q").get('[data-item="away"]').trigger("click");
    const armed = () => pane("q").get<HTMLButtonElement>(".qr-send");
    expect(armed().element.disabled).toBe(true);
    await pane("q").get('.q-card[data-q-index="0"] .option').trigger("click");
    expect(armed().element.disabled).toBe(true);
    await pane("q").get('.q-card[data-q-index="1"] .option').trigger("click");
    const note = pane("q").get(".qr-note");
    await pane("q").get(".qr-scope").setValue("session");
    await note.setValue("original reason");
    expect(armed().element.disabled).toBe(false);
    expect(host.ids()).toEqual([]);
    armed().element.click();
    await flushPromises();
    await note.setValue("later edit");
    await pane("q").get(".qr-bar-close").trigger("click");
    await host.settle("n1");
    expect(host.calls[1]).toEqual(ipc(2, "q", {
      answers: [answer("", ["First"]), answer("", ["Second"])],
      directive: { kind: "away", scope: "session", note: "original reason" },
    }));
    await host.settle("q", "test stop");
  });

  it.each(["ordinary", "live"])("allows a selected %s todo with no other answer", async kind => {
    const q = askToSend("q", 2);
    form(q).whatsNext = kind === "live";
    if (kind === "live") form(q).questions[0].predefinedOptions = [{ text: "End this turn", recommended: false }];
    const attachment = { id: "file", name: "todo.txt", path: "/tmp/todo.txt", sourcePath: "/tmp/todo.txt", storage: "external" };
    const todo = { id: "check", text: "Read the report", createdAtMs: 1, attachments: [attachment] };
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation((command, ...args) => command === "todos_list" ? Promise.resolve([todo]) : original(command, ...args));
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), q);
    expect(button().element.disabled).toBe(true);
    if (kind === "ordinary") await pane("q").get(".todo-toggle").trigger("click");
    await pane("q").get('.option[data-todo-id="check"]').trigger("click");
    expect(button().element.disabled).toBe(false);
    await send();
    await host.settle("n1");
    const submission = host.calls[1].args.submission;
    expect(JSON.parse(JSON.stringify(submission))).toEqual({
      answers: [{
        ...answer("Please work on [Read the report](askhuman://todo/check)."),
        todoIds: ["check"],
      }],
    });
    await host.settle("q", "test stop");
  });

  it("uses the multi-question Submit button after visiting the last question", async () => {
    const host = holdSubmissions(rig);
    const q = askToSend("q", 2);
    form(q).questions.push({ message: "Last question", predefinedOptions: [] });
    await rig.mountInbox(noteToSend("n1", 1), q);
    await pane("q").get('.q-card[data-q-index="1"]').trigger("mousedown");
    const submit = pane("q").findAll<HTMLButtonElement>(".footer button").find(el => el.text().startsWith("Submit"))!;
    expect(submit.element.disabled).toBe(true);
    await pane("q").get('.q-card[data-q-index="1"] textarea').setValue("last only");
    expect(submit.element.disabled).toBe(false);
    submit.element.click();
    await flushPromises();
    await host.settle("n1");
    expect(host.calls[1].args.submission.answers).toEqual([answer(), answer("last only")]);
    await host.settle("q", "test stop");
  });

  it("can send an armed instruction without a written answer in free mode", async () => {
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), askToSend("q", 2));
    await pane("q").get(".qr-trigger").trigger("click");
    await pane("q").get('[data-item="mute"]').trigger("click");
    expect(button().element.disabled).toBe(false);
    await send();
    await host.settle("n1");
    expect(host.calls[1]).toEqual(ipc(2, "q", { answers: [answer()], directive: { kind: "mute", scope: "session" } }));
    await host.settle("q", "test stop");
  });

  it.each(["q.png", "q.txt"])("accepts a question's %s alone after it is ready", async name => {
    const image = name.endsWith(".png");
    const wait = gate();
    const pic = "data:image/png;base64,QUJD";
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation((command, ...args) => command === "popup_drop_read_image"
      ? wait.promise.then(() => pic) : original(command, ...args));
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), askToSend("q", 2));
    const field = qField().element;
    field.focus();
    const atPoint = Object.getOwnPropertyDescriptor(document, "elementFromPoint");
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: () => field });
    try {
      if (image) await qField().setValue("already answered");
      rig.drop([`/tmp/${name}`]);
      await flushPromises();
      if (image) {
        expect(button().element.disabled).toBe(true);
        await qField().setValue("");
        wait.release();
        await flushPromises();
      }
    } finally {
      if (atPoint) Object.defineProperty(document, "elementFromPoint", atPoint);
      else Reflect.deleteProperty(document, "elementFromPoint");
    }
    expect(button().element.disabled).toBe(false);
    await send();
    await host.settle("n1");
    expect(host.calls[1].args.submission.answers).toEqual([{
      ...answer(), ...(image ? { images: [{ data: pic, mediaType: "image/png", filename: name }] } : { files: [`/tmp/${name}`] }),
    }]);
    await host.settle("q", "test stop");
  });

  it("waits for the real completion and leaves the separate late row unread", async () => {
    const host = holdSubmissions(rig);
    await seed(askToSend("b", 4, { agentSessionId: "other" }));
    const existing = pane("q").element;
    await send();
    await host.settle("n1");
    await host.terminal("n1", "popup", "sent");
    await arrive(noteToSend("n3", 5));
    await host.settle("n2");
    await host.terminal("n2", "popup", "sent");
    await host.settle("q");
    expect(pane("q").element).toBe(existing);
    expect(rows()).toEqual(["q", "b", "n3"]);
    expect(rig.row("n3").classes()).toContain("unread");
    await host.terminal("q", "popup", "sent");
    expect(host.ids()).toEqual(["n1", "n2", "q"]);
    expect(rows()).toEqual(["b", "n3"]);
    expect(rig.row("b").attributes("aria-current")).toBe("true");
    expect(rig.row("n3").classes()).toContain("unread");
    expect(rig.inbox.get(".inbox-root").attributes("data-completion-phase")).toBeUndefined();
  });

  it("lets an outside terminal queued after Q save and remove its own late note", async () => {
    const host = holdSubmissions(rig);
    await seed();
    await send();
    await arrive(noteToSend("n3", 4));
    await arrive(noteToSend("n4", 5));
    await rig.select("n3");
    const existing = pane("n3").element;
    const reply = pane("n3").get('[data-note-reply="n3"]');
    await reply.get("[data-reply-primary]").trigger("mousedown");
    await reply.get("textarea").setValue("keep the late note's draft");
    await finishNotes(host);
    await host.settle("q");
    invoke.mockClear();

    const question = host.terminal("q", "popup", "sent");
    const note = host.terminal("n3", "agent", undefined, true);
    await Promise.all([question, note]);

    expect(rows()).toEqual(["n4"]);
    expect(pane("n4").element).toBe(existing);
    expect(rig.inbox.find('[role="alert"]').exists()).toBe(false);
    expect(rig.inbox.get(".inbox-hint-source").text()).toBe("agent");
    expect(invoke.mock.calls.filter(([command]) => command === "popup_inbox_draft")).toEqual([
      ["popup_inbox_draft", { requestId: "n3", draft: { answers: [answer("keep the late note's draft")] } }],
    ]);
  });

  it("redeclares the open late visit when Q ends elsewhere during a stopped batch", async () => {
    const host = holdSubmissions(rig);
    await seed(noteToSend("n3", 4), noteToSend("n4", 5));
    await send();
    expect(host.ids()).toEqual(["n1"]);
    await rig.select("n3");
    const frame = pane("n3").element;
    invoke.mockClear();
    await host.terminal("q", "phone");
    await host.settle("n1", "note failed");
    expect(host.ids()).toEqual(["n1"]);
    expect(rows()).toEqual(["n1"]);
    expect(pane("n1").element).toBe(frame);
    expect(rig.row("n1").attributes("aria-current")).toBe("true");
    expect(invoke.mock.calls.filter(([command]) => command === "popup_inbox_activate")).toEqual([
      ["popup_inbox_activate", { requestId: "n2" }],
      ["popup_inbox_activate", { requestId: "n3" }],
      ["popup_inbox_activate", { requestId: "n4" }],
      ["popup_inbox_activate", { requestId: "n1", page: ["n1", "n2", "n3", "n4"] }],
    ]);
  });

  it.each(["surviving note", "empty page"])("cleans up a batch note that moved out of the current row, %s", async presence => {
    const host = holdSubmissions(rig);
    await seed();
    const existing = pane("q").element;
    await send();
    await arrive({ ...noteToSend("n1", 1), agentSessionId: "other" });
    expect(rows()).toEqual(["n1", "q"]);
    if (presence === "surviving note") await arrive(noteToSend("n3", 2));
    await finishNotes(host);
    expect(rows()).toContain("n1");
    await host.settle("q");
    await host.terminal("q", "popup", "sent");

    if (presence === "surviving note") {
      expect(rows()).toEqual(["n3"]);
      expect(pane("n3").element).toBe(existing);
    } else {
      expect(rig.inbox.find("[data-inbox-request]").exists()).toBe(false);
      expect(invoke.mock.calls.filter(([command]) => command === "popup_inbox_idle")).toEqual([["popup_inbox_idle"]]);
    }
  });

  it("finishes only the originating visit while B is on screen", async () => {
    const host = holdSubmissions(rig);
    await seed(askToSend("b", 4, { agentSessionId: "other" }));
    await send();
    await host.settle("n1");
    await host.terminal("n1", "popup", "sent");
    await rig.select("b");
    const existing = pane("b").element;
    const field = pane("b").get<HTMLTextAreaElement>("textarea");
    field.element.focus();
    await field.setValue("new page");
    invoke.mockClear();
    await host.settle("n2");
    await host.terminal("n2", "popup", "sent");
    await host.settle("q");
    await host.terminal("q", "popup", "sent");
    expect(rows()).toEqual(["b"]);
    expect(pane("b").element).toBe(existing);
    expect(document.activeElement).toBe(field.element);
    expect(field.element.value).toBe("new page");
    expect(invoke.mock.calls.filter(([command]) => command !== "submit_popup")).toEqual([["popup_inbox_rows", { rows: [] }]]);
  });

  it("lets B be opened, but shares one batch lock between the two send paths", async () => {
    const host = holdSubmissions(rig);
    const b1 = noteToSend("b1", 4);
    const b2 = noteToSend("b2", 5);
    b1.agentSessionId = b2.agentSessionId = "other";
    await seed(b1, b2);
    await send();
    await host.settle("n1");
    await rig.select("b1");
    await pane("b1").get(".note-send").trigger("click");
    expect(host.ids()).toEqual(["n1", "n2"]);

    await host.settle("n2", "batch stopped");
    await pane("b1").get(".note-send").trigger("click");
    expect(host.ids()).toEqual(["n1", "n2", "b1"]);
    await host.terminal("n1", "agent", undefined, true);
    await host.settle("b1", "test stop");
  });

  it("waits for the real event even if the sidebar has already removed a batch note", async () => {
    const host = holdSubmissions(rig);
    await seed(askToSend("b", 4, { agentSessionId: "other" }));
    await send();
    await arrive(askToSend("q2", 5));
    await rig.select("b");
    await host.terminal("n1", "popup", "sent");
    await rig.inbox.get('.inbox-entry:has([data-inbox-row="n1"]) .flag-ack').trigger("click");
    await flushPromises();
    expect(host.ids()).toEqual(["n1", "n2"]);
    await host.settle("n2");
    expect(pane("n1").find('.ng-head[data-note-member="n2"]').exists()).toBe(false);

    await host.settle("n1");
    expect(host.ids()).toEqual(["n1", "n2", "q"]);
    await host.settle("q");
    await host.terminal("q", "popup", "sent");
    expect(rows()).toContain("q");
    await host.terminal("n2", "popup", "sent");
    expect(rows()).toEqual(["b", "q2"]);
    expect(rig.row("b").attributes("aria-current")).toBe("true");
  });

  it("settles the original batch in the small window without reopening a page", async () => {
    const host = holdSubmissions(rig);
    await seed(askToSend("b", 4, { agentSessionId: "other" }));
    await rig.inbox.get('.inbox-entry:has([data-inbox-row="b"]) .flag-archive').trigger("click");
    await send();
    await rig.inbox.get('.inbox-entry:has([data-inbox-row="q"]) .flag-archive').trigger("click");
    await flushPromises();
    const root = rig.inbox.get(".inbox-root");
    expect(root.attributes("data-view")).toBe("collapsed");
    const { phases, disconnect } = completionPhases();
    invoke.mockClear();
    for (const id of ["n1", "n2", "q"]) {
      await host.settle(id);
      await host.terminal(id, "popup", "sent");
    }
    disconnect();
    expect(rows()).toEqual(["b"]);
    expect(root.attributes("data-view")).toBe("collapsed");
    expect(phases).toEqual([]);
    expect(invoke.mock.calls.filter(([command]) => command === "popup_inbox_activate")).toEqual([]);
    expect(invoke.mock.calls.some(([command, args]) => command === "popup_inbox_layout" && args.collapsed)).toBe(true);
  });

  it.each(["expanded", "collapsed"])("idles the %s window when the whole batch ends without a local answer", async view => {
    const host = holdSubmissions(rig);
    await seed();
    await send();
    if (view === "collapsed") await rig.inbox.get('.inbox-entry:has([data-inbox-row="q"]) .flag-archive').trigger("click");
    await flushPromises();
    expect(rig.inbox.get(".inbox-root").attributes("data-view")).toBe(view);
    await finishNotes(host);
    await host.terminal("q", "agent");
    await host.settle("q");
    expect(rig.inbox.find("[data-inbox-request]").exists()).toBe(false);
    expect(invoke.mock.calls.filter(([command]) => command === "popup_inbox_idle")).toEqual([["popup_inbox_idle"]]);
  });

  it.each([true, false])("uses window activity when only a deferred card remains, active=%s", async foreground => {
    const host = holdSubmissions(rig);
    await seed(askToSend("b", 4, { agentSessionId: "other" }));
    await rig.inbox.get('.inbox-entry:has([data-inbox-row="b"]) .flag-archive').trigger("click");
    await send();
    await finishNotes(host);
    rig.events.get("popup-app-active")!({ payload: foreground });
    await host.terminal("q", "agent");
    await host.settle("q");
    expect(rows()).toEqual(["b"]);
    expect(rig.inbox.get(".inbox-root").attributes("data-view")).toBe(foreground ? "expanded" : "collapsed");
    if (foreground) {
      expect(rig.row("b").attributes("aria-current")).toBe("true");
      expect(rig.inbox.get(".inbox-hint-source").text()).toBe("agent");
    } else {
      expect(invoke.mock.calls.some(([cmd, args]) => cmd === "popup_inbox_layout" && args.collapsed)).toBe(true);
      expect(rig.inbox.find(".inbox-hint-source").exists()).toBe(false);
    }
  });

  it.each(["n1", "n2", "q"])("stops after the in-flight %s when the fixed question ends remotely", async current => {
    const host = holdSubmissions(rig);
    await seed();
    const before = pane("q").element;
    await send();
    if (current !== "n1") {
      await host.settle("n1");
      await host.terminal("n1", "popup", "sent");
    }
    if (current === "q") {
      await host.settle("n2");
      await arrive(noteToSend("n3", 4));
    }
    await host.terminal("q", "agent", undefined, true);
    if (current === "n1") await arrive(askToSend("b", 5, { agentSessionId: "other" }));
    expect(invoke.mock.calls).toContainEqual(["popup_inbox_draft", { requestId: "q", draft: { answers: [answer("answer to Q")] } }]);
    expect(pane("q").element).toBe(before);
    expect(getComputedStyle(before).display).not.toBe("none");
    await host.settle(current);
    expect(host.ids()).toEqual(current === "n1" ? ["n1"] : current === "n2" ? ["n1", "n2"] : ["n1", "n2", "q"]);
    const survivor = current === "n1" ? "n1" : "n2";
    expect(pane(survivor).element).toBe(before);
    expect(rig.inbox.get(".inbox-root").attributes("data-completion-phase")).toBeUndefined();
    expect(rig.inbox.get(".inbox-hint-source").text()).toBe("agent");
    await host.terminal("n2", "popup", "sent");
    if (current === "q") expect(rows()).toEqual(["n3"]);
  });

  it("does not call a note that ended before its turn", async () => {
    const host = holdSubmissions(rig);
    await seed();
    await send();
    await host.terminal("n2", "agent");
    await host.settle("n1");
    expect(host.ids()).toEqual(["n1", "q"]);
    await host.settle("q");
    await host.terminal("q", "popup");
    expect(rows()).toEqual(["n1"]);
  });

  it("continues on a no-longer-pending note without removing it before its real terminal", async () => {
    const host = holdSubmissions(rig);
    await seed();
    await fill("n1", "save me after the real event");
    await send();
    await host.settle("n1", "popup request is no longer pending");
    expect(host.ids()).toEqual(["n1", "n2"]);
    expect(pane("q").find('.ng-head[data-note-member="n1"]').exists()).toBe(true);
    await host.terminal("n1", "agent", undefined, true);
    expect(invoke.mock.calls).toContainEqual(["popup_inbox_draft", { requestId: "n1",
      draft: { answers: [answer("save me after the real event")] },
    }]);
    await host.settle("n2", "test stop");
  });

  it("releases the failure immediately, even when a successful prefix event is still in flight", async () => {
    const host = holdSubmissions(rig);
    await seed();
    await fill("n2", "keep this draft");
    await send();
    await host.settle("n1");
    await host.settle("n2", "rejected");
    expect(pane("q").get(".ng-error").text()).toContain("rejected");
    expect(button().element.disabled).toBe(true);
    await host.terminal("n1", "agent", undefined, true);
    expect(button().element.disabled).toBe(false);
    await send();
    expect(host.ids()).toEqual(["n1", "n2", "n2"]);
    expect(host.calls[2].args.submission.answers).toEqual([answer("keep this draft")]);
    await host.settle("n2", "test stop");
  });

  it.each(["off", "wake"])("does not acknowledge an existing reply if its mode changes to %s", async mode => {
    const host = holdSubmissions(rig);
    await seed();
    await fill("n2", "keep my reply");
    await send();
    await host.settle("n1");
    const failure = mode === "off" ? "unavailable" : "needsWake";
    await host.settle("n2", failure);
    await host.terminal("n1", "popup", "sent");
    expect(pane("q").get(".ng-error").text()).toContain(mode === "off" ? "cannot receive a reply" : "requires waking");
    expect(pane("q").find(".note-wake-confirm").exists()).toBe(false);
    await send();
    if (mode === "off") {
      expect(host.ids()).toEqual(["n1", "n2"]);
    } else {
      expect(host.ids()).toEqual(["n1", "n2", "n2"]);
      expect(host.calls[2].args).toEqual(host.calls[1].args);
      await host.settle("n2", failure);
    }
    expect(host.calls[1].args).toEqual({ requestId: "n2", submission: { answers: [answer("keep my reply")], directive: undefined } });
    expect(pane("q").get(".ng-error").text()).toContain(mode === "off" ? "cannot receive a reply" : "requires waking");
    expect(pane("q").find(".note-wake-confirm").exists()).toBe(false);
    expect(pane("q").get<HTMLTextAreaElement>('[data-note-reply="n2"] textarea').element.value).toBe("keep my reply");
  });

  it("clears N2's old batch error when a retry starts with another note in flight", async () => {
    const wait = gate();
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation((command, ...args) => command === "popup_drop_read_image"
      ? wait.promise.then(() => "data:image/png;base64,QUJD") : original(command, ...args));
    const host = holdSubmissions(rig);
    await seed();
    const field = await fill("n2", "keep this reply");
    await send();
    field.element.focus();
    const atPoint = Object.getOwnPropertyDescriptor(document, "elementFromPoint");
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: () => field.element });
    try {
      rig.drop(["/tmp/held.png"]);
      await flushPromises();
      expect(invoke.mock.calls).toContainEqual(["popup_drop_read_image", { path: "/tmp/held.png" }]);
      await host.terminal("n1", "popup", "sent");
      await host.settle("n1");
      expect(host.ids()).toEqual(["n1"]);
      expect(pane("q").get('[data-note-reply="n2"] .ng-error').text()).toContain("This card is not ready to send.");
      wait.release();
      await flushPromises();
    } finally {
      if (atPoint) Object.defineProperty(document, "elementFromPoint", atPoint);
      else Reflect.deleteProperty(document, "elementFromPoint");
    }
    await arrive(noteToSend("n0", 0));
    await send();
    expect(host.ids()).toEqual(["n1", "n0"]);
    expect(pane("q").find('[data-note-reply="n2"] .ng-error').exists()).toBe(false);
    await host.settle("n0", "test stop");
  });

  it("keeps the question, its error and its draft on final rejection", async () => {
    const host = holdSubmissions(rig);
    await seed();
    await send();
    for (const id of ["n1", "n2"]) {
      await host.terminal(id, "popup", "sent");
      await host.settle(id);
    }
    await host.settle("q", "host rejected the answer");
    expect(rows()).toEqual(["q"]);
    expect(pane("q").get(".popup-submission-error").text()).toContain("host rejected the answer");
    expect(pane("q").get<HTMLTextAreaElement>("textarea").element.value).toBe("answer to Q");
  });

  it("does not replay a note's completion when Q ends as popup without sent", async () => {
    const host = holdSubmissions(rig);
    await seed(askToSend("b", 4, { agentSessionId: "other" }));
    await send();
    for (const id of ["n1", "n2"]) {
      await host.terminal(id, "popup", "sent");
      await host.settle(id);
    }
    const { phases, disconnect } = completionPhases();
    await host.settle("q");
    await host.terminal("q", "popup");
    disconnect();
    expect(phases).toEqual([]);
    expect(rows()).toEqual(["b"]);
    expect(rig.row("b").attributes("aria-current")).toBe("true");
  });

  it("tells the next card who answered the batch question without a send animation", async () => {
    const host = holdSubmissions(rig);
    await seed(askToSend("b", 4, { agentSessionId: "other" }));
    vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    const animated: string[] = [];
    const observer = new MutationObserver(records => {
      for (const record of records) {
        const phase = (record.target as HTMLElement).getAttribute("data-answer-phase");
        if (phase) animated.push(phase);
        if (record.oldValue) animated.push(record.oldValue);
      }
    });
    observer.observe(rig.inbox.get(".inbox-body").element, {
      subtree: true, attributeFilter: ["data-answer-phase"], attributeOldValue: true,
    });
    try {
      await send();
      for (const id of ["n1", "n2"]) {
        await host.terminal(id, "popup", "sent");
        await host.settle(id);
      }
      await host.terminal("q", "agent");
      await host.settle("q");
      expect(rig.row("b").attributes("aria-current")).toBe("true");
      expect(rig.inbox.get(".inbox-hint-source").text()).toBe("agent");
      expect(animated.filter(phase => phase === "out" || phase === "in")).toEqual([]);
    } finally { observer.disconnect(); }
  });

  it("keeps the close dialog and skips the remote handover hint behind it", async () => {
    const host = holdSubmissions(rig);
    await seed(askToSend("b", 4, { agentSessionId: "other" }));
    await send();
    await finishNotes(host);
    rig.events.get("popup-inbox-close")!({ payload: undefined });
    await flushPromises();
    expect(rig.inbox.find(".inbox-close-dialog").exists()).toBe(true);
    await host.terminal("q", "agent");
    await host.settle("q");
    expect(rig.row("b").attributes("aria-current")).toBe("true");
    expect(rig.inbox.find(".inbox-close-dialog").exists()).toBe(true);
    expect(rig.inbox.find(".inbox-hint-source").exists()).toBe(false);
  });

  it("hands off a remote answer only after the pending window expansion settles", async () => {
    const host = holdSubmissions(rig);
    await seed(askToSend("b", 4, { agentSessionId: "other" }));
    await rig.inbox.get('.inbox-entry:has([data-inbox-row="b"]) .flag-archive').trigger("click");
    await send();
    await rig.inbox.get('.inbox-entry:has([data-inbox-row="q"]) .flag-archive').trigger("click");
    await flushPromises();
    await finishNotes(host);
    const root = rig.inbox.get(".inbox-root");
    expect(root.attributes("data-view")).toBe("collapsed");

    let release!: () => void;
    const layout = new Promise<void>(resolve => { release = resolve; });
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation(async (command, ...args) => {
      if (command === "popup_inbox_layout") await layout;
      return original(command, ...args);
    });
    rig.events.get("popup-inbox-focus")!({ payload: "q" });
    await flushPromises();
    expect(root.attributes("data-shifting")).toBe("yes");
    rig.events.get("popup-app-active")!({ payload: true });
    await host.terminal("q", "agent");
    await host.settle("q");
    expect(root.attributes("data-shifting")).toBe("yes");
    expect(rig.inbox.find(".inbox-hint-source").exists()).toBe(false);
    expect(rig.row("b").attributes("aria-current")).toBeUndefined();

    release();
    await flushPromises();
    expect(root.attributes("data-shifting")).toBe("no");
    expect(rig.row("b").attributes("aria-current")).toBe("true");
    expect(rig.inbox.get(".inbox-hint-source").text()).toBe("agent");
    expect(host.ids()).toEqual(["n1", "n2", "q"]);
  });

  it("lets a late local terminal after timeout use the ordinary single-question completion", async () => {
    const host = holdSubmissions(rig);
    await seed(askToSend("b", 4, { agentSessionId: "other" }));
    await send();
    for (const id of ["n1", "n2"]) {
      await host.terminal(id, "popup", "sent");
      await host.settle(id);
    }
    await host.settle("q", "popup answer acknowledgement timed out");
    expect(pane("q").get(".popup-submission-error").text()).toContain("timed out");
    const { phases, disconnect } = completionPhases();
    await host.terminal("q", "popup", "sent");
    disconnect();
    expect(phases).toContain("waiting");
    expect(rows()).toEqual(["b"]);
    expect(host.ids()).toEqual(["n1", "n2", "q"]);
  });

  it("stops when the answer is cleared while the note step is in flight", async () => {
    const host = holdSubmissions(rig);
    await seed();
    await send();
    await qField().setValue("   ");
    for (const id of ["n1", "n2"]) {
      await host.terminal(id, "popup", "sent");
      await host.settle(id);
    }
    expect(host.ids()).toEqual(["n1", "n2"]);
    expect(rows()).toEqual(["q"]);
    expect(pane("q").get(".popup-submission-error").text()).toContain("Answer the question before sending.");
    await pane("q").get("textarea").setValue("a new answer");
    await send();
    await host.settle("q", "new rejection");
    expect(pane("q").get(".popup-submission-error").text()).toContain("new rejection");
  });

  it("lets the old note batch finish without attributing its completion to a new Q", async () => {
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), noteToSend("n2", 2));
    const existing = pane("n1").element;
    await pane("n1").get(".note-send").trigger("click");
    await host.settle("n1");
    await host.terminal("n1", "popup", "sent");
    await arrive(askToSend("q", 3));
    const draft = pane("n1").get<HTMLTextAreaElement>('.question-pane[data-note-member="q"] textarea');
    await draft.setValue("answer to Q");
    expect(button("n1").element.disabled).toBe(true);
    await host.settle("n2");
    await host.terminal("n2", "popup", "sent");
    expect(host.ids()).toEqual(["n1", "n2"]);
    expect(rows()).toEqual(["q"]);
    expect(pane("q").element).toBe(existing);
    expect(pane("q").get<HTMLTextAreaElement>("textarea").element).toBe(draft.element);
    expect(draft.element.value).toBe("answer to Q");
    expect(button().element.disabled).toBe(false);
  });

  it("does not treat another request as an eligible Q port", async () => {
    const host = holdSubmissions(rig);
    const stop = askToSend("stop", 2, { kind: "stop" });
    await rig.mountInbox(noteToSend("n1", 1), stop, permission("p", 3));
    expect(rows()).toEqual(["n1", "stop", "p"]);
    expect(host.ids()).toEqual([]);
    await rig.select("stop");
    expect(pane("stop").getComponent(PopupRegions).props("members")[0].scope!.groupKind).toBeUndefined();
  });
});
