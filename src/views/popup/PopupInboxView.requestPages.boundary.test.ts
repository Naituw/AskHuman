import { flushPromises } from "@vue/test-utils";
import { describe, expect, it } from "vitest";
import { isMac } from "../../lib/platform";
import { useRequestPageInbox } from "./requestPageInbox.testkit";
import { askToSend, holdSubmissions, noteToSend } from "./requestPageSend.testkit";

const answer = (userInput = "", selectedOptions: string[] = []) => ({ userInput, selectedOptions, images: [], files: [] });
const submission = (requestId: string, userInput = "", selectedOptions: string[] = []) =>
  ["submit_popup", { requestId, submission: { answers: [answer(userInput, selectedOptions)] } }];
const n1 = () => noteToSend("n1", 1), n2 = () => noteToSend("n2", 2);
const q = () => askToSend("q", 3);
const n3 = () => noteToSend("n3", 5), n4 = () => noteToSend("n4", 6);
const bystander = () => askToSend("b", 4, { agentSessionId: "other" });

describe("the desktop question boundary", () => {
  const rig = useRequestPageInbox(true);
  const { mountInbox, arrive, select, pane, row, invoke } = rig;
  const rows = () => rig.inbox.findAll(".inbox-row").map(entry => entry.attributes("data-inbox-row"));
  const cards = (id: string) => pane(id).findAll(".ng-head").map(head => head.attributes("data-note-member"));
  const shown = () => rig.inbox.get('.inbox-request[inert="false"]').attributes("data-inbox-request");
  const windowForm = () => rig.inbox.get(".inbox-root").attributes("data-view");
  const terminalInvokes = () => invoke.mock.calls.filter(([cmd]) => ["submit_popup", "cancel_popup", "popup_inbox_draft"].includes(cmd));
  const expandMini = async () => {
    await rig.inbox.get(".mini-expand").trigger("click");
    await flushPromises();
  };
  const later = async (id: string) => {
    await rig.inbox.get(`.inbox-entry:has([data-inbox-row="${id}"]) .flag-archive`).trigger("click");
    await flushPromises();
  };
  const draft = async (face: string, text: string, member?: string) => {
    const root = member ? pane(face).get(`[data-note-reply="${member}"]`) : pane(face);
    const button = root.find("[data-reply-primary]");
    if (button.exists()) await button.trigger("mousedown");
    const editor = root.get<HTMLTextAreaElement>("textarea");
    editor.element.focus();
    await editor.setValue(text);
    editor.element.setSelectionRange(1, 4, "backward");
    return editor.element;
  };
  const finish = async (requestId: string, winner: string) => {
    rig.events.get("popup-inbox-terminal")!({ payload: { requestId, winner, keepDraft: winner === "agent" } });
    await flushPromises();
  };
  const settleNote = async (host: ReturnType<typeof holdSubmissions>, id: string) => {
    await host.terminal(id, "popup", "sent");
    await host.settle(id);
  };

  it.each(["Send", "Cancel"])("scopes %s receipts, unread, Later, drafts and Find to their own rows", async action => {
    const host = holdSubmissions(rig);
    const submit = invoke.getMockImplementation()!;
    let settleCancel!: () => void;
    invoke.mockImplementation((command, ...args) => command === "cancel_popup"
      ? new Promise<void>(resolve => { settleCancel = resolve; }) : submit(command, ...args));
    await mountInbox(n1(), n2(), q(), bystander(), n3(), n4());
    await select("n3");
    const editor = await draft("n3", "late draft", "n3");
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "f", bubbles: true, cancelable: true, [isMac ? "metaKey" : "ctrlKey"]: true }));
    await flushPromises();
    const find = pane("n3").get<HTMLInputElement>(".popup-find-input");
    await find.setValue("Note");
    const lateFrame = pane("n3").element;
    await select("q");
    await arrive(noteToSend("n5", 7));
    await later("n3");
    expect(row("n3").classes()).toEqual(expect.arrayContaining(["unread", "secondary"]));
    expect(row("n3").get("em").text()).toBe("Draft");
    const field = pane("q").get<HTMLTextAreaElement>('.question-pane[data-note-member="q"] textarea');
    await field.setValue("answer to Q");
    invoke.mockClear();

    const phases: (string | null)[] = [];
    const observer = new MutationObserver(records => phases.push(...records.map(record => record.oldValue)));
    observer.observe(rig.inbox.get(".inbox-root").element, {
      attributes: true, attributeFilter: ["data-completion-phase"], attributeOldValue: true,
    });
    try {
      if (action === "Send") await pane("q").get(".footer .btn-primary").trigger("click");
      else {
        await pane("q").get("[data-page-cancel-trigger]").trigger("click");
        expect(rig.inbox.get(".page-cancel-dialog").text()).toContain("2 notes");
        await rig.inbox.get(".page-cancel-apply").trigger("click");
      }
      await flushPromises();
      const acknowledged = [submission("n1", "", ["Received"]), submission("n2", "", ["Received"])];
      const batch = [...acknowledged, action === "Send"
        ? submission("q", "answer to Q") : ["cancel_popup", { requestId: "q" }]];
      expect(terminalInvokes()).toEqual(acknowledged.slice(0, 1));
      await host.settle("n1");
      expect(terminalInvokes()).toEqual(acknowledged);
      await host.terminal("n1", "popup", "sent");
      await host.terminal("n2", "popup", "sent");
      expect(terminalInvokes()).toEqual(acknowledged);
      await host.settle("n2");
      expect(terminalInvokes()).toEqual(batch);
      if (action === "Send") await host.settle("q");
      else { settleCancel(); await flushPromises(); }
      expect(shown()).toBe("q");
      expect(phases).not.toContain("waiting");
      await host.terminal("q", "popup", action === "Send" ? "sent" : undefined);
      expect(terminalInvokes()).toEqual(batch);
      expect(phases.filter(phase => phase === "waiting")).toHaveLength(action === "Send" ? 1 : 0);
    } finally { observer.disconnect(); }

    expect(shown()).toBe("b");
    expect(rows()).toEqual(["b", "n3"]);
    expect(row("n3").classes()).toEqual(expect.arrayContaining(["unread", "secondary"]));
    expect(row("n3").get("em").text()).toBe("Draft");
    await select("n3");
    expect(pane("n3").element).toBe(lateFrame);
    expect(cards("n3")).toEqual(["n3", "n4", "n5"]);
    expect(pane("n3").get('[data-note-reply="n3"] textarea').element).toBe(editor);
    expect(editor.value).toBe("late draft");
    expect(pane("n3").get<HTMLInputElement>(".popup-find-input").element.value).toBe("Note");
    expect(pane("n3").findAll("[data-popup-find]").map(hit => hit.element.closest("[data-find-seg]")?.getAttribute("data-find-seg")))
      .toEqual(["n3:message", "n4:message", "n5:message"]);
  });

  it("sends a reply from its own late row and submits a different surviving draft with Q2", async () => {
    const host = holdSubmissions(rig);
    await mountInbox(n1(), n2(), q(), n3());
    await select("n3");
    await draft("n3", "interject from N3");
    const button = pane("n3").get(".note-send");
    expect(button.text()).toContain("Interject");
    await button.trigger("click");
    await flushPromises();
    expect(terminalInvokes()).toEqual([submission("n3", "interject from N3")]);
    await host.settle("n3");
    await host.terminal("n3", "popup", "sent");
    expect(shown()).toBe("q");
    await arrive(n4());
    await select("n4");
    const editor = await draft("n4", "retain N4 for Q2");
    const frame = pane("n4").element;
    await select("q");
    await pane("q").get<HTMLTextAreaElement>('.question-pane[data-note-member="q"] textarea').setValue("finish Q");
    await pane("q").get(".footer .btn-primary").trigger("click");
    await flushPromises();
    await settleNote(host, "n1");
    await settleNote(host, "n2");
    await host.settle("q");
    await host.terminal("q", "popup", "sent");
    expect(shown()).toBe("n4");
    expect(document.activeElement).toBe(editor);

    await arrive(askToSend("q2", 7));
    expect(pane("q2").element).toBe(frame);
    expect(document.activeElement).toBe(editor);
    expect(editor.value).toBe("retain N4 for Q2");
    expect([editor.selectionStart, editor.selectionEnd, editor.selectionDirection]).toEqual([1, 4, "backward"]);
    await pane("q2").get<HTMLTextAreaElement>('.question-pane[data-note-member="q2"] textarea').setValue("finish Q2");
    await pane("q2").get(".footer .btn-primary").trigger("click");
    await flushPromises();
    await settleNote(host, "n4");
    await host.settle("q2");
    await host.terminal("q2", "popup", "sent");
    expect(terminalInvokes()).toEqual([
      submission("n3", "interject from N3"), submission("n1", "", ["Received"]), submission("n2", "", ["Received"]),
      submission("q", "finish Q"), submission("n4", "retain N4 for Q2"), submission("q2", "finish Q2"),
    ]);
    expect(rows()).toEqual([]);
  });

  it.each([false, true])("keeps the late note through a cancellation retry and marks it seen in the foreground workspace (%s)", async persistent => {
    if (persistent) rig.workspace();
    const host = holdSubmissions(rig);
    await mountInbox(n1(), n2(), q());
    await arrive(n3());
    expect(row("n3").classes()).toContain("unread");
    const frame = pane("q").element;
    await pane("q").get("[data-page-cancel-trigger]").trigger("click");
    await flushPromises();
    await settleNote(host, "n1");
    await host.settle("n2", "unavailable");
    await host.terminal("q", "popup");
    expect(shown()).toBe("n2");
    expect(cards("n2")).toEqual(["n2", "n3"]);
    await rig.inbox.get(".page-cancel-apply").trigger("click");
    await flushPromises();
    await settleNote(host, "n2");
    expect(shown()).toBe("n3");
    expect(pane("n3").element).toBe(frame);
    expect(row("n3").classes().includes("unread")).toBe(!persistent);
    expect(terminalInvokes()).toEqual([submission("n1", "", ["Received"]), submission("n2", "", ["Received"]),
      ["cancel_popup", { requestId: "q" }], submission("n2", "", ["Received"])]);
  });

  it.for((["expanded", "collapsed"] as const).flatMap(mode => [
    { member: "q", winner: "phone", remaining: ["n1", "n2", "n3", "n4"], rep: "n1" },
    { member: "q", winner: "agent", remaining: ["n1", "n2", "n3", "n4"], rep: "n1" },
    { member: "n1", winner: "phone", remaining: ["n3", "n4"], rep: "n3" },
    { member: "n3", winner: "phone", remaining: ["n4"], rep: "n4" },
  ].map(ending => ({ mode, ...ending }))))("keeps $member ending via $winner local to its row in $mode", async ({ mode, member, winner, remaining, rep }) => {
      await mountInbox(n1(), n2(), q(), n3(), n4());
      await select("n3");
      const field = await draft("n3", "draft on N4", "n4");
      const frame = pane("n3").element;
      if (mode === "collapsed") {
        await later("q");
        await later("n3");
        expect(windowForm()).toBe("collapsed");
      }
      await finish(member, winner);
      expect(windowForm()).toBe(mode);
      expect(rows()).toEqual(member === "q" ? ["n1"] : ["q", rep]);
      if (mode === "collapsed") await expandMini();
      expect(shown()).toBe(rep);
      expect(pane(rep).element).toBe(frame);
      expect(cards(rep)).toEqual(remaining.length === 1 ? [] : remaining);
      expect(pane(rep).findAll<HTMLTextAreaElement>("textarea").find(box => box.element === field)?.element.value).toBe("draft on N4");
      expect(terminalInvokes()).toEqual(winner === "agent" ? [["popup_inbox_draft", { requestId: "q", draft: null }]] : []);
      if (member === "n1") {
        await select("q");
        expect(cards("q")).toEqual(["n2", "q"]);
      }
  });

  it("aggregates Later by all remaining members of each row", async () => {
    await mountInbox(n1(), n2(), q(), n3(), n4());
    await later("q");
    expect(shown()).toBe("n3");
    expect(row("q").classes()).toContain("secondary");
    expect(row("n3").classes()).not.toContain("secondary");
    await later("n3");
    expect(windowForm()).toBe("collapsed");
    await arrive(noteToSend("n5", 7));
    expect(shown()).toBe("n3");
    expect(row("n3").classes()).not.toContain("secondary");
    expect(row("q").classes()).toContain("secondary");
    await finish("n5", "phone");
    expect(row("n3").classes()).toContain("secondary");
    expect(row("q").classes()).toContain("secondary");
  });

  it.each([{ seq: 7, selected: "q" }, { seq: 3, selected: "n3" }])
    ("preserves the open N3 editor as a newly eligible question with sequence $seq arrives", async ({ seq, selected }) => {
      await mountInbox(n3());
      const editor = await draft("n3", "written before Q was shown");
      const frame = pane("n3").element;
      await arrive(askToSend("q", seq));
      expect(shown()).toBe(selected);
      expect(pane(selected).element).toBe(frame);
      expect(rows()).toEqual(seq === 7 ? ["q"] : ["q", "n3"]);
      expect(document.activeElement).toBe(editor);
      expect(editor.value).toBe("written before Q was shown");
      expect([editor.selectionStart, editor.selectionEnd, editor.selectionDirection]).toEqual([1, 4, "backward"]);
    });
});
