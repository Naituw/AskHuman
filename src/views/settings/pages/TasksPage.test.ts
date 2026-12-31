// Settings → Remote control → Agent tasks: the one switch the phone and the IM channels share, the terminal
// the tasks open in, the permission mode, the Agent readiness list (a matrix: one row per Agent, one fixed
// column per condition, a check where met and a cross button where missing; an Agent that cannot start tasks
// is a grey "Unsupported" row with dashes), the folders a task may start in, and the links to the new-task
// options that live on the Agents' own pages.
import { flushPromises, mount } from "@vue/test-utils";
import { ref } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../../i18n";
import { setConfigValue } from "../../../lib/configPatch";
import { copyToClipboard } from "../../../lib/clipboard";
import { saveAgentCollaborationSettings, type AntigravityLaunchStatus, type CursorLaunchStatus } from "../../../lib/ipc";
import type { AgentKind, AgentTaskReadiness, AgentTaskTerminalStatus, AppConfig } from "../../../lib/types";
import type { ReadinessIssue } from "../readiness";
import TasksPage from "./TasksPage.vue";

const useSettingsContext = vi.hoisted(() => vi.fn());

vi.mock("../context", () => ({ useSettingsContext }));
vi.mock("../../../lib/ipc", () => ({ saveAgentCollaborationSettings: vi.fn(async (settings) => settings) }));
vi.mock("../../../lib/clipboard", () => ({ copyToClipboard: vi.fn(async () => true) }));

function agent(
  kind: AgentKind,
  label: string,
  missing: ReadinessIssue[] = [],
  launchSupported = true,
): AgentTaskReadiness {
  const lacks = (what: ReadinessIssue) => missing.includes(what);
  return {
    kind,
    label,
    command: kind,
    executable: lacks("binary") ? null : `/usr/local/bin/${kind}`,
    version: null,
    binaryReady: !lacks("binary"),
    lifecycleReady: !lacks("lifecycle"),
    integrationReady: !lacks("integration"),
    integrationMode: "cli",
    ready: missing.length === 0,
    launchSupported,
    diagnostics: [],
  };
}

const AGENTS = [
  agent("claude", "Claude Code"),
  agent("codex", "Codex", ["lifecycle", "integration"]),
  agent("pi", "Pi", ["binary", "lifecycle", "integration"]),
];
// An Agent family that cannot start a task: it lacks everything, and nothing the person does changes
// that. (A synthetic row: every real family can start one.)
const ANTIGRAVITY = agent("antigravity", "Antigravity", ["binary", "lifecycle", "integration"], false);

const CONDITIONS: ReadinessIssue[] = ["binary", "lifecycle", "integration"];
const AGENT_ROWS = ".readiness-matrix .readiness-row:not(.readiness-head)";

interface MountOptions {
  agentCollaboration?: Partial<AppConfig["agentCollaboration"]>;
  busy?: boolean;
  enabled?: boolean;
  windows?: boolean;
  mac?: boolean;
  readOnly?: boolean;
  message?: string;
  permission?: string;
  workspaces?: unknown[];
  rexAvailable?: boolean;
  daemonService?: AgentTaskTerminalStatus["daemonService"];
  /** The handlers the window gives the page; without them the page saves the choice itself. */
  handlers?: boolean;
}

function mountPage(items: AgentTaskReadiness[] = AGENTS, options: MountOptions = {}) {
  const config = ref({
    general: { daemonLifecycle: "keepalive" },
    channels: { autoActivation: false, autoEndWatch: false },
    agentCollaboration: options.agentCollaboration,
    agentTasks: {
      enabled: options.enabled ?? true,
      permissionPrompt: options.permission ?? "ask",
      cursorMax: { policy: "enforce-off", plan: "auto" },
    },
    permissions: { codexRelaxedShell: false },
  } as unknown as AppConfig);
  const api = {
    config,
    rebaseDedicated: (path: string, value: unknown) => setConfigValue(config.value, path, value),
    isMac: ref(options.mac ?? true),
    isWindows: ref(options.windows ?? false),
    limits: ref({ everydayIntegrationsReadOnly: options.readOnly ?? false }),
    supportsAgentTasks: ref(true),
    navigate: vi.fn(),
    goTo: vi.fn(),
    persist: vi.fn(async () => {}),
    changeDaemonLifecycle: vi.fn(),
    toggleAgentTasks: vi.fn(),
    rexAvailable: ref(options.rexAvailable ?? true),
    daemonService: ref(options.daemonService),
    ...(options.handlers
      ? { changeAgentTaskTerminal: vi.fn(), changeRexSessionMode: vi.fn() }
      : {}),
    testAgentTaskTerminal: vi.fn(),
    taskSettingsBusy: ref(options.busy ?? false),
    taskSettingsMessage: ref(options.message ?? ""),
    refreshAgentTaskSettings: vi.fn(),
    taskReadiness: ref(items),
    taskWorkspaces: ref(options.workspaces ?? []),
    openReadinessIssue: vi.fn(),
    openWorkspacePanel: vi.fn(),
  };
  useSettingsContext.mockReturnValue(api);
  return { wrapper: mount(TasksPage, { global: { plugins: [i18n] } }), api };
}

describe("TasksPage: Agent readiness", () => {
  beforeEach(() => {
    // The Codex card teleports its session sheet into the settings window.
    document.body.innerHTML = '<div class="settings"></div>';
    i18n.global.locale.value = "en";
    useSettingsContext.mockReset();
  });

  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("lets users disable default worktree trust inheritance with tasks and collaboration off", async () => {
    const { wrapper } = mountPage(AGENTS, { enabled: false, agentCollaboration: { enabled: false } });
    const toggle = wrapper.get<HTMLInputElement>('[data-testid="task-inherit-worktree-trust"]');
    expect(toggle.isVisible()).toBe(true);
    expect(toggle.element.checked).toBe(true);

    await toggle.setValue(false);
    await flushPromises();
    expect(saveAgentCollaborationSettings).toHaveBeenCalledWith(
      { enabled: false, inheritWorktreeTrust: false },
      { enabled: false },
    );
    expect(toggle.element.checked).toBe(false);
  });

  it("shows each Agent as its badge, its name and one status tag", async () => {
    const { wrapper } = mountPage();
    await flushPromises();

    const rows = wrapper.findAll(AGENT_ROWS);
    expect(rows.map((row) => row.get(".brand-badge").attributes("data-badge"))).toEqual([
      "claude",
      "codex",
      "pi",
    ]);
    expect(rows.map((row) => row.get(".label").text())).toEqual([
      "Claude Code",
      "Codex",
      "Pi",
    ]);

    const ready = wrapper.get('[data-testid="readiness-tag-claude"]');
    expect(ready.text()).toBe("Ready");
    expect(ready.classes()).toEqual(expect.arrayContaining(["status-tag", "ok"]));
    for (const kind of ["codex", "pi"]) {
      const tag = wrapper.get(`[data-testid="readiness-tag-${kind}"]`);
      expect(tag.text(), kind).toBe("Not ready");
      expect(tag.classes(), kind).toEqual(expect.arrayContaining(["status-tag", "warn"]));
    }
  });

  it("gives every Agent the same three condition columns, under one localized header", async () => {
    const { wrapper } = mountPage();
    await flushPromises();

    const head = wrapper.get(".readiness-head");
    expect(head.findAll(".readiness-cell").map((cell) => cell.text())).toEqual([
      "CLI",
      "Lifecycle",
      "Integration",
    ]);
    // The header is decoration for the eye: each cell carries its own accessible name.
    expect(head.attributes("aria-hidden")).toBe("true");
    for (const row of wrapper.findAll(AGENT_ROWS)) {
      expect(row.findAll(".readiness-cell")).toHaveLength(CONDITIONS.length);
    }
  });

  it("shows a check where a condition is met and a cross button where it is missing, in column order", async () => {
    const { wrapper } = mountPage();
    await flushPromises();

    const cells = (kind: string) =>
      wrapper
        .findAll(`[data-testid="readiness-${kind}"] .readiness-cell`)
        .map((cell) => (cell.find(".readiness-fix").exists() ? "missing" : cell.find(".readiness-ok").exists() ? "met" : "?"));
    expect(cells("claude")).toEqual(["met", "met", "met"]);
    expect(cells("codex")).toEqual(["met", "missing", "missing"]);
    expect(cells("pi")).toEqual(["missing", "missing", "missing"]);

    // Only a missing condition is a button; the checks are not clickable.
    expect(wrapper.findAll('[data-testid="readiness-claude"] button')).toHaveLength(0);
    expect(wrapper.findAll('[data-testid="readiness-codex"] button')).toHaveLength(2);
    // No tick or cross glyph is printed as text: the marks are drawn.
    for (const row of wrapper.findAll(AGENT_ROWS)) expect(row.text()).not.toMatch(/[✓×]/);
  });

  it("names each mark for assistive technology and says what a cross does", async () => {
    const { wrapper } = mountPage();
    await flushPromises();

    expect(
      wrapper.get('[data-testid="readiness-claude"] .readiness-ok').attributes("aria-label"),
    ).toBe("Claude Code: CLI");

    const binary = wrapper.get('[data-testid="readiness-issue-pi-binary"]');
    const lifecycle = wrapper.get('[data-testid="readiness-issue-codex-lifecycle"]');
    const integration = wrapper.get('[data-testid="readiness-issue-codex-integration"]');
    expect(binary.attributes("aria-label")).toBe("Pi: CLI unavailable");
    expect(lifecycle.attributes("aria-label")).toBe("Codex: Lifecycle tracking not ready");
    expect(integration.attributes("aria-label")).toBe("Codex: Integration unavailable");
    expect(binary.attributes("title")).toBe("CLI unavailable · Go to the corresponding setting");
    expect(lifecycle.attributes("title")).toBe(
      "Lifecycle tracking not ready · Go to the corresponding setting",
    );
    expect(integration.attributes("title")).toBe(
      "Integration unavailable · Go to the corresponding setting",
    );
  });

  it("sends each missing condition to where it is fixed", async () => {
    const { wrapper, api } = mountPage();
    await flushPromises();

    await wrapper.get('[data-testid="readiness-issue-pi-binary"]').trigger("click");
    await wrapper.get('[data-testid="readiness-issue-codex-lifecycle"]').trigger("click");
    await wrapper.get('[data-testid="readiness-issue-codex-integration"]').trigger("click");
    expect(api.openReadinessIssue.mock.calls).toEqual([
      ["pi", "binary"],
      ["codex", "lifecycle"],
      ["codex", "integration"],
    ]);
  });

  it("shows an Agent that cannot start tasks as a grey tag with dashes, not as crosses to fix", async () => {
    const { wrapper } = mountPage([...AGENTS, ANTIGRAVITY]);
    await flushPromises();

    const tag = wrapper.get('[data-testid="readiness-tag-antigravity"]');
    expect(tag.text()).toBe("Unsupported");
    // Grey, like the Channels page's "not configured": not the orange of "Not ready".
    expect(tag.classes()).toEqual(expect.arrayContaining(["status-tag", "muted"]));
    expect(tag.classes()).not.toContain("warn");

    const row = wrapper.get('[data-testid="readiness-antigravity"]');
    const cells = row.findAll(".readiness-cell");
    expect(cells).toHaveLength(CONDITIONS.length);
    expect(cells.map((cell) => cell.text())).toEqual(["–", "–", "–"]);
    // Nothing to click, and no ready-check either: no condition applies.
    expect(row.findAll("button")).toHaveLength(0);
    expect(row.find(".readiness-ok").exists()).toBe(false);
    expect(row.find(".readiness-fix").exists()).toBe(false);
  });

  it("keeps the supported rows around an unsupported one exactly as they were", async () => {
    const { wrapper } = mountPage([...AGENTS, ANTIGRAVITY]);
    await flushPromises();

    expect(wrapper.get('[data-testid="readiness-tag-claude"]').text()).toBe("Ready");
    expect(wrapper.get('[data-testid="readiness-tag-pi"]').text()).toBe("Not ready");
    expect(wrapper.findAll('[data-testid="readiness-pi"] .readiness-fix')).toHaveLength(3);
  });

  it("has no legend under the matrix: the tags and the cells say it, whichever Agents are listed", async () => {
    const without = mountPage();
    await flushPromises();
    expect(without.wrapper.find("#task-readiness .sx-group-footer").exists()).toBe(false);

    const withOne = mountPage([...AGENTS, ANTIGRAVITY]);
    await flushPromises();
    expect(withOne.wrapper.find("#task-readiness .sx-group-footer").exists()).toBe(false);
  });

  it("speaks the language for the unsupported tag too", async () => {
    const { wrapper } = mountPage([...AGENTS, ANTIGRAVITY]);
    i18n.global.locale.value = "zh";
    await flushPromises();

    expect(wrapper.get('[data-testid="readiness-tag-antigravity"]').text()).toBe("暂不支持");
  });

  it("follows the language and the Agents the context reports", async () => {
    const { wrapper } = mountPage();
    i18n.global.locale.value = "zh";
    await flushPromises();

    expect(wrapper.get('[data-testid="readiness-tag-claude"]').text()).toBe("已就绪");
    expect(wrapper.get('[data-testid="readiness-tag-codex"]').text()).toBe("未就绪");
    expect(wrapper.get(".readiness-head").findAll(".readiness-cell").map((cell) => cell.text())).toEqual([
      "CLI",
      "生命周期",
      "集成",
    ]);
    expect(
      wrapper.get('[data-testid="readiness-issue-pi-lifecycle"]').attributes("aria-label"),
    ).toBe("Pi: 生命周期追踪未就绪");
  });

  it("shows no matrix, only the loading state, until the first readiness arrives", async () => {
    const { wrapper } = mountPage([], { busy: true });
    await flushPromises();

    expect(wrapper.find(".readiness-matrix").exists()).toBe(false);
    expect(wrapper.find("#task-readiness .sx-group-footer").exists()).toBe(false);
    expect(wrapper.find(".settings-section-loading").exists()).toBe(true);
  });
});

// The verdict on each row is the backend's (`startable`): the one the phone and IM act on, which also
// counts Codex's Desktop App and Cursor's Agents window. Such an Agent starts without its CLI, so the
// CLI's own columns are not crosses to fix.
describe("TasksPage: Agents that start in their app or window", () => {
  const CODEX_APP: AgentTaskReadiness = {
    ...agent("codex", "Codex", ["binary", "lifecycle"]),
    startable: true,
    startRoute: "desktop",
  };
  const CURSOR_WINDOW: AgentTaskReadiness = {
    ...agent("cursor", "Cursor", ["binary"]),
    startable: true,
    startRoute: "desktop",
  };
  const ANTIGRAVITY_APP: AgentTaskReadiness = {
    ...agent("antigravity", "Antigravity", ["binary", "lifecycle"]),
    startable: true,
    startRoute: "desktop",
  };

  beforeEach(() => {
    document.body.innerHTML = '<div class="settings"></div>';
    i18n.global.locale.value = "en";
    useSettingsContext.mockReset();
  });

  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("is Ready with the place it starts in, although its CLI is missing", async () => {
    const { wrapper } = mountPage([agent("claude", "Claude Code"), CODEX_APP, CURSOR_WINDOW]);
    await flushPromises();

    // A ready CLI needs no place named: the row is plainly Ready.
    expect(wrapper.get('[data-testid="readiness-tag-claude"]').text()).toBe("Ready");
    const codex = wrapper.get('[data-testid="readiness-tag-codex"]');
    expect(codex.text()).toBe("Ready · Desktop App");
    expect(codex.classes()).toEqual(expect.arrayContaining(["status-tag", "ok"]));
    expect(wrapper.get('[data-testid="readiness-tag-cursor"]').text()).toBe("Ready · Agents window");
  });

  it("names the Antigravity App as the place a task starts in", async () => {
    const { wrapper } = mountPage([ANTIGRAVITY_APP]);
    await flushPromises();

    const tag = wrapper.get('[data-testid="readiness-tag-antigravity"]');
    expect(tag.text()).toBe("Ready · Antigravity App");
    expect(tag.classes()).toEqual(expect.arrayContaining(["status-tag", "ok"]));
    // Its CLI's own conditions are not needed, so they are dashes and not crosses.
    expect(wrapper.find('[data-testid="readiness-skip-antigravity-binary"]').exists()).toBe(true);
    expect(wrapper.find(".readiness-fix").exists()).toBe(false);
  });

  it("shows the CLI's own conditions as dashes rather than crosses to fix", async () => {
    const { wrapper } = mountPage([CODEX_APP]);
    await flushPromises();

    const row = wrapper.get('[data-testid="readiness-codex"]');
    expect(row.findAll(".readiness-cell").map((cell) => cell.text())).toEqual(["–", "–", ""]);
    expect(row.find(".readiness-fix").exists()).toBe(false);
    const skipped = row.get('[data-testid="readiness-skip-codex-binary"]');
    expect(skipped.attributes("title")).toBe(i18n.global.t("settings.agentTasks.cliNotNeeded"));
    expect(skipped.attributes("aria-label")).toContain("Codex: CLI");
    // What is met is still a check: the integration is needed by the app route too.
    expect(row.findAll(".readiness-ok")).toHaveLength(1);
  });

  it("keeps a missing integration as a cross: the app or window route needs it as well", async () => {
    const odd: AgentTaskReadiness = {
      ...agent("cursor", "Cursor", ["binary", "integration"]),
      startable: true,
      startRoute: "desktop",
    };
    const { wrapper } = mountPage([odd]);
    await flushPromises();

    expect(wrapper.find('[data-testid="readiness-issue-cursor-integration"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="readiness-skip-cursor-integration"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="readiness-skip-cursor-binary"]').exists()).toBe(true);
  });

  it("leaves an Agent that starts through its CLI exactly as before", async () => {
    const { wrapper } = mountPage([{ ...agent("claude", "Claude Code"), startable: true, startRoute: "terminal" }]);
    await flushPromises();

    expect(wrapper.get('[data-testid="readiness-tag-claude"]').text()).toBe("Ready");
    expect(wrapper.find('[data-testid^="readiness-skip-"]').exists()).toBe(false);
    expect(wrapper.findAll('[data-testid="readiness-claude"] .readiness-ok')).toHaveLength(3);
  });

  it("takes the backend's verdict over the CLI's: a ready CLI whose routes are all unusable is Not ready", async () => {
    const { wrapper } = mountPage([{ ...agent("claude", "Claude Code"), startable: false, startRoute: null }]);
    await flushPromises();

    expect(wrapper.get('[data-testid="readiness-tag-claude"]').text()).toBe("Not ready");
  });

  it("speaks Chinese for the place it starts in", async () => {
    const { wrapper } = mountPage([CODEX_APP, CURSOR_WINDOW]);
    i18n.global.locale.value = "zh";
    await flushPromises();

    expect(wrapper.get('[data-testid="readiness-tag-codex"]').text()).toBe("就绪 · Desktop App");
    expect(wrapper.get('[data-testid="readiness-tag-cursor"]').text()).toBe("就绪 · Agents 窗口");
  });

  it("speaks Chinese for the Antigravity App too", async () => {
    const { wrapper } = mountPage([ANTIGRAVITY_APP]);
    i18n.global.locale.value = "zh";
    await flushPromises();

    expect(wrapper.get('[data-testid="readiness-tag-antigravity"]').text()).toBe("就绪 · Antigravity App");
  });
});

// Starts in its app, with a launch status on it: still nothing to explain.
const CODEX_APP_FOR_BLOCKERS: AgentTaskReadiness = {
  ...agent("codex", "Codex", ["binary"]),
  startable: true,
  startRoute: "desktop",
  launch: {
    preference: "desktop",
    target: "desktop",
    desktopAvailable: true,
    terminalAvailable: false,
    desktopReason: null,
    terminalReason: "cliNotDetected",
    integrated: true,
  },
};

// An Agent with two routes that has neither: the crosses only cover the CLI's side, so the row says
// why in both routes' words (the backend's launch status).
describe("TasksPage: why an Agent with two routes cannot start", () => {
  const STUCK_LAUNCH: CursorLaunchStatus = {
    preference: "terminal",
    target: null,
    desktopAvailable: false,
    terminalAvailable: false,
    desktopReason: "appNotRunning",
    terminalReason: "cliNotDetected",
    integrated: true,
  };
  const STUCK_CURSOR: AgentTaskReadiness = {
    ...agent("cursor", "Cursor", ["binary", "lifecycle"]),
    startable: false,
    startRoute: null,
    launch: STUCK_LAUNCH,
  };

  beforeEach(() => {
    document.body.innerHTML = '<div class="settings"></div>';
    i18n.global.locale.value = "en";
    useSettingsContext.mockReset();
  });

  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("names what each route lacks, the preferred route first, under the Agent's row", async () => {
    const { wrapper } = mountPage([STUCK_CURSOR]);
    await flushPromises();

    const item = wrapper.get('[data-testid="readiness-cursor"]');
    const note = item.get('[data-testid="readiness-blockers-cursor"]');
    expect(note.text()).toBe(
      [
        i18n.global.t("cursorDesktop.launch.reasons.cliNotDetected"),
        i18n.global.t("cursorDesktop.launch.reasons.appNotRunning"),
      ].join(i18n.global.t("desktop.reasonSeparator")),
    );
    // Part of the same item as the row, so the two stay together.
    expect(item.find(".readiness-row").exists()).toBe(true);
    expect(item.findAll(".readiness-fix").length).toBeGreaterThan(0);
  });

  it("names what keeps the Antigravity App and agy from starting a task, the App first", async () => {
    const stuck: AntigravityLaunchStatus = {
      preference: "desktop",
      target: null,
      desktopAvailable: false,
      terminalAvailable: false,
      desktopReason: "sidecarsNotAllowed",
      terminalReason: "cliNotDetected",
      integrated: true,
    };
    const { wrapper } = mountPage([
      { ...agent("antigravity", "Antigravity", ["binary"]), startable: false, startRoute: null, launch: stuck },
    ]);
    await flushPromises();

    expect(wrapper.get('[data-testid="readiness-blockers-antigravity"]').text()).toBe(
      [
        i18n.global.t("antigravityDesktop.launch.reasons.sidecarsNotAllowed"),
        i18n.global.t("antigravityDesktop.launch.reasons.cliNotDetected"),
      ].join(i18n.global.t("desktop.reasonSeparator")),
    );
  });

  it("puts the Desktop route first when that is the preference", async () => {
    const { wrapper } = mountPage([{ ...STUCK_CURSOR, launch: { ...STUCK_LAUNCH, preference: "desktop" } }]);
    await flushPromises();

    const note = wrapper.get('[data-testid="readiness-blockers-cursor"]').text();
    expect(note.indexOf(i18n.global.t("cursorDesktop.launch.reasons.appNotRunning"))).toBeLessThan(
      note.indexOf(i18n.global.t("cursorDesktop.launch.reasons.cliNotDetected")),
    );
  });

  it("says nothing for an Agent that can start, for one with the CLI alone, or without a launch status", async () => {
    const { wrapper } = mountPage([
      CODEX_APP_FOR_BLOCKERS,
      agent("pi", "Pi", ["binary", "lifecycle", "integration"]),
      { ...STUCK_CURSOR, launch: null },
    ]);
    await flushPromises();

    expect(wrapper.find('[data-testid^="readiness-blockers-"]').exists()).toBe(false);
  });
});

describe("TasksPage: the switch and the rest of the page", () => {
  beforeEach(() => {
    document.body.innerHTML = '<div class="settings"></div>';
    i18n.global.locale.value = "en";
    useSettingsContext.mockReset();
  });

  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("is titled by the page's name, with whether it is allowed as a tag beside it", async () => {
    const on = mountPage();
    await flushPromises();
    expect(on.wrapper.get("h1").text()).toBe("Agent tasks");
    expect(on.wrapper.get('[data-testid="tasks-state"]').text()).toBe("Allowed");
    expect(on.wrapper.get('[data-testid="tasks-state"]').classes()).toContain("ok");

    const off = mountPage(AGENTS, { enabled: false });
    await flushPromises();
    expect(off.wrapper.get('[data-testid="tasks-state"]').text()).toBe("Not allowed");
    expect(off.wrapper.get('[data-testid="tasks-state"]').classes()).toContain("muted");
  });

  it("has no line under its title and puts the how-it-works in the switch's tip", async () => {
    const { wrapper } = mountPage();
    await flushPromises();

    expect(wrapper.find(".sx-head-sub").exists()).toBe(false);
    expect(wrapper.get("#agent-tasks .sx-info").attributes("data-tip")).toContain("!new in Slack");
  });

  it("hands the switch to the shared handler, which asks for the confirmation, and keeps its price in the tip", async () => {
    const { wrapper, api } = mountPage(AGENTS, { enabled: false });
    await flushPromises();

    const toggle = wrapper.get<HTMLInputElement>('[data-testid="agent-tasks-switch"]');
    expect(toggle.element.checked).toBe(false);
    expect(wrapper.find("#agent-tasks .sx-row-sub").exists()).toBe(false);
    expect(wrapper.find("#agent-tasks .sx-group-footer").exists()).toBe(false);
    expect(wrapper.get("#agent-tasks .sx-info").attributes("data-tip")).toContain("starts automatically where supported");
    await toggle.setValue(true);
    expect(api.toggleAgentTasks).toHaveBeenCalledTimes(1);
  });

  it("shows only the switch and the terminal while the switch is off", async () => {
    const { wrapper } = mountPage(AGENTS, { enabled: false });
    await flushPromises();

    expect(wrapper.find("#agent-tasks").exists()).toBe(true);
    expect(wrapper.find("#task-terminal").exists()).toBe(true);
    for (const id of ["#task-permission", "#task-readiness", "#task-workspaces", "#task-launch"]) {
      expect(wrapper.find(id).exists(), id).toBe(false);
    }
    // Refreshing the readiness list only makes sense once there is one.
    expect(wrapper.findAll("#task-terminal button").map((b) => b.text())).not.toContain("Refresh");
  });

  describe("the terminal", () => {
    it("lets macOS users switch between Terminal.app and Rex and pick Rex session mode", async () => {
      const { wrapper, api } = mountPage();
      await flushPromises();

      const segmented = wrapper.get('[data-testid="agent-task-terminal"]');
      const buttons = segmented.findAll("button");
      expect(buttons.map((b) => b.text())).toEqual(["Terminal.app", "Rex"]);
      expect(wrapper.find('[data-testid="rex-session-mode-row"]').exists()).toBe(false);

      await buttons[1].trigger("click");
      expect(api.config.value.agentTasks.terminal).toBe("rex");
      expect(api.persist).toHaveBeenCalledTimes(1);
      expect(wrapper.find('[data-testid="rex-session-mode-row"]').exists()).toBe(true);

      const select = wrapper.get('[data-testid="rex-session-mode-row"] select');
      await select.setValue("shared");
      expect(api.config.value.agentTasks.rexSessionMode).toBe("shared");
      expect(api.persist).toHaveBeenCalledTimes(2);
    });

    it("leaves the change to the window's own handlers when it has them", async () => {
      const { wrapper, api } = mountPage(AGENTS, { handlers: true });
      await flushPromises();

      await wrapper.get('[data-testid="agent-task-terminal"]').findAll("button")[1].trigger("click");
      expect(api.changeAgentTaskTerminal).toHaveBeenCalledWith("rex");
      expect(api.persist).not.toHaveBeenCalled();
    });

    it("says when Rex was chosen but is not installed", async () => {
      const { wrapper } = mountPage(AGENTS, { rexAvailable: false });
      await flushPromises();
      expect(wrapper.find('[data-testid="rex-unavailable"]').exists()).toBe(false);

      await wrapper.get('[data-testid="agent-task-terminal"]').findAll("button")[1].trigger("click");
      expect(wrapper.get('[data-testid="rex-unavailable"]').text()).toContain("Rex");
    });

    it.each(["Windows", "Linux"])("hides all Rex controls on %s even with a saved Rex preference", async (os) => {
      const { wrapper, api } = mountPage(AGENTS, { windows: os === "Windows", mac: false, rexAvailable: false });
      api.config.value.agentTasks.terminal = "rex";
      await flushPromises();

      expect(wrapper.find('[data-testid="agent-task-terminal"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="rex-session-mode-row"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="rex-unavailable"]').exists()).toBe(false);
      expect(wrapper.find("#task-service").exists()).toBe(false);
      expect(wrapper.get("#task-terminal").text()).toContain("CLI terminal");
      await wrapper.get("#task-terminal .btn").trigger("click");
      expect(api.testAgentTaskTerminal).toHaveBeenCalledTimes(1);
    });

    it("refreshes the Agent list on request, and not while it is still working", async () => {
      const { wrapper, api } = mountPage();
      await flushPromises();
      const refresh = wrapper.findAll("#task-terminal button").find((b) => b.text() === "Refresh")!;
      await refresh.trigger("click");
      expect(api.refreshAgentTaskSettings).toHaveBeenCalledWith(true);

      const busy = mountPage(AGENTS, { busy: true });
      await flushPromises();
      expect(
        busy.wrapper.findAll("#task-terminal button").find((b) => b.text() === "Refresh")!.attributes("disabled"),
      ).toBeDefined();
    });
  });

  describe("Linux background service", () => {
    const systemd = { backend: "systemd", installed: true, enabled: true, supervised: false, linger: false } as const;

    it("distinguishes an enabled unit from active supervision and offers to copy the linger command", async () => {
      const { wrapper, api } = mountPage(AGENTS, { mac: false, daemonService: systemd });
      const service = wrapper.get("#task-service");
      expect(service.findAll(".sx-pill").map((pill) => pill.text())).toEqual(["Yes", "Yes", "No"]);
      expect(service.get("code").text()).toBe("loginctl enable-linger");
      await service.get("button").trigger("click");
      expect(copyToClipboard).toHaveBeenCalledWith("loginctl enable-linger");

      api.daemonService.value = { ...systemd, enabled: false, linger: null };
      await flushPromises();
      expect(service.findAll(".sx-pill").map((pill) => pill.text())).toEqual(["Yes", "No", "No"]);
      expect(service.text()).toContain(i18n.global.t("settings.agentTasks.lingerUnknown"));
      expect(service.find("button").exists()).toBe(false);
    });

    it("shows graphical autostart or manual startup without systemd linger instructions", async () => {
      const { wrapper, api } = mountPage(AGENTS, { mac: false, daemonService: { ...systemd, backend: "autostart" } });
      expect(wrapper.get("#task-service").text()).toContain(i18n.global.t("settings.agentTasks.serviceAutostart"));
      expect(wrapper.find("#task-service code").exists()).toBe(false);
      api.daemonService.value = { ...systemd, backend: "unsupported", installed: false, enabled: false };
      await flushPromises();
      expect(wrapper.get("#task-service").text()).toBe(i18n.global.t("settings.agentTasks.serviceUnsupported"));
      expect(wrapper.get('[data-testid="agent-tasks-switch"]').attributes("disabled")).toBeUndefined();
    });
  });

  describe("permission prompts", () => {
    it("saves the mode, and warns in red only for the one that skips every prompt", async () => {
      const { wrapper, api } = mountPage();
      await flushPromises();

      expect(wrapper.find("#task-permission .sx-sub-err").exists()).toBe(false);
      await wrapper.get("#task-permission select").setValue("yolo");
      expect(api.config.value.agentTasks.permissionPrompt).toBe("yolo");
      expect(api.persist).toHaveBeenCalledTimes(1);
      expect(wrapper.get("#task-permission .sx-sub-err").text()).toBe(i18n.global.t("settings.agentTasks.yoloWarning"));
    });
  });

  describe("workspaces", () => {
    it("counts the folders a task may start in and opens the panel that manages them", async () => {
      const { wrapper, api } = mountPage(AGENTS, { workspaces: [{ path: "/a" }, { path: "/b" }] });
      await flushPromises();

      expect(wrapper.get("#task-workspaces").text()).toContain(
        i18n.global.t("settings.agentTasks.workspaceCount", { n: 2 }),
      );
      await wrapper.get("#task-workspaces .btn").trigger("click");
      expect(api.openWorkspacePanel).toHaveBeenCalledTimes(1);
    });

    it("says it is loading while the list is on its way", async () => {
      const { wrapper } = mountPage(AGENTS, { busy: true });
      await flushPromises();
      expect(wrapper.get("#task-workspaces").text()).toContain("Loading");
    });
  });

  describe("how each Agent starts", () => {
    it("links every Agent to its own new-task launch section", async () => {
      const { wrapper, api } = mountPage();
      await flushPromises();

      const group = wrapper.get("#task-launch");
      expect(group.findAll(".sx-row").map((row) => row.text())).toEqual([
        "Cursor",
        "Claude Code",
        "Codex",
        "Grok",
        "Antigravity",
        "Pi",
        "DeepSeek Harness",
      ]);
      await wrapper.get('[data-testid="task-launch-cursor"]').trigger("click");
      expect(api.goTo).toHaveBeenLastCalledWith("agents/cursor#cursor-launch");
      await wrapper.get('[data-testid="task-launch-claude"]').trigger("click");
      expect(api.goTo).toHaveBeenLastCalledWith("agents/claude#claude-launch");
      await wrapper.get('[data-testid="task-launch-antigravity"]').trigger("click");
      expect(api.goTo).toHaveBeenLastCalledWith("agents/antigravity#antigravity-launch");
      await wrapper.get('[data-testid="task-launch-dsh"]').trigger("click");
      expect(api.goTo).toHaveBeenLastCalledWith("agents/dsh#dsh-launch");
    });

    it("keeps all Agents on non-Mac platforms (for CLI launch commands) and hides the list in read-only builds", async () => {
      const nonMac = mountPage(AGENTS, { mac: false });
      await flushPromises();
      expect(nonMac.wrapper.find('[data-testid="task-launch-codex"]').exists()).toBe(true);
      expect(nonMac.wrapper.find('[data-testid="task-launch-cursor"]').exists()).toBe(true);

      const readOnly = mountPage(AGENTS, { readOnly: true });
      await flushPromises();
      expect(readOnly.wrapper.find("#task-launch").exists()).toBe(false);
    });
  });

  it("shows the message the last action left, and nothing when there is none", async () => {
    const quiet = mountPage();
    await flushPromises();
    expect(quiet.wrapper.find('[data-testid="task-settings-message"]').exists()).toBe(false);

    const { wrapper } = mountPage(AGENTS, { message: "Terminal test sent." });
    await flushPromises();
    expect(wrapper.get('[data-testid="task-settings-message"]').text()).toBe("Terminal test sent.");
  });

  it("speaks Chinese when the interface is Chinese", async () => {
    i18n.global.locale.value = "zh";
    const { wrapper } = mountPage();
    await flushPromises();

    expect(wrapper.get("h1").text()).toBe("Agent 任务");
    expect(wrapper.get('[data-testid="tasks-state"]').text()).toBe("已允许");
    expect(wrapper.get("#task-permission").text()).toContain("权限与安全");
  });
});
