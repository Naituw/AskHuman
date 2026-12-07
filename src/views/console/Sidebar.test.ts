import { mount } from "@vue/test-utils";
import { beforeEach, describe, expect, it } from "vitest";
import { i18n } from "../../i18n";
import type { AgentRecord } from "../../lib/types";
import Sidebar from "./Sidebar.vue";

const record = (overrides: Partial<AgentRecord>): AgentRecord => ({
  seq: 5,
  kind: "codex",
  sessionId: "parent-session",
  title: "Same native title",
  cwd: "/tmp/project",
  startedAt: 1_700_000_000,
  lastActivity: 1_700_000_010,
  state: "working",
  ...overrides,
});

describe("Agent console Sidebar", () => {
  beforeEach(() => {
    i18n.global.locale.value = "zh";
    localStorage.clear();
  });

  it("distinguishes a forked session with its direct parent sequence", () => {
    const parent = record({});
    const child = record({
      seq: 6,
      sessionId: "child-session",
      forkedFromSessionId: parent.sessionId,
      state: "idle",
    });
    const wrapper = mount(Sidebar, {
      props: {
        groups: [
          {
            key: "/tmp/project",
            label: "project",
            path: "/tmp/project",
            items: [parent, child],
          },
        ],
        recent: [],
        selectedId: child.sessionId,
        newTaskSupported: true,
        todoCounts: {},
        nowMs: 1_700_000_020_000,
      },
      global: { plugins: [i18n] },
    });

    const rows = wrapper.findAll(".sess");
    expect(rows).toHaveLength(2);
    expect(rows[0].find(".fork-mini").exists()).toBe(false);
    expect(rows[1].find(".fork-mini").text()).toBe("从 #5 分叉");
  });

  it("shows Agent brand badges with corner status dots and deduplicates known Agent names", () => {
    const working = record({ kind: "claude", sessionId: "s-work", state: "working" });
    const waiting = record({
      kind: "codex",
      sessionId: "s-wait",
      state: "working",
      waitingRequestId: "req-1",
    });
    const ended = record({ kind: "pi", sessionId: "s-end", state: "ended", endedAt: 1_700_000_010 });
    const custom = record({
      kind: "custom-cli" as AgentRecord["kind"],
      sessionId: "s-custom",
      state: "idle",
    });
    const wrapper = mount(Sidebar, {
      props: {
        groups: [
          {
            key: "/tmp/project",
            label: "project",
            path: "/tmp/project",
            items: [working, waiting, ended, custom],
          },
        ],
        recent: [],
        selectedId: working.sessionId,
        newTaskSupported: true,
        todoCounts: {},
        nowMs: 1_700_000_020_000,
      },
      global: { plugins: [i18n] },
    });

    const rows = wrapper.findAll(".sess");
    expect(rows).toHaveLength(4);

    // Known working Agent: brand badge + green working dot, name omitted from subtext.
    expect(rows[0].find('[data-badge="claude"]').exists()).toBe(true);
    expect(rows[0].find('.sess-status-dot[data-status="working"]').exists()).toBe(true);
    expect(rows[0].find(".sess-sub").text()).not.toContain("Claude");

    // Waiting Agent: avatar carries waiting class for the logo bounce + amber corner dot.
    expect(rows[1].find('[data-badge="codex"]').exists()).toBe(true);
    expect(rows[1].find(".sess-avatar").classes()).toContain("waiting");
    expect(rows[1].find('.sess-status-dot[data-status="waiting"]').exists()).toBe(true);

    // Ended session: no corner status dot.
    expect(rows[2].find('[data-badge="pi"]').exists()).toBe(true);
    expect(rows[2].find(".sess-status-dot").exists()).toBe(false);

    // Unknown / non-Agent caller: falls back to askhuman badge and keeps text label in subtext.
    expect(rows[3].find('[data-badge="askhuman"]').exists()).toBe(true);
    expect(rows[3].find('.sess-status-dot[data-status="idle"]').exists()).toBe(true);
    expect(rows[3].find(".sess-sub").text()).toContain("custom-cli");
  });
});
