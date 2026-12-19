import { flushPromises } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PopupInboxRequest } from "../../lib/types";
import { useRequestPageInbox } from "./requestPageInbox.testkit";
import * as tauriEvent from "@tauri-apps/api/event";
import { askToSend, noteToSend } from "./requestPageSend.testkit";

const picture = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGOQm/AfAAJ9Aa5x8yHNAAAAAElFTkSuQmCC";
const position = { x: 400, y: 300 };
const path = "/tmp/report.pdf";
const label = "Release to add to this request";
const noteLabel = "Release to add to this note";

function form(item: PopupInboxRequest) {
  if (item.interaction.type !== "ask") throw new Error("Expected an ask fixture");
  return item.interaction.request;
}

describe("drop and chooser on a real mixed request page", () => {
  const rig = useRequestPageInbox(true);
  const { invoke } = rig;
  const pane = () => rig.pane("q");
  const note = () => pane().get('[data-note-reply="n1"]');
  /** The note cards wearing the frame of a file drag: a card is a run of elements, so the frame is its own element. */
  const framed = () => rig.inbox.findAll("[data-drop-frame]").map(frame => frame.attributes("data-drop-frame"));
  const question = (index: number) => pane().get(`.q-card[data-q-index="${index}"]`);
  const ledger = (...commands: string[]) => invoke.mock.calls.filter(([name]) => commands.includes(name));
  const drops = () => ledger("popup_drop_log").map(([, args]) => args.entry).filter(entry => entry.action === "drop");
  const files = () => rig.inbox.findAll(".reply-file").map(file => [
    file.element.closest("[data-note-member]")?.getAttribute("data-note-member"),
    file.element.closest(".q-card")?.getAttribute("data-q-index"),
    file.get(".rf-name").text(),
  ]);
  const images = () => rig.inbox.findAll(".thumb-preview").map(file => [
    file.element.closest("[data-note-member]")?.getAttribute("data-note-member"),
    file.attributes("data-question-index"),
  ]);
  const physicalHit = Object.getOwnPropertyDescriptor(document, "elementFromPoint");
  const scrollIntoView = Object.getOwnPropertyDescriptor(Element.prototype, "scrollIntoView");
  let hit: Element | null;

  beforeEach(() => {
    hit = null;
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: () => hit });
    Object.defineProperty(Element.prototype, "scrollIntoView", { configurable: true, value: vi.fn() });
    vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
    const original = invoke.getMockImplementation()!;
    invoke.mockImplementation(async (command, ...args) => {
      if (command === "attachments_exist") return args[0].paths.map(() => true);
      if (command === "popup_inbox_layout" && args[0].preview) {
        return { ...await original(command, ...args), previewWidth: 320, frame: { width: 1132, height: 620 } };
      }
      if (command === "popup_drop_read_image") return picture;
      if (command === "popup_preview_read") return { ...args[0], content: { kind: "text", text: "Preview document" } };
      return original(command, ...args);
    });
  });
  afterEach(() => {
    if (physicalHit) Object.defineProperty(document, "elementFromPoint", physicalHit);
    else Reflect.deleteProperty(document, "elementFromPoint");
    if (scrollIntoView) Object.defineProperty(Element.prototype, "scrollIntoView", scrollIntoView);
    else Reflect.deleteProperty(Element.prototype, "scrollIntoView");
    vi.restoreAllMocks();
  });

  async function mount(strict = false, secondNote = false) {
    const n = noteToSend("n1", 1);
    form(n).message.text = "A note about the build";
    form(n).message.files = [{ path: "/tmp/note.pdf", name: "note.pdf", size: 12, isImage: false }];
    const q = askToSend("q", 3);
    form(q).message.text = "A question about the build";
    form(q).selectOnly = strict;
    form(q).questions = ["First", "Second", "Third"].map(message => ({
      message, predefinedOptions: [{ text: "Yes", recommended: false }],
    }));
    const b = askToSend("b", 4, { agentSessionId: "other" });
    const notes = [n];
    if (secondNote) {
      const sibling = noteToSend("n2", 2);
      form(sibling).message = { text: "The second note", files: [{ path: "/tmp/second.pdf", name: "second.pdf", size: 12, isImage: false }] };
      notes.push(sibling);
    }
    await rig.mountInbox(...notes, q, b);
    expect(rig.row("q").attributes("aria-current")).toBe("true");
  }
  async function editNote() {
    await note().get("[data-reply-primary]").trigger("mousedown");
    const editor = note().get<HTMLTextAreaElement>("textarea");
    expect(document.activeElement).toBe(editor.element);
    return editor;
  }
  async function drag(type: "enter" | "over" | "drop" | "leave", element: Element | null, paths = [path]) {
    hit = element;
    // Aiming starts an animation loop. Hold the geometry clock at the current frame.
    const raf = window.requestAnimationFrame;
    if (type === "enter" || type === "over") window.requestAnimationFrame = () => 1;
    try {
      rig.dragEvent({ type, paths, position });
      await flushPromises();
    } finally { window.requestAnimationFrame = raf; }
  }

  function pastePicture(editor: EventTarget) {
    const file = new File([Uint8Array.from(atob(picture.split(",")[1]), char => char.charCodeAt(0))], "pasted.png", { type: "image/png" });
    const paste = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(paste, "clipboardData", { value: { items: [{ kind: "file", type: file.type, getAsFile: () => file }] } });
    editor.dispatchEvent(paste);
    return paste;
  }

  it("drops at the third question and still pastes into the focused note reply", async () => {
    await mount();
    const editor = await editNote();
    await drag("enter", question(2).element);
    expect(question(2).attributes("data-drop-label")).toBe("Release to add to question 3");
    expect(question(2).classes()).toContain("drop-target");
    expect(framed()).toEqual([]);
    expect(pane().find(".drop-hint").exists()).toBe(false);
    await drag("drop", question(2).element);
    expect(files()).toEqual([["q", "2", "report.pdf"]]);
    expect(drops()).toEqual([expect.objectContaining({ requestId: "q", target: "card", outcome: "added", paths: [path] })]);
    expect(document.activeElement).toBe(editor.element);
    const paste = pastePicture(editor.element);
    await vi.waitFor(() => expect(images()).toEqual([["n1", "0"]]), { timeout: 300 });
    expect(paste.defaultPrevented).toBe(true);
  });

  it("keeps the same question aimed at the same point when editor focus changes", async () => {
    await mount();
    const card = question(0).element;
    await drag("enter", card);
    expect(question(0).classes()).toContain("drop-target");
    await editNote();
    await drag("over", card);
    expect(framed()).toEqual([]);
    expect(question(0).classes()).toContain("drop-target");
  });

  it.each([
    '.ng-head[data-note-member="n2"] .note-tag',
    '.note-message[data-note-member="n2"]',
    '[data-note-reply="n2"] [data-reply-primary]',
    '.note-message[data-note-member="n2"] .attachments .att-name',
  ])("drops on the closed note at %s while a different reply has focus", async selector => {
    await mount(false, true);
    const editor = await editNote();
    const target = () => pane().get(selector).element;
    const other = () => pane().get('[data-note-reply="n2"]');
    expect(other().attributes("data-reply-state")).toBe("quiet");
    await drag("enter", target());
    expect(framed()).toEqual(["n2"]);
    expect(rig.inbox.get("[data-drop-frame]").attributes("data-drop-label")).toBe(noteLabel);
    expect(pane().find(".q-card.drop-target, .drop-hint").exists()).toBe(false);
    await drag("drop", target());
    expect(files()).toEqual([["n2", undefined, "report.pdf"]]);
    expect(drops()).toEqual([expect.objectContaining({ requestId: "n2", target: "card", outcome: "added", paths: [path] })]);
    expect(other().attributes("data-reply-state")).toBe("waiting");
    expect(document.activeElement).toBe(editor.element);
  });

  it("rechecks the card at release and keeps the editor and selection in the same visit", async () => {
    await mount();
    const card = question(2).element;
    await drag("enter", question(0).element);
    expect(question(0).classes()).toContain("drop-target");
    const editor = await editNote();
    await editor.setValue("draft reply");
    editor.element.setSelectionRange(0, 5, "backward");
    const originalPane = pane().element;
    const activate = ledger("popup_inbox_activate", "popup_show_window", "popup_inbox_layout");
    rig.windowFocus.mockClear();
    await drag("drop", card);
    expect(ledger("popup_inbox_activate", "popup_show_window", "popup_inbox_layout")).toEqual(activate);
    expect(rig.windowFocus).toHaveBeenCalledTimes(1);
    expect(rig.dragRegistration).toHaveBeenCalledTimes(1);
    expect(pane().element).toBe(originalPane);
    expect(note().get("textarea").element).toBe(editor.element);
    expect(document.activeElement).toBe(editor.element);
    expect([editor.element.value, editor.element.selectionStart, editor.element.selectionEnd, editor.element.selectionDirection])
      .toEqual(["draft reply", 0, 5, "backward"]);
    expect(files()).toEqual([["q", "2", "report.pdf"]]);
  });

  it("uses the question under the pointer even when a note chip has focus", async () => {
    await mount();
    const chip = pane().get<HTMLElement>('[data-note-member="n1"] .attachment').element;
    chip.focus();
    expect(document.activeElement).toBe(chip);
    await drag("enter", question(2).element);
    expect(question(2).attributes("data-drop-label")).toBe("Release to add to question 3");
    expect(pane().find(".drop-hint").exists()).toBe(false);
    await drag("drop", question(2).element);
    expect(files()).toEqual([["q", "2", "report.pdf"]]);
    expect(drops()).toEqual([expect.objectContaining({ requestId: "q", target: "card", outcome: "added" })]);
  });

  it("uses Q's current question on the page background while the note editor has focus", async () => {
    await mount();
    const navbar = pane().get(".navbar").element;
    await drag("enter", navbar);
    expect(pane().get(".drop-hint").text()).toBe("Release to add to question 1");
    await question(1).trigger("mousedown");
    expect(pane().get(".drop-hint").text()).toBe("Release to add to question 1");
    await editNote();
    await drag("over", navbar);
    expect(pane().get(".drop-hint").text()).toBe("Release to add to question 2");
    expect(framed()).toEqual([]);
    await drag("drop", navbar);
    expect(files()).toEqual([["q", "1", "report.pdf"]]);
    expect(drops()).toEqual([expect.objectContaining({ requestId: "q", target: "body", outcome: "added" })]);
  });

  it("lets the current mixed sidebar row target Q while a note reply has focus", async () => {
    await mount();
    await question(1).trigger("mousedown");
    await editNote();
    await drag("enter", rig.row("q").element);
    expect(rig.row("q").classes()).toContain("drop-target");
    await drag("drop", rig.row("q").element);
    expect(files()).toEqual([["q", "1", "report.pdf"]]);
    expect(drops()).toEqual([expect.objectContaining({ requestId: "q", target: "row", outcome: "added" })]);
  });

  it("keeps a closed mixed page's question as the destination of a compact row drop", async () => {
    rig.workspace();
    await mount();
    await question(1).trigger("mousedown");
    await editNote();
    rig.events.get("popup-inbox-close")!({ payload: undefined });
    await flushPromises();
    rig.events.get("popup-mini-drop")!({ payload: { id: "q", paths: [path] } });
    await flushPromises();
    expect(files()).toEqual([["q", "1", "report.pdf"]]);
    expect(drops()).toEqual([expect.objectContaining({ requestId: "q", target: "row", outcome: "added" })]);
    expect(rig.invoke.mock.calls.filter(([cmd, args]) => cmd === "popup_workspace" && args.action.kind === "reveal")).toHaveLength(2);
  });

  it("targets the other sidebar request even with a note reply focused", async () => {
    await mount();
    await editNote();
    await drag("drop", rig.row("b").element);
    expect(rig.pane("b").get(".rf-name").text()).toBe("report.pdf");
    expect(drops()).toEqual([expect.objectContaining({ requestId: "b", target: "row", outcome: "added" })]);
  });

  it("does not lend another visit's note to the last physical hit when release has no point", async () => {
    await mount();
    const otherNote = noteToSend("other", 0);
    otherNote.agentSessionId = "other";
    await rig.arrive(otherNote);
    await drag("enter", question(2).element);
    expect(question(2).classes()).toContain("drop-target");
    rig.events.get("popup-inbox-focus")!({ payload: "b" });
    await flushPromises();
    const otherReply = rig.pane("b").get('[data-note-reply="other"]');
    await otherReply.get("[data-reply-primary]").trigger("mousedown");
    expect(document.activeElement).toBe(otherReply.get("textarea").element);
    await drag("drop", null);
    expect(drops()).toEqual([expect.objectContaining({ requestId: "q", target: "card", outcome: "added" })]);
    expect(question(2).get(".rf-name").text()).toBe("report.pdf");
  });

  it("does not light a strict Q card and reports its own refusal", async () => {
    await mount(true);
    await drag("enter", question(2).element);
    expect(pane().find("[data-drop-label], .drop-hint").exists()).toBe(false);
    await drag("drop", question(2).element);
    expect(files()).toEqual([]);
    expect(drops()).toEqual([expect.objectContaining({ requestId: "q", target: "card", outcome: "not_accepting" })]);
    expect(rig.inbox.get(".inbox-notice").text()).toMatch(/First.*does not take attachments/);
  });

  it("refuses the strict card under the pointer even when a note can take files and has focus", async () => {
    await mount(true);
    await editNote();
    await drag("enter", question(2).element);
    expect(pane().find("[data-drop-label], .drop-hint").exists()).toBe(false);
    await drag("drop", question(2).element);
    expect(files()).toEqual([]);
    expect(drops()).toEqual([expect.objectContaining({ requestId: "q", target: "card", outcome: "not_accepting" })]);
    expect(rig.inbox.get(".inbox-notice").text()).toMatch(/First.*does not take attachments/);
  });

  it("does not advertise a strict mixed sidebar row through the note's eligibility", async () => {
    await mount(true);
    await editNote();
    await drag("enter", rig.row("q").element);
    expect(rig.row("q").classes()).not.toContain("can-drop");
    expect(rig.row("q").classes()).not.toContain("drop-target");
  });

  it("names the note whose reply is off while another note has focus", async () => {
    await mount(false, true);
    await editNote();
    for (const [event, listener] of vi.mocked(tauriEvent.listen).mock.calls) {
      if (event === "agent-resolved") listener({ event, id: 1, payload: { requestId: "n2", replyMode: "off" } });
    }
    await flushPromises();
    expect(pane().get('[data-note-reply="n2"] button[data-reply-primary]').attributes("disabled")).toBeDefined();
    const target = pane().get('.note-message[data-note-member="n2"]').element;
    await drag("enter", target);
    expect(pane().find("[data-drop-label], .drop-hint").exists()).toBe(false);
    await drag("drop", target);
    expect(files()).toEqual([]);
    expect(drops()).toEqual([expect.objectContaining({ requestId: "n2", target: "card", outcome: "not_accepting" })]);
    expect(rig.inbox.get(".inbox-notice").text()).toMatch(/The second note.*does not take attachments/);
  });

  it("refuses the preview even when a note reply has focus", async () => {
    await mount();
    await pane().get('[data-note-member="n1"] .attachment').trigger("click");
    await flushPromises();
    await vi.dynamicImportSettled();
    await editNote();
    await drag("drop", pane().get(".attachment-preview").element);
    expect(files()).toEqual([]);
    expect(drops()).toEqual([expect.objectContaining({ target: "preview", outcome: "on_preview" })]);
  });

  it("keeps a note's own drag silent on the source note's card", async () => {
    await mount();
    await editNote();
    await pane().get('[data-note-member="n1"] .attachment').trigger("dragstart");
    await flushPromises();
    const target = pane().get('.note-message[data-note-member="n1"]').element;
    await drag("enter", target, ["/tmp/note.pdf"]);
    expect(pane().find("[data-drop-label], .drop-hint").exists()).toBe(false);
    await drag("drop", target, ["/tmp/note.pdf"]);
    expect(files()).toEqual([]);
    expect(drops()).toEqual([expect.objectContaining({ requestId: "n1", target: "card", outcome: "own_drag_out", own: true })]);
    expect(rig.inbox.find(".inbox-notice").exists()).toBe(false);
  });

  it("can drag a note's existing attachment to the question under the pointer", async () => {
    await mount();
    await editNote();
    await pane().get('[data-note-member="n1"] .attachment').trigger("dragstart");
    await drag("drop", question(2).element, ["/tmp/note.pdf"]);
    expect(files()).toEqual([["q", "2", "note.pdf"]]);
    expect(drops()).toEqual([expect.objectContaining({ requestId: "q", target: "card", outcome: "added", own: true })]);
  });

  it("takes a file on the visible note while the question is loading", async () => {
    const n = noteToSend("n1", 1);
    form(n).message.text = "A note before the question";
    await rig.mountInbox(n);
    let ready!: () => void;
    rig.initGate.set("q", new Promise<void>(resolve => { ready = resolve; }));
    await rig.arrive(askToSend("q", 2));
    expect(pane().get(".question-status").text()).toBe("Loading…");
    const target = pane().get(".note-message").element;
    try {
      await drag("enter", target);
      expect(framed()).toEqual(["n1"]);
      expect(pane().get("[data-drop-frame]").attributes("data-drop-label")).toBe(noteLabel);
      await drag("drop", target);
      expect(pane().get(".rf-name").text()).toBe("report.pdf");
      expect(drops()).toEqual([expect.objectContaining({ requestId: "n1", target: "card", outcome: "added" })]);
    } finally {
      ready();
      await flushPromises();
    }
    expect(files()).toEqual([["n1", undefined, "report.pdf"]]);
  });

  async function mountNotesOnly(secondReplyMode: "interject" | "off" = "interject") {
    const second = noteToSend("n2", 2);
    form(second).message.text = "The second note";
    form(second).replyMode = secondReplyMode;
    await rig.mountInbox(noteToSend("n1", 1), second);
    return rig.pane("n1");
  }

  async function editFirstNote() {
    const reply = rig.pane("n1").get('[data-note-reply="n1"]');
    await reply.get("[data-reply-primary]").trigger("mousedown");
    const editor = reply.get("textarea").element;
    expect(document.activeElement).toBe(editor);
    return editor;
  }

  it.each([
    { focused: true, hitId: "n2" },
    { focused: false, hitId: "n1" },
  ])("aims and drops on notes-only card $hitId with another reply focused: $focused", async ({ focused, hitId }) => {
    const view = await mountNotesOnly();
    const editor = focused ? await editFirstNote() : null;
    if (!editor) (document.activeElement as HTMLElement).blur();
    const target = view.get(`.ng-head[data-note-member="${hitId}"]`).element;
    const reply = () => view.get(`[data-note-reply="${hitId}"]`);
    expect(reply().attributes("data-reply-state")).toBe("quiet");
    await drag("enter", target);
    expect(framed()).toEqual([hitId]);
    expect(view.get("[data-drop-frame]").attributes("data-drop-label")).toBe(noteLabel);
    expect(view.find(".drop-hint").exists()).toBe(false);
    await drag("drop", target);
    expect(files()).toEqual([[hitId, undefined, "report.pdf"]]);
    expect(drops()).toEqual([expect.objectContaining({ requestId: hitId, target: "card", outcome: "added" })]);
    expect(reply().attributes("data-reply-state")).toBe("waiting");
    if (editor) {
      expect(document.activeElement).toBe(editor);
      expect(pastePicture(editor).defaultPrevented).toBe(true);
      await vi.waitFor(() => expect(images()).toEqual([["n1", "0"]]), { timeout: 300 });
    }
  });

  it.each(["body", "row"])("keeps the focused note as the notes-only %s destination", async surface => {
    const view = await mountNotesOnly();
    await editFirstNote();
    const row = rig.row("n1");
    const target = surface === "row" ? row.element : view.get(".content").element;
    await drag("enter", target);
    expect(view.find("[data-drop-label]").exists()).toBe(false);
    if (surface === "row") expect(row.classes()).toContain("drop-target");
    else expect(view.get(".drop-hint").text()).toBe(label);
    await drag("drop", target);
    expect(files()).toEqual([["n1", undefined, "report.pdf"]]);
    expect(drops()).toEqual([expect.objectContaining({ requestId: "n1", target: surface, outcome: "added" })]);
  });

  it("keeps the other notes dark when the notes-only card under the pointer refuses files", async () => {
    const view = await mountNotesOnly("off");
    await editFirstNote();
    const target = view.get('.note-message[data-note-member="n2"]').element;
    await drag("enter", target);
    expect(view.find("[data-drop-label], .drop-hint").exists()).toBe(false);
    await drag("drop", target);
    expect(files()).toEqual([]);
    expect(drops()).toEqual([expect.objectContaining({ requestId: "n2", target: "card", outcome: "not_accepting" })]);
    expect(rig.inbox.get(".inbox-notice").text()).toMatch(/The second note.*does not take attachments/);
  });

  async function chooseFrom(button: Element) {
    const clicked: HTMLInputElement[] = [];
    const picker = vi.spyOn(HTMLInputElement.prototype, "click").mockImplementation(function (this: HTMLInputElement) {
      clicked.push(this);
    });
    try {
      button.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
      expect(clicked).toHaveLength(1);
    } finally { picker.mockRestore(); }
    return clicked[0];
  }
  async function returnFile(input: HTMLInputElement) {
    const file = new File([Uint8Array.from(atob(picture.split(",")[1]), char => char.charCodeAt(0))], "picked.png", { type: "image/png" });
    Object.defineProperty(input, "files", { configurable: true, value: [file] });
    input.dispatchEvent(new Event("change", { bubbles: true }));
    await vi.waitFor(() => expect(images()).toHaveLength(1), { timeout: 300 });
  }

  it("returns a note chooser file to its original core after switching to another request", async () => {
    await mount();
    const editor = await editNote();
    const input = await chooseFrom(note().get(".img-btn").element);
    await rig.select("b");
    expect(rig.row("b").attributes("aria-current")).toBe("true");
    await returnFile(input);
    expect(rig.pane("b").find(".thumb-preview").exists()).toBe(false);
    await rig.select("q");
    expect(images()).toEqual([["n1", "0"]]);
    expect(note().get("textarea").element).toBe(editor.element);
  });

  it("returns the chooser file to Q's third question after selecting the first", async () => {
    await mount();
    const third = question(2).get<HTMLTextAreaElement>("textarea");
    await third.trigger("mousedown");
    third.element.focus();
    await flushPromises();
    const input = await chooseFrom(question(2).get(".img-btn").element);
    const first = question(0).get<HTMLTextAreaElement>("textarea");
    await question(0).trigger("mousedown");
    first.element.focus();
    expect(document.activeElement).toBe(first.element);
    await returnFile(input);
    expect(images()).toEqual([["q", "2"]]);
  });
});
