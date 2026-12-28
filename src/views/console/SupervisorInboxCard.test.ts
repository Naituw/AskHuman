import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import zh from "../../i18n/zh";
import type { AgentCloseCapability, AgentRecord, SupervisorInboxItem } from "../../lib/types";
import AgentsView from "../AgentsView.vue";
import AdoptModal from "./AdoptModal.vue";
import SupervisorInboxCard from "./SupervisorInboxCard.vue";

const { invoke, events } = vi.hoisted(() => ({
  invoke: vi.fn(),
  events: new Map<string, (event: { payload: unknown }) => void>(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke, Channel: class {} }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, handler: (event: { payload: unknown }) => void) => {
    events.set(name, handler);
    return () => events.delete(name);
  },
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));
vi.mock("../../lib/desktopV7", async importOriginal => ({
  ...await importOriginal<typeof import("../../lib/desktopV7")>(),
  connectDesktopV7: async () => null,
}));

const agent = (sessionId: string, extra: Partial<AgentRecord> = {}): AgentRecord => ({
  sessionId, title: sessionId, kind: "claude", startedAt: 1, lastActivity: 2, state: "idle", ...extra,
});
const lead = agent("lead", { title: "Team lead", kind: "codex" });
const child = agent("child", {
  supervisorSessionId: "lead", waitingSupervisor: true, waitingSupervisorRequestId: "req1",
  waitingSupervisorPreview: "Ready for review",
});
const item: SupervisorInboxItem = {
  requestId: "req1", childKind: child.kind, childSessionId: "child", childTitle: "Worker",
  kind: "ask", single: true, selectOnly: false, message: "Review changes", files: [], createdAt: 1,
  questions: [{ index: 1, question: "Ship?", options: [
    { label: "Yes", recommended: true }, { label: "No", recommended: false },
  ] }],
};
const symbols = /[\p{Extended_Pictographic}\u2600-\u27bf]/u;
const global = () => ({
  plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })],
  stubs: { teleport: true },
});
let w: VueWrapper;
beforeEach(() => {
  localStorage.clear();
  HTMLDialogElement.prototype.showModal = function () { this.open = true; };
  invoke.mockReset().mockImplementation(async (cmd: string) => {
    if (cmd === "agents_init") return { theme: "light", lang: "en", newTaskSupported: true, agentCollaborationEnabled: true };
    if (cmd === "away_cached") return { global: null, sessions: [], escalatedWaiting: 0 };
    if (cmd === "interject_peek") return { text: "", entries: 0, attachments: [] };
    if (cmd === "collab_read_supervisor_inbox") return [item];
    if (cmd === "new_task_projects" || cmd === "todos_projects") return [];
    return null;
  });
});
afterEach(() => {
  w.unmount();
  events.clear();
});
async function send(name: string, payload: unknown) {
  events.get(name)!({ payload });
  await flushPromises();
}
async function open(first: AgentRecord, ...rest: AgentRecord[]) {
  w = mount(AgentsView, { attachTo: document.body, global: global() });
  await flushPromises();
  await send("agents-goto", { session: first.sessionId, targetHost: first.hostId });
  await send("agents-updated", [first, ...rest]);
}

describe("SupervisorInboxCard", () => {
  it("shows numbered questions, recommendation, round zero and both actions", async () => {
    w = mount(SupervisorInboxCard, { global: global(), props: { items: [
      item, { ...item, requestId: "req2", kind: "whatsNext", reworkRound: 0, questions: [] },
    ] } });
    expect(w.find("svg").exists()).toBe(true);
    expect(w.get("code").text()).toBe("req1");
    for (const text of ["Worker", "Claude", "ask", "Review changes", "1. Ship?", "2. No", "whatsNext", "round 0"])
      expect(w.text()).toContain(text);
    expect(w.text()).not.toContain("round 0/");
    expect(w.get(".recommended").text()).toContain("1. Yes");
    expect(w.text()).not.toMatch(symbols);
    for (const messages of [en, zh]) expect(JSON.stringify(messages.console.supervision)).not.toMatch(symbols);
    await w.get("button").trigger("click");
    await w.findAll("button")[3].trigger("click");
    expect(w.emitted("selectChild")).toEqual([["claude", "child"]]);
    expect(w.emitted("overrideRequest")).toEqual([["req2"]]);
    await w.setProps({ items: [] });
    expect(w.find("section").exists()).toBe(false);
  });
});

describe("AdoptModal", () => {
  it("excludes self, descendants, silent, ended and remote sessions but allows detached descendants", async () => {
    const detached = agent("detached", { parentSessionId: "lead" });
    w = mount(AdoptModal, { global: global(), props: { target: lead, candidates: [
      lead, child, agent("nested", { supervisorSessionId: "child" }), agent("old", { state: "ended" }),
      agent("remote", { hostId: "other" }), agent("quiet", { silent: true }), detached,
    ] } });
    expect(w.findAll(".choices button")).toHaveLength(1);
    expect(w.text()).not.toMatch(symbols);
    await w.get(".choices button").trigger("click");
    expect(w.emitted("choose")).toEqual([[detached]]);
    await w.get("dialog").trigger("cancel");
    await w.get("dialog").trigger("click");
    expect(w.emitted("close")).toHaveLength(2);
  });
});

describe("AgentsView supervision", () => {
  it("keeps the indigo supervisor banner separate from human waiting and allows direct answers", async () => {
    await open(child, lead);
    const banner = w.get(".supervisor-wait");
    expect(banner.text()).toContain("Team lead");
    expect(banner.text()).toContain("Ready for review");
    expect(banner.text()).not.toMatch(symbols);
    expect(w.find(".ws-wait").exists()).toBe(false);
    await banner.get("button").trigger("click");
    expect(invoke).toHaveBeenCalledWith("collab_promote_supervised_request", { requestId: "req1" });
    await send("agents-updated", [{ ...child, waitingRequestId: "human" }, lead]);
    expect(w.find(".supervisor-wait").exists()).toBe(false);
    expect(w.find(".ws-wait").exists()).toBe(true);
  });

  it.each([".collab-strip .detach", ".supervisor-wait button:last-child"])("detaches via %s and reports failure", async selector => {
    await open(child, lead);
    invoke.mockRejectedValueOnce("Detach failed");
    await w.get(selector).trigger("click");
    await flushPromises();
    expect(invoke).toHaveBeenCalledWith("collab_detach_session", { agent: "claude", sessionId: "child" });
    expect(w.get('[role="alert"]').text()).toContain("Detach failed");
  });

  it("links a silent child to its parent without adoption or detach actions and counts active children", async () => {
    const silent = agent("quiet", { silent: true, parentSessionId: "lead", supervisorSessionId: null, state: "working" });
    await open(silent, lead, child, { ...silent, sessionId: "old", state: "ended" });
    const buttons = w.findAll(".collab-strip button");
    expect(buttons).toHaveLength(1);
    expect(buttons[0].text()).toContain("Team lead");
    await w.get('[data-testid="console-more"]').trigger("click");
    expect(w.find(".adopt").exists()).toBe(false);
    await buttons[0].trigger("click");
    await flushPromises();
    expect(w.get(".collab-strip").text()).toContain("2 children");
  });

  it("reveals the parent of an ended child in a collapsed project", async () => {
    localStorage.setItem("askhuman.console.collapsed", JSON.stringify(["/work/one"]));
    await open(agent("child", {
      cwd: "/work/two", parentSessionId: "lead", spawnedByCollab: true, state: "ended",
    }), { ...lead, cwd: "/work/one" });
    expect(w.findAll(".group")).toHaveLength(1);
    expect(w.findAll(".sess").map(row => row.attributes("data-session-key"))).toEqual(["lead", "child"]);
    await w.get(".proj-toggle").trigger("click");
    expect(w.find('[data-session-key="lead"]').exists()).toBe(false);
    const link = w.get(".collab-strip button");
    expect(link.text()).toBe("Parent: Team lead");
    await link.trigger("click");
    await flushPromises();
    expect(w.get(".ws-head-title").text()).toBe("Team lead");
    expect(w.get(".sess.selected").attributes("data-session-key")).toBe("lead");
  });

  it("opens adoption through More without adding a strip to a standalone session", async () => {
    await open(agent("target"), lead);
    expect(w.find(".collab-strip").exists()).toBe(false);
    await w.get('[data-testid="console-more"]').trigger("click");
    await w.get(".adopt").trigger("click");
    await w.get("dialog .choices button").trigger("click");
    expect(invoke).toHaveBeenCalledWith("collab_adopt_session", {
      targetAgent: "claude", targetSessionId: "target", supervisorAgent: "codex", supervisorSessionId: "lead",
    });
    expect(w.find("dialog").exists()).toBe(false);
  });

  it("hides adoption entries when Agent collaboration is disabled and updates live", async () => {
    await open(agent("target"), lead);
    await send("agent-collaboration-updated", { enabled: false });
    await w.get('[data-testid="console-more"]').trigger("click");
    expect(w.find(".adopt").exists()).toBe(false);
    await send("agent-collaboration-updated", { enabled: true });
    expect(w.find(".adopt").exists()).toBe(true);
  });

  it("loads by count, refreshes after override, and jumps to the child", async () => {
    const pending = { ...lead, pendingInboxCount: 1 };
    await open(lead, child);
    const reads = () => invoke.mock.calls.filter(([cmd]) => cmd === "collab_read_supervisor_inbox");
    expect(reads()).toHaveLength(0);
    await send("agents-updated", [pending, child]);
    expect(reads()).toEqual([["collab_read_supervisor_inbox", { agent: "codex", sessionId: "lead" }]]);
    await send("agents-updated", [{ ...pending, lastActivity: 9 }, child]);
    expect(reads()).toHaveLength(1);
    await w.get(".supervisor-inbox button:last-child").trigger("click");
    await flushPromises();
    expect(invoke).toHaveBeenCalledWith("collab_promote_supervised_request", { requestId: "req1" });
    expect(reads()).toHaveLength(2);
    await w.get(".supervisor-inbox button").trigger("click");
    expect(w.find(".supervisor-inbox").exists()).toBe(false);
    expect(w.find(".supervisor-wait").exists()).toBe(true);
  });

  it("allows adoption from the existing strip only while active", async () => {
    const detached = agent("detached", { parentSessionId: "lead" });
    await open(detached, lead);
    await w.get(".collab-strip button:last-child").trigger("click");
    expect(w.find("dialog").exists()).toBe(true);
    await send("agents-updated", [{ ...detached, state: "ended" }, lead]);
    expect(w.find("dialog").exists()).toBe(false);
    expect(w.findAll(".collab-strip button")).toHaveLength(1);
  });

  it("ignores a late inbox response after the pending count clears", async () => {
    await open(lead);
    let resolve!: (items: SupervisorInboxItem[]) => void;
    const pending = new Promise<SupervisorInboxItem[]>(done => { resolve = done; });
    invoke.mockImplementation(async (cmd: string) => cmd === "collab_read_supervisor_inbox" ? pending : null);
    await send("agents-updated", [{ ...lead, pendingInboxCount: 1 }]);
    expect(invoke).toHaveBeenCalledWith("collab_read_supervisor_inbox", { agent: "codex", sessionId: "lead" });
    await send("agents-updated", [lead]);
    resolve([item]);
    await flushPromises();
    expect(w.find(".supervisor-inbox").exists()).toBe(false);
  });

  it("hides supervision actions and inbox reads for remote sessions", async () => {
    await open({ ...child, hostId: "remote", pendingInboxCount: 1 });
    expect(w.find(".collab-strip").exists()).toBe(true);
    expect(w.find(".detach, .supervisor-wait, .supervisor-inbox").exists()).toBe(false);
    expect(invoke.mock.calls.some(([cmd]) => cmd.startsWith("collab_"))).toBe(false);
  });
});

describe("AgentsView close session", () => {
  const button = '[data-testid="console-close-session"]';
  const capability: AgentCloseCapability = {
    supported: true, closing: false, needsConfirmation: false, closesPane: false, processGen: 17,
  };

  it("offers close on a standalone terminal even with collaboration off and sends the captured generation directly", async () => {
    const local = agent("terminal", { closeCapability: capability });
    await open(local);
    await send("agent-collaboration-updated", { enabled: false });
    expect(w.find(".collab-strip").exists()).toBe(false);
    expect(w.get(button).attributes("aria-label")).toBe("Close session");
    expect(w.get(button).find("svg").exists()).toBe(true);
    let finish!: () => void;
    invoke.mockReturnValueOnce(new Promise(resolve => { finish = () => resolve({ ok: true }); }));
    await w.get(button).trigger("click");
    expect(w.find("dialog").exists()).toBe(false);
    expect(invoke).toHaveBeenCalledWith("collab_close_session", {
      agent: "claude", sessionId: "terminal", force: false, expectedProcessGen: 17,
    });
    expect(w.get<HTMLButtonElement>(button).element.disabled).toBe(true);
    finish();
    await flushPromises();
    expect(w.get<HTMLButtonElement>(button).element.disabled).toBe(false);
    await send("agents-updated", [{ ...local, closeCapability: { ...capability, closing: true } }]);
    expect(w.get<HTMLButtonElement>(button).element.disabled).toBe(true);
    expect(w.get(button).attributes("aria-label")).toBe("Closing…");
  });

  it.each([
    agent("remote", { hostId: "other", closeCapability: capability }),
    agent("ended", { state: "ended", closeCapability: capability }),
    agent("unsupported", { closeCapability: { ...capability, supported: false } }),
    agent("legacy"),
  ])("hides close for $sessionId", async record => {
    await open(record);
    expect(w.find(button).exists()).toBe(false);
  });

  it("confirms the original session and process even after a new snapshot and selection change", async () => {
    const original = agent("first", {
      title: "Build app", state: "working",
      closeCapability: { ...capability, needsConfirmation: true, confirmReason: "working", closesPane: true },
    });
    const other = { ...lead, closeCapability: { ...capability, processGen: 31 } };
    await open(original, other);
    await w.get(button).trigger("click");
    expect(invoke).not.toHaveBeenCalledWith("collab_close_session", expect.anything());
    await send("agents-updated", [{ ...original, closeCapability: { ...capability, processGen: 18 } }, other]);
    await send("agents-goto", { session: other.sessionId });
    expect(w.get(".ws-head-title").text()).toBe("Team lead");
    const dialog = w.get("dialog[open]");
    expect(dialog.text()).toContain("Build app");
    expect(dialog.text()).toContain(en.console.supervision.closeConfirmWorkingPane);
    invoke.mockResolvedValueOnce({ ok: false, code: "sessionChanged" });
    await dialog.get('[data-testid="console-close-confirm"]').trigger("click");
    await flushPromises();
    expect(invoke).toHaveBeenCalledWith("collab_close_session", {
      agent: "claude", sessionId: "first", force: true, expectedProcessGen: 17,
    });
    expect(w.find("dialog").exists()).toBe(false);
    expect(w.get('[role="alert"]').text()).toContain("Build app");
    expect(w.get('[role="alert"]').text()).toContain(en.console.supervision.closeErrorChanged);
  });

  it.each([
    ["humanOwned", en.console.supervision.closeConfirmHumanOwned],
    ["working", en.console.supervision.closeConfirmWorking],
  ] as const)("explains %s closure and permits cancellation", async (confirmReason, message) => {
    await open(agent("terminal", { closeCapability: { ...capability, needsConfirmation: true, confirmReason } }));
    await w.get(button).trigger("click");
    expect(w.get("dialog").text()).toContain(message);
    await w.get("dialog button").trigger("click");
    expect(w.find("dialog").exists()).toBe(false);
    expect(invoke).not.toHaveBeenCalledWith("collab_close_session", expect.anything());
  });

  it.each([
    { partial: true },
    { processClosed: true, paneClosed: false },
  ])("warns when pane closure is incomplete (%o)", async receipt => {
    await open(agent("terminal", { closeCapability: { ...capability, closesPane: true } }));
    invoke.mockResolvedValueOnce({ ok: true, ...receipt });
    await w.get(button).trigger("click");
    await flushPromises();
    expect(w.get('[role="alert"]').text()).toContain(en.console.supervision.closePartial);
  });

  it("allows process-only closure without a pane warning", async () => {
    await open(agent("terminal", { closeCapability: capability }));
    invoke.mockResolvedValueOnce({ ok: true, processClosed: true, paneClosed: false });
    await w.get(button).trigger("click");
    await flushPromises();
    expect(w.find('[role="alert"]').exists()).toBe(false);
  });

  it.each([
    ["sessionChanged", en.console.supervision.closeErrorChanged],
    ["deliveryInProgress", en.console.supervision.closeErrorDelivery],
    ["sharedHostProtected", en.console.supervision.closeErrorSharedHost],
    ["unsupportedByDaemon", en.console.supervision.closeErrorUnsupported],
    ["other", "Failed to close session: Terminal unavailable"],
  ])("surfaces a %s receipt as an alert", async (code, message) => {
    await open(agent("terminal", { closeCapability: capability }));
    invoke.mockResolvedValueOnce({ ok: false, code, reason: "Terminal unavailable" });
    await w.get(button).trigger("click");
    await flushPromises();
    expect(w.get('[role="alert"]').text()).toBe(message);
    expect(w.get<HTMLButtonElement>(button).element.disabled).toBe(false);
  });

  it("reports IPC failures and clears the alert on a successful retry", async () => {
    await open(agent("terminal", { closeCapability: capability }));
    invoke.mockRejectedValueOnce("Daemon unavailable");
    await w.get(button).trigger("click");
    await flushPromises();
    expect(w.get('[role="alert"]').text()).toBe("Failed to close session: Daemon unavailable");
    invoke.mockResolvedValueOnce({ ok: true });
    await w.get(button).trigger("click");
    await flushPromises();
    expect(w.find('[role="alert"]').exists()).toBe(false);
  });
});
