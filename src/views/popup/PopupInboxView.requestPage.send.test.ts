import { flushPromises } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { isMac } from "../../lib/platform";
import type { AskRequest, PopupInboxRequest } from "../../lib/types";
import { permission } from "./pageProjection.testkit";
import { useRequestPageInbox } from "./requestPageInbox.testkit";
import { askToSend, holdSubmissions, noteToSend } from "./requestPageSend.testkit";
import PopupRegions from "./PopupRegions.vue";

vi.mock("./requestPagesEnabled", () => ({ REQUEST_PAGES_ENABLED: true }));

function form(item: PopupInboxRequest): AskRequest {
  if (item.interaction.type !== "ask") throw new Error("Expected an ask");
  return item.interaction.request;
}
function key(target: EventTarget, value: string) {
  target.dispatchEvent(new KeyboardEvent("keydown", { key: value, [isMac ? "metaKey" : "ctrlKey"]: true, bubbles: true, cancelable: true }));
}
function gate() {
  let release!: () => void;
  let reject!: (reason: string) => void;
  const promise = new Promise<void>((resolve, fail) => { release = resolve; reject = fail; });
  return { promise, release, reject };
}
const answer = (userInput = "", selectedOptions: string[] = []) => ({ userInput, selectedOptions, images: [], files: [] });
const ipc = (serial: number, requestId: string, submission: object) => ({ serial, command: "submit_popup", args: { requestId, submission } });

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

  async function annotate(id: string, text: string) {
    const body = pane("q").get(`[data-annotation-root][data-note-member="${id}"]`).element;
    const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
    const textNode = walker.nextNode()!;
    const range = document.createRange();
    range.selectNodeContents(textNode);
    const prior = Object.getOwnPropertyDescriptor(Range.prototype, "getBoundingClientRect");
    Object.defineProperty(Range.prototype, "getBoundingClientRect", { configurable: true, value: () => new DOMRect(100, 120, 120, 20) });
    try {
      body.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
      const selection = window.getSelection()!;
      selection.removeAllRanges();
      selection.addRange(range);
      document.dispatchEvent(new MouseEvent("pointerup", { bubbles: true }));
      await new Promise(resolve => setTimeout(resolve, 10));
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

  it.each(["note first", "question first"])("sends each card's own wire payload once, %s", async order => {
    const q = askToSend("q", 5);
    form(q).annotatable = true;
    form(q).questions[0].predefinedOptions = [{ text: "Use B", recommended: false }];
    const n1 = noteToSend("n1", 1, "Seen by N1");
    const n2 = noteToSend("n2", 3);
    const b = askToSend("b", 2, { agentSessionId: "other" });
    const c = askToSend("c", 6, { agentSessionId: "third" });
    const pic = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGOQm/AfAAJ9Aa5x8yHNAAAAAElFTkSuQmCC";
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

  it("defers the mixed key and the real preset menu without sending Q", async () => {
    const q = askToSend("q", 2);
    form(q).quickReplies = ["A preset"];
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), q);
    const group = pane("q").getComponent(PopupRegions).props("members").find(member => member.id === "q")!.scope!.group!;
    expect(group.canSendPage({ kind: "preset", text: "A preset" })).toBe(true);
    expect(group.canSendPage({ kind: "preset", text: "   " })).toBe(false);
    await pane("q").get(".qr-trigger").trigger("click");
    await pane("q").get(".qr-item").trigger("click");
    await flushPromises();
    expect(host.ids()).toEqual([]);
    await qField().setValue("ready");
    expect(group.canSendPage({ kind: "preset", text: "A preset" })).toBe(false);
    key(qField().element, "Enter");
    await flushPromises();
    expect(host.ids()).toEqual([]);
    await send();
    expect(host.ids()).toEqual(["n1"]);
    await host.settle("n1", "test stop");
  });

  it("counts Q options, but neither blank text nor annotations nor a note's reply", async () => {
    const host = holdSubmissions(rig);
    const q = askToSend("q", 2);
    form(q).annotatable = true;
    form(q).questions[0].predefinedOptions = [{ text: "Option", recommended: false }];
    await rig.mountInbox(noteToSend("n1", 1), q);
    await fill("n1", "note only");
    await qField().setValue("  ");
    await annotate("q", "annotation only");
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
      answers: [{ ...answer(kind === "live" ? "Read the report" : "Also look into this todo task: Read the report"),
        todoIds: ["check"], todoSelections: [{ id: "check", attachments: [attachment] }],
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

  it("waits for the real completion and keeps a late N3 in the same view without an exit", async () => {
    const host = holdSubmissions(rig);
    await seed();
    const existing = pane("q").element;
    await send();
    await host.settle("n1");
    await host.terminal("n1", "popup", "sent");
    await arrive(noteToSend("n3", 4));
    const late = await fill("n3", "do not submit this");
    await host.settle("n2");
    await host.terminal("n2", "popup", "sent");
    await host.settle("q");
    expect(pane("q").element).toBe(existing);
    expect(rows()).toEqual(["q"]);
    await host.terminal("q", "popup", "sent");
    expect(host.ids()).toEqual(["n1", "n2", "q"]);
    expect(rows()).toEqual(["n3"]);
    expect(pane("n3").element).toBe(existing);
    expect(pane("n3").get("textarea").element).toBe(late.element);
    expect(late.element.value).toBe("do not submit this");
    expect(rig.inbox.get(".inbox-root").attributes("data-completion-phase")).toBeUndefined();
  });

  it("lets an outside terminal queued after Q save and remove its own late note", async () => {
    const host = holdSubmissions(rig);
    await seed();
    const existing = pane("q").element;
    await send();
    await arrive(noteToSend("n3", 4));
    await fill("n3", "keep the late note's draft");
    await arrive(noteToSend("n4", 5));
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

  it.each(["surviving note", "empty page"])("cleans up a batch note that moved out of the current row, %s", async presence => {
    const host = holdSubmissions(rig);
    await seed();
    const existing = pane("q").element;
    await send();
    await arrive({ ...noteToSend("n1", 1), agentSessionId: "other" });
    expect(rows()).toEqual(["n1", "q"]);
    if (presence === "surviving note") await arrive(noteToSend("n3", 4));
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
    expect(invoke.mock.calls.filter(([command]) => command !== "submit_popup")).toEqual([]);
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
    await pane("q").get(".btn-later").trigger("click");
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
    if (view === "collapsed") await pane("q").get(".btn-later").trigger("click");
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
    expect(host.ids()).toEqual(["n1", "n2", "n2"]);
    await host.settle("n2", failure);
    expect(host.calls.slice(1).map(call => call.args)).toEqual([
      { requestId: "n2", submission: { answers: [answer("keep my reply")], directive: undefined } },
      { requestId: "n2", submission: { answers: [answer("keep my reply")], directive: undefined } },
    ]);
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
