// useAgentTasks: where a readiness link goes (docs/specs/settings-agents-channels-cards.md §8).
import { mount } from "@vue/test-utils";
import { defineComponent, h, ref } from "vue";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import type { AppConfig } from "../../lib/types";
import type { SettingsCore } from "./context";
import { AGENT_INSTALL_DOCS, useAgentTasks } from "./useAgentTasks";

const ipc = vi.hoisted(() => ({
  agentTaskReadiness: vi.fn(),
  agentTaskTerminalStatus: vi.fn(async () => ({ rexAvailable: true })),
  agentTaskTestTerminal: vi.fn(),
  agentTaskWorkspaceAdd: vi.fn(),
  agentTaskWorkspaceForget: vi.fn(),
  agentTaskWorkspaceHide: vi.fn(),
  agentTaskWorkspacePin: vi.fn(),
  agentTaskWorkspaces: vi.fn(),
  openPath: vi.fn(async () => {}),
}));

vi.mock("../../lib/ipc", () => ipc);
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

function mountComposable() {
  const core = {
    config: ref<AppConfig | null>(null),
    everydayIntegrationsReadOnly: ref(false),
    secretsPresent: ref({}),
    persist: vi.fn(async () => {}),
  } as unknown as SettingsCore;
  const nav = { navigate: vi.fn(), gotoSettingsTarget: vi.fn(async () => {}) };
  let api!: ReturnType<typeof useAgentTasks>;
  const wrapper = mount(
    defineComponent({
      setup() {
        api = useAgentTasks(core, nav);
        return () => h("div");
      },
    }),
    { global: { plugins: [i18n] } },
  );
  return { wrapper, api, nav };
}

describe("useAgentTasks: readiness links", () => {
  beforeEach(() => {
    ipc.openPath.mockClear();
  });

  it("opens the Agent's official install guide for a missing CLI, without leaving the page", async () => {
    const { api, nav } = mountComposable();

    await api.openReadinessIssue("claude", "binary");

    expect(ipc.openPath).toHaveBeenCalledWith(AGENT_INSTALL_DOCS.claude);
    expect(nav.navigate).not.toHaveBeenCalled();
    expect(nav.gotoSettingsTarget).not.toHaveBeenCalled();
  });

  it("goes to the lifecycle row on the Agent's page, falling back to its integration group", async () => {
    const { api, nav } = mountComposable();

    await api.openReadinessIssue("claude", "lifecycle");

    expect(nav.navigate).toHaveBeenCalledWith({ page: "agents", child: "claude" });
    // Only an integrated Agent has a lifecycle row; any other lands on its integration group.
    expect(nav.gotoSettingsTarget).toHaveBeenCalledWith("lifecycle-claude", "integration-claude");
  });

  it("goes to the Agent's integration group for an unavailable integration", async () => {
    const { api, nav } = mountComposable();

    await api.openReadinessIssue("grok", "integration");

    expect(nav.navigate).toHaveBeenCalledWith({ page: "agents", child: "grok" });
    expect(nav.gotoSettingsTarget).toHaveBeenCalledWith("integration-grok", "integration-grok");
  });

  it("navigates before it jumps, so the target is on the page it scrolls", async () => {
    const { api, nav } = mountComposable();
    const order: string[] = [];
    nav.navigate.mockImplementation(() => order.push("navigate"));
    nav.gotoSettingsTarget.mockImplementation(async () => {
      order.push("jump");
    });

    await api.openReadinessIssue("codex", "integration");

    expect(order).toEqual(["navigate", "jump"]);
  });
});
