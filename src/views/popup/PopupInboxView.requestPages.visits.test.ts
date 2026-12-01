import { describe, expect, it, vi } from "vitest";
import type { PopupInboxRequest } from "../../lib/types";
import { note, question } from "./pageProjection.testkit";
import { useRequestPageInbox } from "./requestPageInbox.testkit";
import PopupRegions from "./PopupRegions.vue";

vi.mock("./requestPagesEnabled", () => ({ REQUEST_PAGES_ENABLED: true }));

function ask(id: string, sequence: number, patch?: Partial<PopupInboxRequest>) {
  const request = question(id, sequence, patch);
  if (request.interaction.type !== "ask") throw new Error("Expected a question");
  request.interaction.request.selectOnly = false;
  return request;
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

  function expectDeclarations(...calls: [string, string[]?][]) {
    const ledger = invoke.mock.calls.filter(([command]) => command === activation)
      .map(([command, args], index) => ({ number: index + 1, id: args.requestId, command, args }));
    expect(ledger).toEqual(calls.map(([id, page], index) => ({
      number: index + 1, id, command: activation, args: page ? { requestId: id, page } : { requestId: id },
    })));
    invoke.mockClear();
  }

  async function type(representative: string, message: string, member?: string) {
    const target = member === undefined ? pane(representative) : pane(representative).get(`[data-note-reply="${member}"]`);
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

  it("a note joins an already open question", async () => {
    await mountInbox(ask("q1", 1));
    const existing = frame("q1");
    const typing = await type("q1", "answer in progress");
    invoke.mockClear();
    await arrive(note("n1", 2));
    expectDeclarations(["n1"], ["q1", ["n1", "q1"]]);
    expectFrame("q1", existing);
    expectEditing("q1", typing);
    expect(scroller("q1").firstElementChild?.getAttribute("data-note-member")).toBe("n1");
  });

  it.each([
    { position: "first", existing: [], arrival: note("n1", 2), rejected: "n1", attempted: [["n1"]], surviving: [["q1"]] },
    { position: "middle", existing: [note("n1", 2), note("n2", 3)], arrival: note("n3", 4), rejected: "n2",
      attempted: [["n1"], ["n2"]], surviving: [["n1"], ["n3"], ["q1", ["n1", "n3", "q1"]]] },
  ] satisfies { position: string; existing: PopupInboxRequest[]; arrival: PopupInboxRequest; rejected: string;
    attempted: [string, string[]?][]; surviving: [string, string[]?][] }[])
    ("waits for the terminal event when the $position note activation reports no longer pending",
      async ({ existing, arrival, rejected, attempted, surviving }) => {
        await mountInbox(ask("q1", 1), ...existing);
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

  it.each(["switch", "q1", "q2"])("a second question holds only the visible composition until %s", async release => {
    await mountInbox(note("n1", 1));
    await arrive(ask("q1", 2));
    const existing = frame("q1");
    invoke.mockClear();
    await arrive(ask("q2", 3));
    await arrive(note("n3", 4));
    expectDeclarations();
    expectFrame("q1", existing);
    expect(requestRows()).toEqual(["q1", "q2", "n3"]);
    expect(Array.from(scroller("q1").querySelectorAll(".ng-head")).map(card => card.getAttribute("data-note-member"))).toEqual(["n1"]);

    if (release === "switch") {
      await select("q2");
      expectDeclarations(["q2"]);
      expect(requestRows()).toEqual(["n1", "q1", "q2"]);
      expect(row("q2").attributes("aria-current")).toBe("true");
    } else {
      const survivor = release === "q1" ? "q2" : "q1";
      await end(release);
      expectDeclarations(["n1"], ["n3"], [survivor, ["n1", "n3", survivor]]);
      expectFrame(survivor, existing);
      expect(requestRows()).toEqual([survivor]);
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
