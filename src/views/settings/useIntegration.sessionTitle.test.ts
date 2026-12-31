// The session title settings as the window holds them: what shows before anything was saved, that a
// switch changes a copy until the save returns, what a save leaves behind (the settings as saved, how
// each Agent's instructions went, a refreshed status for the Agents that changed), and clearing the
// history.
import { mount } from "@vue/test-utils";
import { defineComponent } from "vue";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import type { SessionTitleConfig } from "../../lib/types";
import { settings } from "../setup/setup.testkit";
import { createCore } from "./context";
import { modeStatus, sessionTitleSettings } from "./integration.testkit";
import { useIntegration } from "./useIntegration";

vi.mock("tauri-plugin-liquid-glass-api", () => ({ isGlassSupported: vi.fn() }));

const ipc = vi.hoisted(() => ({
  saveSessionTitleSettings: vi.fn(),
  clearSessionTitleHistory: vi.fn(),
  getPrompt: vi.fn(),
  agentModeStatus: vi.fn(),
}));

vi.mock("../../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/ipc")>()),
  ...ipc,
}));

const t = (key: string, params?: Record<string, unknown>) => i18n.global.t(key, params ?? {});

function mountIntegration(sessionTitle?: SessionTitleConfig) {
  const base = settings().config;
  if (sessionTitle) base.sessionTitle = sessionTitle;
  const core = createCore();
  const { config } = core;
  config.value = base;
  let api!: ReturnType<typeof useIntegration>;
  const Harness = defineComponent({
    setup() {
      api = useIntegration(core, {
        invalidateAgentReadiness: vi.fn(),
        ensurePiReadiness: vi.fn(),
        ensureCodexReadiness: vi.fn(),
      });
      return () => null;
    },
  });
  mount(Harness, { global: { plugins: [i18n] } });
  return { api, config, core };
}

beforeEach(() => {
  i18n.global.locale.value = "en";
  for (const mock of Object.values(ipc)) mock.mockReset();
  ipc.getPrompt.mockResolvedValue("prompt");
  ipc.agentModeStatus.mockResolvedValue(modeStatus());
  ipc.clearSessionTitleHistory.mockResolvedValue(0);
});

describe("the session title settings", () => {
  it("keep the master switch off when the configuration has no such section yet", () => {
    const { api } = mountIntegration();
    expect(api.sessionTitle.value).toEqual(sessionTitleSettings({ enabled: false }));
  });

  it("show what the configuration holds, filling an Agent it does not name", () => {
    const { api } = mountIntegration({
      enabled: false,
      perAgent: { claude: false },
      syncTerminal: false,
      syncNative: true,
      recordHistory: false,
    } as unknown as SessionTitleConfig);
    expect(api.sessionTitle.value).toEqual(
      sessionTitleSettings({
        enabled: false,
        perAgent: { cursor: true, claude: false, codex: true, grok: true, pi: true, antigravity: true, dsh: true },
        syncTerminal: false,
        recordHistory: false,
      }),
    );
  });
});

describe("saving them", () => {
  it("sends the changed copy, and keeps what shows until the save is back", async () => {
    const { api, config, core } = mountIntegration(sessionTitleSettings());
    let finish!: (saved: unknown) => void;
    ipc.saveSessionTitleSettings.mockReturnValue(new Promise((resolve) => (finish = resolve)));

    const saving = api.saveSessionTitle((draft) => (draft.enabled = false));
    expect(api.sessionTitleBusy.value).toBe(true);
    expect(ipc.saveSessionTitleSettings).toHaveBeenCalledWith(sessionTitleSettings({ enabled: false }), sessionTitleSettings(), false);
    expect(api.sessionTitle.value.enabled).toBe(true);

    finish({ sessionTitle: sessionTitleSettings({ enabled: false }), results: [] });
    await saving;
    expect(api.sessionTitle.value.enabled).toBe(false);
    expect(config.value?.sessionTitle?.enabled).toBe(false);
    core.acceptPreferences({ "sessionTitle.enabled": true });
    expect(api.sessionTitle.value.enabled).toBe(true);
    expect(api.sessionTitleBusy.value).toBe(false);
    expect(api.sessionTitleMessage.value).toBe(t("settings.sessionTitle.saved"));
  });

  it("changes one Agent's row without touching the others", async () => {
    const { api } = mountIntegration();
    ipc.saveSessionTitleSettings.mockImplementation(async (sessionTitle) => ({ sessionTitle, results: [] }));
    await api.saveSessionTitle((draft) => (draft.perAgent.codex = false));
    expect(ipc.saveSessionTitleSettings.mock.calls[0][1].perAgent.codex).toBe(true);
    expect(api.sessionTitle.value.perAgent).toEqual({
      cursor: true,
      claude: true,
      codex: false,
      grok: true,
      pi: true,
      antigravity: true,
      dsh: true,
    });
  });

  it("reads again the status of the Agents whose instructions were written or failed, and the prompt", async () => {
    const { api } = mountIntegration();
    ipc.saveSessionTitleSettings.mockResolvedValue({
      sessionTitle: sessionTitleSettings({ enabled: false }),
      results: [
        { agent: "claude", applied: true, error: null },
        { agent: "codex", applied: false, error: "read-only" },
        { agent: "grok", applied: false, error: null },
      ],
    });
    await api.saveSessionTitle((draft) => (draft.enabled = false));
    expect(ipc.agentModeStatus.mock.calls.map(([agent]) => agent).sort()).toEqual(["claude", "codex"]);
    expect(ipc.getPrompt).toHaveBeenCalled();
    expect(api.sessionTitleResults.value).toHaveLength(3);
  });

  it("leaves what shows as it was, and says why, when the save failed", async () => {
    const { api } = mountIntegration();
    ipc.saveSessionTitleSettings.mockRejectedValue("the configuration is read-only");
    await api.saveSessionTitle((draft) => (draft.syncNative = false));
    expect(api.sessionTitle.value.syncNative).toBe(true);
    expect(api.sessionTitleError.value).toBe("the configuration is read-only");
    expect(api.sessionTitleBusy.value).toBe(false);
    expect(api.sessionTitleMessage.value).toBe("");
  });

  it("ignores a second save while one is under way", async () => {
    const { api } = mountIntegration();
    let finish!: (saved: unknown) => void;
    ipc.saveSessionTitleSettings.mockReturnValue(new Promise((resolve) => (finish = resolve)));
    const first = api.saveSessionTitle((draft) => (draft.enabled = false));
    await api.saveSessionTitle((draft) => (draft.recordHistory = false));
    expect(ipc.saveSessionTitleSettings).toHaveBeenCalledTimes(1);
    finish({ sessionTitle: sessionTitleSettings({ enabled: false }), results: [] });
    await first;
  });

  it("asks again for every Agent, with what is saved, when the person retries", async () => {
    const { api } = mountIntegration(sessionTitleSettings({ enabled: false }));
    ipc.saveSessionTitleSettings.mockImplementation(async (sessionTitle) => ({ sessionTitle, results: [] }));
    await api.retrySessionTitle();
    expect(ipc.saveSessionTitleSettings).toHaveBeenCalledWith(
      sessionTitleSettings({ enabled: false }), sessionTitleSettings({ enabled: false }), true,
    );
  });
});

describe("clearing the history", () => {
  it("says how many changes went", async () => {
    const { api } = mountIntegration();
    ipc.clearSessionTitleHistory.mockResolvedValue(42);
    await expect(api.clearSessionTitles()).resolves.toBe(42);
    expect(api.sessionTitleMessage.value).toBe(t("settings.sessionTitle.cleared", { count: 42 }));
    expect(api.sessionTitleError.value).toBeNull();
  });

  it("says why it could not, and returns nothing", async () => {
    const { api } = mountIntegration();
    ipc.clearSessionTitleHistory.mockRejectedValue("the history is locked");
    await expect(api.clearSessionTitles()).resolves.toBeNull();
    expect(api.sessionTitleError.value).toBe("the history is locked");
  });
});
