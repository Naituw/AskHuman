import { flushPromises } from "@vue/test-utils";
import { describe, expect, it } from "vitest";
import { note, question } from "./pageProjection.testkit";
import { useRequestPageInbox } from "./requestPageInbox.testkit";

const activate = (requestId: string, page?: string[]) => ["popup_inbox_activate", page ? { requestId, page } : { requestId }];
const showWindow = (requestId: string) => ["popup_show_window", { requestId }];
const layout = (sidebar: boolean, arrival: boolean) => [
  ["popup_inbox_layout", { sidebar, sidebarWidth: null, preview: false, mainExtent: null }],
  ["popup_inbox_commit", { revision: 1 }],
  ["popup_inbox_finish", { revision: 1, arrival }],
];

describe("the default request-page module", () => {
  const rig = useRequestPageInbox(false);
  const { invoke, mountInbox, arrive, end } = rig;
  const activations = () => invoke.mock.calls.filter(([command]) => command === "popup_inbox_activate");

  it("keeps the single question's roots and find segments unmarked", async () => {
    await mountInbox(question("q1", 1));
    expect(rig.pane("q1").find("[data-note-member], [data-sent]").exists()).toBe(false);
    expect(rig.pane("q1").get('[data-find-seg="q-0-msg"]').text()).toBe("Which?");
  });

  it("restores the focused member in one cold mixed page", async () => {
    rig.initialFocus("n1");
    await mountInbox(note("n1", 1), note("n2", 2), question("q", 3));
    expect(rig.inbox.findAll(".inbox-row").map(row => row.attributes("data-inbox-row"))).toEqual(["q"]);
    expect(rig.row("q").attributes("aria-current")).toBe("true");
    expect(rig.pane("q").findAll(".ng-head").map(head => head.attributes("data-note-member"))).toEqual(["n1", "n2", "q"]);
    const init = (requestId: string) => ["popup_init", { requestId }];
    const cancelRead = (requestId: string, generation: number) => ["popup_preview_cancel_read", { requestId, generation }];
    const claim = (requestId: string) => ["popup_draft_claim", { requestId }];
    const todos = ["todos_list", { project: "/work/app" }];
    const resolved = (requestId: string) => ["popup_agent_resolved", { requestId }];
    const postPaint = [["speech_available"], ["popup_setup_hint"]];
    expect(invoke.mock.calls).toEqual([
      ["popup_app_active"], ["popup_inbox_init"],
      ["popup_inbox_rows", { rows: [["n1", "n2", "q"]] }],
      init("n1"), init("n2"), init("q"),
      ...postPaint, ...postPaint, ...postPaint,
      cancelRead("n1", 1), cancelRead("n2", 1), cancelRead("q", 1),
      ["popup_update_state"], ["popup_update_state"], ["popup_update_state"],
      claim("n1"), claim("n2"), claim("q"),
      todos, todos, todos,
      resolved("n1"), resolved("n2"), resolved("q"),
      activate("n1"), activate("n2"), activate("q", ["n1", "n2", "q"]),
      cancelRead("n1", 2), cancelRead("n2", 2), cancelRead("q", 2),
      ["popup_set_session_title", { title: null }],
      ...layout(true, false), showWindow("q"),
      showWindow("n1"), showWindow("n2"),
      // The marks of the sessions, this Mac's and the copy of the other Macs', are read once the page is up (docs/specs/session-marks.md).
      ["session_marks_load"], ["session_marks_remote_load"],
    ]);
    expect(rig.windowFocus).toHaveBeenCalledTimes(1);
  });

  it("declares only the new note representative and retains the page field on a singleton", async () => {
    await mountInbox(note("n1", 1), note("n2", 2), note("n3", 3));
    invoke.mockClear();
    await end("n1");
    expect(activations()).toEqual([activate("n2", ["n2", "n3"])]);
    invoke.mockClear();
    await end("n2");
    expect(activations()).toEqual([activate("n3", ["n3"])]);
  });

  it("leaves the host declaration alone when a non-representative note leaves", async () => {
    await mountInbox(note("n1", 1), note("n2", 2), note("n3", 3));
    invoke.mockClear();
    await end("n2");
    expect(activations()).toEqual([]);
  });

  it("activates the other notes before declaring the enlarged page", async () => {
    await mountInbox(note("n1", 1), note("n2", 2));
    invoke.mockClear();
    await arrive(note("n3", 3));
    expect(activations()).toEqual([activate("n2"), activate("n3"), activate("n1", ["n1", "n2", "n3"])]);
  });

  it("finishes a legacy declaration before handling a representative's concurrent terminal event", async () => {
    await mountInbox(note("n1", 1), note("n2", 2));
    const original = invoke.getMockImplementation()!;
    let release!: () => void;
    const gate = new Promise<void>(resolve => { release = resolve; });
    invoke.mockImplementation(async (command, args) => {
      if (command === "popup_inbox_activate" && args.requestId === "n2" && !args.page) await gate;
      return original(command, args);
    });
    invoke.mockClear();
    await arrive(note("n3", 3));
    expect(activations()).toEqual([activate("n2")]);
    await end("n1");
    release();
    await flushPromises();
    expect(activations()).toEqual([
      activate("n2"), activate("n3"), activate("n1", ["n1", "n2", "n3"]), activate("n2", ["n2", "n3"]),
    ]);
  });

  it("hands the page to an older arrival only once its surface is ready", async () => {
    await mountInbox(note("n2", 2), note("n3", 3));
    let ready!: () => void;
    rig.initGate.set("n1", new Promise<void>(resolve => { ready = resolve; }));
    invoke.mockClear();
    await arrive(note("n1", 1));
    expect(rig.inbox.get('.inbox-request:not([inert="true"])').attributes("data-inbox-request")).toBe("n2");
    expect(activations()).toEqual([activate("n1"), activate("n3"), activate("n2", ["n1", "n2", "n3"])]);
    invoke.mockClear();
    ready();
    await flushPromises();
    expect(rig.inbox.get('.inbox-request:not([inert="true"])').attributes("data-inbox-request")).toBe("n1");
    expect(activations()).toEqual([activate("n1", ["n1", "n2", "n3"])]);
  });

  it.each(["arrival", "reconcile"])("claims the older representative and commits its replacement layout after a superseded %s", async transaction => {
    await mountInbox(note("n2", 2), note("n3", 3));
    let ready!: () => void, release!: () => void;
    rig.initGate.set("n1", new Promise<void>(resolve => { ready = resolve; }));
    const gate = new Promise<void>(resolve => { release = resolve; });
    const original = invoke.getMockImplementation()!;
    let hold = transaction === "arrival";
    invoke.mockImplementation(async (command, ...args) => {
      if (hold && command === "popup_inbox_layout") await gate;
      return original(command, ...args);
    });
    invoke.mockClear();
    await arrive(note("n1", 1));
    expect(activations()).toEqual([activate("n1"), activate("n3"), activate("n2", ["n1", "n2", "n3"])]);
    if (transaction === "reconcile") {
      hold = true;
      invoke.mockClear();
      rig.events.get("popup-inbox-reconcile")!({ payload: undefined });
      await flushPromises();
    }
    expect(invoke.mock.calls).toContainEqual(layout(true, false)[0]);
    ready();
    await flushPromises();
    expect(rig.inbox.get('.inbox-request:not([inert="true"])').attributes("data-inbox-request")).toBe("n1");
    expect(invoke.mock.calls).not.toContainEqual(showWindow("n1"));
    invoke.mockClear();
    release();
    await flushPromises();
    const relevant = ["popup_inbox_activate", "popup_inbox_layout", "popup_inbox_commit", "popup_inbox_finish", "popup_show_window"];
    expect(invoke.mock.calls.filter(([command]) => relevant.includes(command))).toEqual([
      ["popup_inbox_finish", { revision: 1, arrival: false }],
      activate("n1", ["n1", "n2", "n3"]), ...layout(true, false), showWindow("n1"),
    ]);
    expect(rig.inbox.find(".inbox-error").exists()).toBe(false);
  });

  it("accepts a drop through the newer note when the older representative's last reply mode is off", async () => {
    const idle = note("n1", 1);
    if (idle.interaction.type !== "ask") throw new Error("Expected a note");
    idle.interaction.request.replyMode = "off";
    // The next show has the now-working session's mode. The inbox learns reply modes per request.
    await mountInbox(idle);
    await arrive(note("n2", 2));
    const page = rig.pane("n1");
    expect(page.get('[data-note-reply="n1"] button').attributes("disabled")).toBeDefined();
    await rig.openReply("n2");
    const editor = page.get<HTMLTextAreaElement>('[data-note-reply="n2"] textarea');
    expect(editor.element.disabled).toBe(false);
    editor.element.blur();
    const previous = Object.getOwnPropertyDescriptor(document, "elementFromPoint");
    const row = rig.row("n1");
    let target = row.element;
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: () => target });
    const before = activations();
    try {
      const raf = window.requestAnimationFrame;
      window.requestAnimationFrame = () => 1;
      try {
        rig.dragEvent({ type: "enter", paths: ["/tmp/report.pdf"], position: { x: 120, y: 90 } });
        await flushPromises();
      } finally { window.requestAnimationFrame = raf; }
      const rowAim = row.classes();
      target = page.get(".content").element;
      rig.drop(["/tmp/report.pdf"]);
      await flushPromises();
      expect(invoke.mock.calls.filter(([command]) => command === "popup_drop_log").map(([, { entry }]) => entry).slice(-1))
        .toEqual([expect.objectContaining({ action: "drop", requestId: "n2", target: "body", outcome: "added" })]);
      expect(page.get('[data-note-reply="n2"] .rf-name').text()).toBe("report.pdf");
      expect(rowAim).toContain("can-drop");
      expect(rowAim).toContain("drop-target");
      expect(activations()).toEqual(before);
    } finally {
      if (previous) Object.defineProperty(document, "elementFromPoint", previous);
      else Reflect.deleteProperty(document, "elementFromPoint");
    }
  });

  it("keeps the current pure-note sidebar row's existing attachment-chip focus route", async () => {
    const older = note("n1", 1);
    if (older.interaction.type !== "ask") throw new Error("Expected a note");
    older.interaction.request.message.files = [{ path: "/tmp/note.pdf", name: "note.pdf", size: 12, isImage: false }];
    await mountInbox(older, note("n2", 2));
    const chip = rig.pane("n1").get<HTMLElement>('[data-note-member="n1"] .attachment');
    chip.element.focus();
    expect(document.activeElement).toBe(chip.element);
    const previous = Object.getOwnPropertyDescriptor(document, "elementFromPoint");
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: () => rig.row("n1").element });
    try {
      rig.drop(["/tmp/report.pdf"]);
      await flushPromises();
      expect(rig.pane("n1").get('[data-note-reply="n1"] .rf-name').text()).toBe("report.pdf");
      expect(rig.pane("n1").find('[data-note-reply="n2"] .reply-file').exists()).toBe(false);
    } finally {
      if (previous) Object.defineProperty(document, "elementFromPoint", previous);
      else Reflect.deleteProperty(document, "elementFromPoint");
    }
  });

  it("keeps the pure-note page's drop frame when the newest note is the destination", async () => {
    await mountInbox(note("n1", 1), note("n2", 2));
    const page = rig.pane("n1");
    expect(page.get('[data-note-reply="n2"]').attributes("data-reply-state")).toBe("quiet");
    const previous = Object.getOwnPropertyDescriptor(document, "elementFromPoint");
    const raf = window.requestAnimationFrame;
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: () => page.get(".content").element });
    window.requestAnimationFrame = () => 1;
    try {
      rig.dragEvent({ type: "enter", paths: ["/tmp/report.pdf"], position: { x: 300, y: 300 } });
      await flushPromises();
      expect(page.get(".drop-hint").text()).toBe("Release to add to this request");
      expect(page.find("[data-drop-label]").exists()).toBe(false);
    } finally {
      window.requestAnimationFrame = raf;
      if (previous) Object.defineProperty(document, "elementFromPoint", previous);
      else Reflect.deleteProperty(document, "elementFromPoint");
    }
  });
});
