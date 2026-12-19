// The Agents page: what is out of date across every Agent, the style Agents without their own follow,
// the list of Agents (each opens its page), and the prompt for one that is set up by hand.
import { mount } from "@vue/test-utils";
import { ref } from "vue";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../../i18n";
import type { AgentId, AgentModeStatus, AppConfig } from "../../../lib/types";
import { settings } from "../../setup/setup.testkit";
import { AGENT_DEFINITIONS, modeStatus, sessionTitleContext } from "../integration.testkit";
import AgentsHubPage from "./AgentsHubPage.vue";

const useSettingsContext = vi.hoisted(() => vi.fn());

vi.mock("../context", () => ({ useSettingsContext }));

interface Options {
  /** Statuses by Agent; an Agent not named is not integrated. */
  modes?: Partial<Record<AgentId, AgentModeStatus>>;
  readErrors?: Partial<Record<AgentId, boolean>>;
  update?: Partial<{ total: number; rule: number; hook: number; mcp: number; profiles: number }>;
  updateAllBusy?: boolean;
  loading?: boolean;
  piVersionProbing?: boolean;
  /** Agents that have a style of their own, as set on their page. */
  ownStyles?: Partial<Record<AgentId, "aligned" | "autonomous" | "custom">>;
}

function mountHub(options: Options = {}) {
  const modes = Object.fromEntries(
    AGENT_DEFINITIONS.map((agent) => [agent.id, options.modes?.[agent.id] ?? modeStatus({ mode: "none" })]),
  ) as Record<AgentId, AgentModeStatus>;
  const base = settings().config;
  for (const [agent, style] of Object.entries(options.ownStyles ?? {})) {
    base.general.agentCollaborationStyles = { ...base.general.agentCollaborationStyles, [agent]: { style } };
  }
  const context = {
    config: ref<AppConfig | null>(base),
    navigate: vi.fn(),
    AGENTS: AGENT_DEFINITIONS,
    modes: ref(modes),
    modeReadError: ref<Partial<Record<AgentId, boolean>>>(options.readErrors ?? {}),
    piVersionLoading: ref(options.piVersionProbing ?? false),
    modeLoading: ref(new Set(options.loading ? AGENT_DEFINITIONS.map(agent => agent.id) : [])),
    updateSummary: ref({ total: 0, rule: 0, hook: 0, mcp: 0, profiles: 0, ...options.update }),
    updateAllBusy: ref(options.updateAllBusy ?? false),
    updateAll: vi.fn(),
    collabBusy: ref({}),
    collabError: ref({}),
    collabMessage: ref({}),
    collabResults: ref({}),
    collabDefaults: ref({ aligned: "aligned body", autonomous: "autonomous body" }),
    collaborationSummary: vi.fn((id: AgentId) => `style of ${id}`),
    saveAgentCollaborationStyle: vi.fn(),
    retryCollaborationStyle: vi.fn(),
    ...sessionTitleContext(),
    prompt: ref(""),
    promptCopied: ref(false),
    promptVariant: ref<"cli" | "mcp">("cli"),
    promptSupportsCli: ref(true),
    promptSupportsMcp: ref(true),
    setPromptAgent: vi.fn(),
    setPromptVariant: vi.fn(),
    copyPrompt: vi.fn(),
    mcpExampleJson: "",
    mcpExampleToml: "",
    mcpJsonCopied: ref(false),
    mcpTomlCopied: ref(false),
    copyMcpExample: vi.fn(),
  };
  useSettingsContext.mockReturnValue(context);
  const wrapper = mount(AgentsHubPage, { global: { plugins: [i18n] } });
  return { wrapper, context };
}

const t = (key: string, params?: Record<string, unknown>) => i18n.global.t(key, params ?? {});
const rowOf = (wrapper: ReturnType<typeof mountHub>["wrapper"], id: AgentId) =>
  wrapper.get(`[data-testid="agent-row-${id}"]`);
const pills = (row: ReturnType<typeof rowOf>) => row.findAll(".sx-pill").map((pill) => pill.text());

describe("AgentsHubPage", () => {
  beforeEach(() => {
    i18n.global.locale.value = "en";
    useSettingsContext.mockReset();
  });

  it("is titled by its name, with no line under the title", () => {
    const { wrapper } = mountHub();
    expect(wrapper.get("h1").text()).toBe(t("settings.ui.nav.agents"));
    expect(wrapper.find(".sx-head-sub").exists()).toBe(false);
  });

  describe("the list", () => {
    it("has a row for every Agent, in order, with its mark and name", () => {
      const { wrapper } = mountHub();
      const rows = wrapper.findAll('#agents-list [data-testid^="agent-row-"]');
      expect(rows.map((row) => row.get(".sx-row-label").text())).toEqual(AGENT_DEFINITIONS.map((agent) => agent.title));
      expect(rows.map((row) => row.get(".brand-badge").attributes("data-badge"))).toEqual(
        AGENT_DEFINITIONS.map((agent) => agent.id),
      );
    });

    it("opens an Agent's page from its row", async () => {
      const { wrapper, context } = mountHub();
      await rowOf(wrapper, "codex").trigger("click");
      expect(context.navigate).toHaveBeenCalledWith({ page: "agents", child: "codex" });
    });

    it("says an Agent that is not integrated is off, and has no style to summarise", () => {
      const { wrapper, context } = mountHub();
      const row = rowOf(wrapper, "cursor");
      expect(pills(row)).toEqual([t("settings.integration.modeNone")]);
      expect(row.find(".sx-row-sub").exists()).toBe(false);
      expect(context.collaborationSummary).not.toHaveBeenCalled();
    });

    it("shows an integrated Agent's mode and its tag, and says nothing of a style it takes from the default", () => {
      const { wrapper, context } = mountHub({
        modes: { cursor: modeStatus({ mode: "cli" }), claude: modeStatus({ mode: "mcp" }) },
      });
      const cursor = rowOf(wrapper, "cursor");
      expect(pills(cursor)).toEqual([t("settings.integration.modeCli"), t("settings.integration.tag.integrated")]);
      expect(cursor.find(".sx-row-sub").exists()).toBe(false);
      expect(context.collaborationSummary).not.toHaveBeenCalled();
      expect(pills(rowOf(wrapper, "claude"))[0]).toBe(t("settings.integration.modeMcp"));
    });

    it("names the style of an integrated Agent only when it has one of its own", () => {
      const { wrapper } = mountHub({
        modes: { cursor: modeStatus({ mode: "cli" }), claude: modeStatus({ mode: "mcp" }), codex: modeStatus({ mode: "none" }) },
        ownStyles: { cursor: "autonomous", codex: "aligned" },
      });
      expect(rowOf(wrapper, "cursor").get(".sx-row-sub").text()).toBe(
        t("settings.integration.collabSummary", { style: "style of cursor" }),
      );
      expect(rowOf(wrapper, "claude").find(".sx-row-sub").exists()).toBe(false);
      // An Agent that is not integrated has no style to name, whatever was chosen before.
      expect(rowOf(wrapper, "codex").find(".sx-row-sub").exists()).toBe(false);
    });

    it("tags what needs a look: an update, a version, a policy, leftovers", () => {
      const { wrapper } = mountHub({
        modes: {
          claude: modeStatus({ needsUpdate: true, hookNeedsUpdate: true }),
          codex: modeStatus({ mode: "mcp", agentVersion: "0.140.0", minimumVersion: "0.144.1", versionSupported: false }),
          cursor: modeStatus({
            mode: "none",
            lifecycle: {
              enabled: false,
              preferenceConfigured: false,
              installed: true,
              outdated: false,
              supported: true,
              needsUpdate: true,
              cleanupRequired: true,
            },
          }),
        },
      });
      const tag = (agent: AgentId, key: string) => wrapper.find(`[data-testid="agent-tag-${agent}-${key}"]`);
      expect(tag("claude", "needsUpdate").text()).toBe("Update available");
      expect(tag("codex", "unsupportedVersion").text()).toBe("Version unsupported");
      expect(tag("cursor", "cleanup").text()).toBe("Needs cleanup");
      // Leftovers are a tag of their own: such an Agent is not also called "off".
      expect(pills(rowOf(wrapper, "cursor"))).toEqual(["Needs cleanup"]);
    });

    it("does not judge Pi's version while the probe is running", () => {
      const status = modeStatus({
        mode: "cli",
        mcpSupported: false,
        runtimeArtifactKind: "extension",
        versionSupported: false,
        minimumVersion: "0.82.0",
      });
      const probing = mountHub({ modes: { pi: status }, piVersionProbing: true });
      expect(probing.wrapper.find('[data-testid="agent-tag-pi-unsupportedVersion"]').exists()).toBe(false);
      const probed = mountHub({ modes: { pi: status } });
      expect(probed.wrapper.find('[data-testid="agent-tag-pi-unsupportedVersion"]').exists()).toBe(true);
    });

    it("shows an unreadable status as that and nothing else", () => {
      const { wrapper, context } = mountHub({
        modes: { antigravity: modeStatus({ mode: "mcp" }) },
        readErrors: { antigravity: true },
      });
      const row = rowOf(wrapper, "antigravity");
      expect(pills(row)).toEqual(["Status unreadable"]);
      expect(row.find(".sx-row-sub").exists()).toBe(false);
      expect(context.collaborationSummary).not.toHaveBeenCalledWith("antigravity");
    });

    it("keeps the rows navigable without showing an uninstalled state during loading", () => {
      const { wrapper } = mountHub({ loading: true });
      expect(rowOf(wrapper, "claude").text()).not.toContain(t("settings.integration.modeNone"));
      expect(wrapper.get("#agents-list").text()).toContain(t("common.loading"));
    });
  });

  describe("the updates waiting across Agents", () => {
    it("shows nothing when there are none", () => {
      expect(mountHub().wrapper.find('[data-testid="update-overview"]').exists()).toBe(false);
    });

    it("says what the updates are made of and offers to apply them all", async () => {
      const { wrapper, context } = mountHub({ update: { total: 5, rule: 2, hook: 1, mcp: 1, profiles: 1 } });
      const callout = wrapper.get('[data-testid="update-overview"]');
      expect(callout.text()).toContain(t("settings.integration.updatesAvailable"));
      expect(callout.text()).toContain(
        [
          `${t("settings.integration.rulesLabel")} ×2`,
          `${t("settings.integration.hookLabel")} ×1`,
          `${t("settings.integration.mcpConfigLabel")} ×1`,
          `${t("settings.integration.profiles.title")} ×1`,
        ].join(" · "),
      );
      await wrapper.get('[data-testid="update-all"]').trigger("click");
      expect(context.updateAll).toHaveBeenCalledTimes(1);
    });

    it("leaves out the kinds that have none", () => {
      const { wrapper } = mountHub({ update: { total: 1, hook: 1 } });
      const text = wrapper.get('[data-testid="update-overview"]').text();
      expect(text).toContain(`${t("settings.integration.hookLabel")} ×1`);
      expect(text).not.toContain(t("settings.integration.rulesLabel"));
      expect(text).not.toContain(t("settings.integration.mcpConfigLabel"));
    });

    it("locks the button while the updates are being applied", () => {
      const { wrapper } = mountHub({ update: { total: 1, rule: 1 }, updateAllBusy: true });
      expect(wrapper.get('[data-testid="update-all"]').attributes("disabled")).toBeDefined();
    });

    it("waits for the status to load before saying anything", () => {
      const { wrapper } = mountHub({ update: { total: 3, rule: 3 }, loading: true });
      expect(wrapper.find('[data-testid="update-overview"]').exists()).toBe(false);
    });
  });

  describe("the default collaboration style", () => {
    it("is chosen here for every Agent without its own, and saved at once", async () => {
      const { wrapper, context } = mountHub();
      const editor = wrapper.get("#collaboration-default");
      expect(editor.get(".seg.active").text()).toBe(t("settings.integration.collabAligned"));
      const autonomous = editor.findAll(".seg").find((seg) => seg.text() === t("settings.integration.collabAutonomous"))!;
      await autonomous.trigger("click");
      expect(context.saveAgentCollaborationStyle).toHaveBeenCalledWith(null, "autonomous", null);
    });
  });

  it("ends with the prompt for an Agent that is set up by hand, for no Agent in particular", () => {
    const { wrapper, context } = mountHub();
    expect(wrapper.find("#manual-integration").exists()).toBe(true);
    expect(context.setPromptAgent).toHaveBeenCalledWith("");
  });

  it("speaks Chinese when the interface is Chinese", () => {
    i18n.global.locale.value = "zh";
    const { wrapper } = mountHub({ modes: { cursor: modeStatus({ mode: "cli" }) } });
    expect(wrapper.get("h1").text()).toBe(t("settings.ui.nav.agents"));
    expect(pills(rowOf(wrapper, "cursor"))).toContain(t("settings.integration.tag.integrated"));
  });
});
