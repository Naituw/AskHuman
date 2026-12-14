import { flushPromises } from "@vue/test-utils";
import { describe, expect, it } from "vitest";
import { isMac } from "../../lib/platform";
import { useRequestPageInbox } from "./requestPageInbox.testkit";
import { askToSend, holdSubmissions, noteToSend } from "./requestPageSend.testkit";

describe("legacy note batch on the default module", () => {
  const rig = useRequestPageInbox(true);

  it("removes only the sent notes if the reader has switched to B", async () => {
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), noteToSend("n2", 2), askToSend("b", 3, { agentSessionId: "other" }));
    await rig.pane("n1").get(".note-send").trigger("click");
    await host.settle("n1");
    await host.terminal("n1", "popup", "sent");
    expect(host.ids()).toEqual(["n1", "n2"]);
    await rig.select("b");
    const pane = rig.pane("b").element;
    const field = rig.pane("b").get<HTMLTextAreaElement>("textarea");
    field.element.focus();
    await field.setValue("still pending");
    rig.invoke.mockClear();

    await host.settle("n2");
    await host.terminal("n2", "popup", "sent");
    expect(rig.inbox.findAll(".inbox-row").map(row => row.attributes("data-inbox-row"))).toEqual(["b"]);
    expect(rig.pane("b").element).toBe(pane);
    expect(rig.pane("b").get("textarea").element).toBe(field.element);
    expect(field.element.value).toBe("still pending");
    expect(document.activeElement).toBe(field.element);
    expect(rig.invoke.mock.calls).toEqual([["popup_inbox_rows", { rows: [] }]]);
  });

  it("keeps an arriving third note out of the legacy batch and advances to the existing successor", async () => {
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), noteToSend("n2", 2), askToSend("b", 4, { agentSessionId: "other" }));
    await rig.pane("n1").get(".note-send").trigger("click");
    await host.settle("n1");
    await host.terminal("n1", "popup", "sent");
    await rig.arrive(noteToSend("n3", 3));
    expect(rig.pane("n1").findAll(".ng-head").map(card => card.attributes("data-note-member"))).toEqual(["n1", "n2", "n3"]);
    expect(rig.pane("n1").findAll(".ng-head[data-sent]").map(card => card.attributes("data-note-member"))).toEqual(["n1", "n2"]);
    rig.invoke.mockClear();

    await host.settle("n2");
    await host.terminal("n2", "popup", "sent");
    expect(host.ids()).toEqual(["n1", "n2"]);
    expect(rig.inbox.findAll(".inbox-row").map(row => row.attributes("data-inbox-row"))).toEqual(["n3", "b"]);
    expect(rig.row("b").attributes("aria-current")).toBe("true");
    expect(rig.invoke.mock.calls.filter(([command]) => command === "popup_inbox_activate")).toEqual([
      ["popup_inbox_activate", { requestId: "b" }],
    ]);
  });

  it("keeps sending a legacy page when the open reply holds only a file", async () => {
    const host = holdSubmissions(rig);
    await rig.mountInbox(noteToSend("n1", 1), noteToSend("n2", 2));
    const reply = rig.pane("n1").get('[data-note-reply="n2"]');
    await rig.openReply("n2");
    const field = reply.get<HTMLTextAreaElement>("textarea").element;
    field.focus();
    const atPoint = Object.getOwnPropertyDescriptor(document, "elementFromPoint");
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: () => field });
    try {
      rig.drop(["/tmp/only.txt"]);
      await flushPromises();
    } finally {
      if (atPoint) Object.defineProperty(document, "elementFromPoint", atPoint);
      else Reflect.deleteProperty(document, "elementFromPoint");
    }
    expect(reply.find(".reply-file").exists()).toBe(true);
    expect(field.value).toBe("");
    expect(document.activeElement).toBe(field);
    field.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", [isMac ? "metaKey" : "ctrlKey"]: true,
      bubbles: true, cancelable: true }));
    await flushPromises();
    expect(host.ids()).toEqual(["n1"]);
    await host.settle("n1");
    expect(host.calls).toStrictEqual([
      { serial: 1, command: "submit_popup", args: { requestId: "n1", submission: {
        answers: [{ selectedOptions: ["Received"], userInput: "", images: [], files: [] }],
      } } },
      { serial: 2, command: "submit_popup", args: { requestId: "n2", submission: {
        answers: [{ selectedOptions: [], userInput: "", images: [], files: ["/tmp/only.txt"] }], directive: undefined,
      } } },
    ]);
    await host.settle("n2");
    await host.terminal("n1", "popup", "sent");
    await host.terminal("n2", "popup", "sent");
  });
});
