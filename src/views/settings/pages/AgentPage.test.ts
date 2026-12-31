// One Agent's page (Settings → Agents → <Agent>): the mode switch, what AskHuman installed and the
// capabilities that can be switched, the notices of the Agents that have them, the header tags, and
// the groups that belong to the Agent alone.
import { mount, type DOMWrapper, type VueWrapper } from "@vue/test-utils";
import { nextTick, ref } from "vue";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../../i18n";
import { setConfigValue } from "../../../lib/configPatch";
import type { AgentId, AgentModeStatus, AppConfig } from "../../../lib/types";
import {
  AGENT_DEFINITIONS as AGENTS,
  modeStatus,
  sessionTitleContext,
  sessionTitleSettings,
} from "../integration.testkit";
import { settings } from "../../setup/setup.testkit";
import { revealSettingsTarget } from "../targetAction";
import AgentPage from "./AgentPage.vue";

const useSettingsContext = vi.hoisted(() => vi.fn());
const saveAgentCollaborationSettings = vi.hoisted(() => vi.fn(async (settings) => settings));

vi.mock("../context", () => ({ useSettingsContext }));
vi.mock("../../../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../lib/ipc")>()),
  saveAgentCollaborationSettings,
}));
vi.mock("../CursorDesktopSettings.vue", () => ({ default: { template: '<div class="cursor-desktop-settings-stub"><slot name="launch" /></div>' } }));
vi.mock("../CursorMaxCard.vue", () => ({ default: { template: '<div class="cursor-max-stub" />' } }));
vi.mock("../CodexDesktopSettings.vue", () => ({ default: { template: '<div class="codex-desktop-settings-stub"><slot name="launch" /></div>' } }));
vi.mock("../PermissionRulesCard.vue", () => ({ default: { template: '<div class="permission-rules-stub" />' } }));
vi.mock("../AntigravityDesktopSettings.vue", () => ({
  default: { template: '<div class="antigravity-desktop-settings-stub"><slot name="launch" /></div>' },
}));
vi.mock("../DshHostSettings.vue", () => ({
  default: { template: '<div class="dsh-host-settings-stub"><slot name="launch" /></div>' },
}));
vi.mock("../AgentLaunchCommandRow.vue", () => ({
  default: {
    props: ["agent", "preferDesktop"],
    template: '<div class="launch-command-row-stub" :data-agent="agent" :data-prefer-desktop="String(Boolean(preferDesktop))" />',
  },
}));
vi.mock("../AgentProfilesSection.vue", () => ({ default: { template: '<div class="agent-profiles-section-stub" />' } }));

function settingsContext(id: AgentId, status: AgentModeStatus, piVersionProbing = false) {
  const agent = AGENTS.find((candidate) => candidate.id === id)!;
  const config = ref<AppConfig | null>(settings().config);
  return {
    isMac: true,
    supportsAgentTasks: ref(true),
    config,
    rebaseDedicated: (path: string, value: unknown) => setConfigValue(config.value!, path, value),
    route: ref({ page: "agents", child: id as string }),
    navigate: vi.fn(),
    revealLabel: "Reveal",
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
    collabBusy: ref({}),
    collabError: ref({}),
    collabMessage: ref({}),
    collabResults: ref({}),
    collabDefaults: ref({ aligned: "aligned body", autonomous: "autonomous body" }),
    saveAgentCollaborationStyle: vi.fn(),
    retryCollaborationStyle: vi.fn(),
    ...sessionTitleContext(),
    AGENTS: [agent],
    modes: ref({ [id]: status } as Record<AgentId, AgentModeStatus>),
    modeReadError: ref<Partial<Record<AgentId, boolean>>>({}),
    modeLoading: ref(new Set<AgentId>()),
    piVersionLoading: ref(piVersionProbing),
    modeBusy: ref<Record<string, boolean>>({ [id]: false }),
    modeMessage: ref<Record<string, string | null>>({ [id]: null }),
    modeError: ref<Record<string, boolean>>({ [id]: false }),
    refreshMode: vi.fn(),
    setMode: vi.fn(),
    togglePermission: vi.fn(),
    toggleLifecycle: vi.fn(),
    toggleStop: vi.fn(),
    toggleDelegated: vi.fn(),
    toggleAskQuestion: vi.fn(),
    permissionBlockedText: vi.fn((reason: string) => `blocked: ${reason}`),
    updateArtifact: vi.fn(),
    addProfile: vi.fn(),
    toggleProfile: vi.fn(),
    removeProfile: vi.fn(),
    syncProfile: vi.fn(),
    dismissDiscoveredProfile: vi.fn(),
    revealProfile: vi.fn(),
    openMenuKey: ref<string | null>(null),
    toggleOpenMenu: vi.fn(),
    closeOpenMenu: vi.fn(),
    revealFile: vi.fn(),
    openFile: vi.fn(),
  };
}

type Context = ReturnType<typeof settingsContext>;

/** A page on a context the test may change first (an unreadable status, a message …). */
function mountAgent(
  id: AgentId,
  status: AgentModeStatus,
  options: { piVersionProbing?: boolean; change?: (context: Context) => void } = {},
) {
  const context = settingsContext(id, status, options.piVersionProbing === true);
  options.change?.(context);
  useSettingsContext.mockReturnValue(context);
  const wrapper = mount(AgentPage, { global: { plugins: [i18n] } });
  return { wrapper, context };
}

const t = (key: string, params?: Record<string, unknown>) => i18n.global.t(key, params ?? {});

/** What a page says: its text plus what its rows keep behind their "i". */
function withTips(wrapper: VueWrapper): string {
  return [wrapper.text(), ...wrapper.findAll("[data-tip]").map((el) => el.attributes("data-tip"))].join("\n");
}

/** What a row says: its text plus what it keeps behind its "i". */
function rowWithTips(row: DOMWrapper<Element>): string {
  return [row.text(), ...row.findAll("[data-tip]").map((el) => el.attributes("data-tip"))].join("\n");
}

/** The labels of the rows on the page, in order. */
const rowLabels = (wrapper: VueWrapper) => wrapper.findAll(".sx-row-label").map((label) => label.text());

/** The row labelled with this key's text. */
function rowByLabel(wrapper: VueWrapper, key: string) {
  const label = t(key);
  const row = wrapper
    .findAll(".sx-row")
    .find((candidate) => candidate.find(".sx-row-label").exists() && candidate.get(".sx-row-label").text() === label);
  expect(row, `a row labelled "${label}"`).toBeDefined();
  return row!;
}

/** Whether the group around the element is shown (the page hides a group with `display: none`). */
const shown = (wrapper: VueWrapper, selector: string) =>
  (wrapper.get(selector).element.closest(".sx-group") as HTMLElement).style.display !== "none";
const pillOf = (row: ReturnType<typeof rowByLabel>) => row.get(".sx-pill");
const tagOf = (wrapper: VueWrapper, agent: AgentId, key: string) =>
  wrapper.find(`[data-testid="agent-tag-${agent}-${key}"]`);
const modeLabels = (wrapper: VueWrapper, id: AgentId) =>
  wrapper.findAll(`#integration-${id} .seg`).map((button) => button.text());

const lifecycle = (over: Partial<AgentModeStatus["lifecycle"]> = {}): AgentModeStatus["lifecycle"] => ({
  enabled: true,
  preferenceConfigured: true,
  installed: true,
  outdated: false,
  supported: true,
  needsUpdate: false,
  cleanupRequired: false,
  ...over,
});

const permission = (over: Partial<AgentModeStatus["permission"]> = {}): AgentModeStatus["permission"] => ({
  supported: true,
  unsupportedReason: null,
  enabled: true,
  configured: true,
  outdated: false,
  needsUpdate: false,
  knownBlockedReason: null,
  otherHandlersDetected: false,
  ...over,
});

describe("AgentPage", () => {
  beforeEach(() => {
    i18n.global.locale.value = "en";
    useSettingsContext.mockReset();
  });

  describe("the head", () => {
    it("shows the mark, the name, an Integrated tag and the mode switch", () => {
      const { wrapper } = mountAgent("claude", modeStatus());
      expect(wrapper.find('.sx-head .brand-badge[data-badge="claude"]').exists()).toBe(true);
      expect(wrapper.get("h1").text()).toBe("Claude Code");
      expect(tagOf(wrapper, "claude", "integrated").text()).toBe("Integrated");
      expect(tagOf(wrapper, "claude", "needsUpdate").exists()).toBe(false);
      expect(wrapper.find("#integration-claude .segmented").exists()).toBe(true);
    });

    it("gives a not-integrated Agent a bare head: no tag", () => {
      const { wrapper } = mountAgent("cursor", modeStatus({ mode: "none" }));
      expect(wrapper.findAll(".sx-head .sx-pill")).toHaveLength(0);
      expect(wrapper.find("#integration-cursor .segmented").exists()).toBe(true);
    });

    it("tags an update that is waiting", () => {
      const { wrapper } = mountAgent("claude", modeStatus({ needsUpdate: true, hookNeedsUpdate: true }));
      expect(tagOf(wrapper, "claude", "needsUpdate").text()).toBe("Update available");
    });

    it("tags the leftovers of an earlier integration on a not-integrated Agent", () => {
      const { wrapper } = mountAgent(
        "cursor",
        modeStatus({ mode: "none", lifecycle: lifecycle({ enabled: false, preferenceConfigured: false, needsUpdate: true, cleanupRequired: true }) }),
      );
      expect(tagOf(wrapper, "cursor", "cleanup").text()).toBe("Needs cleanup");
      expect(tagOf(wrapper, "cursor", "integrated").exists()).toBe(false);
    });

    it("tags an Agent whose own policy keeps the hooks from running", () => {
      const { wrapper } = mountAgent(
        "claude",
        modeStatus({ permission: permission({ knownBlockedReason: "managed_hooks_disabled" }) }),
      );
      expect(tagOf(wrapper, "claude", "blocked").text()).toBe("Hooks blocked");
    });

    it("tags a Codex that is too old, and does not judge Pi's version while the probe is running", () => {
      const codex = mountAgent(
        "codex",
        modeStatus({ mode: "mcp", agentVersion: "0.140.0", minimumVersion: "0.144.1", versionSupported: false }),
      );
      expect(tagOf(codex.wrapper, "codex", "unsupportedVersion").text()).toBe("Version unsupported");

      const pi = mountAgent(
        "pi",
        modeStatus({
          mode: "cli",
          mcpSupported: false,
          runtimeArtifactKind: "extension",
          versionSupported: false,
          minimumVersion: "0.82.0",
        }),
        { piVersionProbing: true },
      );
      expect(tagOf(pi.wrapper, "pi", "unsupportedVersion").exists()).toBe(false);
    });

    it("speaks Chinese when the interface is Chinese", () => {
      i18n.global.locale.value = "zh";
      const { wrapper } = mountAgent("claude", modeStatus());
      expect(tagOf(wrapper, "claude", "integrated").text()).toBe(t("settings.integration.tag.integrated"));
      expect(tagOf(wrapper, "claude", "integrated").text()).not.toBe("Integrated");
    });
  });

  describe("the page", () => {
    it("gives a not-integrated Agent only its mode switch", () => {
      const { wrapper } = mountAgent("cursor", modeStatus({ mode: "none" }));
      expect(wrapper.text()).not.toContain(t("settings.ui.agent.installed"));
      expect(wrapper.find("#lifecycle-cursor").exists()).toBe(false);
      expect(wrapper.find(".cursor-desktop-settings-stub").exists()).toBe(false);
      expect(wrapper.find(".agent-profiles-section-stub").exists()).toBe(false);
      expect(shown(wrapper, "#collaboration-cursor")).toBe(false);
    });

    it("shows what AskHuman installed, and the collaboration style, once the Agent is integrated", () => {
      const { wrapper } = mountAgent("claude", modeStatus());
      expect(wrapper.text()).toContain(t("settings.ui.agent.installed"));
      expect(shown(wrapper, "#collaboration-claude")).toBe(true);
      expect(wrapper.find(".agent-profiles-section-stub").exists()).toBe(true);
    });

    it("folds what most people never touch at the end of the installed group, closed until opened", async () => {
      const { wrapper } = mountAgent("claude", modeStatus());
      const group = wrapper.findAll(".sx-group")[1];
      const toggle = group.get('[data-testid="advanced-toggle"]');
      expect(toggle.text()).toBe(t("settings.ui.advanced"));
      expect(toggle.attributes("aria-expanded")).toBe("false");

      // The style and the extra directories are in the fold, which is the last thing in the card.
      const fold = group.get(".sx-adv");
      expect(fold.attributes("inert")).toBeDefined();
      expect(fold.find("#collaboration-claude").exists()).toBe(true);
      expect(fold.find(".agent-profiles-section-stub").exists()).toBe(true);
      expect(group.get(".sx-card").element.lastElementChild).toBe(fold.element.parentElement);

      await toggle.trigger("click");
      expect(toggle.attributes("aria-expanded")).toBe("true");
      expect(fold.attributes("inert")).toBeUndefined();
    });

    it("opens the fold when a jump lands on something in it", async () => {
      const { wrapper } = mountAgent("claude", modeStatus());
      const toggle = wrapper.get('[data-testid="advanced-toggle"]');
      expect(toggle.attributes("aria-expanded")).toBe("false");
      revealSettingsTarget(wrapper.get("#collaboration-claude").element);
      await nextTick();
      expect(toggle.attributes("aria-expanded")).toBe("true");
    });

    it("keeps the rows of what is installed outside the fold", () => {
      const { wrapper } = mountAgent("claude", modeStatus());
      const outside = wrapper
        .findAll(".sx-group")[1]
        .findAll(".sx-row-label")
        .filter((label) => !label.element.closest(".sx-adv"))
        .map((label) => label.text());
      expect(outside).toContain(t("settings.integration.lifecycleTitle"));
      expect(outside).not.toContain(t("settings.integration.collabTitle"));
    });

    it.each(AGENTS.map((agent) => agent.id))(
      "gates %s collaboration controls on a readable, active integration",
      async (id) => {
        const { wrapper, context } = mountAgent(id, modeStatus({ mode: "none" }));
        const visible = () => shown(wrapper, `#collaboration-${id}`);
        expect(visible()).toBe(false);

        context.modes.value[id].mode = AGENTS.find((agent) => agent.id === id)!.recommended;
        await nextTick();
        expect(visible()).toBe(true);

        context.modeReadError.value[id] = true;
        await nextTick();
        expect(visible()).toBe(false);
      },
    );

    it("retains an unsaved custom draft while the integration is switched off and on", async () => {
      const { wrapper, context } = mountAgent("cursor", modeStatus());
      await wrapper.get("#collaboration-cursor select").setValue("custom");
      await wrapper.get("#collaboration-cursor textarea").setValue("unsaved custom draft");
      context.modes.value.cursor.mode = "none";
      await nextTick();
      expect(shown(wrapper, "#collaboration-cursor")).toBe(false);
      context.modes.value.cursor.mode = "cli";
      await nextTick();
      expect(shown(wrapper, "#collaboration-cursor")).toBe(true);
      const draft = wrapper.get("#collaboration-cursor textarea").element as HTMLTextAreaElement;
      expect(draft.value).toBe("unsaved custom draft");
      expect(context.config.value!.general.agentCollaborationStyles?.cursor).toBeUndefined();
    });

    it("hands a saved style to the handler, for this Agent", async () => {
      const { wrapper, context } = mountAgent("cursor", modeStatus());
      await wrapper.get("#collaboration-cursor select").setValue("autonomous");
      const save = wrapper.findAll("#collaboration-cursor button").find((b) => b.text() === t("settings.integration.collabSave"))!;
      await save.trigger("click");
      expect(context.saveAgentCollaborationStyle).toHaveBeenCalledWith("cursor", "autonomous", null);
    });

    it("shows a loading state instead of the groups while the integration status loads", () => {
      const { wrapper } = mountAgent("pi", modeStatus({ mode: "none" }), {
        change: (context) => {
          context.modeLoading.value.add("pi");
        },
      });
      expect(wrapper.find("#integration-pi").exists()).toBe(false);
      expect(wrapper.text()).toContain(t("common.loading"));
    });

    it("puts the message of the last action at the top, in the colour of its outcome", () => {
      const ok = mountAgent("claude", modeStatus(), {
        change: (context) => {
          context.modeMessage.value.claude = "Saved";
        },
      });
      expect(ok.wrapper.get('[data-testid="agent-result"]').text()).toBe("Saved");
      expect(ok.wrapper.get('[data-testid="agent-result"]').classes()).toContain("ok");

      const failed = mountAgent("claude", modeStatus(), {
        change: (context) => {
          context.modeMessage.value.claude = "Could not write";
          context.modeError.value.claude = true;
        },
      });
      expect(failed.wrapper.get('[data-testid="agent-result"]').classes()).toContain("err");
    });

    it("does not report an unreadable integration state as an uninstalled mode, and offers to read it again", async () => {
      const { wrapper, context } = mountAgent("antigravity", modeStatus({ mode: "none" }), {
        change: (c) => {
          c.modeReadError.value = { antigravity: true };
          c.modeMessage.value.antigravity = "state unreadable";
          c.modeError.value.antigravity = true;
        },
      });
      expect(wrapper.find("#integration-antigravity .segmented").exists()).toBe(false);
      expect(wrapper.text()).toContain("state unreadable");
      expect(tagOf(wrapper, "antigravity", "unreadable").text()).toBe("Status unreadable");
      const retry = wrapper.findAll("button").find((b) => b.text() === t("settings.integration.retryStatus"))!;
      await retry.trigger("click");
      expect(context.refreshMode).toHaveBeenCalledWith("antigravity");
      expect(wrapper.text()).not.toContain(t("settings.ui.agent.installed"));
    });
  });

  describe("the mode switch", () => {
    it("hands a chosen mode to the handler, and marks the recommended one", async () => {
      const { wrapper, context } = mountAgent("claude", modeStatus());
      expect(modeLabels(wrapper, "claude")).toEqual([
        t("settings.integration.modeCli") + t("settings.integration.recommendedTag"),
        t("settings.integration.modeMcp"),
        t("settings.integration.modeNone"),
      ]);
      await wrapper.findAll("#integration-claude .seg")[1].trigger("click");
      expect(context.setMode).toHaveBeenCalledWith("claude", "mcp");
    });

    it("shows Pi as CLI-only", () => {
      const { wrapper } = mountAgent("pi", modeStatus({ mcpSupported: false, runtimeArtifactKind: "extension" }));
      const labels = modeLabels(wrapper, "pi");
      expect(labels).toContain(t("settings.integration.modeCli") + t("settings.integration.recommendedTag"));
      expect(labels).not.toContain(t("settings.integration.modeMcp"));
    });

    it("offers Grok MCP only", () => {
      const { wrapper } = mountAgent("grok", modeStatus({ mode: "mcp" }));
      const labels = modeLabels(wrapper, "grok");
      expect(labels.some((text) => text.includes(t("settings.integration.modeCli")))).toBe(false);
      expect(labels).toContain(t("settings.integration.modeMcp") + t("settings.integration.recommendedTag"));
    });

    it("offers Antigravity's family CLI and MCP without requiring an agy binary", () => {
      const { wrapper } = mountAgent(
        "antigravity",
        modeStatus({ mode: "none", mcpSupported: true, agentVersion: null, versionSupported: false }),
      );
      const labels = modeLabels(wrapper, "antigravity");
      expect(labels.some((text) => text.includes(t("settings.integration.modeCli")))).toBe(true);
      expect(labels.some((text) => text.includes(t("settings.integration.modeMcp")))).toBe(true);
    });

    it("is locked while a change is being made", () => {
      const { wrapper } = mountAgent("claude", modeStatus(), {
        change: (context) => {
          context.modeBusy.value.claude = true;
        },
      });
      for (const seg of wrapper.findAll("#integration-claude .seg")) {
        expect(seg.attributes("disabled")).toBeDefined();
      }
    });
  });

  describe("what AskHuman installed", () => {
    it("names the instructions by what carries them", () => {
      const cursor = mountAgent("cursor", modeStatus());
      expect(rowWithTips(rowByLabel(cursor.wrapper, "settings.integration.rulesLabel"))).toContain(
        t("settings.integration.cursorRulesHint"),
      );
      const grok = mountAgent("grok", modeStatus({ mode: "mcp" }));
      expect(rowWithTips(rowByLabel(grok.wrapper, "settings.integration.skillLabel"))).toContain(
        t("settings.integration.grokSkillHint"),
      );
    });

    it("shows default-on lifecycle drift, with the update that fixes it", async () => {
      const { wrapper, context } = mountAgent(
        "claude",
        modeStatus({ lifecycle: lifecycle({ preferenceConfigured: false, installed: false, needsUpdate: true }) }),
      );
      const row = rowByLabel(wrapper, "settings.integration.lifecycleTitle");
      expect((row.get("input").element as HTMLInputElement).checked).toBe(true);
      expect(pillOf(row).text()).toBe(t("settings.integration.notConfigured"));
      await row.get(".btn-update").trigger("click");
      expect(context.updateArtifact).toHaveBeenCalledWith("claude", "hook");
      expect(rowByLabel(wrapper, "settings.integration.hookLabel").find(".btn-update").exists()).toBe(false);
    });

    it("respects an explicit lifecycle opt-out without showing an update", () => {
      const { wrapper } = mountAgent("codex", modeStatus({ lifecycle: lifecycle({ enabled: false, installed: false }) }));
      const row = rowByLabel(wrapper, "settings.integration.lifecycleTitle");
      expect((row.get("input").element as HTMLInputElement).checked).toBe(false);
      expect(row.find(".btn-update").exists()).toBe(false);
    });

    it("hands the lifecycle switch to its handler", async () => {
      const { wrapper, context } = mountAgent("claude", modeStatus());
      await rowByLabel(wrapper, "settings.integration.lifecycleTitle").get("input").setValue(false);
      expect(context.toggleLifecycle).toHaveBeenCalledWith("claude", false);
    });

    it("says lifecycle tracking is unsupported where the Agent cannot, without a switch", () => {
      const { wrapper } = mountAgent("claude", modeStatus({ lifecycle: lifecycle({ supported: false, enabled: false, installed: false }) }));
      const row = rowByLabel(wrapper, "settings.integration.lifecycleTitle");
      expect(pillOf(row).text()).toBe(t("settings.integration.capabilityUnsupported"));
      expect(row.find("input").exists()).toBe(false);
    });

    it("renders lifecycle tracking as the last row of the installed group, ahead of its folded options", () => {
      const { wrapper } = mountAgent(
        "claude",
        modeStatus({
          permission: permission(),
          askQuestion: { supported: true, enabled: true, installed: true, outdated: false },
        }),
      );
      const labels = wrapper
        .findAll(".sx-group")[1]
        .findAll(".sx-row-label")
        .filter((label) => !label.element.closest(".sx-adv"))
        .map((label) => label.text());
      expect(labels[labels.length - 1]).toBe(t("settings.integration.lifecycleTitle"));
      expect(labels).toContain(t("settings.integration.permissionTitle"));
      expect(labels).toContain(t("settings.integration.askQuestionTitle"));
    });

    it("prompts cleanup for a legacy lifecycle in None mode", async () => {
      const { wrapper, context } = mountAgent(
        "cursor",
        modeStatus({
          mode: "none",
          lifecycle: lifecycle({ enabled: false, preferenceConfigured: false, installed: true, needsUpdate: true, cleanupRequired: true }),
        }),
      );
      const callout = wrapper.get("#lifecycle-cursor");
      expect(callout.text()).toContain(t("settings.integration.lifecycleCleanupHint"));
      await callout.get(".btn-update").trigger("click");
      expect(context.updateArtifact).toHaveBeenCalledWith("cursor", "hook");
    });

    it("hides lifecycle controls for a clean None mode", () => {
      const { wrapper } = mountAgent("grok", modeStatus({ mode: "none", lifecycle: lifecycle({ enabled: false, installed: false }) }));
      expect(wrapper.find("#lifecycle-grok").exists()).toBe(false);
    });

    it.each(["cursor", "claude"] as const)(
      "shows the installed %s CLI timeout hook without requiring a recovery hook",
      (agent) => {
        const { wrapper } = mountAgent(
          agent,
          modeStatus({ mode: "cli", timeoutHookInstalled: true, recoveryHookInstalled: false }),
        );
        const hookRow = rowByLabel(wrapper, "settings.integration.hookLabel");
        expect(pillOf(hookRow).text()).toBe(t("settings.integration.installed"));
        expect(pillOf(hookRow).classes()).toContain("ok");
      },
    );

    it("does not let a recovery hook mask a missing Cursor timeout hook", () => {
      const { wrapper } = mountAgent("cursor", modeStatus({ timeoutHookInstalled: false, recoveryHookInstalled: true }));
      const hookRow = rowByLabel(wrapper, "settings.integration.hookLabel");
      expect(pillOf(hookRow).text()).toBe(t("settings.integration.notInstalled"));
      expect(pillOf(hookRow).classes()).toContain("muted");
    });

    it("has no hook row where the Agent has no managed timeout hook, and no row to apologise for it", () => {
      const { wrapper } = mountAgent(
        "antigravity",
        modeStatus({ mode: "cli", mcpSupported: true, timeoutHookSupported: false }),
      );
      expect(rowLabels(wrapper)).not.toContain(t("settings.integration.hookLabel"));
      const claude = mountAgent("claude", modeStatus({ mode: "cli" }));
      expect(rowLabels(claude.wrapper)).toContain(t("settings.integration.hookLabel"));
    });

    it.each([false, true])("presents the Codex protocol as its SessionStart hook when installed=%s", (installed) => {
      const { wrapper } = mountAgent(
        "codex",
        modeStatus({
          mode: "cli",
          rulePath: "~/.codex/hooks.json",
          ruleInstalled: installed,
          timeoutHookSupported: false,
          timeoutHookInstalled: false,
        }),
      );
      const protocolRow = rowByLabel(wrapper, "settings.integration.protocolLabel");
      expect(pillOf(protocolRow).text()).toBe(
        t(installed ? "settings.integration.installed" : "settings.integration.notInstalled"),
      );
      expect(pillOf(protocolRow).classes()).toContain(installed ? "ok" : "muted");
      expect(protocolRow.text()).toContain("~/.codex/hooks.json");
      expect(rowWithTips(protocolRow)).toContain(t("settings.integration.codexProtocolHint"));
      // The protocol row is the hook: there is no separate Codex rules or timeout hook row.
      const labels = wrapper.findAll(".sx-row-label").map((label) => label.text());
      expect(labels).not.toContain(t("settings.integration.rulesLabel"));
      expect(labels).not.toContain(t("settings.integration.hookLabel"));
      // Codex cannot extend a CLI tool timeout; its CLI mode says to prefer MCP.
      expect(wrapper.text()).toContain(t("settings.integration.codexCliHint"));
    });

    it("routes a Codex protocol update through the rule artifact", async () => {
      const { wrapper, context } = mountAgent(
        "codex",
        modeStatus({ mode: "mcp", ruleInstalled: true, ruleNeedsUpdate: true, needsUpdate: true }),
      );
      await rowByLabel(wrapper, "settings.integration.protocolLabel").get(".btn-update").trigger("click");
      expect(context.updateArtifact).toHaveBeenCalledWith("codex", "rule");
    });

    it("uses the aggregate CLI hook update action without changing timeout readiness", async () => {
      const { wrapper, context } = mountAgent(
        "claude",
        modeStatus({ timeoutHookInstalled: true, recoveryHookInstalled: false, hookNeedsUpdate: true }),
      );
      const hookRow = rowByLabel(wrapper, "settings.integration.hookLabel");
      expect(pillOf(hookRow).text()).toBe(t("settings.integration.installed"));
      await hookRow.get(".btn-update").trigger("click");
      expect(context.updateArtifact).toHaveBeenCalledWith("claude", "hook");
    });

    it.each(["cursor", "claude", "codex", "grok"] as const)(
      "routes %s MCP recovery drift through the MCP artifact",
      async (agent) => {
        const { wrapper, context } = mountAgent(
          agent,
          modeStatus({ mode: "mcp", mcpConfigInstalled: true, mcpNeedsUpdate: true, recoveryHookInstalled: false }),
        );
        const mcpRow = rowByLabel(wrapper, "settings.integration.mcpConfigLabel");
        expect(pillOf(mcpRow).text()).toBe(t("settings.integration.installed"));
        await mcpRow.get(".btn-update").trigger("click");
        expect(context.updateArtifact).toHaveBeenCalledWith(agent, "mcp");
      },
    );

    it("opens an installed file from the menu of its row", async () => {
      const { wrapper, context } = mountAgent("claude", modeStatus(), {
        change: (c) => {
          c.openMenuKey.value = "claude:rule";
        },
      });
      const row = rowByLabel(wrapper, "settings.integration.rulesLabel");
      await row.get(".menu-wrap > .btn").trigger("click");
      expect(context.toggleOpenMenu).toHaveBeenCalledWith("claude:rule");
      const items = row.findAll(".menu-item");
      await items[0].trigger("click");
      expect(context.revealFile).toHaveBeenCalledWith("claude", "rule");
      await items[1].trigger("click");
      expect(context.openFile).toHaveBeenCalledWith("claude", "rule");
    });

    it.each([false, true])("binds the delegated-run switch to the preference (enabled=%s)", async (enabled) => {
      const { wrapper, context } = mountAgent(
        "codex",
        modeStatus({ mode: "mcp", delegated: { supported: true, enabled } }),
      );
      const row = rowByLabel(wrapper, "settings.integration.delegatedTitle");
      const input = row.get("input");
      expect((input.element as HTMLInputElement).checked).toBe(enabled);
      expect(rowWithTips(row)).toContain(t("settings.integration.delegatedHint"));
      await input.setValue(!enabled);
      expect(context.toggleDelegated).toHaveBeenCalledWith("codex", !enabled);
    });

    it("hides the delegated-run switch where it does not apply", () => {
      const unsupported = mountAgent("claude", modeStatus({ delegated: { supported: false, enabled: false } }));
      expect(unsupported.wrapper.text()).not.toContain(t("settings.integration.delegatedTitle"));
      const none = mountAgent("codex", modeStatus({ mode: "none", delegated: { supported: true, enabled: false } }));
      expect(none.wrapper.text()).not.toContain(t("settings.integration.delegatedTitle"));
    });
  });

  describe("capabilities", () => {
    it("hands the end-of-turn check's switch and update to its handler, and warns of another handler", async () => {
      const { wrapper, context } = mountAgent(
        "claude",
        modeStatus({
          stop: { supported: true, enabled: true, installed: true, outdated: true, otherHandlersDetected: true },
        }),
      );
      const row = rowByLabel(wrapper, "settings.integration.stopTitle");
      expect(pillOf(row).text()).toBe(t("settings.integration.configured"));
      expect(row.text()).toContain(t("settings.integration.stopCoexist"));
      await row.get("input").setValue(false);
      expect(context.toggleStop).toHaveBeenCalledWith("claude", false);
      await row.get(".btn-update").trigger("click");
      expect(context.updateArtifact).toHaveBeenLastCalledWith("claude", "hook");
      expect(context.toggleStop).toHaveBeenCalledTimes(1);
    });

    it("has no end-of-turn row where the Agent gives no completion event", () => {
      const { wrapper } = mountAgent(
        "cursor",
        modeStatus({ stop: { supported: false, enabled: false, installed: false, outdated: false, otherHandlersDetected: false } }),
      );
      expect(rowLabels(wrapper)).not.toContain(t("settings.integration.stopTitle"));
    });

    it("explains the end-of-turn check by what the Agent does", () => {
      const grok = mountAgent("grok", modeStatus({ mode: "mcp" }));
      expect(withTips(grok.wrapper)).toContain(t("settings.integration.stopGrokHint"));
      const claude = mountAgent("claude", modeStatus());
      expect(withTips(claude.wrapper)).toContain(t("settings.integration.stopHint"));
    });

    it("hands the permission switch and update to their handlers, and explains why hooks do not run", async () => {
      const { wrapper, context } = mountAgent(
        "claude",
        modeStatus({
          permission: permission({ knownBlockedReason: "managed_hooks_disabled", otherHandlersDetected: true }),
          permissionNeedsUpdate: true,
        }),
      );
      const row = rowByLabel(wrapper, "settings.integration.permissionTitle");
      expect(row.text()).toContain("blocked: managed_hooks_disabled");
      expect(row.text()).toContain(t("settings.integration.permissionClaudeCoexist"));
      await row.get("input").setValue(false);
      expect(context.togglePermission).toHaveBeenCalledWith("claude", false);
      await row.get(".btn-update").trigger("click");
      expect(context.updateArtifact).toHaveBeenCalledWith("claude", "hook");
    });

    it("says why Pi has no permission handover, and leaves the row out for an Agent where that is no surprise", () => {
      const pi = mountAgent("pi", modeStatus({ mcpSupported: false, runtimeArtifactKind: "extension" }));
      expect(pi.wrapper.text()).toContain(t("settings.integration.piPermissionUnsupported"));
      const cursor = mountAgent("cursor", modeStatus());
      expect(rowLabels(cursor.wrapper)).not.toContain(t("settings.integration.permissionTitle"));
    });

    it("hands the native-question takeover to its handler", async () => {
      const { wrapper, context } = mountAgent(
        "claude",
        modeStatus({ askQuestion: { supported: true, enabled: true, installed: true, outdated: true } }),
      );
      const row = rowByLabel(wrapper, "settings.integration.askQuestionTitle");
      await row.get("input").setValue(false);
      expect(context.toggleAskQuestion).toHaveBeenCalledWith("claude", false);
      await row.get(".btn-update").trigger("click");
      expect(context.toggleAskQuestion).toHaveBeenLastCalledWith("claude", true);
    });
  });

  describe("the session title rule", () => {
    const rowOf = (wrapper: VueWrapper) => rowByLabel(wrapper, "settings.sessionTitle.agentTitle");
    const checked = (row: ReturnType<typeof rowByLabel>) => (row.get("input").element as HTMLInputElement).checked;

    it("is a row of an integrated Agent, on as everything is by default, and of no other", () => {
      const integrated = mountAgent("claude", modeStatus());
      expect(checked(rowOf(integrated.wrapper))).toBe(true);
      expect(rowWithTips(rowOf(integrated.wrapper))).toContain(t("settings.sessionTitle.agentTip"));

      const bare = mountAgent("claude", modeStatus({ mode: "none" }));
      expect(shown(bare.wrapper, "#integration-claude")).toBe(true);
      expect(bare.wrapper.findAll(".sx-row-label").map((label) => label.text())).not.toContain(
        t("settings.sessionTitle.agentTitle"),
      );
    });

    it("asks to save this Agent's switch alone", async () => {
      const { wrapper, context } = mountAgent("codex", modeStatus({ mode: "mcp" }));
      await rowOf(wrapper).get("input").setValue(false);
      expect(context.saveSessionTitle).toHaveBeenCalledTimes(1);
      const draft = sessionTitleSettings();
      (context.saveSessionTitle.mock.calls[0][0] as (draft: ReturnType<typeof sessionTitleSettings>) => void)(draft);
      expect(draft).toEqual(sessionTitleSettings({ perAgent: { ...sessionTitleSettings().perAgent, codex: false } }));
    });

    it("shows an Agent that was switched off as off", () => {
      const { wrapper } = mountAgent("grok", modeStatus({ mode: "mcp" }), {
        change: (context) => {
          context.sessionTitle.value = sessionTitleSettings({
            perAgent: { ...sessionTitleSettings().perAgent, grok: false },
          });
        },
      });
      expect(checked(rowOf(wrapper))).toBe(false);
    });

    it("is off and held, and says whose switch did it, while the Agents page has the master switch off", () => {
      const { wrapper } = mountAgent("claude", modeStatus(), {
        change: (context) => {
          context.sessionTitle.value = sessionTitleSettings({ enabled: false });
        },
      });
      const row = rowOf(wrapper);
      expect(checked(row)).toBe(false);
      expect(row.get("input").attributes("disabled")).toBeDefined();
      expect(row.text()).toContain(t("settings.sessionTitle.agentMasterOff"));
    });

    it("says when the title shows in the Agent's own interface, as the Agent's level has it", () => {
      const said = (agent: AgentId, status: Partial<AgentModeStatus>) =>
        rowOf(mountAgent(agent, modeStatus(status)).wrapper).text();
      expect(said("cursor", { titleNative: "live" })).toContain(t("settings.sessionTitle.native.live"));
      expect(said("codex", { mode: "mcp", titleNative: "live" })).toContain(
        t("settings.sessionTitle.native.codex"),
      );
      expect(said("claude", { titleNative: "later" })).toContain(t("settings.sessionTitle.native.laterClaude"));
      expect(said("grok", { mode: "mcp", titleNative: "none" })).toContain(t("settings.sessionTitle.native.none"));
    });

    it("says Claude Code needs lifecycle tracking, as its title arrives through a hook", () => {
      const lifecycle = { ...modeStatus().lifecycle, installed: false };
      const row = rowOf(mountAgent("claude", modeStatus({ titleNative: "later", lifecycle })).wrapper);
      expect(row.text()).toContain(t("settings.sessionTitle.native.claudeNeedsTracking"));
    });

    it("says nothing of the Agent's own interface while that switch is off", () => {
      const { wrapper } = mountAgent("cursor", modeStatus({ titleNative: "live" }), {
        change: (context) => {
          context.sessionTitle.value = sessionTitleSettings({ syncNative: false });
        },
      });
      expect(rowOf(wrapper).text()).not.toContain(t("settings.sessionTitle.native.live"));
    });

    it("holds its switch while a title setting is being saved", () => {
      const { wrapper } = mountAgent("claude", modeStatus(), {
        change: (context) => {
          context.sessionTitleBusy.value = true;
        },
      });
      expect(rowOf(wrapper).get("input").attributes("disabled")).toBeDefined();
    });

    it("offers the update that carries the rule when the instructions are out of date", async () => {
      const { wrapper, context } = mountAgent("claude", modeStatus({ ruleNeedsUpdate: true }));
      await rowOf(wrapper).get(".btn-update").trigger("click");
      expect(context.updateArtifact).toHaveBeenCalledWith("claude", "rule");
    });

    it("offers no update for a rule that is off, as there is nothing to carry", () => {
      const off = mountAgent("claude", modeStatus({ ruleNeedsUpdate: true }), {
        change: (context) => {
          context.sessionTitle.value = sessionTitleSettings({
            perAgent: { ...sessionTitleSettings().perAgent, claude: false },
          });
        },
      });
      expect(rowOf(off.wrapper).find(".btn-update").exists()).toBe(false);
      const current = mountAgent("claude", modeStatus());
      expect(rowOf(current.wrapper).find(".btn-update").exists()).toBe(false);
    });
  });

  describe("versions", () => {
    it("reports a Codex too old to receive the protocol through a hook", () => {
      const old = mountAgent(
        "codex",
        modeStatus({ mode: "mcp", agentVersion: "0.140.0", minimumVersion: "0.144.1", versionSupported: false }),
      );
      expect(old.wrapper.text()).toContain("0.140.0");
      expect(old.wrapper.text()).toContain("0.144.1");

      const fine = mountAgent(
        "codex",
        modeStatus({ mode: "mcp", agentVersion: "0.150.0", minimumVersion: "0.144.1", versionSupported: true }),
      );
      expect(fine.wrapper.text()).not.toContain(
        t("settings.integration.codexVersionUnsupported", { version: "0.150.0", minimum: "0.144.1" }),
      );
    });

    it("shows Pi as CLI-only and labels the managed runtime as an Extension", () => {
      const { wrapper } = mountAgent(
        "pi",
        modeStatus({
          mode: "cli",
          mcpSupported: false,
          runtimeArtifactKind: "extension",
          agentVersion: "0.82.0",
          minimumVersion: "0.82.0",
        }),
      );
      expect(modeLabels(wrapper, "pi")).not.toContain(t("settings.integration.modeMcp"));
      rowByLabel(wrapper, "settings.integration.extensionLabel");
      expect(withTips(wrapper)).toContain(t("settings.integration.piExtensionHint"));
    });

    it("reports an unsupported Pi version", () => {
      const { wrapper } = mountAgent(
        "pi",
        modeStatus({
          mode: "cli",
          mcpSupported: false,
          runtimeArtifactKind: "extension",
          agentVersion: "0.81.9",
          minimumVersion: "0.82.0",
          versionSupported: false,
        }),
      );
      expect(wrapper.text()).toContain(t("settings.integration.piVersionUnsupported", { version: "0.81.9", minimum: "0.82.0" }));
    });

    it("reports a Pi that cannot be found", () => {
      const { wrapper } = mountAgent(
        "pi",
        modeStatus({
          mode: "cli",
          mcpSupported: false,
          runtimeArtifactKind: "extension",
          agentVersion: null,
          minimumVersion: "0.82.0",
          versionSupported: false,
        }),
      );
      expect(wrapper.text()).toContain(t("settings.integration.piVersionMissing", { minimum: "0.82.0" }));
    });

    it("does not show a Pi version error while the version probe is in flight", () => {
      const { wrapper } = mountAgent(
        "pi",
        modeStatus({
          mode: "cli",
          mcpSupported: false,
          runtimeArtifactKind: "extension",
          versionSupported: false,
          minimumVersion: "0.82.0",
        }),
        { piVersionProbing: true },
      );
      expect(wrapper.text()).toContain(t("common.loading"));
      expect(wrapper.text()).not.toContain(t("settings.integration.piVersionMissing", { minimum: "0.82.0" }));
    });
  });

  describe("Antigravity", () => {
    const notice = (wrapper: VueWrapper, key: "plugin-disabled" | "grant-hint") =>
      wrapper.find(`[data-testid="antigravity-${key}"]`);
    const mountMode = (overrides: Partial<AgentModeStatus>) =>
      mountAgent("antigravity", modeStatus({ mode: "mcp", ...overrides })).wrapper;

    it("offers the plugin's lifecycle switch", () => {
      const { wrapper } = mountAgent(
        "antigravity",
        modeStatus({ mode: "cli", mcpSupported: true, timeoutHookSupported: false }),
      );
      expect(withTips(wrapper)).toContain(t("settings.integration.antigravityLifecycleHint"));
      expect(withTips(wrapper)).not.toContain(t("settings.integration.codexProtocolHint"));
      expect(wrapper.find("#lifecycle-antigravity input").exists()).toBe(true);
    });

    it("explains the Stop confirmation by its sub-agents rather than by the generic hint", () => {
      const { wrapper } = mountAgent(
        "antigravity",
        modeStatus({ mode: "cli", mcpSupported: true, timeoutHookSupported: false }),
      );
      expect(withTips(wrapper)).toContain(t("settings.integration.stopAntigravityHint"));
      expect(withTips(wrapper)).not.toContain(t("settings.integration.stopHint"));
    });

    it("says so when the user switched the plugin off inside Antigravity, and then skips the grant hint", () => {
      const wrapper = mountMode({ hostPluginDisabled: true, mcpGrant: false });
      expect(notice(wrapper, "plugin-disabled").text()).toBe(t("settings.integration.antigravityPluginDisabled"));
      expect(notice(wrapper, "grant-hint").exists()).toBe(false);
    });

    it("explains the one-time Always allow step until the grant is seen", () => {
      expect(notice(mountMode({ mcpGrant: false }), "grant-hint").text()).toBe(t("settings.integration.antigravityGrantHint"));
      expect(notice(mountMode({ mcpGrant: true }), "grant-hint").exists()).toBe(false);
      // Not in MCP mode the question does not apply, and the backend sends null.
      expect(notice(mountMode({ mode: "cli", mcpGrant: null }), "grant-hint").exists()).toBe(false);
    });

    it("shows neither notice when the state could not be read", () => {
      const { wrapper } = mountAgent(
        "antigravity",
        modeStatus({ mode: "mcp", hostPluginDisabled: true, mcpGrant: false }),
        {
          change: (context) => {
            context.modeReadError.value = { antigravity: true };
          },
        },
      );
      expect(notice(wrapper, "plugin-disabled").exists()).toBe(false);
      expect(notice(wrapper, "grant-hint").exists()).toBe(false);
    });

    it("shows no Antigravity notice on other Agents", () => {
      const { wrapper } = mountAgent("claude", modeStatus({ hostPluginDisabled: true, mcpGrant: false }));
      expect(notice(wrapper, "plugin-disabled").exists()).toBe(false);
      expect(notice(wrapper, "grant-hint").exists()).toBe(false);
    });

    describe("the note on how it is installed", () => {
      const scope = () => t("settings.integration.antigravityScope");

      it("is behind the \"i\" of the rules row of the installed group, not a footer under it", () => {
        const { wrapper } = mountAgent("antigravity", modeStatus({ mode: "mcp", mcpSupported: true }));
        expect(withTips(wrapper)).toContain(scope());
        expect(wrapper.findAll(".sx-group-footer").map((footer) => footer.text())).not.toContain(scope());
      });

      it("is not on the page of someone who has not integrated Antigravity", () => {
        const { wrapper } = mountAgent("antigravity", modeStatus({ mode: "none", mcpSupported: true }));
        expect(withTips(wrapper)).not.toContain(scope());
      });

      it.each(AGENTS.filter((agent) => agent.id !== "antigravity").map((agent) => agent.id))(
        "is not on %s's page",
        (id) => {
          const { wrapper } = mountAgent(id, modeStatus());
          expect(withTips(wrapper)).not.toContain(scope());
        },
      );
    });

    it("keeps profile hints off the page of an Agent that is not integrated", () => {
      const { wrapper } = mountAgent(
        "antigravity",
        modeStatus({
          mode: "none",
          discoveredProfiles: [
            {
              agent: "antigravity",
              root: "/Users/test/host-data/providers/antigravity/ac0a3dfd",
              displayRoot: "~/host-data/providers/antigravity/ac0a3dfd",
              label: "antigravity",
              source: "discovered",
            },
          ],
        }),
      );
      expect(wrapper.find(".agent-profiles-section-stub").exists()).toBe(false);
      expect(wrapper.find(".antigravity-desktop-settings-stub").exists()).toBe(false);
    });
  });

  describe("what only one Agent has", () => {
    it("shows Cursor's desktop group only inside an active Cursor integration, and its Max card where tasks are supported", () => {
      const active = mountAgent("cursor", modeStatus());
      expect(active.wrapper.find(".cursor-desktop-settings-stub").exists()).toBe(true);
      expect(active.wrapper.find(".cursor-max-stub").exists()).toBe(true);

      const none = mountAgent("cursor", modeStatus({ mode: "none" }));
      expect(none.wrapper.find(".cursor-desktop-settings-stub").exists()).toBe(false);

      const unsupported = mountAgent("cursor", modeStatus(), {
        change: (context) => {
          context.supportsAgentTasks.value = false;
        },
      });
      expect(unsupported.wrapper.find(".cursor-max-stub").exists()).toBe(false);
    });

    it("shows Codex's desktop group on a Mac only, and its grants card always", () => {
      const mac = mountAgent("codex", modeStatus({ mode: "mcp" }));
      expect(mac.wrapper.find(".codex-desktop-settings-stub").exists()).toBe(true);
      expect(mac.wrapper.find(".permission-rules-stub").exists()).toBe(true);

      const other = mountAgent("codex", modeStatus({ mode: "mcp" }), {
        change: (context) => {
          context.isMac = false;
        },
      });
      expect(other.wrapper.find(".codex-desktop-settings-stub").exists()).toBe(false);
      expect(other.wrapper.find(".permission-rules-stub").exists()).toBe(true);
    });

    it("shows Antigravity's desktop group inside an active integration", () => {
      expect(
        mountAgent("antigravity", modeStatus({ mode: "mcp" })).wrapper.find(".antigravity-desktop-settings-stub").exists(),
      ).toBe(true);
      expect(
        mountAgent("antigravity", modeStatus({ mode: "none" })).wrapper.find(".antigravity-desktop-settings-stub").exists(),
      ).toBe(false);
    });

    it("shows none of them on another Agent's page", () => {
      const { wrapper } = mountAgent("claude", modeStatus());
      for (const stub of [
        ".cursor-desktop-settings-stub",
        ".cursor-max-stub",
        ".codex-desktop-settings-stub",
        ".permission-rules-stub",
        ".antigravity-desktop-settings-stub",
      ]) {
        expect(wrapper.find(stub).exists(), stub).toBe(false);
      }
    });

    it("hands the manual integration to the page's own Agent", () => {
      const { context } = mountAgent("claude", modeStatus());
      expect(context.setPromptAgent).toHaveBeenCalledWith("claude");
    });

    it("renders the CLI launch command row for every Agent whenever tasks are supported", () => {
      // Integrated dual-route Agent embeds the row inside its launch slot and reports desktop preference.
      const agyMac = mountAgent("antigravity", modeStatus({ mode: "mcp" }));
      const agyMacRow = agyMac.wrapper.get(".antigravity-desktop-settings-stub .launch-command-row-stub");
      expect(agyMacRow.attributes("data-agent")).toBe("antigravity");
      expect(agyMacRow.attributes("data-prefer-desktop")).toBe("true");

      // Non-integrated dual-route Agent still exposes its own launch group so custom paths can be configured anytime.
      const agyNone = mountAgent("antigravity", modeStatus({ mode: "none" }));
      expect(agyNone.wrapper.get("#antigravity-launch .launch-command-row-stub").attributes("data-agent")).toBe("antigravity");

      // CLI-only Agent renders a standalone launch group.
      const claude = mountAgent("claude", modeStatus({ mode: "none" }));
      expect(claude.wrapper.get("#claude-launch .launch-command-row-stub").attributes("data-agent")).toBe("claude");

      // Unsupported platform (Linux) hides the CLI launch command row.
      const unsupported = mountAgent("claude", modeStatus(), {
        change: (context) => {
          context.supportsAgentTasks.value = false;
        },
      });
      expect(unsupported.wrapper.find(".launch-command-row-stub").exists()).toBe(false);
    });

    it("keeps what manual integration lacks behind the \"i\" of its title, not in a footer", () => {
      const { wrapper } = mountAgent("claude", modeStatus());
      const group = wrapper.get("#manual-integration");
      expect(group.get("h2 .sx-info").attributes("data-tip")).toBe(t("settings.integration.manualLifecycleHint"));
      expect(group.find(".sx-group-footer").exists()).toBe(false);
    });

    it("shows the per-Agent collaboration policy row in the regular capability list only when Labs collaboration is on", async () => {
      saveAgentCollaborationSettings.mockClear();
      const disabled = mountAgent("codex", modeStatus({ mode: "cli" }), {
        change: (context) => {
          context.config.value!.agentCollaboration = {
            enabled: false,
            defaultPolicy: "ask",
            adoptPolicy: "ask",
            targets: {},
            pairs: {},
            maxDepth: 4,
            maxChildrenPerParent: 16,
            allowYoloSpawn: false,
            defaultSpawnPermission: "inherit",
            autoCloseGraceSecs: 0,
            inheritWorktreeTrust: true,
            rexPlacement: "auto",
          };
        },
      });
      expect(disabled.wrapper.find("#agent-collab-codex").exists()).toBe(false);

      const enabled = mountAgent("codex", modeStatus({ mode: "cli" }), {
        change: (context) => {
          context.config.value!.agentCollaboration = {
            enabled: true,
            defaultPolicy: "ask",
            adoptPolicy: "ask",
            targets: {},
            pairs: {},
            maxDepth: 4,
            maxChildrenPerParent: 16,
            allowYoloSpawn: false,
            defaultSpawnPermission: "inherit",
            autoCloseGraceSecs: 180,
            inheritWorktreeTrust: true,
            rexPlacement: "auto",
          };
        },
      });
      const row = enabled.wrapper.get("#agent-collab-codex");
      expect(row.element.closest(".sx-adv")).toBeNull();
      expect(row.get('[data-testid="agent-collab-default"]').attributes("aria-pressed")).toBe("true");
      await row.get('[data-testid="agent-collab-allow"]').trigger("click");
      expect(saveAgentCollaborationSettings).toHaveBeenLastCalledWith(
        expect.objectContaining({ targets: { codex: "allow" }, autoCloseGraceSecs: 180, inheritWorktreeTrust: true }),
        expect.objectContaining({ targets: {} }),
      );
      enabled.context.config.value!.agentCollaboration!.inheritWorktreeTrust = false;
      await row.get('[data-testid="agent-collab-default"]').trigger("click");
      expect(saveAgentCollaborationSettings).toHaveBeenLastCalledWith(
        expect.objectContaining({ targets: {}, inheritWorktreeTrust: false }),
        expect.objectContaining({ targets: { codex: "allow" }, inheritWorktreeTrust: false }),
      );
    });
  });
});
