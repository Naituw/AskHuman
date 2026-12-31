import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { isGlassSupported } from "tauri-plugin-liquid-glass-api";
import { i18n } from "../../i18n";
import * as ipc from "../../lib/ipc";
import type { AgentKind, AgentModeStatus, AgentTaskReadiness, SecretsPresent } from "../../lib/types";
import SettingsView from "../SettingsView.vue";
import { config, secrets } from "../setup/setup.testkit";
import { useSettingsContext, type SettingsContext } from "./context";
import { modeStatus } from "./integration.testkit";
import { AGENT_IDS } from "./nav";

vi.mock("../../lib/ipc");
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("tauri-plugin-liquid-glass-api", () => ({ isGlassSupported: vi.fn(async () => true) }));
vi.mock("../../lib/platform", async importOriginal => ({
  ...await importOriginal<typeof import("../../lib/platform")>(),
  isMac: true,
  supportsAgentTasks: true,
}));

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(finish => { resolve = finish; });
  return { promise, resolve };
}

function readiness(kind: AgentKind, ready = true): AgentTaskReadiness {
  return {
    kind, label: kind, command: kind, executable: null, version: "0.1.0", binaryReady: true,
    lifecycleReady: true, integrationReady: ready, integrationMode: ready ? "cli" : "none",
    ready, launchSupported: true, diagnostics: [],
  };
}

let ctx: SettingsContext;
function start(address: string) {
  history.replaceState(null, "", "/?tab=" + encodeURIComponent(address));
  return mount(SettingsView, {
    attachTo: document.body,
    global: {
      plugins: [i18n],
      stubs: {
        SetupBanner: { setup() { ctx = useSettingsContext(); }, template: "<div />" },
        SettingsOverlays: true,
      },
    },
  });
}

async function painted() {
  await vi.dynamicImportSettled();
  await flushPromises();
}

enableAutoUnmount(afterEach);
beforeEach(() => {
  vi.resetAllMocks();
  i18n.global.locale.value = "en";
  const snapshot = config();
  Object.assign(snapshot.channels.telegram, { chatId: "42", enabled: true });
  Object.assign(snapshot.channels, { popup: { enabled: true } });
  Object.assign(snapshot.general, { away: { pushAfterSecs: 0, capsule: true, welcomeBack: true } });
  vi.mocked(ipc.getSettingsFast).mockResolvedValue({ config: snapshot, secretsReady: false });
  vi.mocked(ipc.getSettingsSecretPresence).mockResolvedValue(secrets());
  vi.mocked(ipc.settingsChannelHealth).mockResolvedValue({ issues: [], connected: ["telegram"] });
  vi.mocked(ipc.agentModeStatus).mockResolvedValue(modeStatus({ mode: "none" }));
  vi.mocked(ipc.agentTaskReadiness).mockResolvedValue([]);
  vi.mocked(ipc.getPrompt).mockResolvedValue("Example prompt");
  vi.mocked(ipc.collaborationStyleDefaults).mockResolvedValue({ aligned: "a", autonomous: "b" });
  vi.mocked(ipc.mcpCommandPath).mockResolvedValue("/bin/example");
  HTMLElement.prototype.scrollIntoView = vi.fn();
  HTMLElement.prototype.scrollTo = vi.fn();
});
afterEach(() => {
  Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView");
  Reflect.deleteProperty(HTMLElement.prototype, "scrollTo");
  history.replaceState(null, "", "/");
  document.body.innerHTML = "";
});

describe("Settings first paint", () => {
  it("renders and saves before presence arrives, without ever reporting missing credentials", async () => {
    const presence = deferred<SecretsPresent>();
    vi.mocked(ipc.getSettingsSecretPresence).mockReturnValue(presence.promise);
    const view = start("remote/telegram");
    expect(ipc.getSettingsFast).toHaveBeenCalledOnce();
    expect(ipc.getSettingsSecretPresence).toHaveBeenCalledOnce();
    await painted();
    expect(view.find(".sx #channel-telegram").exists()).toBe(true);
    expect(ctx.channelCardState("telegram")).toBeNull();
    expect(view.find('[data-testid="channel-state-telegram"]').exists()).toBe(false);
    const input = view.get('input[type="password"]');
    expect(input.attributes("disabled")).toBeDefined();
    expect(input.attributes("placeholder")).toBe("…");
    ctx.clearSecret("telegram");
    expect(ipc.saveSettings).not.toHaveBeenCalled();
    await ctx.changeTheme("dark");
    const [saved, actions] = vi.mocked(ipc.saveSettings).mock.calls[0];
    expect(saved).toEqual([{ op: "set", path: "general.theme", value: "dark" }]);
    expect(Object.values(actions)).toEqual(Array(6).fill({ kind: "unchanged" }));
    presence.resolve(secrets({ telegramToken: true }));
    await flushPromises();
    expect(ctx.config.value!.general.theme).toBe("dark");
    expect(ctx.channelCardState("telegram")).toBe("connected");
    expect(input.attributes("disabled")).toBeUndefined();
    expect(input.attributes("placeholder")).toBe(ctx.SECRET_PLACEHOLDER);
    expect(ipc.setupChannelStatus).not.toHaveBeenCalled();
    expect(ipc.getSettings).not.toHaveBeenCalled();
  });

  it("keeps missing-channel counts and alerts off Overview until presence is known", async () => {
    const presence = deferred<SecretsPresent>();
    vi.mocked(ipc.getSettingsSecretPresence).mockReturnValue(presence.promise);
    const view = start("overview");
    await painted();
    expect(view.find('[data-testid="overview-all-good"]').exists()).toBe(false);
    expect(view.find('[data-testid="pending-channel:telegram"]').exists()).toBe(false);
    expect(view.get('[data-testid="status-remote"]').text()).not.toContain(i18n.global.t("settings.ui.overview.imNone"));
    expect(ipc.getPrompt).not.toHaveBeenCalled();
    expect(ipc.mcpCommandPath).not.toHaveBeenCalled();
    presence.resolve(secrets());
    await flushPromises();
    expect(view.find('[data-testid="pending-channel:telegram"]').exists()).toBe(true);
  });

  it("shows the Overview remote dot only when the configured IM channel is known", async () => {
    const presence = deferred<SecretsPresent>();
    vi.mocked(ipc.getSettingsSecretPresence).mockReturnValue(presence.promise);
    const view = start("overview");
    await painted();
    expect(ctx.config.value!.channels.ios.enabled).toBe(false);
    const remote = view.get('[data-testid="status-remote"]');
    expect(remote.find(".sx-stat-dot").exists()).toBe(false);
    presence.resolve(secrets({ telegramToken: true }));
    await flushPromises();
    expect(remote.get(".sx-stat-dot").classes()).toContain("ok");
  });

  it("keeps a failed presence read neutral and retries without replacing edited settings", async () => {
    vi.mocked(ipc.getSettingsSecretPresence).mockRejectedValueOnce(new Error("unavailable"))
      .mockResolvedValue(secrets({ telegramToken: true }));
    const view = start("remote");
    await painted();
    expect(ctx.secretsReady.value).toBe(false);
    expect(view.find('[data-testid^="channel-state-"]').exists()).toBe(false);
    await ctx.changeTheme("dark");
    await view.get('[data-testid="secret-presence-error"] button').trigger("click");
    await flushPromises();
    expect(view.find('[data-testid="secret-presence-error"]').exists()).toBe(false);
    expect(ctx.channelCardState("telegram")).toBe("connected");
    expect(ctx.config.value!.general.theme).toBe("dark");
    expect(ipc.getSettingsFast).toHaveBeenCalledOnce();
  });

  it("starts the three General probes together", async () => {
    const count = deferred<number>();
    vi.mocked(ipc.historyCount).mockReturnValue(count.promise);
    vi.mocked(ipc.popupSoundSupport).mockResolvedValue({ kind: "none", names: [] });
    start("away");
    await painted();
    const load = ctx.ensureGeneral();
    expect(ipc.historyCount).toHaveBeenCalledOnce();
    expect(ipc.popupSoundSupport).toHaveBeenCalledOnce();
    expect(isGlassSupported).toHaveBeenCalledOnce();
    count.resolve(37);
    await load;
    expect(ctx.historyTotal.value).toBe(37);
  });

  it.each(["agents/claude#integration-claude", "away#away-push-after"])(
    "finishes the initial %s jump while Grok is pending", async address => {
      const grok = deferred<AgentModeStatus>();
      vi.mocked(ipc.agentModeStatus).mockImplementation(async agent =>
        agent === "grok" ? grok.promise : modeStatus({ mode: "none" }));
      const view = start(address);
      await painted();
      expect(ctx.modeLoading.value.has("grok")).toBe(true);
      expect(ctx.settingsTargetHighlight.value).toBe(address.split("#")[1]);
      expect(HTMLElement.prototype.scrollIntoView).toHaveBeenCalled();
      expect(ipc.agentTaskReadiness).not.toHaveBeenCalled();
      await ctx.goTo("agents");
      await painted();
      expect(view.get('[data-testid="agent-row-grok"]').text()).toContain(i18n.global.t("common.loading"));
      expect(view.get('[data-testid="agent-row-grok"]').text()).not.toContain(i18n.global.t("settings.integration.modeNone"));
      expect(view.get('[data-testid="agent-row-claude"]').text()).toContain(i18n.global.t("settings.integration.modeNone"));
      await ctx.goTo("agents/claude#integration-claude");
      expect(view.get("#integration-claude .seg").attributes("disabled")).toBeUndefined();
      expect(ipc.getPrompt).toHaveBeenLastCalledWith("cli", "claude");
      expect(ipc.mcpCommandPath).not.toHaveBeenCalled();
      ctx.setPromptVariant("mcp");
      expect(ipc.mcpCommandPath).toHaveBeenCalledOnce();
      expect(ipc.agentModeStatus).toHaveBeenCalledTimes(7);
      grok.resolve(modeStatus({ mode: "mcp" }));
      await flushPromises();
      expect(ctx.modes.value.grok.mode).toBe("mcp");
      expect(ipc.agentTaskReadiness).toHaveBeenCalledTimes(2);
    },
  );

  it("publishes each Hub version warning independently without holding up the jump or Claude", async () => {
    const pi = deferred<AgentTaskReadiness[]>();
    const codex = deferred<AgentTaskReadiness[]>();
    vi.mocked(ipc.agentModeStatus).mockImplementation(async () => modeStatus());
    vi.mocked(ipc.agentTaskReadiness).mockImplementation(options =>
      options?.kind === "pi" ? pi.promise : codex.promise);
    const view = start("agents#agents-list");
    await painted();
    expect(ctx.settingsTargetHighlight.value).toBe("agents-list");
    expect(view.find('[data-testid="agent-tag-claude-integrated"]').exists()).toBe(true);
    expect(ipc.agentTaskReadiness).toHaveBeenCalledWith({ kind: "pi" });
    expect(ipc.agentTaskReadiness).toHaveBeenCalledWith({ kind: "codex" });
    codex.resolve([{ ...readiness("codex"), protocolSupported: false }]);
    await flushPromises();
    expect(view.find('[data-testid="agent-tag-codex-unsupportedVersion"]').exists()).toBe(true);
    expect(view.find('[data-testid="agent-tag-pi-unsupportedVersion"]').exists()).toBe(false);
    pi.resolve([{ ...readiness("pi"), binaryReady: false }]);
    await flushPromises();
    expect(view.find('[data-testid="agent-tag-pi-unsupportedVersion"]').exists()).toBe(true);
  });

  it.each([true, false])("drops pre-mutation Tasks reads on returning to Tasks (success = %s)", async success => {
    const old = deferred<AgentTaskReadiness[]>();
    const current = AGENT_IDS.map(kind => readiness(kind));
    vi.mocked(ipc.agentTaskReadiness).mockReturnValueOnce(old.promise).mockResolvedValue(current);
    vi.mocked(ipc.agentTaskWorkspaces).mockResolvedValue([]);
    vi.mocked(ipc.agentTaskTerminalStatus).mockResolvedValue({ rexAvailable: true });
    vi.mocked(ipc.getSettingsFast).mockResolvedValue({ config: config({ agentTasks: true }), secretsReady: false });
    const view = start("remote/tasks");
    await painted();
    expect(ipc.agentTaskReadiness).toHaveBeenCalledOnce();
    await ctx.goTo("agents/claude");
    if (!success) vi.mocked(ipc.agentModeSet).mockRejectedValueOnce(new Error("partial update"));
    await ctx.setMode("claude", "cli");
    expect(ipc.agentTaskReadiness).toHaveBeenCalledOnce();
    const back = ctx.goTo("remote/tasks");
    await painted();
    expect(ipc.agentTaskReadiness).toHaveBeenCalledTimes(2);
    expect(ctx.taskReadiness.value).toEqual(current);
    old.resolve(AGENT_IDS.map(kind => readiness(kind, false)));
    await back;
    await flushPromises();
    expect(ctx.taskReadiness.value).toEqual(current);
    expect(view.get('[data-testid="readiness-claude"]').find(".readiness-fix").exists()).toBe(false);
    expect(ipc.agentTaskTerminalStatus).toHaveBeenCalledOnce();
  });

  it.each(["mode", "rule", "mcp"] as const)("refreshes enabled Tasks opened during a Claude %s update", async change => {
    const mutation = deferred<void>();
    const fresh = deferred<AgentTaskReadiness[]>();
    vi.mocked(ipc.getSettingsFast).mockResolvedValue({ config: config({ agentTasks: true }), secretsReady: false });
    vi.mocked(ipc.agentModeSet).mockReturnValue(mutation.promise);
    vi.mocked(ipc.agentModeUpdateArtifact).mockReturnValue(mutation.promise);
    vi.mocked(ipc.agentTaskWorkspaces).mockResolvedValue([]);
    vi.mocked(ipc.agentTaskTerminalStatus).mockResolvedValue({ rexAvailable: true });
    vi.mocked(ipc.agentTaskReadiness)
      .mockResolvedValueOnce(AGENT_IDS.map(kind => readiness(kind, kind !== "claude")))
      .mockReturnValueOnce(fresh.promise);
    const view = start("agents/claude");
    await painted();
    const saving = change === "mode" ? ctx.setMode("claude", "cli") : ctx.updateArtifact("claude", change);
    await ctx.goTo("remote/tasks");
    await painted();
    expect(view.find('[data-testid="readiness-issue-claude-integration"]').exists()).toBe(true);
    mutation.resolve();
    await saving;
    expect(ipc.agentTaskReadiness).toHaveBeenCalledTimes(2);
    expect(view.find("#task-readiness .settings-section-loading").exists()).toBe(true);
    fresh.resolve(AGENT_IDS.map(kind => readiness(kind)));
    await flushPromises();
    expect(view.get('[data-testid="readiness-claude"]').find(".readiness-fix").exists()).toBe(false);
    expect(ctx.taskSettingsBusy.value).toBe(false);
  });

  it("waits for the targeted mode before resolving a Tasks link to an Agent", async () => {
    const claude = deferred<AgentModeStatus>();
    vi.mocked(ipc.agentModeStatus).mockImplementation(async agent =>
      agent === "claude" ? claude.promise : modeStatus({ mode: "none" }));
    const view = start("away");
    await painted();
    const jump = ctx.openReadinessIssue("claude", "integration");
    await painted();
    expect(view.find("#integration-claude").exists()).toBe(false);
    expect(ctx.settingsTargetHighlight.value).toBe("");
    claude.resolve(modeStatus({ mode: "none" }));
    await jump;
    expect(view.find("#integration-claude").exists()).toBe(true);
    expect(ctx.settingsTargetHighlight.value).toBe("integration-claude");
  });

  it.each([true, false])("never fans a Claude mode change out to Tasks (success = %s)", async success => {
    start("agents/claude");
    await painted();
    expect(ctx.config.value!.agentTasks.enabled).toBe(false);
    vi.mocked(ipc.agentModeStatus).mockClear();
    if (!success) vi.mocked(ipc.agentModeSet).mockRejectedValueOnce(new Error("failed"));
    await ctx.setMode("claude", "cli");
    expect(ctx.modeError.value.claude).toBe(!success);
    expect(ipc.agentModeStatus).toHaveBeenCalledExactlyOnceWith("claude");
    expect(ipc.agentTaskWorkspaces).not.toHaveBeenCalled();
    expect(ipc.agentTaskReadiness).not.toHaveBeenCalled();
    expect(ipc.agentTaskTerminalStatus).not.toHaveBeenCalled();
  });
});
