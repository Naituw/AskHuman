import { flushPromises } from "@vue/test-utils";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AskRequest, ConfirmRequest, PopupInboxRequest } from "../../lib/types";
import { useRequestPageInbox } from "./requestPageInbox.testkit";
import { askToSend, holdSubmissions, noteToSend } from "./requestPageSend.testkit";

vi.hoisted(() => {
  Object.defineProperty(navigator, "userAgent", { configurable: true, value: "Mozilla/5.0 (Macintosh)" });
});

const locale = "en-US";
const start = ["start_speech", { locale }];
const stop = ["stop_speech"];
const flush = ["flush_speech"];
const noteReply = (id = "n1") => `[data-note-reply="${id}"]`;
const micOn = ".mic-btn.loading, .mic-btn.recording";

function question({ strict = false, count = 1, id = "q", other = false } = {}): PopupInboxRequest {
  const item = askToSend(id, other ? 4 : 3, other ? { agentSessionId: "other", project: "/work/other" } : {});
  const request = form(item);
  request.selectOnly = strict;
  request.questions = Array.from({ length: count }, (_, index) => ({
    message: `Question ${index + 1}`, predefinedOptions: [{ text: "Yes", recommended: false }],
  }));
  return item;
}

function form(item: PopupInboxRequest): AskRequest {
  if (item.interaction.type !== "ask") throw new Error("Expected an ask interaction");
  return item.interaction.request;
}

function press(target: EventTarget, key = "d", repeat = false) {
  const event = new KeyboardEvent("keydown", {
    key, code: key === "d" ? "KeyD" : key, metaKey: key === "d", repeat, bubbles: true, cancelable: true,
  });
  target.dispatchEvent(event);
  return event;
}

describe("speech on real popup forms", () => {
  const rig = useRequestPageInbox(true);
  const { invoke } = rig;
  const pane = () => rig.pane("q");
  const note = () => pane().get(noteReply());
  const qEditor = (index = 0) => pane().get<HTMLTextAreaElement>(
    `.q-card[data-q-index="${index}"] textarea, .question-pane[data-note-member="q"] textarea`,
  );
  const qMic = (index = 0) => pane().get(`.q-card[data-q-index="${index}"] .mic-btn, .question-pane[data-note-member="q"] .mic-btn`);
  let calls: unknown[][];
  let timeline: unknown[][];
  let pending: Array<{ command: unknown; resolve: () => void }>;
  let availability: () => boolean | Promise<boolean>;
  const other = () => question({ id: "b", other: true });

  beforeEach(() => {
    calls = [];
    timeline = [];
    pending = [];
    availability = () => true;
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation(async (command, ...args) => {
      if (command === "speech_available") return availability();
      if (["start_speech", "stop_speech", "flush_speech"].includes(command)) {
        const wire = [command, ...args];
        calls.push(wire);
        timeline.push(["call", ...wire]);
        return new Promise<void>(resolve => pending.push({ command, resolve }));
      }
      const result = await original(command, ...args);
      return command === "popup_init" ? { ...result, speechLanguage: locale } : result;
    });
  });

  async function resolve(...commands: string[]) {
    for (const command of commands) {
      const next = pending.shift();
      expect(next?.command).toBe(command);
      timeline.push(["resolve", command]);
      next!.resolve();
    }
    await flushPromises();
  }

  async function native(event: string, payload?: string) {
    timeline.push(["native", event, ...(payload === undefined ? [] : [payload])]);
    rig.events.get(`speech-${event}`)!({ payload });
    await flushPromises();
  }

  async function openNote(id = "n1", visit = pane()) {
    const reply = visit.get(noteReply(id));
    await reply.get("[data-reply-primary]").trigger("mousedown");
    const editor = reply.get<HTMLTextAreaElement>("textarea");
    expect(document.activeElement).toBe(editor.element);
    return editor;
  }

  async function startReady(transcript?: string) {
    await resolve("start_speech");
    await native("ready");
    if (transcript !== undefined) await native("committed", transcript);
  }

  async function stopped() {
    await resolve("stop_speech");
    await native("stopped");
    await native("committed", "late after stop");
    expect(rig.inbox.findAll(micOn)).toHaveLength(0);
    expect(pending).toEqual([]);
  }

  const values = (...editors: HTMLTextAreaElement[]) => editors.map(editor => editor.value);

  it("never starts invisible dictation or submits hidden text on a standalone strict question", async () => {
    await rig.mountStandalone(question({ strict: true }));
    expect(rig.inbox.find("textarea, .mic-btn").exists()).toBe(false);
    press(rig.inbox.get(".option").element);
    await native("ready");
    await native("committed", "hidden transcript");
    await rig.inbox.get(".option").trigger("click");
    await rig.inbox.get(".footer .btn-primary").trigger("click");
    await flushPromises();
    const wire = invoke.mock.calls.filter(([command]) => command === "submit_popup");
    expect({ speech: calls, answers: wire.map(([, args]) => args.submission.answers) }).toEqual({
      speech: [], answers: [[{ selectedOptions: ["Yes"], userInput: "", images: [], files: [] }]],
    });
  });

  it("preserves standalone free text, selection flush, and wire payloads", async () => {
    await rig.mountStandalone(question());
    const editor = rig.inbox.get<HTMLTextAreaElement>("textarea");
    editor.element.focus();
    expect(press(editor.element).defaultPrevented).toBe(true);
    await native("ready");
    await resolve("start_speech");
    await native("volatile", "draft");
    expect(editor.element.value).toBe("draft");
    await native("committed", "spoken");
    editor.element.setSelectionRange(0, 0);
    await editor.trigger("keyup");
    await resolve("flush_speech");
    await native("committed", "prefix ");
    expect(press(editor.element, "Escape").defaultPrevented).toBe(true);
    await stopped();
    expect(editor.element.value).toBe("prefix spoken");
    expect(calls).toEqual([start, flush, stop]);
    expect(timeline).toEqual([
      ["call", ...start], ["native", "ready"], ["resolve", "start_speech"],
      ["native", "volatile", "draft"], ["native", "committed", "spoken"],
      ["call", ...flush], ["resolve", "flush_speech"], ["native", "committed", "prefix "],
      ["call", ...stop], ["resolve", "stop_speech"], ["native", "stopped"], ["native", "committed", "late after stop"],
    ]);
  });

  it("leaves the standalone free-text hotkey inert when speech is unsupported", async () => {
    availability = () => false;
    await rig.mountStandalone(question());
    const editor = rig.inbox.get<HTMLTextAreaElement>("textarea");
    editor.element.focus();
    const event = press(editor.element);
    await flushPromises();
    expect(event.defaultPrevented).toBe(false);
    expect(calls).toEqual([]);
    expect(rig.inbox.find(".speech-error").exists()).toBe(false);
  });

  it("preserves the unconsumed hotkey when a standalone note cannot be replied to", async () => {
    const unavailable = noteToSend("n1", 1);
    form(unavailable).replyMode = "off";
    await rig.mountStandalone(unavailable);
    const editor = rig.inbox.get<HTMLTextAreaElement>("textarea");
    expect(editor.element.disabled).toBe(true);
    expect(press(rig.inbox.get(".content").element).defaultPrevented).toBe(false);
    await native("committed", "ignored");
    expect(editor.element.value).toBe("");
    expect(calls).toEqual([]);
  });

  it("keeps the dedicated permission key handler from starting speech", async () => {
    const request: ConfirmRequest = {
      id: "permission", title: "Run command?", context: [], detail: { summary: "Verify changes", bodyMd: "`pnpm vitest`" },
      choices: [{ id: "allow", label: "Allow once", description: "", role: "primary" }],
      presentation: { type: "singleSelectSubmit", submitLabel: "Submit" },
      dismissActionId: "allow", createdAtMs: 1, expiresAtMs: 2,
    };
    await rig.mountStandalone({ ...question(), requestId: request.id, interaction: { type: "confirm", request } });
    press(rig.inbox.get(".content").element);
    await native("committed", "ignored");
    expect(rig.inbox.find("textarea, .mic-btn").exists()).toBe(false);
    expect(calls).toEqual([]);
  });

  it("routes a hotkey in the focused note reply to that note alone", async () => {
    await rig.mountInbox(noteToSend("n1", 1), question(), other());
    const n = (await openNote()).element;
    const q = qEditor().element;
    press(n);
    await native("ready");
    await resolve("start_speech");
    await native("volatile", "partial");
    expect(values(n, q)).toEqual(["partial", ""]);
    await native("committed", "note only");
    expect(values(n, q)).toEqual(["note only", ""]);
    expect(note().find(".mic-btn.recording").exists()).toBe(true);
    press(n, "Escape");
    await stopped();
    expect(values(n, q)).toEqual(["note only", ""]);
    expect(calls).toEqual([start, stop]);
  });

  it("dictates in Q when an open note reply is not focused", async () => {
    const item = noteToSend("n1", 1);
    form(item).message.files = [{ path: "/tmp/note.pdf", name: "note.pdf", size: 12, isImage: false }];
    await rig.mountInbox(item, question(), other());
    const n = (await openNote()).element;
    const q = qEditor().element;
    const chip = pane().get<HTMLElement>('[data-note-member="n1"] .attachment').element;
    chip.focus();
    press(chip);
    await startReady("question only");
    expect(values(n, q)).toEqual(["", "question only"]);
    expect(qMic().classes()).toContain("recording");
    press(q, "Escape");
    await stopped();
    expect(values(n, q)).toEqual(["", "question only"]);
    expect(calls).toEqual([start, stop]);
  });

  it("can dictate in a focused note beside strict Q and cannot start in strict Q", async () => {
    await rig.mountInbox(noteToSend("n1", 1), question({ strict: true }), other());
    const option = pane().get(".option").element;
    press(option);
    await native("committed", "do not hide this");
    expect(calls).toEqual([]);
    const n = (await openNote()).element;
    press(n);
    await startReady("to the note");
    expect(n.value).toBe("to the note");
    expect(pane().find('.question-pane[data-note-member="q"] textarea').exists()).toBe(false);
    press(n);
    await stopped();
    expect(calls).toEqual([start, stop]);
    expect(n.value).toBe("to the note");
  });

  it.each(["hotkey", "Escape", "Q mic"])("uses %s to stop the recording note without starting Q", async action => {
    await rig.mountInbox(noteToSend("n1", 1), question(), other());
    const n = (await openNote()).element;
    const q = qEditor().element;
    await note().get(".mic-btn").trigger("click");
    await startReady("first");
    if (action === "Q mic") await qMic().trigger("click");
    else press(n, action === "Escape" ? "Escape" : "d");
    await flushPromises();
    await native("committed", " after stop");
    expect(values(n, q)).toEqual(["first", ""]);
    expect(calls).toEqual([start, stop]);
    await stopped();
    expect(values(n, q)).toEqual(["first", ""]);
    expect(note().get("textarea").element).toBe(n);
    if (action === "Q mic") expect(document.activeElement).toBe(n);
  });

  it("can stop a note by hotkey before the arriving Q's speech probe resolves", async () => {
    let release!: (supported: boolean) => void;
    await rig.mountInbox(noteToSend("n1", 1));
    await rig.openReply("n1");
    const n = rig.pane("n1").get<HTMLTextAreaElement>("textarea").element;
    n.focus();
    press(n);
    await startReady("already recording");
    availability = () => new Promise(resolve => { release = resolve; });
    await rig.arrive(question());
    const q = qEditor().element;
    expect(pane().find('.question-pane[data-note-member="q"] .mic-btn').exists()).toBe(false);
    press(n);
    await flushPromises();
    expect(calls).toEqual([start, stop]);
    await stopped();
    expect(values(n, q)).toEqual(["already recording", ""]);
    // An idle Q whose probe is still in flight stays silent.
    q.focus();
    press(q);
    await flushPromises();
    expect(pane().find(".speech-error").exists()).toBe(false);
    expect(calls).toEqual([start, stop]);
    release(true);
    await flushPromises();
  });

  it("stops a note while start is still in flight and keeps late ready from reviving it", async () => {
    await rig.mountInbox(noteToSend("n1", 1), question());
    const n = (await openNote()).element;
    const q = qEditor().element;
    await note().get(".mic-btn").trigger("click");
    expect(note().find(".mic-btn.loading").exists()).toBe(true);
    press(n);
    await flushPromises();
    expect(calls).toEqual([start, stop]);
    await resolve("start_speech");
    await native("ready");
    await stopped();
    expect(values(n, q)).toEqual(["", ""]);
  });

  it("does not treat a held mixed speech hotkey as another explicit action", async () => {
    await rig.mountInbox(noteToSend("n1", 1), question());
    const n = (await openNote()).element;
    const q = qEditor().element;
    q.focus();
    press(q);
    await startReady("first");
    press(q);
    expect(calls).toEqual([start, stop]);
    press(q, "d", true);
    await native("committed", "not another action");
    expect(calls).toEqual([start, stop]);
    await stopped();
    expect(values(n, q)).toEqual(["", "first"]);
    press(q);
    await startReady(" second");
    expect(calls).toEqual([start, stop, start]);
    expect(values(n, q)).toEqual(["", "first second"]);
  });

  it("uses the note mic to stop Q and starts the note only on a second action", async () => {
    await rig.mountInbox(noteToSend("n1", 1), question(), other());
    const q = qEditor().element;
    q.focus();
    press(q);
    await startReady("question");
    const n = (await openNote()).element;
    expect(calls).toEqual([start]);
    await note().get(".mic-btn").trigger("click");
    expect(calls).toEqual([start, stop]);
    await stopped();
    expect(values(n, q)).toEqual(["", "question"]);
    await note().get(".mic-btn").trigger("click");
    await startReady("next action");
    expect(values(n, q)).toEqual(["next action", "question"]);
    expect(calls).toEqual([start, stop, start]);
  });

  it("stops Q before a mic press on another question can switch the editor", async () => {
    await rig.mountInbox(noteToSend("n1", 1), question({ count: 3 }), other());
    const n = (await openNote()).element;
    const first = qEditor(0);
    const third = qEditor(2);
    await third.setValue("third ");
    first.element.focus();
    await flushPromises();
    await qMic(0).trigger("click");
    await startReady("first");
    await qMic(2).trigger("click");
    expect(calls).toEqual([start, stop]);
    await stopped();
    expect(document.activeElement).toBe(first.element);
    expect(values(n, first.element, third.element)).toEqual(["", "first", "third "]);
    await qMic(2).trigger("click");
    await startReady("dictated");
    expect(values(n, first.element, third.element)).toEqual(["", "first", "third dictated"]);
    expect(calls).toEqual([start, stop, start]);
  });

  it("holds the recording question through passive selection and stops on editor switch", async () => {
    await rig.mountInbox(noteToSend("n1", 1), question({ count: 3 }), other());
    const n = (await openNote()).element;
    const first = qEditor(0).element;
    const third = qEditor(2).element;
    third.focus();
    press(third);
    await startReady("first part");
    third.blur();
    await pane().get('.q-card[data-q-index="0"]').trigger("mousedown");
    await native("committed", " still third");
    expect(values(n, first, third)).toEqual(["", "", "first part still third"]);
    first.focus();
    await flushPromises();
    expect(calls).toEqual([start, stop]);
    await stopped();
    expect(values(n, first, third)).toEqual(["", "", "first part still third"]);
  });

  it("stops on the cancel cover and keeps both editors unchanged after Keep", async () => {
    await rig.mountInbox(noteToSend("n1", 1), question(), other());
    const n = (await openNote()).element;
    const q = qEditor().element;
    await note().get(".mic-btn").trigger("click");
    await startReady("kept draft");
    await pane().get("[data-page-cancel-trigger]").trigger("click");
    expect(rig.inbox.find(".page-cancel-dialog").exists()).toBe(true);
    await native("committed", "not through the cover");
    expect(calls).toEqual([start, stop]);
    await stopped();
    await rig.inbox.get(".page-cancel-keep").trigger("click");
    expect(values(n, q)).toEqual(["kept draft", ""]);
    expect(calls).toEqual([start, stop]);
  });

  it("stops on visit switch and ignores transcripts in the prepared and hidden cores", async () => {
    await rig.mountInbox(noteToSend("n1", 1), question(), other());
    const n = (await openNote()).element;
    const q = qEditor().element;
    await note().get(".mic-btn").trigger("click");
    await startReady("before switch");
    await rig.select("b");
    const b = rig.pane("b").get<HTMLTextAreaElement>("textarea").element;
    expect(calls).toEqual([start, stop]);
    await stopped();
    expect(values(n, q, b)).toEqual(["before switch", "", ""]);
  });

  it("stops recording when the workspace closes and keeps the text for its return", async () => {
    rig.workspace();
    await rig.mountInbox(noteToSend("n1", 1), question());
    const n = (await openNote()).element;
    await note().get(".mic-btn").trigger("click");
    await startReady("workspace draft");
    rig.events.get("popup-inbox-close")!({ payload: undefined });
    await flushPromises();
    expect(calls).toEqual([start, stop]);
    await stopped();
    rig.events.get("popup-inbox-focus")!({ payload: "" });
    await flushPromises();
    expect(n.value).toBe("workspace draft");
  });

  it("stops when Answer later collapses the visit into the mini window", async () => {
    await rig.mountInbox(noteToSend("n1", 1), question());
    const n = (await openNote()).element;
    const q = qEditor().element;
    await note().get(".mic-btn").trigger("click");
    await startReady("before mini");
    await pane().get(".btn-later").trigger("click");
    await flushPromises();
    expect(rig.inbox.get(".inbox-root").attributes("data-view")).toBe("collapsed");
    expect(calls).toEqual([start, stop]);
    await stopped();
    expect(values(n, q)).toEqual(["before mini", ""]);
  });

  it("keeps Q recording after a sibling note leaves and stops when Q ends elsewhere", async () => {
    await rig.mountInbox(noteToSend("n1", 1), noteToSend("n2", 2), question(), other());
    const n = (await openNote()).element;
    const q = qEditor().element;
    q.focus();
    press(q);
    await startReady("before");
    await rig.end("n2");
    expect(calls).toEqual([start]);
    await native("committed", " after sibling");
    expect(values(n, q)).toEqual(["", "before after sibling"]);
    await rig.end("q");
    expect(calls).toEqual([start, stop]);
    await stopped();
    expect(values(n, q)).toEqual(["", "before after sibling"]);
  });

  it("stops when the recording note itself ends elsewhere", async () => {
    await rig.mountInbox(noteToSend("n1", 1), question(), other());
    const n = (await openNote()).element;
    const q = qEditor().element;
    await note().get(".mic-btn").trigger("click");
    await startReady("before terminal");
    await rig.end("n1");
    expect(calls).toEqual([start, stop]);
    await stopped();
    expect(values(n, q)).toEqual(["before terminal", ""]);
  });

  it("stops a recording when successful send clears its owner", async () => {
    const sending = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), question(), other());
    const n = (await openNote()).element;
    const q = qEditor().element;
    q.focus();
    press(q);
    await startReady("answer");
    await pane().get(".footer .btn-primary").trigger("click");
    await sending.settle("n1");
    await sending.settle("q");
    expect(sending.calls[1].args.submission.answers[0].userInput).toBe("answer");
    await sending.terminal("n1", "popup", "sent");
    await sending.terminal("q", "popup", "sent");
    expect(calls).toEqual([start, stop]);
    await stopped();
    expect(values(n, q)).toEqual(["", "answer"]);
    expect(sending.timeline).toEqual([
      ["call", "n1"], ["resolve", "n1"], ["call", "q"], ["resolve", "q"],
      ["terminal", "n1", "popup", "sent", undefined], ["terminal", "q", "popup", "sent", undefined],
    ]);
  });

  it("stops an ended recording owner while a mixed send still holds its editor onscreen", async () => {
    const sending = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), question(), other());
    const n = (await openNote()).element;
    const q = qEditor().element;
    q.focus();
    press(q);
    await startReady("before terminal");
    await pane().get(".footer .btn-primary").trigger("click");
    expect(sending.timeline).toEqual([["call", "n1"]]);
    await sending.terminal("n1", "popup", "sent");
    await native("committed", " continued");
    expect(values(n, q)).toEqual(["", "before terminal continued"]);
    expect(calls).toEqual([start]);
    await sending.terminal("q", "agent");
    // H7 keeps the answer surface until the in-flight note has settled.
    expect(qEditor().element).toBe(q);
    await native("committed", " after terminal");
    expect(calls).toEqual([start, stop]);
    await stopped();
    press(q);
    await flushPromises();
    expect(calls).toEqual([start, stop]);
    expect(values(n, q)).toEqual(["", "before terminal continued"]);
    await sending.settle("n1");
    expect(sending.ids()).toEqual(["n1"]);
  });

  it("preserves the legacy pure-note stop-plus-start hotkey handoff", async () => {
    const older = noteToSend("n1", 1);
    form(older).message.files = [{ path: "/tmp/note.pdf", name: "note.pdf", size: 12, isImage: false }];
    await rig.mountInbox(older, noteToSend("n2", 2));
    const page = rig.pane("n1");
    await rig.openReply("n2");
    const second = page.get<HTMLTextAreaElement>(noteReply("n2") + " textarea").element;
    second.focus();
    press(second);
    await startReady("second note");
    const chip = page.get<HTMLElement>('[data-note-member="n1"] .attachment').element;
    chip.focus();
    press(chip);
    await resolve("stop_speech", "start_speech");
    await native("ready");
    await native("committed", "older note");
    const reply = page.get(noteReply("n1"));
    const first = reply.get<HTMLTextAreaElement>("textarea").element;
    expect(reply.attributes("data-reply-state")).toBe("typing");
    expect(values(first, second)).toEqual(["older note", "second note"]);
    expect(calls).toEqual([start, stop, start]);
    press(first, "d", true);
    await stopped();
    expect(calls).toEqual([start, stop, start, stop]);
  });

  it("preserves the legacy pure-note stop-plus-start mic handoff", async () => {
    await rig.mountInbox(noteToSend("n0", 1), noteToSend("n2", 2));
    const page = rig.pane("n0");
    const second = page.get(noteReply("n2"));
    await rig.openReply("n2");
    const secondMic = second.get<HTMLButtonElement>(".mic-btn");
    expect(second.attributes("data-reply-state")).toBe("typing");
    await secondMic.trigger("click");
    await startReady();

    // Tab within the active reply leaves it open and moves focus off the textarea.
    secondMic.element.focus();
    expect(document.activeElement).toBe(secondMic.element);
    await rig.arrive(noteToSend("n1", 3));
    const first = page.get(noteReply("n1"));
    expect(first.attributes("data-reply-state")).toBe("quiet");
    expect(second.attributes("data-reply-state")).toBe("typing");
    expect(calls).toEqual([start]);
    await native("committed", "second note");
    expect(second.get<HTMLTextAreaElement>("textarea").element.value).toBe("second note");

    await rig.openReply("n1");
    await first.get(".mic-btn").trigger("click");
    await resolve("stop_speech", "start_speech");
    await native("ready");
    await native("committed", "first note");
    expect(calls).toEqual([start, stop, start]);
    expect(first.find(".mic-btn.recording").exists()).toBe(true);
    expect(second.find(micOn).exists()).toBe(false);
    expect(values(first.get<HTMLTextAreaElement>("textarea").element,
      second.get<HTMLTextAreaElement>("textarea").element)).toEqual(["first note", "second note"]);
  });
});
