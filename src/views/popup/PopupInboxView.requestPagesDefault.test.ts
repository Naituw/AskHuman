import { flushPromises } from "@vue/test-utils";
import { describe, expect, it } from "vitest";
import { note, question } from "./pageProjection.testkit";
import { useRequestPageInbox } from "./requestPageInbox.testkit";
import { REQUEST_PAGES_ENABLED } from "./requestPagesEnabled";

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

  it("restores a cold snapshot before explicitly reopening the focused request", async () => {
    expect(REQUEST_PAGES_ENABLED).toBe(false);
    rig.initialFocus("n1");
    await mountInbox(note("n1", 1), note("n2", 2), question("q", 3));
    expect(rig.inbox.findAll(".inbox-row").map(row => row.attributes("data-inbox-row"))).toEqual(["n1", "q"]);
    expect(rig.inbox.get('[data-inbox-row="n1"]').attributes("aria-current")).toBe("true");
    expect(invoke.mock.calls).toEqual([
      ["popup_app_active"], ["popup_inbox_init"], activate("n1"), layout(false, false)[0],
      ["popup_init", { requestId: "n1" }],
      ["popup_preview_cancel_read", { generation: 1, requestId: "n1" }],
      ["popup_set_session_title", { title: null }], layout(false, false)[1],
      ["popup_draft_claim", { requestId: "n1" }], ["todos_list", { project: "/work/app" }], layout(false, false)[2],
      showWindow("n1"), ...layout(false, true), ["speech_available"], ["popup_update_state"],
      activate("n2"), activate("n1", ["n1", "n2"]),
      ["popup_init", { requestId: "n2" }], showWindow("n2"), layout(true, true)[0],
      ["popup_agent_resolved", { requestId: "n1" }],
      ["popup_preview_cancel_read", { generation: 1, requestId: "n2" }], ["popup_setup_hint"],
      ["popup_draft_claim", { requestId: "n2" }], ["todos_list", { project: "/work/app" }], ...layout(true, true).slice(1),
      showWindow("q"), layout(true, true)[0], ["speech_available"], ["popup_update_state"], ...layout(true, true).slice(1),
      ["popup_agent_resolved", { requestId: "n2" }], ["popup_setup_hint"],
      activate("n2"), activate("n1", ["n1", "n2"]), ...layout(true, false), showWindow("n1"), showWindow("n1"),
    ]);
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
});
