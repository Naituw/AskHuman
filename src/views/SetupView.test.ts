// The setup wizard window end to end, with only the IPC layer replaced: the shell and its entry
// points, the Agent page, the remote-answering page and the Done page
// (docs/specs/onboarding.md, docs/plans/onboarding.md §3).
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../i18n/en";
import zh from "../i18n/zh";
import { i18n } from "../i18n";
import type {
  ConfigPatchOp,
  SecretActions,
  IosGatewayState,
  IosPhone,
  SetupAgentRow,
  SetupApplyResult,
  SetupChannelStatus,
  SetupEnvReport,
  SetupStatus,
  SettingsPayload,
} from "../lib/types";
import SetupView from "./SetupView.vue";
import { channelRow, env, noChannels, row, settings, status } from "./setup/setup.testkit";

const ipc = vi.hoisted(() => ({
  getSettings: vi.fn(),
  saveSettings: vi.fn(),
  setupStatus: vi.fn(),
  setupAgentsScan: vi.fn(),
  setupEnvCheck: vi.fn(),
  setupApplyAgents: vi.fn(),
  setupChannelStatus: vi.fn(),
  setupSkip: vi.fn(),
  setupFinish: vi.fn(),
  setupProbeStart: vi.fn(),
  setupProbeCancel: vi.fn(),
  saveCollaborationStyle: vi.fn(),
  agentModeStatus: vi.fn(),
  channelHealth: vi.fn(),
  detectCancel: vi.fn(),
  feishuDetectPrepare: vi.fn(),
  feishuDetectWait: vi.fn(),
  openSettings: vi.fn(),
  openInbox: vi.fn(),
  openPath: vi.fn(),
  iosOp: vi.fn(),
  iosPairQr: vi.fn(),
  telegramTest: vi.fn(),
  agentTaskWorkspaces: vi.fn(),
  agentTaskReadiness: vi.fn(),
  agentTaskTerminalStatus: vi.fn(),
}));
const events = vi.hoisted(() => ({
  handlers: new Map<string, (event: { payload: unknown }) => void>(),
}));
const win = vi.hoisted(() => ({ close: vi.fn() }));
// The page offers the Agent-task switch only where a terminal can be driven (macOS, Windows); the
// real value comes from the test runner's user agent, so each test sets the platform it means.
const platform = vi.hoisted(() => ({ isMac: false, supportsAgentTasks: true }));

vi.mock("../lib/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../lib/platform")>()),
  get isMac() {
    return platform.isMac;
  },
  get supportsAgentTasks() {
    return platform.supportsAgentTasks;
  },
}));
vi.mock("../lib/ipc", () => ipc);
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    events.handlers.set(name, handler);
    return () => events.handlers.delete(name);
  }),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({ getCurrentWebviewWindow: () => win }));
// The settings context the wizard shares its core with imports this plugin, which jsdom cannot load.
vi.mock("tauri-plugin-liquid-glass-api", () => ({ isGlassSupported: vi.fn(async () => false) }));

const message = (path: string): string =>
  path.split(".").reduce<unknown>((node, key) => (node as Record<string, unknown>)[key], en) as string;

/** What the daemon's iOS gateway answers: connected to the broker, no phone, unless said otherwise. */
function gateway(over: Partial<IosGatewayState> = {}): IosGatewayState {
  return { connected: true, macId: "mac-1", macName: "MacBook", phones: [], pendingRequests: 0, ...over };
}

function phone(name: string, over: Partial<IosPhone> = {}): IosPhone {
  return {
    phoneId: `phone-${name}`,
    name,
    state: "active",
    online: true,
    foreground: false,
    createdAt: 1,
    lastSeenAt: 2,
    ...over,
  };
}

/** A saved iOS setup with every broker fact in place (what the card in Settings calls configured). */
const IOS_SET_UP = {
  iosHost: "x1a2b3c4.ala.cn-hangzhou.emqxsl.cn",
  iosUsername: "abc123",
  secretsPresent: { iosBrokerPassword: true },
};

/** A mixed Agent list: every kind of row the first page has to treat differently. */
function mixedRows(): SetupAgentRow[] {
  return [
    row({ id: "claude", title: "Claude Code", mode: "cli" }),
    row({
      id: "cursor",
      title: "Cursor",
      recommended: "mcp",
      planned: {
        cli: [],
        mcp: [
          { path: "/u/.cursor/mcp.json", exists: true },
          { path: "/u/.cursor/rules/askhuman.mdc", exists: false },
        ],
      },
    }),
    row({ id: "grok", title: "Grok", mode: "mcp", needsUpdate: true }),
    row({ id: "pi", title: "Pi", statusError: "boom" }),
    row({ id: "codex", title: "Codex", mode: "cli", delivery: "untrusted" }),
    row({ id: "antigravity", title: "Antigravity", detected: false, recommended: "mcp" }),
  ];
}

describe("setup wizard", () => {
  const wrappers: VueWrapper[] = [];
  let payload: SettingsPayload;
  let statusValue: SetupStatus;
  let rowsValue: SetupAgentRow[];
  let envValue: SetupEnvReport;
  let channelRows: SetupChannelStatus[];
  let health: { channel: string; message: string; atMs: number }[];
  let capabilities: Record<string, { supported: boolean; enabled: boolean; installed?: boolean }>;
  // What reached the backend and in which order, for the "style first, then integrations" rules.
  let order: string[];
  let saves: { ops: ConfigPatchOp[]; actions: SecretActions }[];
  const telegramOps = [
    { op: "set", path: "channels.telegram.enabled", value: true },
    { op: "set", path: "channels.telegram.chatId", value: "42" },
  ];
  const enableTasksOps = [
    { op: "set", path: "general.daemonLifecycle", value: "keepalive" },
    { op: "set", path: "agentTasks.enabled", value: true },
  ];
  // The optional checks the wizard asked the backend to start, in order.
  let probeStarts: { id: string; kind: string; channel?: string }[];
  // What the daemon's iOS gateway answers; `null` is "not running".
  let gatewayValue: IosGatewayState | null;
  let rexAvailableValue: boolean;

  beforeEach(() => {
    vi.resetAllMocks();
    i18n.global.locale.value = "en";
    platform.isMac = false;
    platform.supportsAgentTasks = true;
    events.handlers.clear();
    // jsdom has no layout, so it does not implement scrolling an element into view.
    window.HTMLElement.prototype.scrollIntoView = vi.fn();
    gatewayValue = null;
    rexAvailableValue = false;
    payload = settings();
    statusValue = status();
    rowsValue = [row({ id: "claude", mode: "cli" })];
    envValue = env();
    channelRows = noChannels();
    health = [];
    capabilities = {};
    order = [];
    saves = [];

    ipc.getSettings.mockImplementation(async () => structuredClone(payload));
    ipc.saveSettings.mockImplementation(async (ops: ConfigPatchOp[], actions: SecretActions) => {
      order.push("save");
      saves.push({ ops, actions });
    });
    ipc.setupStatus.mockImplementation(async () => statusValue);
    ipc.setupAgentsScan.mockImplementation(async () => rowsValue);
    ipc.setupEnvCheck.mockImplementation(async () => envValue);
    ipc.setupApplyAgents.mockImplementation(async () => []);
    ipc.setupChannelStatus.mockImplementation(async () => channelRows);
    ipc.setupSkip.mockImplementation(async () => {});
    ipc.setupFinish.mockImplementation(async () => {
      order.push("finish");
    });
    probeStarts = [];
    ipc.setupProbeStart.mockImplementation(async (kind: string, channel?: string) => {
      const id = `probe-${probeStarts.length + 1}`;
      probeStarts.push({ id, kind, channel });
      return id;
    });
    ipc.setupProbeCancel.mockImplementation(async () => {});
    ipc.saveCollaborationStyle.mockImplementation(async (_agent, style) => {
      order.push("save", "applyStyle");
      const general = { ...payload.config.general, collaborationStyle: style };
      return { general, results: [] };
    });
    ipc.agentModeStatus.mockImplementation(async () => ({
      lifecycle: { supported: false, enabled: false },
      permission: { supported: false, enabled: false },
      stop: { supported: false, enabled: false, installed: false },
      askQuestion: { supported: false, enabled: false },
      ...capabilities,
    }));
    ipc.channelHealth.mockImplementation(async () => health);
    ipc.detectCancel.mockImplementation(async () => {});
    ipc.openSettings.mockImplementation(async () => {});
    ipc.openPath.mockImplementation(async () => {});
    ipc.iosOp.mockImplementation(async () => ({ kind: "state", state: gatewayValue }));
    ipc.telegramTest.mockImplementation(async () => "Message delivered");
    ipc.agentTaskTerminalStatus.mockImplementation(async () => ({ rexAvailable: rexAvailableValue }));
    win.close.mockImplementation(async () => {
      order.push("close");
    });
  });

  afterEach(() => {
    wrappers.splice(0).forEach((w) => w.unmount());
    document.body.innerHTML = "";
    window.history.replaceState({}, "", "/");
  });

  async function mountWizard(page?: string) {
    window.history.replaceState({}, "", page ? `/?view=setup&page=${page}` : "/?view=setup");
    const wrapper = mount(SetupView, { global: { plugins: [i18n] }, attachTo: document.body });
    wrappers.push(wrapper);
    await flushPromises();
    return wrapper;
  }

  const find = (w: VueWrapper, id: string) => w.find(`[data-testid="${id}"]`);
  const get = (w: VueWrapper, id: string) => w.get(`[data-testid="${id}"]`);
  const text = (w: VueWrapper, id: string) => get(w, id).text();
  const isChecked = (w: VueWrapper, id: string) => (get(w, id).element as HTMLInputElement).checked;
  const isDisabled = (w: VueWrapper, id: string) =>
    (get(w, id).element as HTMLInputElement | HTMLButtonElement).disabled;
  const click = async (w: VueWrapper, id: string) => {
    await get(w, id).trigger("click");
    await flushPromises();
  };
  const emit = async (name: string, payloadValue?: unknown) => {
    events.handlers.get(name)?.({ payload: payloadValue });
    await flushPromises();
  };

  describe("shell", () => {
    it("renders nothing until the settings are loaded", async () => {
      const wrapper = mount(SetupView, { global: { plugins: [i18n] } });
      wrappers.push(wrapper);
      expect(find(wrapper, "setup-window").exists()).toBe(false);
      await flushPromises();
      expect(find(wrapper, "setup-window").exists()).toBe(true);
    });

    it("starts on the first page, with the three steps in the bar", async () => {
      const w = await mountWizard();
      expect(find(w, "agents-lead").exists()).toBe(true);
      expect(get(w, "step-agents").classes()).toContain("active");
      expect(get(w, "step-remote").classes()).not.toContain("active");
      expect(text(w, "step-agents")).toContain("Connect Agents");
      expect(text(w, "step-remote")).toContain("Remote answers");
      expect(text(w, "step-done")).toContain("Done");
    });

    it.each([
      ["remote", "remote-list"],
      ["done", "done-summary"],
      ["agents", "agents-lead"],
      ["bogus", "agents-lead"],
    ])("opens the page named by ?page=%s", async (page, marker) => {
      const w = await mountWizard(page);
      expect(find(w, marker).exists()).toBe(true);
    });

    it("moves an open window to the page an entry point asks for", async () => {
      const w = await mountWizard();
      await emit("setup-goto-page", "done");
      expect(find(w, "done-summary").exists()).toBe(true);
      expect(get(w, "step-done").classes()).toContain("active");
      await emit("setup-goto-page", "nonsense");
      expect(find(w, "agents-lead").exists()).toBe(true);
    });

    it("lets the step bar jump to any page", async () => {
      const w = await mountWizard();
      await click(w, "step-done");
      expect(find(w, "done-summary").exists()).toBe(true);
      await click(w, "step-remote");
      expect(find(w, "remote-list").exists()).toBe(true);
      await click(w, "step-agents");
      expect(find(w, "agents-lead").exists()).toBe(true);
    });

    it("always lands on a page's list when the page changes, not inside a channel form", async () => {
      const w = await mountWizard("remote");
      await click(w, "channel-open-telegram");
      expect(find(w, "channel-form-telegram").exists()).toBe(true);
      await click(w, "step-done");
      await click(w, "step-remote");
      expect(find(w, "remote-list").exists()).toBe(true);
    });

    it("refreshes the status and rescans when the backend says something changed", async () => {
      await mountWizard();
      const statusCalls = ipc.setupStatus.mock.calls.length;
      const scanCalls = ipc.setupAgentsScan.mock.calls.length;
      await emit("setup-status-changed");
      expect(ipc.setupStatus.mock.calls.length).toBe(statusCalls + 1);
      expect(ipc.setupAgentsScan.mock.calls.length).toBe(scanCalls + 1);
    });

    it("gives a step the user already settled a check instead of its number", async () => {
      statusValue = status({ agentsDecided: true, remoteDecided: true });
      const w = await mountWizard("remote");
      expect(get(w, "step-agents").classes()).toContain("done");
      expect(get(w, "step-agents").find(".setup-step-check").exists()).toBe(true);
      // The page being shown keeps its number, and Done is never settled before it is finished.
      expect(get(w, "step-remote").find(".setup-step-check").exists()).toBe(false);
      expect(text(w, "step-remote")).toContain("2");
      expect(get(w, "step-done").classes()).not.toContain("done");
    });

    it("keeps the numbers while nothing is settled", async () => {
      const w = await mountWizard();
      for (const name of ["agents", "remote", "done"]) {
        expect(get(w, `step-${name}`).find(".setup-step-check").exists()).toBe(false);
      }
    });

    it("follows a language change made in another window", async () => {
      const w = await mountWizard();
      await emit("settings-updated", { language: "zh" });
      expect(text(w, "step-agents")).toContain(zh.setup.steps.agents);
    });
  });

  describe("page 1: Agents", () => {
    it("prefills the table: integrated stays ticked, detected is ticked, undetected waits unticked", async () => {
      rowsValue = mixedRows();
      const w = await mountWizard();

      expect(isChecked(w, "agent-check-claude")).toBe(true);
      expect(isChecked(w, "agent-check-cursor")).toBe(true);
      expect(isChecked(w, "agent-check-grok")).toBe(true);
      expect(isChecked(w, "agent-check-codex")).toBe(true);
      // Blocked rows are never ticked.
      expect(isChecked(w, "agent-check-pi")).toBe(false);

      // The undetected Agent is listed below as a small tile: unticked, and it says why.
      expect(find(w, "agent-antigravity").exists()).toBe(true);
      expect(get(w, "agent-antigravity").classes()).toContain("compact");
      expect(text(w, "agent-tag-antigravity-notDetected")).toBe("Not detected");
      expect(isChecked(w, "agent-check-antigravity")).toBe(false);
      // It sits under its own title, not among the detected ones.
      expect(get(w, "agents-main").find('[data-testid="agent-antigravity"]').exists()).toBe(false);
      expect(text(w, "agents-others")).toContain("Other supported Agents");
      expect(text(w, "agents-others")).toContain("select it manually");
      // Something was found, so there is no notice.
      expect(find(w, "agents-none").exists()).toBe(false);
    });

    it("a small tile unfolds its way to connect once it is ticked, and ticking it adds it to the apply", async () => {
      rowsValue = [
        row({ id: "claude", title: "Claude Code", detected: false, recommended: "cli" }),
      ];
      const w = await mountWizard();
      expect(find(w, "agent-mode-claude").exists()).toBe(false);
      expect(text(w, "agents-primary")).toBe("Next");

      await get(w, "agent-check-claude").setValue(true);
      expect(find(w, "agent-mode-claude").exists()).toBe(true);
      expect(text(w, "agents-selected")).toContain("1 selected");
      expect(text(w, "agents-primary")).toBe("Apply and continue");
    });

    it("tags each row with its state", async () => {
      rowsValue = mixedRows();
      const w = await mountWizard();
      expect(text(w, "agent-tag-claude-integrated")).toBe("Connected · CLI");
      expect(text(w, "agent-tag-grok-integrated")).toBe("Connected · MCP");
      // The section title already says "Detected", so a tile does not repeat it.
      expect(find(w, "agent-tag-cursor-detected").exists()).toBe(false);
      expect(text(w, "agent-tag-grok-needsUpdate")).toBe("Update available");
      expect(text(w, "agent-tag-codex-untrusted")).toBe("Needs trust");
      expect(text(w, "agent-tag-pi-unreadable")).toBe("Cannot read state");
    });

    it("explains the Codex trust step and shows why an unreadable row is disabled", async () => {
      rowsValue = mixedRows();
      const w = await mountWizard();
      expect(text(w, "agent-trust-codex")).toContain("trust the AskHuman hook");
      expect(find(w, "agent-trust-claude").exists()).toBe(false);
      expect(isDisabled(w, "agent-check-pi")).toBe(true);
      expect(text(w, "agent-error-pi")).toContain("boom");
      expect(isDisabled(w, "agent-check-claude")).toBe(false);
    });

    // The way to connect is a two-button control; the pressed button is the chosen mode.
    const pressed = (w: VueWrapper, id: string) => get(w, id).attributes("aria-pressed") === "true";
    const modeLabels = (w: VueWrapper, id: string) =>
      get(w, id)
        .findAll("button")
        .map((b) => b.text());

    it("preselects the integrated mode, or the recommended one, and marks the recommended mode", async () => {
      rowsValue = mixedRows();
      const w = await mountWizard();
      expect(pressed(w, "agent-mode-claude-cli")).toBe(true);
      expect(pressed(w, "agent-mode-claude-mcp")).toBe(false);
      expect(modeLabels(w, "agent-mode-claude")).toEqual(["CLI (recommended)", "MCP"]);
      expect(pressed(w, "agent-mode-cursor-mcp")).toBe(true);
      expect(modeLabels(w, "agent-mode-cursor")).toEqual(["CLI", "MCP (recommended)"]);
      // An integrated Agent keeps its own mode even where it is not the recommended one.
      expect(pressed(w, "agent-mode-grok-mcp")).toBe(true);
      expect(pressed(w, "agent-mode-grok-cli")).toBe(false);
    });

    it("shows the only mode an Agent supports as a fixed label, not a choice", async () => {
      rowsValue = [row({ id: "grok", title: "Grok", supportsCli: false, recommended: "mcp" })];
      const w = await mountWizard();
      expect(find(w, "agent-mode-grok-cli").exists()).toBe(false);
      expect(find(w, "agent-mode-grok-mcp").exists()).toBe(false);
      expect(text(w, "agent-mode-grok")).toBe("MCP (recommended)");
    });

    it("choosing how to connect an Agent also ticks it", async () => {
      const w = await mountWizard();
      await get(w, "agent-check-claude").setValue(false);
      expect(isChecked(w, "agent-check-claude")).toBe(false);
      await click(w, "agent-mode-claude-mcp");
      expect(isChecked(w, "agent-check-claude")).toBe(true);
      expect(pressed(w, "agent-mode-claude-mcp")).toBe(true);
      expect(pressed(w, "agent-mode-claude-cli")).toBe(false);
    });

    it("lists the files an apply would touch below the tiles, only for rows that would change", async () => {
      rowsValue = mixedRows();
      const w = await mountWizard();
      // Folded away at first, with only the number of files on the toggle.
      expect(find(w, "agent-files-cursor").exists()).toBe(false);
      expect(text(w, "agents-files-toggle")).toContain("(2)");
      await click(w, "agents-files-toggle");
      const items = get(w, "agent-files-cursor").findAll("li");
      expect(items.map((li) => [li.get(".setup-file-kind").text(), li.get("code").text()])).toEqual([
        ["edit", "/u/.cursor/mcp.json"],
        ["new", "/u/.cursor/rules/askhuman.mdc"],
      ]);
      // Claude is integrated and current: nothing to show.
      expect(find(w, "agent-files-claude").exists()).toBe(false);
    });

    it("leaves out the file list when nothing would be written", async () => {
      const w = await mountWizard();
      expect(find(w, "agents-files").exists()).toBe(false);
    });

    it("greets a first run with a welcome and a rerun with the compact header", async () => {
      rowsValue = [row({ id: "claude", mode: "none" })];
      const first = await mountWizard();
      expect(first.get("h1").text()).toBe("Welcome to AskHuman");
      expect(text(first, "agents-lead")).toContain("Select the Agents to connect");
      expect(first.find(".setup-app-icon").exists()).toBe(true);
      first.unmount();
      wrappers.length = 0;

      // Claude is already connected, so this is somebody coming back.
      rowsValue = [row({ id: "claude", mode: "cli" })];
      const rerun = await mountWizard();
      expect(rerun.get("h1").text()).toBe("Connect your Agents");
      expect(text(rerun, "agents-lead")).toContain("Your existing setup is kept");
      expect(rerun.find(".setup-app-icon").exists()).toBe(false);
    });

    it("the main button follows what would be written", async () => {
      rowsValue = mixedRows();
      const w = await mountWizard();
      // Cursor is new and Grok has an update waiting.
      expect(text(w, "agents-primary")).toBe("Apply and continue");

      await get(w, "agent-check-cursor").setValue(false);
      expect(text(w, "agents-primary")).toBe("Apply and continue");
      await get(w, "agent-check-grok").setValue(false);
      expect(text(w, "agents-primary")).toBe("Next");

      await get(w, "style-autonomous").setValue(true);
      expect(text(w, "agents-primary")).toBe("Apply and continue");
      await get(w, "style-aligned").setValue(true);
      expect(text(w, "agents-primary")).toBe("Next");
    });

    it("an integrated row that is unticked is left alone, never uninstalled", async () => {
      const w = await mountWizard();
      await get(w, "agent-check-claude").setValue(false);
      expect(text(w, "agents-primary")).toBe("Next");
      await click(w, "agents-primary");
      expect(ipc.setupApplyAgents).not.toHaveBeenCalled();
      expect(find(w, "remote-list").exists()).toBe(true);
    });

    it("offers Custom only while custom is what is set", async () => {
      const aligned = await mountWizard();
      expect(find(aligned, "style-aligned").exists()).toBe(true);
      expect(find(aligned, "style-autonomous").exists()).toBe(true);
      expect(find(aligned, "style-custom").exists()).toBe(false);
      expect(isChecked(aligned, "style-aligned")).toBe(true);
      aligned.unmount();
      wrappers.length = 0;

      payload = settings({ style: "custom" });
      const custom = await mountWizard();
      expect(find(custom, "style-custom").exists()).toBe(true);
      expect(isChecked(custom, "style-custom")).toBe(true);
      expect(text(custom, "agents-style")).toContain("Custom (edit in Settings)");
    });

    it("applies the style first, then the integrations, and shows each result in place", async () => {
      rowsValue = mixedRows();
      const applied = mixedRows();
      applied[1] = row({ ...applied[1], mode: "mcp" });
      applied[2] = row({ ...applied[2], needsUpdate: false });
      ipc.setupAgentsScan.mockResolvedValueOnce(rowsValue).mockResolvedValue(applied);
      ipc.setupApplyAgents.mockImplementation(async () => {
        order.push("apply");
        return [
          { agent: "cursor", requested: "mcp", ok: true, error: null, modeAfter: "mcp", delivery: null },
          { agent: "grok", requested: "mcp", ok: true, error: null, modeAfter: "mcp", delivery: null },
        ] satisfies SetupApplyResult[];
      });
      const w = await mountWizard();

      await get(w, "style-autonomous").setValue(true);
      await click(w, "agents-primary");

      expect(order).toEqual(["save", "applyStyle", "apply"]);
      expect(ipc.saveCollaborationStyle).toHaveBeenCalledWith(null, "autonomous");
      expect(ipc.saveSettings).not.toHaveBeenCalled();
      // Only the rows that would change, in table order.
      expect(ipc.setupApplyAgents).toHaveBeenCalledWith([
        { agent: "cursor", mode: "mcp" },
        { agent: "grok", mode: "mcp" },
      ]);
      expect(text(w, "agent-result-cursor")).toBe("✓ Connected · MCP");
      expect(text(w, "agent-result-grok")).toBe("✓ Connected · MCP");
      expect(text(w, "agents-restart")).toContain("must be restarted");

      // The page does not move on by itself: the button now says Continue.
      expect(find(w, "agents-lead").exists()).toBe(true);
      expect(text(w, "agents-primary")).toBe("Continue");
      await click(w, "agents-primary");
      expect(find(w, "remote-list").exists()).toBe(true);
    });

    it("applies only the style when no row would change", async () => {
      const w = await mountWizard();
      await get(w, "style-autonomous").setValue(true);
      await click(w, "agents-primary");
      expect(order).toEqual(["save", "applyStyle"]);
      expect(ipc.setupApplyAgents).not.toHaveBeenCalled();
      expect(text(w, "agents-primary")).toBe("Continue");
    });

    it("keeps a failed row ticked so it can be retried, and says why it failed", async () => {
      rowsValue = mixedRows();
      ipc.setupApplyAgents.mockImplementation(async () => [
        { agent: "cursor", requested: "mcp", ok: false, error: "disk full", modeAfter: "none", delivery: null },
        { agent: "grok", requested: "mcp", ok: true, error: null, modeAfter: "mcp", delivery: null },
      ]);
      const w = await mountWizard();
      await click(w, "agents-primary");
      expect(text(w, "agent-result-cursor")).toBe("✗ disk full");
      expect(text(w, "agent-result-grok")).toContain("✓");
      expect(isChecked(w, "agent-check-cursor")).toBe(true);
      expect(text(w, "agents-primary")).toBe("Apply and continue");
    });

    it("shows a backend error from applying and lets the user try again", async () => {
      rowsValue = mixedRows();
      ipc.setupApplyAgents.mockRejectedValueOnce(new Error("daemon is restarting"));
      const w = await mountWizard();
      await click(w, "agents-primary");
      expect(text(w, "agents-apply-error")).toContain("daemon is restarting");
      expect(isDisabled(w, "agents-primary")).toBe(false);
      expect(text(w, "agents-primary")).toBe("Apply and continue");
    });

    it("a Dev Instance sees the Agent area read-only", async () => {
      rowsValue = mixedRows();
      payload = settings({ readOnly: true });
      const w = await mountWizard();
      expect(find(w, "agents-readonly").exists()).toBe(true);
      expect(isDisabled(w, "agent-check-claude")).toBe(true);
      expect(isDisabled(w, "agent-check-cursor")).toBe(true);
      expect(isDisabled(w, "style-autonomous")).toBe(true);
      // Nothing to apply, but the page can still be left.
      expect(text(w, "agents-primary")).toBe("Next");
      await click(w, "agents-primary");
      expect(ipc.setupApplyAgents).not.toHaveBeenCalled();
      expect(find(w, "remote-list").exists()).toBe(true);
    });

    it("also treats the status flag as read-only", async () => {
      rowsValue = mixedRows();
      statusValue = status({ everydayIntegrationsReadOnly: true });
      const w = await mountWizard();
      expect(find(w, "agents-readonly").exists()).toBe(true);
      expect(text(w, "agents-primary")).toBe("Next");
    });

    it("skips the step only while the Agent question is open, and moves on", async () => {
      const w = await mountWizard();
      await click(w, "agents-skip");
      expect(ipc.setupSkip).toHaveBeenCalledWith("agents");
      expect(find(w, "remote-list").exists()).toBe(true);

      w.unmount();
      wrappers.length = 0;
      statusValue = status({ agentsDecided: true });
      const decided = await mountWizard();
      expect(find(decided, "agents-skip").exists()).toBe(false);
    });

    it("says so when no Agent was found, lists what is supported, and still lets the user continue", async () => {
      rowsValue = [
        row({ id: "claude", title: "Claude Code", detected: false }),
        row({ id: "codex", title: "Codex", detected: false }),
      ];
      const w = await mountWizard();
      // The page leads with the notice, and the header no longer claims anything was preselected.
      expect(find(w, "agents-none").exists()).toBe(true);
      expect(text(w, "agents-none")).toContain("No Agent was found on this device");
      expect(text(w, "agents-lead")).toContain("Install an Agent on this device first");
      expect(find(w, "agents-main").exists()).toBe(false);
      // What AskHuman supports is still there: small, unticked tiles under their own title.
      expect(text(w, "agents-others")).toContain("Supported Agents");
      expect(text(w, "agents-others")).not.toContain("Other supported Agents");
      expect(get(w, "agent-claude").classes()).toContain("compact");
      expect(isChecked(w, "agent-check-claude")).toBe(false);
      expect(isChecked(w, "agent-check-codex")).toBe(false);
      // The rest of the page is unchanged: the style question stays, and the user can move on.
      expect(find(w, "agents-style").exists()).toBe(true);
      expect(text(w, "agents-primary")).toBe("Next");
    });

    describe("check again", () => {
      it("scans again; an Agent that turned up is ticked and the notice goes away", async () => {
        rowsValue = [row({ id: "claude", title: "Claude Code", detected: false })];
        const w = await mountWizard();
        expect(find(w, "agents-none").exists()).toBe(true);
        expect(ipc.setupAgentsScan).toHaveBeenCalledTimes(1);

        rowsValue = [row({ id: "claude", title: "Claude Code", detected: true })];
        await click(w, "agents-rescan");
        expect(ipc.setupAgentsScan).toHaveBeenCalledTimes(2);
        expect(find(w, "agents-none").exists()).toBe(false);
        expect(get(w, "agents-main").find('[data-testid="agent-claude"]').exists()).toBe(true);
        expect(isChecked(w, "agent-check-claude")).toBe(true);
        expect(text(w, "agents-primary")).toBe("Apply and continue");
      });

      it("says so when the second look finds nothing either, and keeps what was ticked by hand", async () => {
        rowsValue = [
          row({ id: "claude", title: "Claude Code", detected: false }),
          row({ id: "codex", title: "Codex", detected: false }),
        ];
        const w = await mountWizard();
        expect(find(w, "agents-rescanned").exists()).toBe(false);

        await get(w, "agent-check-codex").setValue(true);
        await click(w, "agents-rescan");
        expect(text(w, "agents-rescanned")).toContain("still nothing found");
        expect(find(w, "agents-none").exists()).toBe(true);
        expect(isChecked(w, "agent-check-codex")).toBe(true);
        expect(isChecked(w, "agent-check-claude")).toBe(false);
      });

      it("is not offered while a scan is still running", async () => {
        rowsValue = [row({ id: "claude", title: "Claude Code", detected: false })];
        const w = await mountWizard();
        let release: (rows: SetupAgentRow[]) => void = () => {};
        ipc.setupAgentsScan.mockImplementationOnce(
          () => new Promise<SetupAgentRow[]>((resolve) => (release = resolve)),
        );
        await get(w, "agents-rescan").trigger("click");
        expect(isDisabled(w, "agents-rescan")).toBe(true);
        expect(text(w, "agents-rescan")).toBe("Checking…");

        release(rowsValue);
        await flushPromises();
        expect(isDisabled(w, "agents-rescan")).toBe(false);
      });
    });

    it("lets the user retry a scan that failed", async () => {
      ipc.setupAgentsScan.mockRejectedValueOnce(new Error("scan failed"));
      const w = await mountWizard();
      expect(text(w, "agents-scan-error")).toContain("scan failed");
      await get(w, "agents-scan-error").get("button").trigger("click");
      await flushPromises();
      expect(find(w, "agents-scan-error").exists()).toBe(false);
      expect(find(w, "agent-claude").exists()).toBe(true);
    });

    describe("environment cards", () => {
      it("a clean machine gets no card", async () => {
        rowsValue = mixedRows();
        const w = await mountWizard();
        for (const id of ["env-path", "env-transient", "env-installs"]) {
          expect(find(w, id).exists()).toBe(false);
        }
      });

      it("warns about a missing PATH only for an Agent that runs the CLI, with the fix to copy", async () => {
        envValue = env({
          askhumanOnPath: "missing",
          pathFix: { command: "ln -s /app/AskHuman ~/.local/bin/AskHuman", dir: "~/.local/bin", needsPathEdit: true },
        });
        const w = await mountWizard();
        expect(text(w, "env-path-command")).toBe("ln -s /app/AskHuman ~/.local/bin/AskHuman");
        expect(find(w, "env-path-edit").exists()).toBe(true);
      });

      it("does not warn about PATH when no CLI-mode Agent is integrated or about to be", async () => {
        rowsValue = [row({ id: "cursor", mode: "none", detected: true, recommended: "mcp" })];
        envValue = env({
          askhumanOnPath: "missing",
          pathFix: { command: "ln -s x y", dir: "d", needsPathEdit: false },
        });
        const w = await mountWizard();
        expect(find(w, "env-path").exists()).toBe(false);

        // Switching that row to CLI makes the missing PATH matter.
        await click(w, "agent-mode-cursor-cli");
        expect(find(w, "env-path").exists()).toBe(true);
        expect(find(w, "env-path-edit").exists()).toBe(false);
      });

      it("shows the temporary-location and several-installs cards when the check found them", async () => {
        envValue = env({
          transient: { path: "/Users/me/Downloads/AskHuman", kind: "downloads" },
          installs: { message: "Found AskHuman in 2 places" },
        });
        const w = await mountWizard();
        expect(text(w, "env-transient")).toContain("/Users/me/Downloads/AskHuman");
        expect(text(w, "env-installs")).toContain("Found AskHuman in 2 places");
      });

      it("shows nothing when the check itself failed", async () => {
        ipc.setupEnvCheck.mockRejectedValue(new Error("no"));
        const w = await mountWizard();
        expect(find(w, "agents-lead").exists()).toBe(true);
        expect(find(w, "env-path").exists()).toBe(false);
      });
    });
  });

  describe("page 2: remote answering", () => {
    it("lists the IM channels in the settings page's order, iOS last, and recommends only Feishu", async () => {
      const w = await mountWizard("remote");
      const ids = w.findAll('[data-testid^="channel-row-"]').map((el) => el.attributes("data-testid"));
      expect(ids).toEqual([
        "channel-row-feishu",
        "channel-row-telegram",
        "channel-row-dingding",
        "channel-row-slack",
        // Not a guided channel: its tile follows the guided ones and opens its card in Settings.
        "channel-row-ios",
      ]);
      expect(get(w, "channel-row-feishu").find(".setup-recommended").exists()).toBe(true);
      for (const id of ["telegram", "dingding", "slack"]) {
        expect(get(w, `channel-row-${id}`).find(".setup-recommended").exists()).toBe(false);
      }
    });

    it("names what each channel needs, leaving out the field auto-detect fills in", async () => {
      const w = await mountWizard("remote");
      // Telegram has no auto-detect: both fields are typed.
      expect(get(w, "channel-row-telegram").text()).toContain("Needs Bot Token · Chat ID");
      // Feishu's Open ID is filled in by auto-detect, so only the credentials are named.
      expect(get(w, "channel-row-feishu").text()).toContain("Needs App ID · App Secret");
      expect(get(w, "channel-row-feishu").text()).not.toContain("Open ID");
      // The alias in parentheses stays out of the short line.
      expect(get(w, "channel-row-dingding").text()).toContain("Needs ClientId · ClientSecret");
    });

    it("stops naming what a channel needs once it is set up", async () => {
      channelRows = [
        channelRow("feishu", { enabled: true, configured: true, connected: true }),
        channelRow("telegram", { enabled: false, configured: true }),
        // Incomplete: enabled but not configured, so it still says what is missing.
        channelRow("slack", { enabled: true, configured: false }),
      ];
      const w = await mountWizard("remote");
      expect(get(w, "channel-row-feishu").text()).not.toContain("Needs");
      expect(get(w, "channel-row-telegram").text()).not.toContain("Needs");
      expect(get(w, "channel-row-slack").text()).toContain("Needs Bot Token · App-Level Token");
      expect(get(w, "channel-row-dingding").text()).toContain("Needs ClientId · ClientSecret");
    });

    it("shows each channel's state", async () => {
      channelRows = [
        channelRow("telegram"),
        channelRow("slack", { enabled: true, configured: true, connected: true }),
        channelRow("dingding", { enabled: false, configured: true }),
        channelRow("feishu", { enabled: true, configured: false }),
      ];
      const w = await mountWizard("remote");
      expect(text(w, "channel-state-telegram")).toBe("Not set up");
      expect(text(w, "channel-state-slack")).toBe("Set up · connected");
      expect(text(w, "channel-state-dingding")).toBe("Set up (off)");
      expect(text(w, "channel-state-feishu")).toBe("Incomplete");
      // A configured channel is edited, a new one is set up.
      expect(text(w, "channel-open-telegram")).toBe("Set up");
      expect(text(w, "channel-open-dingding")).toBe("Edit");
    });

    it("an enabled channel that is running without a daemon is plain set up, not connected", async () => {
      channelRows = [channelRow("telegram", { enabled: true, configured: true, connected: null })];
      const w = await mountWizard("remote");
      expect(text(w, "channel-state-telegram")).toBe("Set up");
    });

    it("shows a known channel fault the same way the settings page does", async () => {
      channelRows = [channelRow("feishu", { enabled: true, configured: true, connected: false })];
      health = [{ channel: "feishu", message: "auth failed", atMs: Date.now() }];
      const w = await mountWizard("remote");
      expect(text(w, "channel-state-feishu")).toBe("Problem");
      expect(text(w, "channel-row-feishu")).toContain("auth failed");
    });

    describe("the mobile app tile", () => {
      const tile = (w: VueWrapper) => get(w, "channel-row-ios");
      const stepClasses = (w: VueWrapper, n: number) => get(w, `ios-tile-step-${n}`).classes();
      const stepText = (w: VueWrapper, n: number) => text(w, `ios-tile-step-${n}`);
      /** Another window saved the iOS channel, and the wizard window gets its focus back. */
      const comeBack = async () => {
        window.dispatchEvent(new Event("focus"));
        await flushPromises();
      };
      const setUp = (over: Parameters<typeof settings>[0] = {}) => {
        payload = settings({ ios: true, ...IOS_SET_UP, ...over });
      };

      const displays: {
        name: string;
        arrange: () => void;
        kind: string;
        state: string;
        button: string;
      }[] = [
        { name: "nothing set up", arrange: () => {}, kind: "off", state: "Not set up", button: "Start setup" },
        {
          name: "on, with the broker settings not all there",
          arrange: () => {
            payload = settings({ ios: true });
          },
          kind: "incomplete",
          state: "Incomplete",
          button: "Continue setup",
        },
        {
          name: "set up, turned off",
          arrange: () => {
            payload = settings(IOS_SET_UP);
          },
          kind: "stopped",
          state: "Set up (off)",
          button: "Continue setup",
        },
        {
          name: "on and complete, the daemon not saying more",
          arrange: () => setUp(),
          kind: "configured",
          state: "Set up",
          button: "Continue setup",
        },
        {
          name: "connected to the broker, no phone",
          arrange: () => {
            setUp();
            gatewayValue = gateway();
          },
          kind: "await",
          state: "Waiting for a phone",
          button: "Continue setup",
        },
        {
          name: "refused by the broker",
          arrange: () => {
            setUp();
            gatewayValue = gateway({ connected: false, lastError: "authentication failed" });
          },
          kind: "issue",
          state: "Problem",
          button: "View",
        },
        {
          name: "a phone paired",
          arrange: () => {
            setUp();
            gatewayValue = gateway({ phones: [phone("Alice's iPhone")] });
          },
          kind: "paired",
          state: "Ready · 1 phone",
          button: "Manage",
        },
      ];

      it.each(displays)("shows $name as “$state”", async ({ arrange, kind, state, button }) => {
        arrange();
        const w = await mountWizard("remote");
        expect(tile(w).attributes("data-kind")).toBe(kind);
        expect(text(w, "channel-state-ios")).toBe(state);
        expect(text(w, "channel-open-ios")).toBe(button);
      });

      it("lays the road out for a fresh setup: what to prepare, the guide, the three steps", async () => {
        const w = await mountWizard("remote");
        expect(text(w, "ios-tile-needs")).toContain("Needs iOS 17+ or Android 10+");
        expect(text(w, "ios-tile-guide")).toContain("Setup guide");
        expect(stepClasses(w, 1)).toContain("current");
        expect(stepClasses(w, 2)).toContain("upcoming");
        expect(stepClasses(w, 3)).toContain("upcoming");
        expect(stepText(w, 1)).toContain(message("settings.channels.ios.step.broker"));
        expect(stepText(w, 1)).toContain("Direct or via a broker");
        expect(stepText(w, 2)).toContain(message("settings.channels.ios.step.app"));
        expect(stepText(w, 2)).toContain("Install via TestFlight or APK");
        expect(stepText(w, 3)).toContain(message("settings.channels.ios.step.pair"));
        expect(stepText(w, 3)).toContain("Scan, compare codes");
      });

      it("offers the same mobile installs without changing setup progress", async () => {
        ipc.iosPairQr.mockResolvedValue('<svg id="qr"></svg>');
        const w = await mountWizard("remote");
        await click(w, "ios-tile-install");
        expect(text(w, "ios-join")).toContain("TestFlight");
        await click(w, "ios-join-android");
        expect(text(w, "ios-join")).toContain("direct APK");
        expect(ipc.iosPairQr).toHaveBeenLastCalledWith("https://github.com/Naituw/AskHuman/releases");
        expect(find(w, "ios-join-done").exists()).toBe(false);
        expect(stepClasses(w, 1)).toContain("current");
      });

      it("names what is still missing while the setup is incomplete", async () => {
        payload = settings({ ios: true });
        const w = await mountWizard("remote");
        expect(find(w, "ios-tile-needs").exists()).toBe(true);
        expect(stepClasses(w, 1)).toContain("current");
      });

      it("says how far the person got: the broker done, naming it, and the phone next", async () => {
        setUp();
        gatewayValue = gateway();
        const w = await mountWizard("remote");
        expect(stepClasses(w, 1)).toContain("done");
        expect(stepText(w, 1)).toContain("EMQX Cloud · Connected");
        expect(stepClasses(w, 2)).toContain("current");
        expect(stepText(w, 2)).toContain("Install via TestFlight or APK");
        expect(stepClasses(w, 3)).toContain("upcoming");
        // Once it is set up there is nothing left to prepare.
        expect(find(w, "ios-tile-needs").exists()).toBe(false);
      });

      it("shows a Direct listener as connected without broker credentials", async () => {
        payload = settings({ ios: true });
        payload.config.channels.ios.mode = "direct";
        gatewayValue = gateway({ via: "direct", bonjour: true });
        const w = await mountWizard("remote");
        expect(stepText(w, 1)).toContain("Direct mode · Connected");
        expect(stepClasses(w, 2)).toContain("current");
        expect(find(w, "ios-tile-needs").exists()).toBe(false);
      });

      it("names a self-hosted broker by its host", async () => {
        setUp({ iosHost: "mqtt.example.com" });
        gatewayValue = gateway();
        const w = await mountWizard("remote");
        expect(stepText(w, 1)).toContain("mqtt.example.com · Connected");
      });

      it("shows the broker's error under the steps", async () => {
        setUp();
        gatewayValue = gateway({ connected: false, lastError: "authentication failed" });
        const w = await mountWizard("remote");
        expect(text(w, "ios-tile-issue")).toBe("Broker not connected: authentication failed");
        expect(stepClasses(w, 1)).toContain("current");
      });

      it("shows no error while the broker has not answered yet", async () => {
        setUp();
        gatewayValue = gateway({ connected: false });
        const w = await mountWizard("remote");
        expect(find(w, "ios-tile-issue").exists()).toBe(false);
        expect(text(w, "channel-state-ios")).toBe("Set up");
      });

      it("shrinks to the phones' names once a phone is paired, counting only the ones in use", async () => {
        setUp();
        gatewayValue = gateway({
          phones: [
            phone("Alice's iPhone"),
            phone("Alice's iPad", { aliasName: "Desk iPad" }),
            phone("Not confirmed", { state: "pendingConfirm" }),
          ],
        });
        const w = await mountWizard("remote");
        expect(text(w, "channel-state-ios")).toBe("Ready · 2 phones");
        expect(text(w, "ios-tile-phones")).toBe("Alice's iPhone · Desk iPad");
        expect(find(w, "ios-tile-steps").exists()).toBe(false);
        expect(find(w, "ios-tile-needs").exists()).toBe(false);
        // Nothing left to hand to an Agent.
        expect(find(w, "ios-tile-agent").exists()).toBe(false);
        expect(tile(w).classes()).toContain("ok");
      });

      it("is a plain colour for the states that need a look and for the ones that do not", async () => {
        const off = await mountWizard("remote");
        expect(tile(off).classes()).not.toContain("warn");
        expect(tile(off).classes()).not.toContain("ok");
        off.unmount();
        wrappers.length = 0;

        setUp();
        gatewayValue = gateway();
        const waiting = await mountWizard("remote");
        expect(tile(waiting).classes()).toContain("warn");
      });

      it("does not ask the daemon while the channel is off, and asks it once it is on", async () => {
        const off = await mountWizard("remote");
        expect(ipc.iosOp).not.toHaveBeenCalled();
        off.unmount();
        wrappers.length = 0;

        setUp();
        await mountWizard("remote");
        expect(ipc.iosOp).toHaveBeenCalledWith({ op: "state" });
      });

      it("shows a daemon that cannot answer as set up, without a connection to speak of", async () => {
        setUp();
        ipc.iosOp.mockRejectedValue(new Error("daemon unavailable"));
        const w = await mountWizard("remote");
        expect(text(w, "channel-state-ios")).toBe("Set up");
        expect(find(w, "ios-tile-issue").exists()).toBe(false);
      });

      describe("the buttons", () => {
        it.each([
          ["off", () => {}, "remote/ios#channel-ios#start"],
          ["stopped", () => { payload = settings(IOS_SET_UP); }, "remote/ios#channel-ios#start"],
          ["incomplete", () => { payload = settings({ ios: true }); }, "remote/ios#channel-ios"],
          ["configured", () => setUp(), "remote/ios#channel-ios"],
          ["await", () => { setUp(); gatewayValue = gateway(); }, "remote/ios#channel-ios"],
          [
            "issue",
            () => { setUp(); gatewayValue = gateway({ connected: false, lastError: "refused" }); },
            "remote/ios#channel-ios",
          ],
          [
            "paired",
            () => { setUp(); gatewayValue = gateway({ phones: [phone("Alice's iPhone")] }); },
            "remote/ios#channel-ios",
          ],
        ])(
          "open the iOS card in Settings from the %s state; only a card that is off is started",
          async (_kind, arrange, target) => {
            arrange();
            const w = await mountWizard("remote");
            await click(w, "channel-open-ios");
            expect(ipc.openSettings).toHaveBeenCalledTimes(1);
            expect(ipc.openSettings).toHaveBeenCalledWith(target);
            // The tile only reads: opening the card saves nothing from this window.
            expect(saves).toHaveLength(0);
          },
        );

        it("open the setup guide in the interface language", async () => {
          const en = await mountWizard("remote");
          await click(en, "ios-tile-guide");
          expect(ipc.openPath).toHaveBeenLastCalledWith(
            "https://github.com/Naituw/AskHuman/blob/main/docs/wiki/ios-setup.en.md",
          );
          en.unmount();
          wrappers.length = 0;

          // The window takes its language from the saved settings.
          payload = settings();
          payload.config.general.language = "zh";
          const zhWizard = await mountWizard("remote");
          await click(zhWizard, "ios-tile-guide");
          expect(ipc.openPath).toHaveBeenLastCalledWith(
            "https://github.com/Naituw/AskHuman/blob/main/docs/wiki/ios-setup.md",
          );
        });

        it("show the prompt for an Agent in full, bring it into view, and fold it away again", async () => {
          const w = await mountWizard("remote");
          expect(find(w, "ios-agent-box").exists()).toBe(false);
          await click(w, "ios-tile-agent");
          expect(text(w, "ios-agent-prompt")).toBe(message("settings.channels.ios.agentPrompt"));
          expect(window.HTMLElement.prototype.scrollIntoView).toHaveBeenCalledTimes(1);
          // Handing over the prompt asks nothing of the daemon and changes nothing.
          expect(ipc.openSettings).not.toHaveBeenCalled();
          expect(saves).toHaveLength(0);

          await click(w, "ios-tile-agent");
          expect(find(w, "ios-agent-box").exists()).toBe(false);
        });

        it("copy only the prompt that is on screen, and only on a click", async () => {
          const writeText = vi.fn(async () => {});
          Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
          const w = await mountWizard("remote");
          await click(w, "ios-tile-agent");
          expect(writeText).not.toHaveBeenCalled();
          await click(w, "ios-agent-copy");
          expect(writeText).toHaveBeenCalledWith(message("settings.channels.ios.agentPrompt"));
        });
      });

      describe("the footer", () => {
        it("offers Skip while nothing is on, with the note about adding one later", async () => {
          const w = await mountWizard("remote");
          expect(find(w, "remote-skip").exists()).toBe(true);
          expect(find(w, "remote-continue").exists()).toBe(false);
          expect(find(w, "remote-skip-note").exists()).toBe(true);
        });

        it("offers Continue for the iOS app alone, as for an IM channel, and records no skip", async () => {
          setUp();
          gatewayValue = gateway();
          const w = await mountWizard("remote");
          expect(find(w, "remote-skip").exists()).toBe(false);
          expect(find(w, "remote-skip-note").exists()).toBe(false);
          await click(w, "remote-continue");
          expect(ipc.setupSkip).not.toHaveBeenCalled();
        });

        it("counts a channel that is on without being complete or working, as an IM one does", async () => {
          payload = settings({ ios: true });
          const incomplete = await mountWizard("remote");
          expect(find(incomplete, "remote-continue").exists()).toBe(true);
          incomplete.unmount();
          wrappers.length = 0;

          setUp();
          gatewayValue = gateway({ connected: false, lastError: "refused" });
          const issue = await mountWizard("remote");
          expect(find(issue, "remote-continue").exists()).toBe(true);
        });

        it("does not count a channel that is set up but off", async () => {
          payload = settings(IOS_SET_UP);
          const w = await mountWizard("remote");
          expect(find(w, "remote-skip").exists()).toBe(true);
        });
      });

      describe("coming back from Settings", () => {
        it("reads the saved channel again when the window gets focus, and the footer follows", async () => {
          const w = await mountWizard("remote");
          expect(text(w, "channel-state-ios")).toBe("Not set up");
          expect(find(w, "remote-skip").exists()).toBe(true);

          // The person turned the channel on in Settings and got the broker connected.
          setUp();
          gatewayValue = gateway();
          await comeBack();

          expect(text(w, "channel-state-ios")).toBe("Waiting for a phone");
          expect(stepClasses(w, 1)).toContain("done");
          expect(find(w, "remote-continue").exists()).toBe(true);
          expect(find(w, "remote-skip").exists()).toBe(false);
        });

        it("follows a phone that was paired meanwhile, and a channel that was turned off", async () => {
          setUp();
          gatewayValue = gateway();
          const w = await mountWizard("remote");
          expect(text(w, "channel-state-ios")).toBe("Waiting for a phone");

          gatewayValue = gateway({ phones: [phone("Alice's iPhone")] });
          await comeBack();
          expect(text(w, "channel-state-ios")).toBe("Ready · 1 phone");

          payload = settings(IOS_SET_UP);
          await comeBack();
          expect(text(w, "channel-state-ios")).toBe("Set up (off)");
          // Off again: the old answer of the daemon must not linger.
          expect(find(w, "ios-tile-phones").exists()).toBe(false);
          expect(find(w, "remote-skip").exists()).toBe(true);
        });

        it("leaves what is typed into an IM form alone, and saves the iOS channel as Settings left it", async () => {
          const w = await mountWizard("remote");
          await click(w, "channel-open-telegram");
          await get(w, "field-telegram-botToken").setValue("123:abc");
          await get(w, "field-telegram-chatId").setValue("42");

          setUp();
          await comeBack();
          expect((get(w, "field-telegram-botToken").element as HTMLInputElement).value).toBe("123:abc");
          expect((get(w, "field-telegram-chatId").element as HTMLInputElement).value).toBe("42");

          await emit("settings-updated", { theme: "dark" });
          await click(w, "channel-save");
          expect(saves).toHaveLength(1);
          expect(saves[0].ops).toEqual(telegramOps);
          expect(saves[0].actions.telegramToken).toEqual({ kind: "set", value: "123:abc" });
          expect(saves[0].actions.iosBrokerPassword).toEqual({ kind: "unchanged" });
        });

        it("keeps the stored password known, so the tile still counts the setup as complete", async () => {
          const w = await mountWizard("remote");
          expect(text(w, "channel-state-ios")).toBe("Not set up");
          setUp();
          await comeBack();
          expect(text(w, "channel-state-ios")).not.toBe("Incomplete");
          expect(tile(w).attributes("data-kind")).toBe("configured");
        });

        it("applies only the newest of two reads that overlap", async () => {
          const w = await mountWizard("remote");
          let release!: (value: SettingsPayload) => void;
          const slow = new Promise<SettingsPayload>((resolve) => {
            release = resolve;
          });
          setUp();
          gatewayValue = gateway();
          ipc.getSettings.mockImplementationOnce(() => slow).mockImplementation(async () => payload);

          window.dispatchEvent(new Event("focus")); // the first read waits
          window.dispatchEvent(new Event("focus")); // the second answers at once
          await flushPromises();
          expect(text(w, "channel-state-ios")).toBe("Waiting for a phone");

          // The first answer finally arrives, from before the channel was set up.
          release(settings());
          await flushPromises();
          expect(text(w, "channel-state-ios")).toBe("Waiting for a phone");
        });

        it("stops reading when the page is left", async () => {
          const w = await mountWizard("remote");
          await click(w, "step-done");
          const reads = ipc.getSettings.mock.calls.length;
          await comeBack();
          expect(ipc.getSettings.mock.calls.length).toBe(reads);
        });
      });
    });

    it("offers only Skip while no channel is on, and Skip records the decision and moves on", async () => {
      // Where no Agent task can start, there is no screen to stop at: Skip goes straight to Done.
      platform.supportsAgentTasks = false;
      const w = await mountWizard("remote");
      expect(find(w, "remote-continue").exists()).toBe(false);
      await click(w, "remote-skip");
      expect(ipc.setupSkip).toHaveBeenCalledWith("remote");
      expect(find(w, "done-summary").exists()).toBe(true);
    });

    it("moves on to the Agent-task screen from Skip, which needs no channel", async () => {
      const w = await mountWizard("remote");
      await click(w, "remote-skip");
      expect(ipc.setupSkip).toHaveBeenCalledWith("remote");
      expect(find(w, "tasks-page").exists()).toBe(true);
    });

    it("offers Continue, without recording a skip, once a channel is on", async () => {
      channelRows = [channelRow("slack", { enabled: true, configured: true })];
      // Where no Agent task can start, there is no offer to stop at: Continue goes straight to Done.
      platform.supportsAgentTasks = false;
      const w = await mountWizard("remote");
      expect(find(w, "remote-skip").exists()).toBe(false);
      await click(w, "remote-continue");
      expect(ipc.setupSkip).not.toHaveBeenCalled();
      expect(find(w, "done-summary").exists()).toBe(true);
    });

    describe("a channel's detail", () => {
      async function openTelegram(w: VueWrapper) {
        await click(w, "channel-open-telegram");
        expect(find(w, "channel-form-telegram").exists()).toBe(true);
      }

      it("shows the platform-side key points for that channel", async () => {
        const w = await mountWizard("remote");
        await openTelegram(w);
        expect(get(w, "channel-points").findAll("li")).toHaveLength(3);
      });

      it("saves the credentials and turns the channel on through the shared save", async () => {
        const w = await mountWizard("remote");
        await openTelegram(w);
        await get(w, "field-telegram-botToken").setValue("123:abc");
        await get(w, "field-telegram-chatId").setValue("42");
        const refreshes = ipc.setupChannelStatus.mock.calls.length;
        await click(w, "channel-save");

        expect(saves).toHaveLength(1);
        expect(saves[0].ops).toEqual(telegramOps);
        expect(saves[0].actions.telegramToken).toEqual({ kind: "set", value: "123:abc" });
        expect(find(w, "channel-saved").exists()).toBe(true);
        // The list's states are refreshed after the save.
        expect(ipc.setupChannelStatus.mock.calls.length).toBeGreaterThan(refreshes);
      });

      it("saves only Feishu when detection finishes after switching to Telegram", async () => {
        payload = settings({ secretsPresent: { feishuSecret: true } });
        payload.config.channels.feishu.appId = "sample-app";
        ipc.feishuDetectPrepare.mockResolvedValue("1234");
        let detected!: (id: string) => void;
        ipc.feishuDetectWait.mockImplementation(() => new Promise<string>(resolve => { detected = resolve; }));
        const w = await mountWizard("remote");
        await click(w, "channel-open-feishu");
        await click(w, "detect-feishu");
        await click(w, "channel-back");
        await openTelegram(w);
        await get(w, "field-telegram-botToken").setValue("partial");
        detected("sample-open-id");
        await flushPromises();

        expect(saves).toHaveLength(1);
        expect(saves[0].ops).toEqual([{ op: "set", path: "channels.feishu.openId", value: "sample-open-id" }]);
        expect(saves[0].actions.telegramToken).toEqual({ kind: "unchanged" });
        expect((get(w, "field-telegram-botToken").element as HTMLInputElement).value).toBe("partial");
      });

      it("keeps another channel's unfinished form and secret out of the save", async () => {
        const w = await mountWizard("remote");
        await click(w, "channel-open-feishu");
        await get(w, "field-feishu-appId").setValue("draft");
        await get(w, "field-feishu-appSecret").setValue("partial");
        await click(w, "channel-back");
        await openTelegram(w);
        await get(w, "field-telegram-botToken").setValue("123:abc");
        await get(w, "field-telegram-chatId").setValue("42");
        await click(w, "channel-save");
        expect(saves[0].ops).toEqual(telegramOps);
        expect(saves[0].actions.feishuSecret).toEqual({ kind: "unchanged" });
      });

      it("counts a secret that is already stored as filled", async () => {
        payload = settings({ secretsPresent: { telegramToken: true } });
        const w = await mountWizard("remote");
        await openTelegram(w);
        expect((get(w, "field-telegram-botToken").element as HTMLInputElement).placeholder).toBe("••••••••");
        await get(w, "field-telegram-chatId").setValue("42");
        await click(w, "channel-save");
        expect(find(w, "channel-missing").exists()).toBe(false);
        expect(saves).toHaveLength(1);
        expect(saves[0].actions.telegramToken).toEqual({ kind: "unchanged" });
        expect(saves[0].ops).toEqual(telegramOps);
      });

      it("refuses to save with a required field empty, and does not turn the channel on", async () => {
        const w = await mountWizard("remote");
        await openTelegram(w);
        await get(w, "field-telegram-botToken").setValue("123:abc");
        await click(w, "channel-save");
        expect(text(w, "channel-missing")).toBe("Fill in every required field first.");
        expect(saves).toHaveLength(0);
        expect(find(w, "channel-saved").exists()).toBe(false);
      });

      it("takes the channel back off when the save fails, so no later save carries it along", async () => {
        ipc.saveSettings.mockRejectedValueOnce(new Error("config is read-only"));
        const w = await mountWizard("remote");
        await openTelegram(w);
        await get(w, "field-telegram-botToken").setValue("123:abc");
        await get(w, "field-telegram-chatId").setValue("42");
        await click(w, "channel-save");
        expect(find(w, "channel-saved").exists()).toBe(false);
        expect(w.text()).toContain("config is read-only");

        await click(w, "step-done");
        await click(w, "finish");
        expect(ipc.saveSettings).toHaveBeenCalledOnce();
        expect(saves).toHaveLength(0);
        expect(ipc.setupFinish).toHaveBeenCalledOnce();
      });

      it("a retry after a failed save turns the channel on", async () => {
        ipc.saveSettings.mockRejectedValueOnce(new Error("config is read-only"));
        const w = await mountWizard("remote");
        await openTelegram(w);
        await get(w, "field-telegram-botToken").setValue("123:abc");
        await get(w, "field-telegram-chatId").setValue("42");
        await click(w, "channel-save");
        await click(w, "channel-save");
        expect(saves).toHaveLength(1);
        expect(saves[0].ops).toEqual(telegramOps);
        expect(saves[0].actions.telegramToken).toEqual({ kind: "set", value: "123:abc" });
        expect(find(w, "channel-saved").exists()).toBe(true);
        expect(w.text()).not.toContain("config is read-only");
      });

      it("tests the connection with the same call the settings page makes", async () => {
        const w = await mountWizard("remote");
        await openTelegram(w);
        await get(w, "field-telegram-botToken").setValue("123:abc");
        await get(w, "field-telegram-chatId").setValue("42");
        await click(w, "channel-test");
        expect(ipc.telegramTest).toHaveBeenCalledWith({ botToken: "123:abc", chatId: "42", apiBaseUrl: "" });
        expect(text(w, "channel-message")).toBe("Message delivered");
      });

      it("only channels with an auto-detect show the button", async () => {
        const w = await mountWizard("remote");
        await openTelegram(w);
        expect(find(w, "detect-telegram").exists()).toBe(false);
        await click(w, "channel-back");
        await click(w, "channel-open-slack");
        expect(find(w, "detect-slack").exists()).toBe(true);
        expect(get(w, "channel-points").findAll("li")).toHaveLength(5);
      });

      it("opens the channel's guide and its card in Settings", async () => {
        const w = await mountWizard("remote");
        await openTelegram(w);
        await click(w, "channel-guide");
        expect(ipc.openPath).toHaveBeenCalledWith(expect.stringContaining("telegram-setup.en.md"));
        await click(w, "channel-more");
        expect(ipc.openSettings).toHaveBeenCalledWith("remote/telegram");
      });

      it("goes back to the list", async () => {
        const w = await mountWizard("remote");
        await openTelegram(w);
        await click(w, "channel-back");
        expect(find(w, "remote-list").exists()).toBe(true);
        expect(find(w, "channel-form-telegram").exists()).toBe(false);
      });
    });
  });

  describe("the Agent-task screen", () => {
    function enabledSlack() {
      channelRows = [channelRow("slack", { enabled: true, configured: true })];
    }

    /** Leave the remote step the way the page lets this person: Continue with an IM channel, else Skip. */
    async function leaveRemoteStep(w: VueWrapper) {
      await click(w, find(w, "remote-continue").exists() ? "remote-continue" : "remote-skip");
    }

    /** Arrive at the screen with an IM channel on and the default Agent. */
    async function openScreen() {
      enabledSlack();
      const w = await mountWizard("remote");
      await leaveRemoteStep(w);
      return w;
    }

    /** Whether a channel or an Agent is drawn lit (set up) rather than greyed out. */
    const lit = (w: VueWrapper, id: string) => get(w, id).attributes("data-on") === "true";
    const drawn = (w: VueWrapper, list: "tasks-channels" | "tasks-agents") =>
      get(w, list)
        .findAll("li")
        .map((item) => item.attributes("data-testid"));

    it("is the screen after the remote step wherever the platform allows it, and only asks", async () => {
      const w = await openScreen();
      expect(find(w, "tasks-page").exists()).toBe(true);
      expect(find(w, "done-summary").exists()).toBe(false);
      // It belongs to the remote step: the bar keeps showing that one.
      expect(get(w, "step-remote").classes()).toContain("active");
      expect(get(w, "step-done").classes()).not.toContain("active");
      // The question is about allowing it, which is the one thing it asks.
      expect(get(w, "tasks-page").text()).toContain(message("setup.tasks.title"));
      expect(text(w, "tasks-lead")).toBe(message("setup.tasks.lead"));
      expect(text(w, "tasks-later")).toBe(message("setup.tasks.later"));
      expect(text(w, "tasks-enable")).toBe(message("setup.tasks.enable"));
      // Arriving turns nothing on, and nothing is checked: allowing is a permission, not a promise.
      expect(saves).toHaveLength(0);
      expect(ipc.agentTaskReadiness).not.toHaveBeenCalled();
      expect(ipc.agentTaskWorkspaces).not.toHaveBeenCalled();
    });

    it("draws the channels and the Agents, the set-up ones lit and the rest greyed out", async () => {
      payload = settings({ ios: true });
      enabledSlack();
      rowsValue = [
        row({ id: "claude", mode: "cli" }),
        row({ id: "codex", title: "Codex", mode: "mcp" }),
        row({ id: "cursor", title: "Cursor", mode: "none" }),
        row({ id: "antigravity", title: "Antigravity", mode: "mcp" }),
      ];
      const w = await mountWizard("remote");
      await click(w, "remote-continue");
      // One to a row: the phone app first, then the IM channels in the Settings order.
      expect(drawn(w, "tasks-channels")).toEqual([
        "tasks-channel-ios",
        "tasks-channel-feishu",
        "tasks-channel-telegram",
        "tasks-channel-dingding",
        "tasks-channel-slack",
      ]);
      expect(lit(w, "tasks-channel-ios")).toBe(true);
      expect(lit(w, "tasks-channel-slack")).toBe(true);
      expect(lit(w, "tasks-channel-feishu")).toBe(false);
      expect(lit(w, "tasks-channel-telegram")).toBe(false);
      expect(lit(w, "tasks-channel-dingding")).toBe(false);
      // The Agents a task can be created on: every family, Antigravity (through its App) included.
      expect(drawn(w, "tasks-agents")).toEqual([
        "tasks-agent-claude",
        "tasks-agent-codex",
        "tasks-agent-cursor",
        "tasks-agent-grok",
        "tasks-agent-antigravity",
        "tasks-agent-pi",
        "tasks-agent-dsh",
      ]);
      expect(lit(w, "tasks-agent-claude")).toBe(true);
      expect(lit(w, "tasks-agent-codex")).toBe(true);
      expect(lit(w, "tasks-agent-cursor")).toBe(false);
      expect(lit(w, "tasks-agent-grok")).toBe(false);
      expect(lit(w, "tasks-agent-antigravity")).toBe(true);
      expect(lit(w, "tasks-agent-pi")).toBe(false);
      expect(lit(w, "tasks-agent-dsh")).toBe(false);
      // What is greyed out gets one line saying it works once it is set up.
      expect(text(w, "tasks-dim-note")).toBe(message("setup.tasks.dimNote"));
    });

    it("still appears with nothing set up, everything greyed out: the switch is global and easy to miss later", async () => {
      rowsValue = [row({ id: "claude", mode: "none" })];
      const w = await mountWizard("remote");
      await click(w, "remote-skip");
      expect(ipc.setupSkip).toHaveBeenCalledWith("remote");
      expect(find(w, "tasks-page").exists()).toBe(true);
      for (const id of [
        "tasks-channel-ios",
        "tasks-channel-feishu",
        "tasks-channel-telegram",
        "tasks-channel-dingding",
        "tasks-channel-slack",
        "tasks-agent-claude",
        "tasks-agent-codex",
        "tasks-agent-cursor",
        "tasks-agent-grok",
        "tasks-agent-antigravity",
        "tasks-agent-pi",
      ]) {
        expect(lit(w, id)).toBe(false);
      }
      // It can still be allowed: the choice is saved at Done like any other.
      expect(isDisabled(w, "tasks-enable")).toBe(false);
    });

    it("draws the lit ones from what is saved when the step is left, not from what this window loaded", async () => {
      const w = await mountWizard("remote");
      // The iOS app is set up in a Settings window while the wizard stays open.
      payload = settings({ ios: true });
      await click(w, "remote-skip");
      expect(find(w, "tasks-page").exists()).toBe(true);
      expect(lit(w, "tasks-channel-ios")).toBe(true);
    });

    it.each([
      [
        "the feature is already on",
        () => {
          payload = settings({ agentTasks: true, daemonLifecycle: "keepalive" });
        },
      ],
      [
        "the person turned it down on an earlier run",
        () => {
          statusValue = status({ phoneTasksDeclined: true });
        },
      ],
      [
        "the platform cannot run Agent tasks",
        () => {
          platform.supportsAgentTasks = false;
        },
      ],
    ])("is skipped, straight to Done, when %s", async (_name, arrange) => {
      enabledSlack();
      arrange();
      const w = await mountWizard("remote");
      await click(w, "remote-continue");
      expect(find(w, "tasks-page").exists()).toBe(false);
      expect(find(w, "done-summary").exists()).toBe(true);
    });

    it("is not asked when Settings turned the feature on meanwhile, and keeps it on", async () => {
      const w = await mountWizard("remote");
      payload = settings({ ios: true, agentTasks: true, daemonLifecycle: "keepalive" });
      await click(w, "remote-skip");
      expect(find(w, "tasks-page").exists()).toBe(false);
      expect(text(w, "summary-tasks-state")).toBe(message("setup.done.tasksOn"));
      await click(w, "finish");
      expect(ipc.saveSettings).not.toHaveBeenCalled();
    });

    describe("Allow", () => {
      it("goes straight on to Done, and saves only there", async () => {
        const w = await openScreen();
        await click(w, "tasks-enable");
        expect(find(w, "tasks-page").exists()).toBe(false);
        expect(find(w, "done-summary").exists()).toBe(true);
        expect(saves).toHaveLength(0);
        expect(text(w, "summary-tasks-state")).toBe(message("setup.done.tasksOn"));
        // The feature pins the keep-running switch on, and Done saves both.
        expect(isChecked(w, "switch-b")).toBe(true);
        expect(isDisabled(w, "switch-b")).toBe(true);
        expect(text(w, "done-background")).toContain(message("setup.done.switchBLocked"));
        await click(w, "finish");
        expect(saves).toHaveLength(1);
        expect(saves[0].ops).toEqual(enableTasksOps);
      });

      it("works with no remote channel yet: Done says so, and still pins the keep-running switch", async () => {
        const w = await mountWizard("remote");
        await click(w, "remote-skip");
        await click(w, "tasks-enable");
        expect(text(w, "summary-tasks-state")).toBe(message("setup.done.tasksOnNoChannel"));
        // No channel is on, but the feature needs a resident daemon all the same.
        expect(isChecked(w, "switch-b")).toBe(true);
        expect(isDisabled(w, "switch-b")).toBe(true);
        await click(w, "finish");
        expect(saves[0].ops).toEqual(enableTasksOps);
      });

      it("is allowed even when no Agent could start a task: that is not checked here", async () => {
        rowsValue = [row({ id: "claude", mode: "none" })];
        const w = await mountWizard("remote");
        await click(w, "remote-skip");
        await click(w, "tasks-enable");
        expect(text(w, "summary-tasks-state")).toBe(message("setup.done.tasksOnNoChannel"));
        await click(w, "finish");
        expect(saves[0].ops).toEqual(enableTasksOps);
      });
    });

    describe("Not now", () => {
      it("keeps the feature off, remembers the answer and moves on to Done", async () => {
        const w = await openScreen();
        await click(w, "tasks-later");
        expect(ipc.setupSkip).toHaveBeenCalledWith("phoneTasks");
        expect(find(w, "done-summary").exists()).toBe(true);
        expect(text(w, "summary-tasks-state")).toBe(message("setup.done.tasksOff"));
        await click(w, "finish");
        expect(ipc.saveSettings).not.toHaveBeenCalled();
      });

      it("moves on even when the answer cannot be remembered", async () => {
        ipc.setupSkip.mockImplementation(async (domain: string) => {
          if (domain === "phoneTasks") throw new Error("disk full");
        });
        const w = await openScreen();
        await click(w, "tasks-later");
        expect(find(w, "done-summary").exists()).toBe(true);
        expect(text(w, "summary-tasks-state")).toBe(message("setup.done.tasksOff"));
      });

      it("is not asked again on a rerun, though Done still offers the way back", async () => {
        enabledSlack();
        statusValue = status({ phoneTasksDeclined: true });
        const w = await mountWizard("remote");
        await click(w, "remote-continue");
        expect(find(w, "tasks-page").exists()).toBe(false);
        await click(w, "summary-tasks-link");
        expect(find(w, "tasks-page").exists()).toBe(true);
      });
    });

    describe("from the step bar and the Done page", () => {
      it("jumping straight to Done leaves the question to the summary row", async () => {
        const w = await openScreen();
        await click(w, "step-done");
        expect(find(w, "tasks-page").exists()).toBe(false);
        expect(text(w, "summary-tasks-state")).toBe(message("setup.done.tasksOff"));
        // Nothing was allowed or turned down by leaving without an answer.
        expect(ipc.setupSkip).not.toHaveBeenCalledWith("phoneTasks");
        await click(w, "finish");
        expect(ipc.saveSettings).not.toHaveBeenCalled();
      });

      it("Done's row goes back to the screen, and Allow there is saved at Done", async () => {
        enabledSlack();
        const w = await mountWizard("done");
        await click(w, "summary-tasks-link");
        expect(find(w, "tasks-page").exists()).toBe(true);
        expect(get(w, "step-remote").classes()).toContain("active");
        await click(w, "tasks-enable");
        expect(text(w, "summary-tasks-state")).toBe(message("setup.done.tasksOn"));
        await click(w, "finish");
        expect(saves[0].ops).toEqual(enableTasksOps);
      });

      it("a feature that is already on opens on the same screen, and the step bar still leaves it", async () => {
        enabledSlack();
        payload = settings({ agentTasks: true, daemonLifecycle: "keepalive" });
        const w = await mountWizard("done");
        await click(w, "summary-tasks-link");
        expect(find(w, "tasks-page").exists()).toBe(true);
        await click(w, "step-remote");
        expect(find(w, "remote-list").exists()).toBe(true);
      });
    });

    describe("Rex terminal option", () => {
      it("is hidden off macOS or when Rex is not installed", async () => {
        rexAvailableValue = true;
        platform.isMac = false;
        const nonMac = await openScreen();
        expect(find(nonMac, "tasks-rex").exists()).toBe(false);
        expect(ipc.agentTaskTerminalStatus).not.toHaveBeenCalled();
        nonMac.unmount();
        wrappers.length = 0;

        platform.isMac = true;
        rexAvailableValue = false;
        const noRex = await openScreen();
        expect(find(noRex, "tasks-rex").exists()).toBe(false);
      });

      it("pre-selects Rex on macOS when available, shows it on Done, and saves it on top of adopted config", async () => {
        platform.isMac = true;
        rexAvailableValue = true;
        const w = await openScreen();
        expect(find(w, "tasks-rex").exists()).toBe(true);
        expect(isChecked(w, "tasks-rex-switch")).toBe(true);

        await click(w, "tasks-enable");
        expect(text(w, "summary-tasks-state")).toBe(message("setup.done.tasksOn"));
        expect(text(w, "summary-tasks-terminal")).toBe(message("setup.done.tasksTerminalRex"));

        // Another window saves iOS settings while Done is open; finish adopts it and still applies Rex.
        payload = settings({ ios: true, agentTasksTerminal: "system" });
        await click(w, "finish");
        expect(saves).toHaveLength(1);
        expect(saves[0].ops).toEqual([...enableTasksOps, { op: "set", path: "agentTasks.terminal", value: "rex" }]);
      });

      it("keeps the no-channel guidance alongside the Rex chip on Done", async () => {
        platform.isMac = true;
        rexAvailableValue = true;
        const w = await mountWizard("remote");
        await click(w, "remote-skip");
        await click(w, "tasks-enable");
        expect(text(w, "summary-tasks-state")).toBe(message("setup.done.tasksOnNoChannel"));
        expect(text(w, "summary-tasks-terminal")).toBe(message("setup.done.tasksTerminalRex"));
      });

      it("persists system terminal and hides the Rex chip when toggled off before Allow", async () => {
        platform.isMac = true;
        rexAvailableValue = true;
        const w = await openScreen();
        await get(w, "tasks-rex-switch").setValue(false);
        await click(w, "tasks-enable");
        expect(find(w, "summary-tasks-terminal").exists()).toBe(false);
        await click(w, "finish");
        expect(saves[0].ops).toEqual(enableTasksOps);
      });

      it("clears staged terminal on Not now without touching saved terminal", async () => {
        platform.isMac = true;
        rexAvailableValue = true;
        payload = settings({ agentTasks: false, agentTasksTerminal: "rex" });
        const w = await openScreen();
        await get(w, "tasks-rex-switch").setValue(false);
        await click(w, "tasks-later");
        expect(find(w, "summary-tasks-terminal").exists()).toBe(false);
        await click(w, "finish");
        expect(ipc.saveSettings).not.toHaveBeenCalled();
      });

      it("initializes from saved system terminal when reopened via Done's Change link", async () => {
        platform.isMac = true;
        rexAvailableValue = true;
        enabledSlack();
        payload = settings({
          agentTasks: true,
          agentTasksTerminal: "system",
          daemonLifecycle: "keepalive",
        });
        const w = await mountWizard("done");
        expect(find(w, "summary-tasks-terminal").exists()).toBe(false);

        await click(w, "summary-tasks-link");
        expect(isChecked(w, "tasks-rex-switch")).toBe(false);
        await click(w, "tasks-enable");
        expect(find(w, "summary-tasks-terminal").exists()).toBe(false);
        await click(w, "finish");
        expect(ipc.saveSettings).not.toHaveBeenCalled();
      });
    });
  });

  describe("page 3: done", () => {
    function enabledSlack() {
      channelRows = [channelRow("slack", { enabled: true, configured: true })];
    }

    /** The test ids of the summary chips that start with a prefix, in page order. */
    const chipIds = (w: VueWrapper, prefix: string) =>
      w.findAll(`[data-testid^="${prefix}"]`).map((chip) => chip.attributes("data-testid"));

    it("opens AskHuman without finishing setup, and hides that action in Classic mode", async () => {
      const w = await mountWizard("done");
      expect(text(w, "done-open-inbox")).toBe("Open AskHuman");
      await click(w, "done-open-inbox");
      expect(ipc.openInbox).toHaveBeenCalledOnce();
      expect(ipc.setupFinish).not.toHaveBeenCalled();
      expect(win.close).not.toHaveBeenCalled();
      payload.config.general.newWindowDesign = false;
      const classic = await mountWizard("done");
      expect(find(classic, "done-open-inbox").exists()).toBe(false);
    });

    it("summarises the Agents, the style, the channels and what is switched on", async () => {
      rowsValue = mixedRows();
      payload = settings({ style: "autonomous" });
      channelRows = [
        channelRow("slack", { enabled: true, configured: true }),
        channelRow("feishu", { enabled: true, configured: true }),
        channelRow("telegram", { enabled: false, configured: true }),
      ];
      capabilities = {
        lifecycle: { supported: true, enabled: true },
        permission: { supported: true, enabled: false },
        stop: { supported: true, enabled: true, installed: true },
      };
      const w = await mountWizard("done");
      // One chip per connected Agent, in the scan's order, each with the way it is connected.
      expect(chipIds(w, "summary-agent-")).toEqual([
        "summary-agent-claude",
        "summary-agent-grok",
        "summary-agent-codex",
      ]);
      expect(text(w, "summary-agent-claude")).toContain("Claude Code");
      expect(get(w, "summary-agent-claude").get("em").text()).toBe("CLI");
      expect(get(w, "summary-agent-grok").get("em").text()).toBe("MCP");
      expect(get(w, "summary-agent-codex").get("em").text()).toBe("CLI");
      expect(text(w, "summary-style")).toBe(message("settings.integration.collabAutonomous"));
      // Only channels that are on, in the order the remote page lists them.
      expect(chipIds(w, "summary-channel-")).toEqual(["summary-channel-feishu", "summary-channel-slack"]);
      expect(text(w, "summary-channel-slack")).toContain(message("settings.channels.slackTitle"));
      expect(text(w, "summary-channel-feishu")).toContain(message("settings.channels.feishuTitle"));
      expect(text(w, "summary-capabilities")).toContain("Lifecycle tracking · Stop confirmation");
      await click(w, "summary-adjust");
      expect(ipc.openSettings).toHaveBeenCalledWith("agents");
    });

    it("does not advertise Stop confirmation until its handler is installed", async () => {
      rowsValue = [row({ id: "antigravity", mode: "mcp" })];
      capabilities = {
        stop: { supported: true, enabled: true, installed: false },
      };
      const w = await mountWizard("done");
      expect(find(w, "summary-capabilities").exists()).toBe(false);
    });

    it("says none yet when nothing is configured, and hides the capabilities row", async () => {
      rowsValue = [row({ id: "claude", mode: "none" })];
      const w = await mountWizard("done");
      expect(text(w, "summary-agents")).toBe("None yet");
      expect(text(w, "summary-channels")).toBe(message("setup.done.channelsLater"));
      expect(chipIds(w, "summary-agent-")).toEqual([]);
      expect(chipIds(w, "summary-channel-")).toEqual([]);
      expect(find(w, "summary-capabilities").exists()).toBe(false);
    });

    it("still has the summary when the page is opened directly, before any scan", async () => {
      rowsValue = mixedRows();
      const w = await mountWizard("done");
      expect(text(w, "summary-agent-claude")).toContain("Claude Code");
      expect(get(w, "summary-agent-claude").get("em").text()).toBe("CLI");
    });

    it("offers the launch-at-login switch only where there is a tray, from the menu-bar mode", async () => {
      payload = settings({ menuBarIcon: "always" });
      const w = await mountWizard("done");
      expect(isChecked(w, "switch-a")).toBe(true);
      w.unmount();
      wrappers.length = 0;

      statusValue = status({ trayAvailable: false });
      const noTray = await mountWizard("done");
      expect(find(noTray, "switch-a").exists()).toBe(false);
      // Neither switch applies: the whole card goes.
      expect(find(noTray, "done-background").exists()).toBe(false);
    });

    it("offers the keep-running switch only once a channel is on, from the lifecycle mode", async () => {
      payload = settings({ daemonLifecycle: "keepalive" });
      const without = await mountWizard("done");
      expect(find(without, "switch-b").exists()).toBe(false);
      without.unmount();
      wrappers.length = 0;

      enabledSlack();
      const withChannel = await mountWizard("done");
      expect(isChecked(withChannel, "switch-b")).toBe(true);
    });

    it("keeps the keep-running switch on while the Agent-task feature depends on it", async () => {
      enabledSlack();
      payload = settings({ agentTasks: true });
      const w = await mountWizard("done");
      expect(isDisabled(w, "switch-b")).toBe(true);
    });

    describe("the iOS app as a remote channel", () => {
      it("lists the iOS app next to the IM channels that are on", async () => {
        enabledSlack();
        payload = settings({ ios: true });
        const w = await mountWizard("done");
        expect(chipIds(w, "summary-channel-")).toEqual(["summary-channel-slack", "summary-channel-ios"]);
        expect(text(w, "summary-channel-ios")).toContain(message("setup.remote.ios"));
      });

      it("is a remote channel by itself: the summary has it and the keep-running switch is offered", async () => {
        payload = settings({ ios: true, daemonLifecycle: "keepalive" });
        const w = await mountWizard("done");
        expect(chipIds(w, "summary-channel-")).toEqual(["summary-channel-ios"]);
        expect(text(w, "summary-channels")).not.toContain(message("setup.done.channelsLater"));
        expect(isChecked(w, "switch-b")).toBe(true);
        expect(text(w, "done-background")).toContain(message("setup.done.switchBDesc"));
      });
    });

    describe("the Agent-task row: reported here, decided on the Agent-task screen", () => {
      it("shows Not allowed with a way to the screen where it is asked, and no switch for it", async () => {
        enabledSlack();
        const w = await mountWizard("done");
        expect(text(w, "summary-tasks-state")).toBe(message("setup.done.tasksOff"));
        expect(get(w, "summary-tasks").classes()).toContain("none");
        expect(text(w, "summary-tasks-link")).toContain(message("setup.done.tasksEnable"));
        // The decision is not made on this page any more.
        expect(find(w, "switch-c").exists()).toBe(false);
        expect(text(w, "done-background")).not.toContain(message("setup.tasks.title"));
      });

      it("follows the saved setting, with a way to look at it again", async () => {
        enabledSlack();
        payload = settings({ agentTasks: true, daemonLifecycle: "keepalive" });
        const w = await mountWizard("done");
        expect(text(w, "summary-tasks-state")).toBe(message("setup.done.tasksOn"));
        expect(get(w, "summary-tasks").classes()).not.toContain("none");
        expect(text(w, "summary-tasks-link")).toContain(message("setup.done.tasksChange"));
      });

      it("is there with only the iOS app", async () => {
        payload = settings({ ios: true });
        const w = await mountWizard("done");
        expect(find(w, "summary-tasks").exists()).toBe(true);
      });

      it("is there without any remote channel: the switch is global, and a channel may come later", async () => {
        const w = await mountWizard("done");
        expect(find(w, "summary-tasks").exists()).toBe(true);
        expect(text(w, "summary-tasks-state")).toBe(message("setup.done.tasksOff"));
      });

      it("is there with no Agent connected: it is a permission, not a promise that one can start", async () => {
        enabledSlack();
        rowsValue = [row({ id: "claude", mode: "none" })];
        const w = await mountWizard("done");
        expect(find(w, "summary-tasks").exists()).toBe(true);
      });

      it("is left out where the platform cannot run Agent tasks", async () => {
        enabledSlack();
        platform.supportsAgentTasks = false;
        const w = await mountWizard("done");
        expect(find(w, "summary-tasks").exists()).toBe(false);
      });

      it("reports a feature that is on, and says when no channel can use it yet", async () => {
        rowsValue = [row({ id: "claude", mode: "none" })];
        payload = settings({ agentTasks: true, daemonLifecycle: "keepalive" });
        const without = await mountWizard("done");
        expect(text(without, "summary-tasks-state")).toBe(message("setup.done.tasksOnNoChannel"));
        without.unmount();
        wrappers.length = 0;

        enabledSlack();
        const withChannel = await mountWizard("done");
        expect(text(withChannel, "summary-tasks-state")).toBe(message("setup.done.tasksOn"));
      });

      it("keeps the keep-running switch as saved while the feature is not touched", async () => {
        enabledSlack();
        const w = await mountWizard("done");
        expect(isChecked(w, "switch-b")).toBe(false);
        expect(isDisabled(w, "switch-b")).toBe(false);
        await click(w, "finish");
        expect(ipc.saveSettings).not.toHaveBeenCalled();
      });

      it("leaves a feature that is on alone when Done is finished without touching it", async () => {
        payload = settings({ agentTasks: true, daemonLifecycle: "keepalive" });
        const w = await mountWizard("done");
        await click(w, "finish");
        expect(ipc.saveSettings).not.toHaveBeenCalled();
      });

      it("turning it off on the Agent-task screen lets the keep-running switch be chosen again", async () => {
        enabledSlack();
        payload = settings({ agentTasks: true, daemonLifecycle: "keepalive" });
        const w = await mountWizard("done");
        expect(isDisabled(w, "switch-b")).toBe(true);

        await click(w, "summary-tasks-link");
        await click(w, "tasks-later");
        expect(text(w, "summary-tasks-state")).toBe(message("setup.done.tasksOff"));
        expect(isDisabled(w, "switch-b")).toBe(false);
        // B goes back to what it was: the mode that is saved.
        expect(isChecked(w, "switch-b")).toBe(true);
        await get(w, "switch-b").setValue(false);
        await click(w, "finish");
        expect(saves[0].ops).toEqual([
          { op: "set", path: "general.daemonLifecycle", value: "activity" },
          { op: "set", path: "agentTasks.enabled", value: false },
        ]);
      });

      it("turning it off is saved even when no Agent is connected now", async () => {
        // Allowed on an earlier run, but nothing is connected now: the person can still turn it off.
        rowsValue = [row({ id: "claude", mode: "none" })];
        payload = settings({ agentTasks: true, daemonLifecycle: "keepalive" });
        const w = await mountWizard("done");
        await click(w, "summary-tasks-link");
        await click(w, "tasks-later");
        await click(w, "finish");
        expect(saves[0].ops).toEqual([{ op: "set", path: "agentTasks.enabled", value: false }]);
      });
    });

    describe("what another window saved while the wizard stayed open", () => {
      /** The Settings window saves a new state of the config; the wizard learns nothing until it asks. */
      const savedMeanwhile = (over: Parameters<typeof settings>[0]) => {
        payload = settings(over);
      };

      it("shows an iOS channel that was set up in Settings meanwhile, next to the Agent-task row", async () => {
        const w = await mountWizard("remote");
        savedMeanwhile({ ios: true });
        await click(w, "step-done");
        expect(find(w, "summary-channel-ios").exists()).toBe(true);
        expect(find(w, "summary-tasks").exists()).toBe(true);
      });

      it("shows the feature as on when Settings turned it on, and does not turn it off again", async () => {
        const w = await mountWizard("remote");
        savedMeanwhile({ ios: true, agentTasks: true, daemonLifecycle: "keepalive" });
        await click(w, "step-done");
        expect(text(w, "summary-tasks-state")).toBe(message("setup.done.tasksOn"));
        await click(w, "finish");
        expect(ipc.saveSettings).not.toHaveBeenCalled();
      });

      it("saves on top of what is saved now, so the iOS settings are not overwritten", async () => {
        const w = await mountWizard("done");
        // Settings enables the iOS channel after the wizard loaded its copy; Done is already open.
        savedMeanwhile({ ios: true });
        await click(w, "finish");
        expect(ipc.saveSettings).not.toHaveBeenCalled();
      });

      it("keeps the person's own choice over a newer saved value", async () => {
        payload = settings({ menuBarIcon: "active" });
        const w = await mountWizard("done");
        await get(w, "switch-a").setValue(true);
        savedMeanwhile({ menuBarIcon: "off" });
        await click(w, "finish");
        expect(saves[0].ops).toEqual([{ op: "set", path: "general.menuBarIcon", value: "always" }]);
      });
    });

    it.each([
      ["turns the menu bar on from the active mode", "active", true, "always"],
      ["leaves an off menu bar alone", "off", false, "off"],
      ["leaves an active menu bar alone", "active", false, "active"],
      ["relaxes an always menu bar to active when switched off", "always", false, "active"],
      ["keeps an always menu bar", "always", true, "always"],
    ])("Done %s", async (_name, initial, switchA, expected) => {
      payload = settings({ menuBarIcon: initial });
      const w = await mountWizard("done");
      await get(w, "switch-a").setValue(switchA);
      await click(w, "finish");
      if (expected === initial) expect(ipc.saveSettings).not.toHaveBeenCalled();
      else expect(saves[0].ops).toEqual([{ op: "set", path: "general.menuBarIcon", value: expected }]);
    });

    it.each([
      ["turns the keep-running mode on", "activity", true, "keepalive"],
      ["turns it back to activity when switched off", "keepalive", false, "activity"],
    ])("Done %s", async (_name, initial, switchB, expected) => {
      enabledSlack();
      payload = settings({ daemonLifecycle: initial });
      const w = await mountWizard("done");
      await get(w, "switch-b").setValue(switchB);
      await click(w, "finish");
      expect(saves[0].ops).toEqual([{ op: "set", path: "general.daemonLifecycle", value: expected }]);
    });

    it("leaves the lifecycle alone when no channel is on, and the menu bar alone without a tray", async () => {
      payload = settings({ menuBarIcon: "always", daemonLifecycle: "keepalive" });
      statusValue = status({ trayAvailable: false });
      const w = await mountWizard("done");
      await click(w, "finish");
      expect(ipc.saveSettings).not.toHaveBeenCalled();
    });

    it("finishes with zero settings writes when no decisions changed", async () => {
      const w = await mountWizard("done");
      await click(w, "finish");
      expect(ipc.saveSettings).not.toHaveBeenCalled();
      expect(ipc.setupFinish).toHaveBeenCalledOnce();
      expect(order).toEqual(["finish", "close"]);
    });

    it("saves the choices, then records the decision, then closes the window", async () => {
      const w = await mountWizard("done");
      await get(w, "switch-a").setValue(true);
      await click(w, "finish");
      expect(order).toEqual(["save", "finish", "close"]);
      expect(find(w, "finish-error").exists()).toBe(false);
    });

    it("stays open and says why when saving fails, without recording the decision", async () => {
      ipc.saveSettings.mockRejectedValueOnce(new Error("config is read-only"));
      const w = await mountWizard("done");
      await get(w, "switch-a").setValue(true);
      await click(w, "finish");
      expect(text(w, "finish-error")).toContain("config is read-only");
      expect(order).toEqual([]);
      expect(isDisabled(w, "finish")).toBe(false);
      await click(w, "finish");
      expect(order).toEqual(["save", "finish", "close"]);
    });

    it("stays open and says why when recording the decision fails", async () => {
      ipc.setupFinish.mockRejectedValueOnce(new Error("could not write the login item"));
      const w = await mountWizard("done");
      await click(w, "finish");
      expect(text(w, "finish-error")).toContain("could not write the login item");
      expect(win.close).not.toHaveBeenCalled();
    });
  });

  describe("optional checks", () => {
    /** The backend reports that a check ended. */
    const ended = (probeId: string, kind: string, outcome: string, extra: Record<string, unknown> = {}) =>
      emit("setup-probe-result", { probeId, kind, outcome, ...extra });
    const slackOn = () => {
      channelRows = [channelRow("slack", { enabled: true, configured: true })];
    };

    describe("the desktop popup check", () => {
      it.each([
        ["en", "only on this device", "The test was cancelled."],
        ["zh", "仅在本机", "本次测试已取消"],
      ] as const)("describes a local test and cancellation without assuming a window was closed (%s)", async (language, local, cancelled) => {
        payload.config.general.language = language;
        const w = await mountWizard("done");
        expect(text(w, "probe-popup")).toContain(local);
        await click(w, "probe-popup-start");
        await ended("probe-1", "popup", "cancelled");
        expect(text(w, "probe-popup-status")).toContain(cancelled);
      });

      it("starts the test question and follows it to its end", async () => {
        const w = await mountWizard("done");
        expect(find(w, "probe-popup-status").exists()).toBe(false);
        await click(w, "probe-popup-start");
        expect(probeStarts).toEqual([{ id: "probe-1", kind: "popup" }]);
        expect(text(w, "probe-popup-status")).toBe(message("setup.probe.popup.running"));
        // While it runs the button cancels it.
        expect(find(w, "probe-popup-start").exists()).toBe(false);
        expect(find(w, "probe-popup-cancel").exists()).toBe(true);

        await ended("probe-1", "popup", "ok");
        expect(text(w, "probe-popup-status")).toBe(message("setup.probe.popup.ok"));
        expect(get(w, "probe-popup-status").classes()).toContain("ok");
        // A finished check can be run again.
        expect(text(w, "probe-popup-start")).toBe(message("setup.probe.retry"));
      });

      it.each(["timeout", "cancelled", "failed"])("reports %s as a problem and still lets Done finish", async (outcome) => {
        const w = await mountWizard("done");
        await click(w, "probe-popup-start");
        await ended("probe-1", "popup", outcome);
        expect(text(w, "probe-popup-status")).toBe(message(`setup.probe.popup.${outcome}`));
        expect(get(w, "probe-popup-status").classes()).toContain("err");

        await click(w, "finish");
        expect(order).toEqual(["finish", "close"]);
      });

      it("says why a check could not even start", async () => {
        ipc.setupProbeStart.mockRejectedValueOnce(new Error("daemon is restarting"));
        const w = await mountWizard("done");
        await click(w, "probe-popup-start");
        expect(text(w, "probe-popup-status")).toBe(
          message("setup.probe.startFailed").replace("{error}", "Error: daemon is restarting"),
        );
        expect(get(w, "probe-popup-status").classes()).toContain("err");
      });

      it("cancel stops the check at the backend and brings the start button back", async () => {
        const w = await mountWizard("done");
        await click(w, "probe-popup-start");
        await click(w, "probe-popup-cancel");
        expect(ipc.setupProbeCancel).toHaveBeenCalledWith("probe-1");
        expect(find(w, "probe-popup-status").exists()).toBe(false);
        expect(text(w, "probe-popup-start")).toBe(message("setup.probe.popup.button"));
      });

      it("ignores the end of a check it did not start", async () => {
        const w = await mountWizard("done");
        await click(w, "probe-popup-start");
        await ended("somebody-else", "popup", "ok");
        expect(text(w, "probe-popup-status")).toBe(message("setup.probe.popup.running"));
      });
    });

    describe("the Agent check", () => {
      it("is offered only once an Agent is connected", async () => {
        rowsValue = [row({ id: "claude", mode: "none" })];
        const none = await mountWizard("done");
        expect(find(none, "probe-popup").exists()).toBe(true);
        expect(find(none, "probe-agent").exists()).toBe(false);
        none.unmount();
        wrappers.length = 0;

        rowsValue = [row({ id: "claude", mode: "cli" })];
        const connected = await mountWizard("done");
        expect(find(connected, "probe-agent").exists()).toBe(true);
      });

      it("is not offered in a Dev Instance, whose Agents talk to the everyday daemon", async () => {
        payload = settings({ readOnly: true });
        const w = await mountWizard("done");
        expect(find(w, "probe-agent").exists()).toBe(false);
      });

      it("names the Agent the question came from", async () => {
        rowsValue = [
          row({ id: "claude", title: "Claude Code", mode: "cli" }),
          row({ id: "codex", title: "Codex", mode: "cli" }),
        ];
        const w = await mountWizard("done");
        await click(w, "probe-agent-start");
        expect(probeStarts).toEqual([{ id: "probe-1", kind: "agent" }]);
        expect(text(w, "probe-agent-status")).toBe(message("setup.probe.agent.running"));

        await ended("probe-1", "agent", "ok", { agentKind: "codex" });
        expect(text(w, "probe-agent-status")).toBe("A question arrived from Codex. The connection works.");
      });

      it("lists what to look at when no Agent asked anything, and only then", async () => {
        const w = await mountWizard("done");
        await click(w, "probe-agent-start");
        expect(find(w, "probe-agent-checklist").exists()).toBe(false);
        await ended("probe-1", "agent", "timeout");
        expect(get(w, "probe-agent-checklist").findAll("li")).toHaveLength(5);

        await click(w, "probe-agent-start");
        await ended("probe-2", "agent", "failed");
        expect(find(w, "probe-agent-checklist").exists()).toBe(false);
      });

      it("does not depend on the popup check", async () => {
        const w = await mountWizard("done");
        await click(w, "probe-popup-start");
        await click(w, "probe-agent-start");
        await ended("probe-2", "agent", "timeout");
        expect(text(w, "probe-popup-status")).toBe(message("setup.probe.popup.running"));
        expect(find(w, "probe-agent-checklist").exists()).toBe(true);
      });
    });

    describe("the channel round trip", () => {
      async function openChannel(w: VueWrapper, id: string) {
        await click(w, `channel-open-${id}`);
        expect(find(w, `channel-form-${id}`).exists()).toBe(true);
      }

      it("is offered only for a channel that is saved and on", async () => {
        channelRows = [
          channelRow("telegram", { enabled: true, configured: false }),
          channelRow("dingding", { enabled: false, configured: true }),
          channelRow("slack", { enabled: true, configured: true }),
        ];
        const w = await mountWizard("remote");
        await openChannel(w, "telegram");
        expect(find(w, "probe-channel").exists()).toBe(false);
        await click(w, "channel-back");
        await openChannel(w, "dingding");
        expect(find(w, "probe-channel").exists()).toBe(false);
        await click(w, "channel-back");
        await openChannel(w, "slack");
        expect(find(w, "probe-channel").exists()).toBe(true);
      });

      it("runs for that channel and names it in what it says", async () => {
        slackOn();
        const w = await mountWizard("remote");
        await openChannel(w, "slack");
        await click(w, "probe-channel-start");
        expect(probeStarts).toEqual([{ id: "probe-1", kind: "channel", channel: "slack" }]);
        const params = { channel: message("settings.channels.slackTitle") };
        expect(text(w, "probe-channel-status")).toBe(
          message("setup.probe.channel.running").replace("{channel}", params.channel),
        );

        await ended("probe-1", "channel", "ok", { channel: "slack" });
        expect(text(w, "probe-channel-status")).toBe(
          message("setup.probe.channel.ok").replace("{channel}", params.channel),
        );
      });

      it("shows a failed round trip as a problem with the hint for it", async () => {
        slackOn();
        const w = await mountWizard("remote");
        await openChannel(w, "slack");
        await click(w, "probe-channel-start");
        await ended("probe-1", "channel", "timeout", { channel: "slack" });
        expect(text(w, "probe-channel-status")).toBe(message("setup.probe.channel.timeout"));
        expect(get(w, "probe-channel-status").classes()).toContain("err");
      });

      it("is stopped, and forgotten, when the form is left", async () => {
        slackOn();
        const w = await mountWizard("remote");
        await openChannel(w, "slack");
        await click(w, "probe-channel-start");
        await click(w, "channel-back");
        expect(ipc.setupProbeCancel).toHaveBeenCalledWith("probe-1");
        await openChannel(w, "slack");
        expect(find(w, "probe-channel-status").exists()).toBe(false);
      });

      it("is stopped when the wizard moves to another page", async () => {
        slackOn();
        const w = await mountWizard("remote");
        await openChannel(w, "slack");
        await click(w, "probe-channel-start");
        await click(w, "step-done");
        expect(ipc.setupProbeCancel).toHaveBeenCalledWith("probe-1");
      });
    });

    describe("leaving the wizard", () => {
      it("stops a running check when Done is clicked, and still finishes", async () => {
        const w = await mountWizard("done");
        await click(w, "probe-popup-start");
        await click(w, "finish");
        expect(ipc.setupProbeCancel).toHaveBeenCalledWith("probe-1");
        expect(order).toEqual(["finish", "close"]);
      });

      it("does not stop a check that already ended", async () => {
        const w = await mountWizard("done");
        await click(w, "probe-popup-start");
        await ended("probe-1", "popup", "ok");
        await click(w, "finish");
        expect(ipc.setupProbeCancel).not.toHaveBeenCalled();
      });

      it("stops running checks when the window is hidden or closed", async () => {
        const w = await mountWizard("done");
        await click(w, "probe-popup-start");
        window.dispatchEvent(new Event("pagehide"));
        expect(ipc.setupProbeCancel).toHaveBeenCalledWith("probe-1");
        await flushPromises();
        expect(find(w, "probe-popup-status").exists()).toBe(false);
      });

      it("stops running checks when the view is torn down", async () => {
        const w = await mountWizard("done");
        await click(w, "probe-popup-start");
        w.unmount();
        wrappers.length = 0;
        expect(ipc.setupProbeCancel).toHaveBeenCalledWith("probe-1");
      });
    });
  });
});
