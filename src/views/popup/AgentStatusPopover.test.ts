import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { defineComponent, nextTick, ref } from "vue";
import { createI18n } from "vue-i18n";
import { afterEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import { connectDesktopV7, type ConsoleHost, type DesktopV7Client, type DesktopV7Event } from "../../lib/desktopV7";
import InboxSidebar from "./InboxSidebar.vue";
import { summarizePopupAgents } from "./agentStatusModel";
import { usePopupAgentStatus } from "./usePopupAgentStatus";

vi.mock("../../lib/desktopV7", async importOriginal => ({
  ...await importOriginal<typeof import("../../lib/desktopV7")>(), connectDesktopV7: vi.fn(),
}));

const agent = { kind: "codex", sessionId: "root", title: "Build", state: "working", startedAt: 60, lastActivity: 120 };
const local: ConsoleHost = {
  hostId: "local", hostName: "Local", online: true, brokerConnected: false, receivePaused: false, recentProjects: [],
  agents: [agent, { ...agent, sessionId: "child", title: "Review", supervisorSessionId: "root", quiescence: "waitingSupervisor" }],
};
const remote = { ...local, hostId: "peer", hostName: "Mac Studio", agents: [
  { ...agent, title: "Approve", lastActivityAt: 120, waitingRequestId: "q", waitingPreview: "Proceed?", detached: true },
] };
const summary = summarizePopupAgents([local, remote]);
let wrapper: VueWrapper;
afterEach(() => {
  wrapper.unmount();
  vi.useRealTimers();
  vi.resetAllMocks();
});

function sidebar(status = summary, extra: { newTaskSupported?: boolean } = {}) {
  wrapper = mount(InboxSidebar, {
    attachTo: document.body,
    props: {
      persistent: true, projects: [], selectedId: null, arriving: new Set<string>(), flashed: new Set<string>(),
      blocked: false, motion: null, collapsingGroup: null, agentStatus: status, agentNowMs: 300000,
      ...extra,
    },
    global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] },
  });
  return wrapper.get(".workspace-tools button");
}
const panel = () => document.querySelector<HTMLElement>(".asp-popover");
function press(key: string) {
  document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
}

describe("persistent Agent button", () => {
  it("honors hover intent across the bridge and keeps direct clicks contextual", async () => {
    vi.useFakeTimers();
    const button = sidebar();
    expect(button.get(".ws-agent-badge").text()).toBe("2");
    await button.trigger("pointerenter", { pointerType: "touch" });
    await vi.advanceTimersByTimeAsync(150);
    expect(panel()).toBeNull();
    await button.trigger("pointerenter", { pointerType: "mouse" });
    await vi.advanceTimersByTimeAsync(149);
    expect(panel()).toBeNull();
    await vi.advanceTimersByTimeAsync(1);
    expect(panel()?.parentElement).toBe(document.body);
    await button.trigger("pointerleave");
    await vi.advanceTimersByTimeAsync(199);
    panel()!.dispatchEvent(new Event("pointerenter"));
    await vi.advanceTimersByTimeAsync(201);
    expect(panel()).toBeTruthy();
    panel()!.dispatchEvent(new Event("pointerleave"));
    await vi.advanceTimersByTimeAsync(200);
    expect(panel()).toBeNull();
    await button.trigger("keydown", { key: "ArrowDown" });
    await button.trigger("click");
    expect(wrapper.emitted("tool")).toEqual([["agents"]]);
    expect(panel()).toBeNull();
    expect(wrapper.emitted("agentPopoverToggle")).toEqual([[true], [false], [true], [false]]);
  });

  it("renders supervision separately from human waits and targets the exact host", async () => {
    const button = sidebar();
    await button.trigger("keydown", { key: "ArrowUp" });
    const rows = panel()!.querySelectorAll<HTMLButtonElement>(".asp-row");
    expect(rows).toHaveLength(3);
    expect(rows[0].querySelector(".inbox")?.textContent?.trim()).toBe("1");
    expect(rows[1].textContent).toContain("Managed");
    expect(rows[1].querySelector(".bubble")).toBeTruthy();
    expect(panel()!.querySelectorAll(".bell")).toHaveLength(1);
    expect(rows[2].textContent).toContain("Mac Studio");
    expect(rows[2].textContent).toContain("Proceed?");
    expect(rows[2].textContent).toContain("Detached");
    expect(rows[2].querySelector("time")?.textContent).toBe("3m");
    expect(document.activeElement).toBe(rows[0]);
    press("ArrowDown");
    expect(document.activeElement).toBe(rows[1]);
    press("ArrowUp");
    press("ArrowUp");
    expect(document.activeElement).toBe(panel()!.querySelector<HTMLButtonElement>(".asp-footer"));
    press("ArrowUp");
    expect(document.activeElement).toBe(rows[2]);
    press("Enter");
    await nextTick();
    expect(panel()).toBeNull();
    await button.trigger("keydown", { key: "ArrowDown" });
    press("Enter");
    expect(wrapper.emitted("openAgent")).toEqual([["peer", "root"], ["local", "root"]]);
  });

  it("clamps to the viewport and repositions on resize", async () => {
    const button = sidebar();
    let top = 360;
    vi.spyOn(button.element, "getBoundingClientRect").mockImplementation(() => new DOMRect(window.innerWidth - 40, top, 36, 40));
    await button.trigger("keydown", { key: "ArrowDown" });
    await nextTick();
    expect(panel()?.style.left).toBe(window.innerWidth - 356 + "px");
    expect(panel()?.style.bottom).toBe(window.innerHeight - top + 8 + "px");
    expect(panel()?.style.maxHeight).toBe("344px");
    top = 510;
    window.dispatchEvent(new Event("resize"));
    await nextTick();
    expect(panel()?.style.maxHeight).toBe("414px");
    panel()!.querySelector<HTMLButtonElement>(".asp-footer")!.click();
    expect(wrapper.emitted("openAgentsWindow")).toEqual([[]]);
  });

  it("opens a neutral window from the empty state and restores focus on Escape", async () => {
    const button = sidebar(summarizePopupAgents([]));
    expect(button.find(".ws-agent-badge").exists()).toBe(false);
    await button.trigger("keydown", { key: "ArrowDown" });
    expect(panel()?.textContent).toContain("No active Agents");
    press("Escape");
    await nextTick();
    expect(document.activeElement).toBe(button.element);
    expect(panel()).toBeNull();
    await button.trigger("keydown", { key: "ArrowUp" });
    press("ArrowDown");
    press("Enter");
    expect(wrapper.emitted("openAgentsWindow")).toEqual([[]]);
  });

  it("offers a split New task footer when supported, including empty state and keyboard navigation", async () => {
    const button = sidebar(summarizePopupAgents([]), { newTaskSupported: true });
    await button.trigger("keydown", { key: "ArrowDown" });
    const footers = panel()!.querySelectorAll<HTMLButtonElement>(".asp-footer");
    expect(footers).toHaveLength(2);
    expect(footers[0].textContent).toContain("New task");
    expect(footers[1].textContent).toContain("Agents Window");
    expect(document.activeElement).toBe(footers[0]);

    press("ArrowRight");
    expect(document.activeElement).toBe(footers[1]);
    press("ArrowLeft");
    expect(document.activeElement).toBe(footers[0]);
    press("Enter");
    await nextTick();
    expect(panel()).toBeNull();
    expect(wrapper.emitted("openNewTask")).toEqual([[]]);

    // Also works when sessions are present and preserves footer focus across live updates.
    await wrapper.setProps({ agentStatus: summary });
    await button.trigger("keydown", { key: "ArrowDown" });
    press("ArrowUp");
    const openWindowBtn = panel()!.querySelector<HTMLButtonElement>('[data-footer-key="open-window"]')!;
    expect(document.activeElement).toBe(openWindowBtn);
    press("ArrowLeft");
    const newTaskBtn = panel()!.querySelector<HTMLButtonElement>('[data-footer-key="new-task"]')!;
    expect(document.activeElement).toBe(newTaskBtn);
    await wrapper.setProps({ agentStatus: summarizePopupAgents([local]) });
    await nextTick();
    expect(document.activeElement).toBe(panel()!.querySelector<HTMLButtonElement>('[data-footer-key="new-task"]'));

    // Removing New task support while its button is focused must restore focus to the surviving footer button
    // so Enter never leaks to background popup handlers.
    const leaked = vi.fn();
    window.addEventListener("keydown", leaked);
    try {
      await wrapper.setProps({ newTaskSupported: false });
      await nextTick();
      const surviving = panel()!.querySelector<HTMLButtonElement>('[data-footer-key="open-window"]')!;
      expect(document.activeElement).toBe(surviving);
      press("Enter");
      await nextTick();
      expect(leaked).not.toHaveBeenCalled();
      expect(wrapper.emitted("openAgentsWindow")).toEqual([[]]);
    } finally {
      window.removeEventListener("keydown", leaked);
    }
  });

  it("stops Enter propagation so background popup handlers do not fire, and keeps focus across section moves", async () => {
    const button = sidebar();
    const leaked = vi.fn();
    window.addEventListener("keydown", leaked);
    try {
      await button.trigger("keydown", { key: "ArrowDown" });
      const firstRow = panel()!.querySelector<HTMLButtonElement>(".asp-row")!;
      expect(document.activeElement).toBe(firstRow);
      expect(firstRow.dataset.sessionKey).toBe("root");

      // Move the focused session from running to waiting; focus must follow instead of dropping to body.
      const moved = summarizePopupAgents([
        { ...local, agents: [{ ...agent, waitingRequestId: "q1", waitingPreview: "Need input" }] },
      ]);
      await wrapper.setProps({ agentStatus: moved });
      await nextTick();
      const movedRow = panel()!.querySelector<HTMLButtonElement>('.asp-row[data-session-key="root"]')!;
      expect(document.activeElement).toBe(movedRow);

      leaked.mockClear();
      press("Enter");
      await nextTick();
      expect(leaked).not.toHaveBeenCalled();
      expect(wrapper.emitted("openAgent")).toEqual([["local", "root"]]);
    } finally {
      window.removeEventListener("keydown", leaked);
    }
  });

  it("caps the visible count and dismisses on blur, outside press and blocking", async () => {
    const button = sidebar({ ...summary, runningCount: 100 });
    expect(button.get(".ws-agent-badge").text()).toBe("99+");
    expect(button.attributes("aria-label")).toContain("100");
    for (const dismiss of [
      () => window.dispatchEvent(new Event("blur")),
      () => document.body.dispatchEvent(new Event("pointerdown", { bubbles: true })),
      () => wrapper.setProps({ blocked: true }),
    ]) {
      await button.trigger("keydown", { key: "ArrowDown" });
      expect(panel()).toBeTruthy();
      await dismiss();
      await nextTick();
      expect(panel()).toBeNull();
    }
  });
});

function stream() {
  let handler: (event: DesktopV7Event) => void;
  const unsubscribe = vi.fn();
  const client: DesktopV7Client = {
    onEvent(callback) { handler = callback; return unsubscribe; },
    send: vi.fn().mockResolvedValue(undefined), close: vi.fn(), uploadFiles: vi.fn(),
  };
  return { client, unsubscribe, publish: (event: DesktopV7Event) => handler(event) };
}
function mountStatus() {
  const active = ref(true);
  let status!: ReturnType<typeof usePopupAgentStatus>;
  wrapper = mount(defineComponent({ setup() { status = usePopupAgentStatus(active); return () => null; } }));
  return { active, status };
}

describe("popup desktop stream", () => {
  it("subscribes only to cached state and clears it on close", async () => {
    vi.useFakeTimers();
    const { client, publish, unsubscribe } = stream();
    vi.mocked(connectDesktopV7).mockResolvedValue(client);
    const { active, status } = mountStatus();
    await flushPromises();
    expect(client.send).toHaveBeenCalledExactlyOnceWith({ op: "consoleSubscribeV7" });
    publish({ event: "consoleState", hosts: [local, remote] });
    expect(status.summary.value).toEqual(summary);
    status.setClockRunning(true);
    const start = status.nowMs.value;
    vi.advanceTimersByTime(15000);
    expect(status.nowMs.value).toBe(start + 15000);
    status.setClockRunning(false);
    vi.advanceTimersByTime(15000);
    expect(status.nowMs.value).toBe(start + 15000);
    active.value = false;
    expect(status.summary.value.totalActive).toBe(0);
    expect(unsubscribe).toHaveBeenCalledOnce();
    expect(client.close).toHaveBeenCalledOnce();
  });

  it("closes a late connection even if reopened and leaves a null connection alone", async () => {
    vi.useFakeTimers();
    const { client } = stream();
    vi.mocked(connectDesktopV7).mockResolvedValueOnce(client).mockResolvedValue(null);
    const { active } = mountStatus();
    active.value = false;
    active.value = true;
    await flushPromises();
    expect(client.close).toHaveBeenCalledOnce();
    expect(client.send).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(30000);
    expect(connectDesktopV7).toHaveBeenCalledTimes(2);
  });

  it("backs off only on daemon loss, resets on a frame and cancels on unmount", async () => {
    vi.useFakeTimers();
    const { client, publish } = stream();
    vi.mocked(connectDesktopV7).mockResolvedValue(client);
    mountStatus();
    await flushPromises();
    const lost = { event: "operationError", hostId: "__daemon__", opId: "__disconnected__", error: "closed" } as const;
    publish({ ...lost, hostId: "peer" });
    expect(client.close).not.toHaveBeenCalled();
    let calls = 1;
    for (const ms of [1000, 2000, 4000, 5000, 5000, 1000]) {
      if (calls === 6) publish({ event: "consoleState", hosts: [] });
      publish(lost);
      await vi.advanceTimersByTimeAsync(ms - 1);
      expect(connectDesktopV7).toHaveBeenCalledTimes(calls);
      await vi.advanceTimersByTimeAsync(1);
      expect(connectDesktopV7).toHaveBeenCalledTimes(++calls);
    }
    publish(lost);
    wrapper.unmount();
    await vi.advanceTimersByTimeAsync(5000);
    expect(connectDesktopV7).toHaveBeenCalledTimes(calls);
  });

  it("clears stale sessions on daemon loss and keeps retrying across null reconnect attempts", async () => {
    vi.useFakeTimers();
    const first = stream();
    const second = stream();
    vi.mocked(connectDesktopV7)
      .mockResolvedValueOnce(first.client)
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce(second.client);
    const { status } = mountStatus();
    await flushPromises();
    first.publish({ event: "consoleState", hosts: [local] });
    expect(status.summary.value.runningCount).toBe(2);
    first.publish({ event: "operationError", hostId: "__daemon__", opId: "__disconnected__", error: "closed" });
    expect(status.summary.value.totalActive).toBe(0);
    await vi.advanceTimersByTimeAsync(1000);
    expect(connectDesktopV7).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(2000);
    expect(connectDesktopV7).toHaveBeenCalledTimes(3);
    second.publish({ event: "consoleState", hosts: [local] });
    expect(status.summary.value.runningCount).toBe(2);
  });

  it("keeps retrying after minimize/restore during daemon downtime once previously connected", async () => {
    vi.useFakeTimers();
    const first = stream();
    const recovered = stream();
    vi.mocked(connectDesktopV7)
      .mockResolvedValueOnce(first.client)
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce(recovered.client);
    const { active, status } = mountStatus();
    await flushPromises();
    active.value = false;
    active.value = true;
    await flushPromises();
    expect(connectDesktopV7).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(1000);
    expect(connectDesktopV7).toHaveBeenCalledTimes(3);
    recovered.publish({ event: "consoleState", hosts: [local] });
    expect(status.summary.value.runningCount).toBe(2);
  });

  it("preserves per-session elapsed and waiting anchors across unrelated updates", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-12-21T00:05:00Z"));
    const { client, publish } = stream();
    vi.mocked(connectDesktopV7).mockResolvedValue(client);
    const { status } = mountStatus();
    await flushPromises();
    const peerRunning = { ...local, hostId: "peer", hostName: "Mac Studio", agents: [
      { kind: "codex", sessionId: "r1", title: "Remote", state: "working", startedAt: 100, lastActivityAt: 100, activeElapsedSecs: 30 },
    ] };
    const localWaiting: ConsoleHost = { ...local, agents: [
      { ...agent, sessionId: "w1", lastActivity: Math.floor(Date.now() / 1000) - 180, waitingRequestId: "req-1" },
    ] };
    publish({ event: "consoleState", hosts: [localWaiting, peerRunning] });
    const initialElapsedAnchor = status.anchors.value.elapsedAtMs.get("peer::r1")!;
    const initialWaitingAnchor = status.anchors.value.waitingSinceSecs.get("w1")!;

    // Advance 2 minutes and emit an unrelated update where remote elapsed is still 30 and waiting session lastActivity bumped.
    vi.advanceTimersByTime(120_000);
    const localBumped: ConsoleHost = { ...local, agents: [
      { ...agent, sessionId: "w1", lastActivity: Math.floor(Date.now() / 1000), waitingRequestId: "req-1" },
    ] };
    publish({ event: "consoleState", hosts: [localBumped, peerRunning] });

    expect(status.anchors.value.elapsedAtMs.get("peer::r1")).toBe(initialElapsedAnchor);
    expect(status.anchors.value.waitingSinceSecs.get("w1")).toBe(initialWaitingAnchor);
  });

  it("keeps the sidebar Agent count badge background opaque in light and dark themes", async () => {
    const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
    const css = readFileSync("src/views/popup/workspace.css", "utf8");
    const rules = css.match(/[^\n]*\.ws-agent-badge\s*\{[^}]*\}/g) ?? [];
    expect(rules.length).toBeGreaterThanOrEqual(3);
    for (const rule of rules) {
      const bg = rule.match(/background\s*:\s*([^;]+)/)?.[1]?.trim() ?? "";
      expect(bg).not.toBe("");
      expect(bg).not.toContain("rgba(");
      expect(bg).not.toContain("transparent");
    }
  });
});
