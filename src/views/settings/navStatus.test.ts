// @vitest-environment node
// What the sidebar says besides the names: a count on the Agents row, an orange dot on a page with
// something wrong inside, and a small state dot on each sub-page. Pure rules over the window's state.
import { describe, expect, it } from "vitest";
import type { AgentId, AgentModeStatus, AppConfig } from "../../lib/types";
import type { ChannelState } from "../setup/channelDefs";
import { config as baseConfig } from "../setup/setup.testkit";
import { modeStatus } from "./integration.testkit";
import { AGENT_IDS, DEFAULT_LIMITS, type ImChannelId } from "./nav";
import { agentsNeedingAttention, agentsToUpdate, buildNavStatus, type NavStatusInput } from "./navStatus";

const allNone = () =>
  Object.fromEntries(AGENT_IDS.map((id) => [id, modeStatus({ mode: "none" })])) as Record<AgentId, AgentModeStatus>;

function input(over: Partial<NavStatusInput> = {}): NavStatusInput {
  return {
    config: baseConfig(),
    limits: DEFAULT_LIMITS,
    modes: allNone(),
    modeReadError: {},
    piVersionLoading: false,
    modeLoading: new Set(),
    channelState: () => "unconfigured",
    updateAvailable: false,
    ...over,
  };
}

const states = (byId: Partial<Record<ImChannelId, ChannelState>>) => (id: ImChannelId) => byId[id] ?? "unconfigured";
const stale = (over: Partial<AgentModeStatus> = {}) => modeStatus({ needsUpdate: true, hookNeedsUpdate: true, ...over });
const tooOldCodex = () =>
  modeStatus({ mode: "mcp", agentVersion: "0.140.0", minimumVersion: "0.144.1", versionSupported: false });

describe("agentsToUpdate", () => {
  it("lists the Agents with an update to apply, in the sidebar's order", () => {
    const modes = allNone();
    modes.pi = stale({ mode: "cli", mcpSupported: false, runtimeArtifactKind: "extension" });
    modes.cursor = stale();
    modes.codex = modeStatus({ mode: "mcp" });
    expect(agentsToUpdate({ modes, modeReadError: {}, piVersionLoading: false })).toEqual(["cursor", "pi"]);
  });

  it("includes an Agent that is off but left something out of date behind", () => {
    const modes = allNone();
    modes.grok = modeStatus({ mode: "none", needsUpdate: true });
    expect(agentsToUpdate({ modes, modeReadError: {}, piVersionLoading: false })).toEqual(["grok"]);
  });

  it("leaves out an Agent whose status could not be read", () => {
    const modes = allNone();
    modes.claude = stale();
    expect(agentsToUpdate({ modes, modeReadError: { claude: true }, piVersionLoading: false })).toEqual([]);
  });
});

describe("agentsNeedingAttention", () => {
  it("includes an Agent too old, one whose status cannot be read, and one with an update", () => {
    const modes = allNone();
    modes.codex = tooOldCodex();
    modes.claude = stale();
    modes.cursor = modeStatus({ mode: "cli" });
    expect(agentsNeedingAttention({ modes, modeReadError: { antigravity: true }, piVersionLoading: false })).toEqual([
      "claude",
      "codex",
      "antigravity",
    ]);
  });

  it("does not judge Pi's version while the probe runs", () => {
    const modes = allNone();
    modes.pi = modeStatus({
      mode: "cli",
      mcpSupported: false,
      runtimeArtifactKind: "extension",
      versionSupported: false,
      minimumVersion: "0.82.0",
    });
    expect(agentsNeedingAttention({ modes, modeReadError: {}, piVersionLoading: true })).toEqual([]);
    expect(agentsNeedingAttention({ modes, modeReadError: {}, piVersionLoading: false })).toEqual(["pi"]);
  });
});

describe("buildNavStatus", () => {
  it("says nothing of a window where nothing is set up, and shows every sub-page off", () => {
    const status = buildNavStatus(input());
    expect(status.counts).toEqual({});
    expect(status.attention).toEqual({});
    for (const id of AGENT_IDS) expect(status.dots[`agents/${id}`], id).toBe("off");
    for (const id of ["ios", "feishu", "telegram", "dingding", "slack", "tasks"]) {
      expect(status.dots[`remote/${id}`], id).toBe("off");
    }
  });

  describe("the Agents", () => {
    it("shows an integrated Agent as working", () => {
      const modes = allNone();
      modes.claude = modeStatus({ mode: "cli" });
      expect(buildNavStatus(input({ modes })).dots["agents/claude"]).toBe("ok");
    });

    it("counts the Agents to update on the row, and marks each one, without a dot on the row", () => {
      const modes = allNone();
      modes.cursor = stale();
      modes.claude = stale();
      modes.codex = modeStatus({ mode: "mcp" });
      const status = buildNavStatus(input({ modes }));
      expect(status.counts.agents).toBe(2);
      expect(status.attention.agents).toBeUndefined();
      expect(status.dots["agents/cursor"]).toBe("warn");
      expect(status.dots["agents/claude"]).toBe("warn");
      expect(status.dots["agents/codex"]).toBe("ok");
    });

    it("puts a dot, not a number, on the row for any other trouble", () => {
      const modes = allNone();
      modes.codex = tooOldCodex();
      const status = buildNavStatus(input({ modes }));
      expect(status.counts.agents).toBeUndefined();
      expect(status.attention.agents).toBe(true);
      expect(status.dots["agents/codex"]).toBe("warn");
    });

    it("keeps the number alone when there is an update as well as other trouble", () => {
      const modes = allNone();
      modes.cursor = stale();
      modes.codex = tooOldCodex();
      const status = buildNavStatus(input({ modes }));
      expect(status.counts.agents).toBe(1);
      expect(status.attention.agents).toBeUndefined();
      expect(status.dots["agents/codex"]).toBe("warn");
    });

    it("says nothing about the Agents before their status is read, rather than showing them all off", () => {
      const modes = allNone();
      modes.cursor = stale();
      const status = buildNavStatus(input({ modes, modeLoading: new Set(AGENT_IDS) }));
      expect(status.counts).toEqual({});
      expect(status.attention.agents).toBeUndefined();
      expect(Object.keys(status.dots).some((address) => address.startsWith("agents/"))).toBe(false);
    });

    it("says nothing about the Agents in a window that must not touch them", () => {
      const modes = allNone();
      modes.cursor = stale();
      const status = buildNavStatus(input({ modes, limits: { ...DEFAULT_LIMITS, everydayIntegrationsReadOnly: true } }));
      expect(status.counts).toEqual({});
      expect(Object.keys(status.dots).some((address) => address.startsWith("agents/"))).toBe(false);
      expect(status.dots["remote/ios"]).toBe("off");
    });
  });

  describe("Remote control", () => {
    it("shows the phone app by its switch", () => {
      expect(buildNavStatus(input({ config: baseConfig({ ios: true }) })).dots["remote/ios"]).toBe("ok");
      expect(buildNavStatus(input({ config: baseConfig({ ios: false }) })).dots["remote/ios"]).toBe("off");
    });

    it.each<[ChannelState, "ok" | "warn" | "off"]>([
      ["unconfigured", "off"],
      ["configuredOff", "off"],
      ["incomplete", "warn"],
      ["ready", "ok"],
      ["connected", "ok"],
      ["issue", "warn"],
    ])("shows an IM channel that is %s as %s", (state, dot) => {
      const status = buildNavStatus(input({ channelState: states({ slack: state }) }));
      expect(status.dots["remote/slack"]).toBe(dot);
      expect(status.attention.remote === true).toBe(dot === "warn");
    });

    it("puts a dot on the row when a channel needs a look, and not when they are only on or off", () => {
      expect(buildNavStatus(input({ channelState: states({ feishu: "issue" }) })).attention.remote).toBe(true);
      expect(
        buildNavStatus(input({ channelState: states({ feishu: "connected", telegram: "configuredOff" }) })).attention.remote,
      ).toBeUndefined();
    });

    it("shows Agent tasks by their switch, and has no dot for them where the platform has none", () => {
      expect(buildNavStatus(input({ config: baseConfig({ agentTasks: true }) })).dots["remote/tasks"]).toBe("ok");
      expect(buildNavStatus(input({ config: baseConfig({ agentTasks: false }) })).dots["remote/tasks"]).toBe("off");
      const none = buildNavStatus(input({ limits: { ...DEFAULT_LIMITS, supportsAgentTasks: false } }));
      expect(none.dots["remote/tasks"]).toBeUndefined();
    });

    it("has no dots before the config has loaded", () => {
      const status = buildNavStatus(input({ config: null as AppConfig | null }));
      expect(Object.keys(status.dots).some((address) => address.startsWith("remote/"))).toBe(false);
      expect(status.attention.remote).toBeUndefined();
    });
  });

  it("marks About when a newer version is available", () => {
    expect(buildNavStatus(input({ updateAvailable: true })).attention.about).toBe(true);
    expect(buildNavStatus(input({ updateAvailable: false })).attention.about).toBeUndefined();
  });
});
