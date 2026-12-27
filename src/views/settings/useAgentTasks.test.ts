// useAgentTasks: where a readiness link goes (docs/specs/settings-agents-channels-cards.md §8).
import { mount } from "@vue/test-utils";
import { defineComponent, h, ref } from "vue";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import type { AgentTaskTerminalStatus, AppConfig } from "../../lib/types";
import type { SettingsCore } from "./context";
import { useAgentTasks } from "./useAgentTasks";

const ipc = vi.hoisted(() => ({
  agentTaskReadiness: vi.fn(),
  agentTaskTerminalStatus: vi.fn(async (): Promise<AgentTaskTerminalStatus> => ({ rexAvailable: true })),
  agentTaskTestTerminal: vi.fn(),
  agentTaskWorkspaceAdd: vi.fn(),
  agentTaskWorkspaceForget: vi.fn(),
  agentTaskWorkspaceHide: vi.fn(),
  agentTaskWorkspacePin: vi.fn(),
  agentTaskWorkspaces: vi.fn(),
  openPath: vi.fn(async () => {}),
}));

vi.mock("../../lib/ipc", () => ipc);
vi.mock("../../lib/platform", () => ({ supportsAgentTasks: true }));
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
        api = useAgentTasks(core, nav, () => false);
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

  it("goes to the CLI launch command row on the Agent's page for a missing CLI", async () => {
    const { api, nav } = mountComposable();

    await api.openReadinessIssue("claude", "binary");

    expect(ipc.openPath).not.toHaveBeenCalled();
    expect(nav.navigate).toHaveBeenCalledWith({ page: "agents", child: "claude" });
    expect(nav.gotoSettingsTarget).toHaveBeenCalledWith("cli-command-claude", "claude-launch");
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

it("shares an in-flight Tasks read and releases it after both failure and success", async () => {
  const { api, wrapper } = mountComposable();
  ipc.agentTaskReadiness.mockResolvedValue([]);
  ipc.agentTaskWorkspaces.mockRejectedValueOnce(new Error("unavailable")).mockResolvedValue([]);
  await Promise.all([api.ensureAgentTaskSettings(), api.ensureAgentTaskSettings()]);
  expect(ipc.agentTaskWorkspaces).toHaveBeenCalledTimes(1);
  expect(api.taskSettingsMessage.value).toContain("unavailable");
  const daemonService = { backend: "systemd", installed: true, enabled: true, supervised: false, linger: false } as const;
  ipc.agentTaskTerminalStatus.mockResolvedValueOnce({ rexAvailable: false, daemonService });
  await api.ensureAgentTaskSettings();
  expect(api.taskSettingsMessage.value).toBe("");
  expect(api.daemonService.value).toEqual(daemonService);
  await api.ensureAgentTaskSettings();
  expect(api.rexAvailable.value).toBe(true);
  expect(api.daemonService.value).toBeUndefined();
  expect(ipc.agentTaskWorkspaces).toHaveBeenCalledTimes(3);
  wrapper.unmount();
});

it("invalidates only the changed Agent and never treats one version probe as a full Tasks report", async () => {
  const { api, wrapper } = mountComposable();
  ipc.agentTaskReadiness.mockReset().mockImplementation(async ({ kind }) => [{ kind }]);
  await api.ensurePiReadiness();
  await api.ensureCodexReadiness();
  expect(api.taskReadiness.value).toEqual([]);
  api.invalidateAgentReadiness("codex");
  await api.ensurePiReadiness();
  await api.ensureCodexReadiness();
  expect(ipc.agentTaskReadiness.mock.calls).toEqual([
    [{ kind: "pi" }], [{ kind: "codex" }], [{ kind: "codex" }],
  ]);
  wrapper.unmount();
});

it("ignores an invalidated batch failure while a new Tasks visit is loading", async () => {
  const { api, wrapper } = mountComposable();
  let fail!: (error: Error) => void;
  let finish!: () => void;
  ipc.agentTaskWorkspaces.mockResolvedValue([]);
  ipc.agentTaskReadiness.mockReset()
    .mockImplementationOnce(() => new Promise((_, reject) => { fail = reject; }))
    .mockImplementationOnce(() => new Promise(resolve => { finish = () => resolve([]); }));
  const stale = api.ensureAgentTaskSettings();
  api.invalidateAgentReadiness("claude");
  const current = api.ensureAgentTaskSettings();
  fail(new Error("stale error"));
  await stale;
  expect(api.taskSettingsBusy.value).toBe(true);
  expect(api.taskSettingsMessage.value).toBe("");
  const shared = api.ensureAgentTaskSettings();
  expect(ipc.agentTaskReadiness).toHaveBeenCalledTimes(2);
  finish();
  await Promise.all([current, shared]);
  expect(api.taskSettingsBusy.value).toBe(false);
  wrapper.unmount();
});
