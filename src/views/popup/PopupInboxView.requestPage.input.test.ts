import { config, flushPromises } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { isMac } from "../../lib/platform";
import type { AskRequest, PopupInboxRequest, TodoEntry } from "../../lib/types";
import { useRequestPageInbox } from "./requestPageInbox.testkit";
import * as tauriEvent from "@tauri-apps/api/event";
import { askToSend, holdSubmissions, noteToSend } from "./requestPageSend.testkit";

vi.hoisted(() => {
  Object.defineProperty(navigator, "userAgent", { configurable: true, value: "Mozilla/5.0 (Macintosh)" });
});

const primary = isMac ? { metaKey: true } : { ctrlKey: true };
const modifierKey = isMac ? "Meta" : "Control";
const project = "/work/app";
const png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGOQm/AfAAJ9Aa5x8yHNAAAAAElFTkSuQmCC";

function form(item: PopupInboxRequest): AskRequest {
  if (item.interaction.type !== "ask") throw new Error("Expected an ask fixture");
  return item.interaction.request;
}

function press(target: EventTarget, key: string, modifiers: KeyboardEventInit = {}, type = "keydown") {
  const event = new KeyboardEvent(type, { key, ...modifiers, bubbles: true, cancelable: true });
  target.dispatchEvent(event);
  return event;
}

function paste(target: HTMLElement, image?: string) {
  const file = image ? new File([Uint8Array.from(atob(png), char => char.charCodeAt(0))], image, { type: "image/png" }) : null;
  const getAsFile = vi.fn(() => file);
  const clipboard = { items: [{ kind: file ? "file" : "string", type: file ? file.type : "text/plain", getAsFile }] };
  const read = vi.fn(() => clipboard);
  const event = new Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "clipboardData", { get: read });
  target.dispatchEvent(event);
  return { event, read, getAsFile };
}

describe("window input on a real mixed request page", () => {
  const rig = useRequestPageInbox(true);
  const { invoke, pane } = rig;
  const view = () => pane("q");
  const terminalCalls = () => invocations("submit_popup", "cancel_popup");
  const invocations = (...commands: string[]) => invoke.mock.calls.filter(([command]) => commands.includes(command));
  const scrollIntoView = Object.getOwnPropertyDescriptor(Element.prototype, "scrollIntoView");
  const registrations = vi.mocked(tauriEvent.listen);
  beforeEach(() => {
    Object.defineProperty(Element.prototype, "scrollIntoView", { configurable: true, value: vi.fn() });
  });
  afterEach(() => {
    if (scrollIntoView) Object.defineProperty(Element.prototype, "scrollIntoView", scrollIntoView);
    else Reflect.deleteProperty(Element.prototype, "scrollIntoView");
    vi.useRealTimers();
  });

  function emit(name: string, payload: unknown) {
    for (const [registered, listener] of registrations.mock.calls) {
      if (registered === name) listener({ event: name, id: 1, payload });
    }
  }

  function init({ verticalQuestions = true, popupSubmitKey = "cmdEnter" } = {}) {
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation(async (command, ...args) => {
      const value = await original(command, ...args);
      return command === "popup_init" ? { ...value, verticalQuestions, popupSubmitKey } : value;
    });
  }

  function ask(topic = "orbit") {
    const q = askToSend("q", 3);
    form(q).message.text = "A question for this visit";
    form(q).questions = [
      { message: topic + " first", predefinedOptions: [{ text: "Option one", recommended: false }] },
      { message: topic + " second", predefinedOptions: [{ text: "Option two", recommended: false }] },
    ];
    return q;
  }

  async function mount(q = ask(), n = noteToSend("n1", 1), ...others: PopupInboxRequest[]) {
    const b = askToSend("b", 5, { agentSessionId: "other", project: "/work/other" });
    await rig.mountInbox(n, q, b, ...others);
    // Visit B and return so that its window listeners stay registered in the background.
    await rig.select("b");
    await rig.select("q");
  }

  const fieldOf = (position = 0) => view().get<HTMLTextAreaElement>(
    '.q-card[data-q-index="' + position + '"] textarea, .question-pane[data-note-member="q"] textarea',
  );
  const reply = (id = "n1") => view().get('[data-note-reply="' + id + '"]');
  async function openReply(id = "n1") {
    await reply(id).get("[data-reply-primary]").trigger("mousedown");
    await flushPromises();
    const editor = reply(id).get<HTMLTextAreaElement>("textarea");
    expect(document.activeElement).toBe(editor.element);
    return editor;
  }
  const thumbnails = () => rig.inbox.findAll(".thumb-preview").map(thumb => [
    thumb.element.closest("[data-note-member]")?.getAttribute("data-note-member"),
    thumb.attributes("data-question-index"),
    thumb.find("img").attributes("src"),
  ]);
  const dataUrl = "data:image/png;base64," + png;

  it("uses Command-Enter to confirm the whole note page from Cancel in enter mode", async () => {
    init({ popupSubmitKey: "enter" });
    const host = holdSubmissions(rig);
    const first = noteToSend("n1", 1);
    form(first).replyMode = "wake";
    await rig.mountInbox(first, noteToSend("n2", 2));
    const page = pane("n1");
    await page.get('[data-note-reply="n1"] [data-reply-primary]').trigger("mousedown");
    await page.get('[data-note-reply="n1"] textarea').setValue("Continue");
    await page.get(".note-send").trigger("click");
    const cancel = page.get(".note-wake-confirm button").element;
    expect(document.activeElement).toBe(cancel);
    expect(page.get(".note-wake-confirm .btn-primary kbd.sc").text()).toBe("⌘↵");
    press(cancel, "Enter");
    press(cancel, "Enter", { ctrlKey: true });
    press(cancel, "Enter", { metaKey: true, isComposing: true });
    press(cancel, "Enter", { metaKey: true, repeat: true });
    expect(host.ids()).toEqual([]);
    expect(press(cancel, "Enter", { metaKey: true }).defaultPrevented).toBe(true);
    await flushPromises();
    expect(host.calls[0].args.wake).toBe(true);
    await host.settle("n1");
    expect(host.calls[1].args.wake).toBeUndefined();
    await host.settle("n2");
    expect(host.ids()).toEqual(["n1", "n2"]);
  });

  it("pastes one picture into the focused note even when Q is strict", async () => {
    const q = ask();
    form(q).selectOnly = true;
    await mount(q);
    const editor = await openReply();
    const { event, read, getAsFile } = paste(editor.element, "note.png");
    await vi.waitFor(() => expect(thumbnails()).toEqual([["n1", "0", dataUrl]]), { timeout: 300 });
    expect([event.defaultPrevented, read.mock.calls.length, getAsFile.mock.calls.length, thumbnails()]).toEqual(
      [true, 1, 1, [["n1", "0", dataUrl]]],
    );
    const outside = view().get<HTMLButtonElement>('.navbar [title="Settings"]').element;
    outside.focus();
    const rejected = paste(outside, "strict.png");
    await flushPromises();
    expect(rejected.event.defaultPrevented).toBe(false);
    expect(thumbnails()).toEqual([["n1", "0", dataUrl]]);
  });

  it("hands off a picture once to Q question 2 and leaves a text paste native", async () => {
    await mount();
    const noteEditor = await openReply();
    noteEditor.element.blur();
    await flushPromises();
    expect(reply().attributes("data-reply-state")).toBe("typing");
    const editor = fieldOf(1);
    editor.element.focus();
    const picture = paste(editor.element, "question.png");
    const text = paste(editor.element);
    await flushPromises();
    expect([picture.event.defaultPrevented, picture.read.mock.calls.length, picture.getAsFile.mock.calls.length]).toEqual([true, 1, 1]);
    expect([text.event.defaultPrevented, text.read.mock.calls.length, text.getAsFile.mock.calls.length]).toEqual([false, 1, 0]);
    await vi.waitFor(() => expect(thumbnails()).toEqual([["q", "1", dataUrl]]), { timeout: 300 });
  });

  it("reports the focused note's rejection without pasting into Q", async () => {
    await mount();
    const editor = await openReply();
    emit("agent-resolved", { requestId: "n1", replyMode: "off" });
    const { event } = paste(editor.element, "refused.png");
    await flushPromises();
    expect(editor.element.disabled).toBe(true);
    expect(event.defaultPrevented).toBe(true);
    expect(thumbnails()).toEqual([]);
    expect(view().get(".drop-notice").text()).toContain("does not take attachments");
  });

  it("keeps pictures and sends out of the page cancellation cover and mini window", async () => {
    await mount();
    const editor = fieldOf(0);
    await editor.setValue("answer before cancel");
    await view().get("[data-page-cancel-trigger]").trigger("click");
    expect(rig.inbox.find(".page-cancel-dialog").exists()).toBe(true);
    const covered = paste(editor.element, "covered.png");
    press(editor.element, "Enter", primary);
    await flushPromises();
    expect(covered.read).not.toHaveBeenCalled();
    expect(terminalCalls()).toEqual([]);
    await rig.inbox.get(".page-cancel-keep").trigger("click");
    await view().get(".btn-later").trigger("click");
    await rig.pane("b").get(".btn-later").trigger("click");
    await flushPromises();
    expect(rig.inbox.get(".inbox-root").attributes("data-view")).toBe("collapsed");
    const mini = paste(editor.element, "mini.png");
    press(editor.element, "Enter", primary);
    await flushPromises();
    expect(mini.read).not.toHaveBeenCalled();
    expect(terminalCalls()).toEqual([]);
    expect(thumbnails()).toEqual([]);
  });

  it("lets exactly one window core handle modifier, shortcut menu, and Enter", async () => {
    const host = holdSubmissions(rig);
    const q = askToSend("q", 3);
    await mount(q);
    const editor = fieldOf();
    await editor.setValue("answer through the window");
    press(editor.element, modifierKey, primary);
    await flushPromises();
    expect(view().get(".popup-main").classes()).toContain("cmd-held");
    press(editor.element, modifierKey, {}, "keyup");
    await flushPromises();
    expect(view().get(".popup-main").classes()).not.toContain("cmd-held");
    press(editor.element, "x", primary, "keyup");
    await flushPromises();
    expect(view().get(".popup-main").classes()).toContain("cmd-held");
    expect(pane("b").get(".popup-main").classes()).not.toContain("cmd-held");
    press(editor.element, modifierKey, {}, "keyup");
    press(editor.element, "k", primary);
    await flushPromises();
    expect(rig.inbox.findAll(".qr-menu")).toHaveLength(1);
    const menu = view().get(".qr-menu");
    press(menu.element, "Escape");
    await flushPromises();
    expect(rig.inbox.findAll(".qr-menu")).toHaveLength(0);
    press(editor.element, "Enter", primary);
    await flushPromises();
    expect(host.ids()).toEqual(["n1"]);
    await host.settle("n1");
    expect(host.ids()).toEqual(["n1", "q"]);
    await host.settle("q");
    await host.terminal("n1", "popup", "sent");
    await host.terminal("q", "popup", "sent");
    expect(host.ids()).toEqual(["n1", "q"]);
  });

  it("closes only the focused open note reply on Escape", async () => {
    await mount();
    const editor = await openReply();
    await editor.setValue("still in the note");
    const esc = press(editor.element, "Escape");
    await flushPromises();
    expect([esc.defaultPrevented, reply().attributes("data-reply-state")]).toEqual([true, "waiting"]);
    expect(rig.inbox.find(".inbox-close-dialog, .page-cancel-dialog").exists()).toBe(false);
    expect(terminalCalls()).toEqual([]);

    await reply().get("[data-reply-primary]").trigger("mousedown");
    const noteEditor = reply().get<HTMLTextAreaElement>("textarea").element;
    noteEditor.blur();
    await flushPromises();
    expect(reply().attributes("data-reply-state")).toBe("typing");
    const qEditor = fieldOf().element;
    qEditor.focus();
    const outside = press(qEditor, "Escape");
    await flushPromises();
    expect(outside.defaultPrevented).toBe(false);
    expect(reply().attributes("data-reply-state")).toBe("typing");
    expect(terminalCalls()).toEqual([]);
  });

  it("keeps a clipboard image out of the answer when pasting into the armed note", async () => {
    await mount(askToSend("q", 3));
    await view().get(".qr-trigger").trigger("click");
    await view().get('[data-item="away"]').trigger("click");
    const editor = view().get<HTMLInputElement>(".qr-note");
    editor.element.focus();
    const arm = paste(editor.element, "armed.png");
    await flushPromises();
    expect([arm.event.defaultPrevented, arm.read.mock.calls.length, thumbnails()]).toEqual([false, 0, []]);
  });

  it("keeps a clipboard image out of the answer when pasting into an annotation", async () => {
    const q = askToSend("q", 3);
    form(q).annotatable = true;
    form(q).message.text = "Select these words for an annotation";
    await mount(q);
    const body = view().get('[data-note-member="q"][data-annotation-root]').element;
    const range = document.createRange();
    range.selectNodeContents(document.createTreeWalker(body, NodeFilter.SHOW_TEXT).nextNode()!);
    const bound = Object.getOwnPropertyDescriptor(Range.prototype, "getBoundingClientRect");
    Object.defineProperty(Range.prototype, "getBoundingClientRect", {
      configurable: true, value: () => new DOMRect(100, 120, 120, 20),
    });
    const selection = window.getSelection()!;
    try {
      body.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
      selection.removeAllRanges();
      selection.addRange(range);
      document.dispatchEvent(new MouseEvent("pointerup", { bubbles: true }));
      await vi.waitFor(() => expect(view().find(".an-fab").exists()).toBe(true), { timeout: 300 });
      await view().get(".an-fab").trigger("click");
      const editor = view().get<HTMLTextAreaElement>(".an-editor textarea");
      expect(document.activeElement).toBe(editor.element);
      const annotation = paste(editor.element, "annotation.png");
      await flushPromises();
      expect([annotation.event.defaultPrevented, annotation.read.mock.calls.length, thumbnails()]).toEqual([false, 0, []]);
    } finally {
      selection.removeAllRanges();
      if (bound) Object.defineProperty(Range.prototype, "getBoundingClientRect", bound);
      else Reflect.deleteProperty(Range.prototype, "getBoundingClientRect");
    }
  });

  it("uses the original close flow for the window key and keeps settings actions singular", async () => {
    await mount();
    const editor = fieldOf().element;
    press(editor, ",", primary);
    await flushPromises();
    expect(invocations("open_settings")).toEqual([]);
    await view().get('.navbar [title="Settings"]').trigger("click");
    press(editor, "k", primary);
    await flushPromises();
    await view().get('[data-item="manage"]').trigger("click");
    expect(invocations("open_settings")).toEqual([
      ["open_settings", { tab: null }], ["open_settings", { tab: "popup#quick-replies" }],
    ]);
    const now = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 1000);
    try {
      press(editor, "w", primary);
      await flushPromises();
      expect(rig.inbox.findAll(".inbox-close-dialog")).toHaveLength(1);
      expect(terminalCalls()).toEqual([]);
    } finally { now.mockRestore(); }
  });

  it("does not send before the mixed question is ready", async () => {
    await rig.mountInbox(noteToSend("n1", 1));
    let release!: () => void;
    const loading = new Promise<void>(resolve => { release = resolve; });
    rig.initGate.set("q", loading);
    await rig.arrive(askToSend("q", 3));
    expect(view().find(".question-status.status-loading").exists()).toBe(true);
    const key = press(view().get(".content").element, "Enter", primary);
    await flushPromises();
    expect(key.defaultPrevented).toBe(false);
    expect(terminalCalls()).toEqual([]);
    release();
    await flushPromises();
  });

  it("walks one shared find hit at a time and preserves the Q mark in source mode", async () => {
    const q = askToSend("q", 3);
    form(q).message.text = "**needle** message";
    const n = noteToSend("n1", 1);
    form(n).message.text = "needle note";
    await mount(q, n);
    const editor = await openReply();
    press(editor.element, "f", primary);
    await flushPromises();
    const find = view().get<HTMLInputElement>(".popup-find-input");
    expect(rig.inbox.findAll(".popup-find-input")).toHaveLength(1);
    await find.setValue("needle");
    await flushPromises();
    const currentHit = () => view().get("mark.popup-find-hit-current").element.closest("[data-find-seg]")?.getAttribute("data-find-seg");
    expect(currentHit()).toBe("n1:message");
    press(find.element, "g", primary);
    await flushPromises();
    expect(currentHit()).toBe("q:message");
    const toggle = () => view().get('.msg-tools[data-note-member="q"] button:nth-child(2)');
    await toggle().trigger("click");
    await flushPromises();
    expect(currentHit()).toBe("q:message");
    expect(view().get('pre[data-find-seg="q:message"] mark').text()).toBe("needle");
    await toggle().trigger("click");
    await flushPromises();
    expect(view().get('[data-find-seg="q:message"] strong mark').text()).toBe("needle");
    expect(currentHit()).toBe("q:message");
    expect(view().get(".popup-find-input").element).toBe(find.element);
  });

  it("reveals a real mark on sequential question 2 without losing the logical hit", async () => {
    const stubs = config.global.stubs;
    config.global.stubs = { ...stubs, transition: false };
    try {
      init({ verticalQuestions: false });
      await mount();
      press(fieldOf().element, "f", primary);
      await flushPromises();
      const find = view().get<HTMLInputElement>(".popup-find-input");
      await find.setValue("orbit");
      await flushPromises();
      const mark = () => view().get("mark.popup-find-hit-current");
      expect(mark().element.closest("[data-find-seg]")?.getAttribute("data-find-seg")).toBe("q:q-0-msg");
      press(find.element, "g", primary);
      await flushPromises();
      expect(view().get(".q-label").text()).toContain("2/2");
      expect(mark().text()).toBe("orbit");
      expect(mark().element.closest("[data-find-seg]")?.getAttribute("data-find-seg")).toBe("q:q-1-msg");
      expect(view().get(".popup-find-input").element).toBe(find.element);
    } finally { config.global.stubs = stubs; }
  });

  it.each(["ordinary", "What's next", "sequential first and last"])("routes %s todo keys and writes through Q only", async mode => {
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    const q = mode === "sequential first and last" ? ask() : askToSend("q", 3);
    if (mode === "What's next") {
      form(q).whatsNext = true;
      form(q).questions[0].predefinedOptions = [
        { text: "Continue", recommended: true }, { text: "End this turn", recommended: false },
      ];
    }
    if (mode === "sequential first and last") init({ verticalQuestions: false });
    let store: TodoEntry[] = [{ id: "shared", text: "existing", createdAtMs: 1 }];
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation((command, ...args) => {
      switch (command) {
        case "todos_list": return Promise.resolve([...store]);
        case "todos_add": {
          const added = { id: "added", text: args[0].text as string, createdAtMs: 2 };
          store = [...store, added];
          return Promise.resolve(added);
        }
        case "todos_complete":
        case "todos_remove":
          store = store.filter(entry => entry.id !== args[0].id);
          return Promise.resolve(true);
        default: return original(command, ...args);
      }
    });
    await mount(q);
    if (mode === "sequential first and last") {
      press(fieldOf().element, "t", primary);
      await flushPromises();
      expect(invocations("open_todos")).toEqual([["open_todos", { dir: project }]]);
      expect(view().find(".todo-add textarea").exists()).toBe(false);
      press(fieldOf().element, "Enter", primary);
      await flushPromises();
      expect(view().get(".q-label").text()).toContain("2/2");
    }
    const editor = await openReply();
    press(editor.element, "t", primary);
    await flushPromises();
    const todo = () => view().get<HTMLTextAreaElement>(".todo-add textarea");
    expect(view().findAll(".todo-add textarea")).toHaveLength(1);
    expect(view().findAll(".todo-section")).toHaveLength(mode === "What's next" ? 0 : 1);
    expect(document.activeElement).toBe(todo().element);
    press(todo().element, "Enter", primary);
    press(todo().element, "Escape");
    await flushPromises();
    expect(view().find(".todo-add textarea").exists()).toBe(false);
    expect(terminalCalls()).toEqual([]);
    expect(invocations("todos_add")).toEqual([]);
    press(fieldOf().element, "t", primary);
    await flushPromises();
    await todo().setValue("Visible task");
    press(todo().element, "Enter", primary);
    await flushPromises();
    expect(invocations("todos_add")).toEqual([["todos_add", {
      project, text: "Visible task", filePaths: [], pastedImages: [],
    }]]);
    expect(terminalCalls()).toEqual([]);
    const addedRow = view().get('[data-todo-id="added"]');
    expect(addedRow.classes()).toContain("todo-added");
    expect(vi.mocked(Element.prototype.scrollIntoView).mock.contexts).toContain(addedRow.element);
    await view().get('[data-todo-id="shared"] .todo-act-done').trigger("click");
    await vi.advanceTimersByTimeAsync(1000);
    await flushPromises();
    const currentAddedRow = () => view().get('[data-todo-id="added"]');
    await currentAddedRow().get(".todo-act-del").trigger("click");
    await currentAddedRow().get(".todo-del-confirm").trigger("click");
    await flushPromises();
    expect(invocations("todos_complete", "todos_remove")).toEqual([
      ["todos_complete", { project, id: "shared" }], ["todos_remove", { project, id: "added" }],
    ]);
  });

  it("scrolls an added todo in visible Q even when a hidden visit has the same id", async () => {
    const original = invoke.getMockImplementation()!;
    const existing = { id: "same", text: "Hidden task", createdAtMs: 1 };
    let added: TodoEntry | undefined;
    invoke.mockImplementation(async (command, ...args) => {
      if (command === "todos_list") return args[0].project === "/work/other" ? [existing] : added ? [added] : [];
      if (command === "todos_add") return added = { ...existing, text: "New visible task" };
      return original(command, ...args);
    });
    await rig.mountInbox(askToSend("b", 0, { agentSessionId: "other", project: "/work/other" }), noteToSend("n1", 1), askToSend("q", 3));
    press(pane("b").get("textarea").element, "t", primary);
    await flushPromises();
    const hidden = pane("b").get('[data-todo-id="same"]').element;
    await rig.select("q");
    press(fieldOf().element, "t", primary);
    await flushPromises();
    const todo = view().get(".todo-add textarea");
    await todo.setValue("New visible task");
    const scrolls = vi.mocked(Element.prototype.scrollIntoView);
    scrolls.mockClear();
    press(todo.element, "Enter", primary);
    await flushPromises();
    const visible = view().get('[data-todo-id="same"]');
    expect(rig.inbox.get('[data-todo-id="same"]').element).toBe(hidden);
    expect(visible.text()).toContain("New visible task");
    expect(scrolls.mock.contexts).toContain(visible.element);
    expect(scrolls.mock.contexts).not.toContain(hidden);
  });

  function withPreviews(native = true) {
    vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
    const geometry = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      return this.matches(".attachment-preview-native") ? new DOMRect(578, 48, 320, 570) : new DOMRect();
    });
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation(async (command, ...args) => {
      switch (command) {
        case "popup_inbox_layout":
          return args[0].preview ? { ...await original(command, ...args), previewWidth: 320, frame: { width: 1132, height: 620 } }
            : original(command, ...args);
        case "popup_inbox_resize_preview":
          return { ...await original("popup_inbox_layout"), revision: 2, mainWidth: args[0].mainExtent, previewWidth: 300 };
        case "popup_preview_read":
          return { ...args[0], content: native ? { kind: "native" } : { kind: "text", text: "Text of " + args[0].requestId } };
        default:
          return original(command, ...args);
      }
    });
    return () => geometry.mockRestore();
  }

  function withAttachments() {
    const n = noteToSend("n1", 1);
    const q = askToSend("q", 3);
    for (const item of [n, q]) form(item).message.files = [
      { path: "/tmp/" + item.requestId + ".pdf", name: item.requestId + ".pdf", size: 24, isImage: false },
    ];
    return { n, q };
  }

  const previewName = () => view().get(".attachment-preview-name").text();
  async function openPreview(id: string) {
    await view().get('[data-note-member="' + id + '"] .attachment, .attachments[data-note-member="' + id + '"] .attachment').trigger("click");
    await vi.dynamicImportSettled();
    await flushPromises();
  }

  it("keeps same-index note and question attachments distinct and opens reply images on their owner", async () => {
    const restore = withPreviews(false);
    try {
      const { n, q } = withAttachments();
      await rig.mountInbox(n, askToSend("b", 5, { agentSessionId: "other", project: "/work/other" }));
      await rig.openReply("n1");
      const editor = pane("n1").get<HTMLTextAreaElement>("textarea").element;
      editor.focus();
      paste(editor, "reply.png");
      await vi.waitFor(() => expect(pane("n1").find(".thumb-preview").exists()).toBe(true), { timeout: 300 });
      await rig.arrive(q);
      await openPreview("n1");
      expect(previewName()).toBe("n1.pdf");
      expect(view().get(".attachment-preview").text()).toContain("Text of n1");
      emit("popup-preview-native-key", { requestId: "n1", index: 0, key: "f", metaKey: true, selection: "Not a native PDF" });
      await flushPromises();
      expect(view().find(".attachment-preview .popup-find-input").exists()).toBe(false);
      await openPreview("q");
      expect(previewName()).toBe("q.pdf");
      expect(view().get(".attachment-preview").text()).toContain("Text of q");
      expect(invocations("popup_preview_read").map(([, args]) => [args.requestId, args.index])).toEqual([["n1", 0], ["q", 0]]);
      expect(thumbnails()).toEqual([["n1", "0", dataUrl]]);
      const reads = invocations("popup_preview_read").length;
      await view().get(".thumb-preview").trigger("click");
      await flushPromises();
      expect(previewName()).toBe("reply.png");
      expect(view().get(".thumb-preview").attributes("aria-pressed")).toBe("true");
      expect(view().get(".thumb-preview").find("img").attributes("src")).toBe(dataUrl);
      expect(invocations("popup_preview_read")).toHaveLength(reads);
    } finally { restore(); }
  });

  it("keeps previews separate between the two rows of one session", async () => {
    const restore = withPreviews();
    const activeView = () => rig.inbox.get('.inbox-request[inert="false"]');
    const activePreview = () => activeView().get(".attachment-preview-name").text();
    try {
      const { n, q } = withAttachments();
      const n3 = noteToSend("n3", 4), n4 = noteToSend("n4", 5);
      form(n3).message.files = [{ path: "/tmp/n3.pdf", name: "n3.pdf", size: 24, isImage: false }];
      await rig.mountInbox(n, q, n3, n4);
      await openPreview("q");
      expect(activePreview()).toBe("q.pdf");
      await rig.select("n3");
      expect(activeView().find(".attachment-preview").exists()).toBe(false);
      await activeView().get('[data-note-member="n3"] .attachment').trigger("click");
      await flushPromises();
      expect(activePreview()).toBe("n3.pdf");
      await rig.select("q");
      expect(activePreview()).toBe("q.pdf");
      await rig.select("n3");
      expect(activePreview()).toBe("n3.pdf");
      invoke.mockClear();
      await rig.end("q");
      expect(activePreview()).toBe("n3.pdf");
      expect(activeView().attributes("data-inbox-request")).toBe("n1");
      expect(invocations("popup_preview_native").map(([, args]) => [args.requestId, args.index])).toEqual([["n3", 0]]);
    } finally { restore(); }
  });

  it.each(["n1", "q"])("sends a DOM attachment Enter to the %s card that owns the file", async id => {
    const restore = withPreviews();
    try {
      const { n, q } = withAttachments();
      await mount(q, n);
      const attachment = view().get<HTMLElement>('[data-note-member="' + id + '"] .attachment');
      attachment.element.focus();
      const key = press(attachment.element, "Enter");
      await flushPromises();
      expect(key.defaultPrevented).toBe(true);
      expect(invocations("open_path")).toEqual([["open_path", { path: "/tmp/" + id + ".pdf" }]]);
      expect(terminalCalls()).toEqual([]);
    } finally { restore(); }
  });

  it("validates native file ownership and restores the note surface after Keep", async () => {
    const restore = withPreviews();
    try {
      const { n, q } = withAttachments();
      await mount(q, n);
      await openPreview("n1");
      expect(previewName()).toBe("n1.pdf");
      expect(invocations("popup_preview_native").slice(-1)[0]?.[1]).toMatchObject({ requestId: "n1", index: 0 });
      await view().get(".attachment-preview-divider").trigger("keydown.right");
      await flushPromises();
      expect(invocations("popup_inbox_resize_preview")).toEqual([
        ["popup_inbox_resize_preview", { requestId: "n1", mainExtent: 580, finished: true }],
      ]);
      emit("popup-preview-native-key", { requestId: "q", index: 0, key: "f", metaKey: true, selection: "wrong owner" });
      emit("popup-preview-native-key", { requestId: "n1", index: 1, key: "f", metaKey: true, selection: "wrong index" });
      await flushPromises();
      expect(view().find(".popup-find-input").exists()).toBe(false);
      await fieldOf().setValue("answer draft");
      await view().get("[data-page-cancel-trigger]").trigger("click");
      expect(invocations("popup_preview_native").slice(-1)[0]?.[1]).toMatchObject({ requestId: "n1", index: null });
      emit("popup-preview-native-key", { requestId: "n1", index: 0, key: "f", metaKey: true, selection: "hidden" });
      emit("popup-preview-native-key", { requestId: "n1", index: 0, key: "Escape" });
      await flushPromises();
      expect(view().find(".popup-find-input").exists()).toBe(false);
      expect(rig.inbox.find(".page-cancel-dialog").exists()).toBe(true);
      await rig.inbox.get(".page-cancel-keep").trigger("click");
      await flushPromises();
      expect(invocations("popup_preview_native").slice(-1)[0]?.[1]).toMatchObject({ requestId: "n1", index: 0 });
      await openPreview("q");
      const surfaces = invocations("popup_preview_native").map(([, args]) => [args.requestId, args.index]);
      expect(surfaces.slice(-3)).toEqual([["n1", 0], ["n1", null], ["q", 0]]);
      expect(previewName()).toBe("q.pdf");
    } finally { restore(); }
  });

  it("routes a nonrepresentative native PDF's Find and Escape once through the visible visit", async () => {
    const restore = withPreviews();
    try {
      vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
      const { n, q } = withAttachments();
      await mount(q, n);
      await openPreview("n1");
      const native = (key: string, modifiers: object = {}) =>
        emit("popup-preview-native-key", { requestId: "n1", index: 0, key, ...modifiers });
      native("f", { metaKey: true, selection: "selected PDF text" });
      await flushPromises();
      expect(view().get<HTMLInputElement>(".popup-find-input").element.value).toBe("selected PDF text");
      await vi.advanceTimersByTimeAsync(100);
      const search = invocations("popup_preview_find").map(([, args]) => args.search).find(payload => payload.action === "search")!;
      expect(search).toMatchObject({ requestId: "n1", index: 0, query: "selected PDF text" });
      emit("popup-preview-find", { requestId: "n1", index: 0, generation: search.generation, current: 0, total: 3, status: "ready" });
      await flushPromises();
      native("g", { metaKey: true });
      await flushPromises();
      expect(view().get(".popup-main").classes()).not.toContain("cmd-held");
      expect(invocations("popup_preview_find").map(([, args]) => args.search).filter(payload => payload.action === "go")).toEqual([{
        ...search, action: "go", navigate: false, delta: 1,
      }]);
      native("Escape");
      await flushPromises();
      expect([view().find(".popup-find-input").exists(), previewName()]).toEqual([false, "n1.pdf"]);
      native("Escape");
      await flushPromises();
      expect(view().find(".attachment-preview").exists()).toBe(false);
      expect(terminalCalls()).toEqual([]);
    } finally { restore(); }
  });

  it.each(["w", "Enter"])("handles native %s from a note preview once on Q's window core", async key => {
    const restore = withPreviews();
    try {
      const host = holdSubmissions(rig);
      const { n, q } = withAttachments();
      await mount(q, n);
      await fieldOf().setValue("answer in Q");
      await openPreview("n1");
      const now = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 1000);
      try {
        emit("popup-preview-native-key", { requestId: "n1", index: 0, key, metaKey: true });
        await flushPromises();
      } finally { now.mockRestore(); }
      if (key === "w") {
        expect(rig.inbox.findAll(".inbox-close-dialog")).toHaveLength(1);
        expect(host.ids()).toEqual([]);
      } else {
        expect(host.ids()).toEqual(["n1"]);
        await host.settle("n1");
        expect(host.ids()).toEqual(["n1", "q"]);
        await host.settle("q");
        await host.terminal("n1", "popup", "sent");
        await host.terminal("q", "popup", "sent");
      }
    } finally { restore(); }
  });
});
