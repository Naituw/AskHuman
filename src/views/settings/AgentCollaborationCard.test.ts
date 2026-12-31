import { flushPromises, mount } from "@vue/test-utils";
import { ref } from "vue";
import { beforeEach, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import { saveAgentCollaborationSettings } from "../../lib/ipc";
import type { AgentCollaborationConfig } from "../../lib/types";
import AgentCollaborationCard from "./AgentCollaborationCard.vue";

const useSettingsContext = vi.hoisted(() => vi.fn());
vi.mock("./context", () => ({ useSettingsContext }));
vi.mock("./CollaborationStyleEditor.vue", () => ({ default: { template: "<div data-testid='collab-style' />" } }));
vi.mock("./AgentNotesCard.vue", () => ({ default: { template: "<div data-testid='agent-notes' />" } }));
vi.mock("./SessionTitleCard.vue", () => ({ default: { template: "<div data-testid='session-title' />" } }));
vi.mock("../../lib/ipc", () => ({ saveAgentCollaborationSettings: vi.fn() }));

const save = vi.mocked(saveAgentCollaborationSettings);

function makeConfig(overrides: Partial<AgentCollaborationConfig> = {}): AgentCollaborationConfig {
  return {
    enabled: true,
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
    ...overrides,
  };
}

function mountCard(overrides: Partial<AgentCollaborationConfig> = {}, isMac = true) {
  const agentCollaboration = makeConfig(overrides);
  const config = ref({ agentCollaboration });
  useSettingsContext.mockReturnValue({
    config, isMac,
    rebaseDedicated: (key: "agentCollaboration", value: AgentCollaborationConfig) => { config.value[key] = value; },
  });
  const wrapper = mount(AgentCollaborationCard, { global: { plugins: [i18n] } });
  return { wrapper, config };
}

beforeEach(() => {
  i18n.global.locale.value = "en";
  save.mockReset().mockImplementation(async (settings) => settings);
});

it.each(["en", "zh"] as const)("renders a compact graduated card without experimental badge, selects, numeric limits, or emoji in %s", (locale) => {
  i18n.global.locale.value = locale;
  const { wrapper } = mountCard();
  expect(wrapper.get("h2").text()).toContain(locale === "en" ? "Agent Collaboration" : "Agent 协作");
  expect(wrapper.find("h2 .sx-badge").exists()).toBe(false);
  expect(wrapper.text()).not.toMatch(/\p{Extended_Pictographic}|\p{Regional_Indicator}|\uFE0F|\u20E3/u);
  expect(wrapper.text()).not.toContain("settings.agentCollaboration.");
  // No raw selects, numeric guardrail inputs, target dump, or manual pair builder.
  expect(wrapper.findAll("select")).toHaveLength(0);
  expect(wrapper.findAll('input[type="number"]')).toHaveLength(0);
  expect(wrapper.find('[data-testid="pairs-manage"]').exists()).toBe(false);
  expect(wrapper.get('[data-testid="defaultPolicy-ask"]').attributes("aria-pressed")).toBe("true");
  // Advanced options stay folded by default.
  expect(wrapper.get('[data-testid="advanced-toggle"]').attributes("aria-expanded")).toBe("false");
});

it.each(["en", "zh"] as const)("saves worktree trust from advanced options in %s", async locale => {
  i18n.global.locale.value = locale;
  const { wrapper, config } = mountCard();
  const row = wrapper.get(".sx-adv #agent-collaboration-worktree-trust");
  const toggle = row.get<HTMLInputElement>('[data-testid="inherit-worktree-trust"]');
  expect(wrapper.find(".sx-adv-wrap.open").exists()).toBe(false);
  await wrapper.get('[data-testid="advanced-toggle"]').trigger("click");
  expect(wrapper.find(".sx-adv-wrap.open").exists()).toBe(true);
  expect(row.text()).toContain(locale === "en" ? "Inherit trust for Git worktrees" : "Git Worktree 自动继承信任");
  const tip = row.get("[data-tip]").attributes("data-tip");
  expect(tip).toBe(i18n.global.t("settings.agentCollaboration.inheritWorktreeTrustTip"));
  const tips = wrapper.findAll("[data-tip]").map(el => el.attributes("data-tip"));
  const copy = [wrapper.text(), ...tips].join("\n");
  expect(copy).not.toContain("settings.agentCollaboration.");
  expect(copy).not.toMatch(/\p{Extended_Pictographic}|\p{Regional_Indicator}|\uFE0F|\u20E3|[\u2700-\u27BF]/u);
  expect(toggle.element.checked).toBe(true);
  for (const inheritWorktreeTrust of [false, true]) {
    const previous = config.value.agentCollaboration;
    await toggle.setValue(inheritWorktreeTrust);
    expect(save).toHaveBeenLastCalledWith({ ...previous, inheritWorktreeTrust }, previous);
    expect(toggle.element.checked).toBe(inheritWorktreeTrust);
  }
});

it("defaults worktree trust to on for older settings", async () => {
  const { wrapper } = mountCard({ inheritWorktreeTrust: undefined });
  await wrapper.get('[data-testid="advanced-toggle"]').trigger("click");
  expect(wrapper.get<HTMLInputElement>('[data-testid="inherit-worktree-trust"]').element.checked).toBe(true);
});

it("hides all collaboration controls when disabled by default", () => {
  const { wrapper } = mountCard({ enabled: false });
  expect(wrapper.get<HTMLInputElement>('[data-testid="collaboration-enabled"]').element.checked).toBe(false);
  expect(wrapper.find('[data-testid="defaultPolicy-ask"]').exists()).toBe(false);
  expect(wrapper.find('[data-testid="advanced-toggle"]').exists()).toBe(false);
});

it("lives on Agents → Behavior below SessionTitleCard without gating on Labs", async () => {
  const { default: AgentBehaviorPage } = await import("./pages/AgentBehaviorPage.vue");
  const config = ref({
    general: {},
    experimental: { enabled: false },
    agentCollaboration: makeConfig({ enabled: false }),
  });
  useSettingsContext.mockReturnValue({
    config,
    isMac: true,
    collabBusy: ref({ default: false }),
    collabError: ref({ default: "" }),
    collabDefaults: ref({}),
    collabMessage: ref({ default: "" }),
    collabResults: ref({ default: [] }),
    saveAgentCollaborationStyle: vi.fn(),
    retryCollaborationStyle: vi.fn(),
  });
  const wrapper = mount(AgentBehaviorPage, { global: { plugins: [i18n] } });
  expect(wrapper.find("#agent-collaboration").exists()).toBe(true);
  expect(wrapper.get<HTMLInputElement>('[data-testid="collaboration-enabled"]').element.checked).toBe(false);
});

it("hides controls immediately and rolls back a failed save inline", async () => {
  let reject!: (reason: Error) => void;
  save.mockReturnValueOnce(new Promise((_, fail) => { reject = fail; }));
  const { wrapper } = mountCard();
  const toggle = () => wrapper.get<HTMLInputElement>('[data-testid="collaboration-enabled"]');
  await toggle().setValue(false);
  expect(save).toHaveBeenCalledWith(expect.objectContaining({ enabled: false }), expect.objectContaining({ enabled: true }));
  expect(wrapper.find('[data-testid="defaultPolicy-ask"]').exists()).toBe(false);
  expect(toggle().element.disabled).toBe(true);
  reject(new Error("Cannot write settings"));
  await flushPromises();
  expect(toggle().element.checked).toBe(true);
  expect(wrapper.get('[role="alert"]').text()).toContain("Cannot write settings");
});

it("saves default policy, folded advanced toggles, and Rex layout switch (macOS only)", async () => {
  const { wrapper, config } = mountCard();
  await wrapper.get('[data-testid="defaultPolicy-allow"]').trigger("click");
  await wrapper.get('[data-testid="advanced-toggle"]').trigger("click");
  await wrapper.get('[data-testid="adoptPolicy-deny"]').trigger("click");
  await wrapper.get<HTMLInputElement>('[data-testid="allowYoloSpawn"]').setValue(true);
  await wrapper.get<HTMLInputElement>('[data-testid="rex-optimize"]').setValue(false);
  expect(config.value.agentCollaboration).toMatchObject({
    defaultPolicy: "allow",
    adoptPolicy: "deny",
    allowYoloSpawn: true,
    rexPlacement: "tab",
  });
  await wrapper.get<HTMLInputElement>('[data-testid="rex-optimize"]').setValue(true);
  expect(config.value.agentCollaboration.rexPlacement).toBe("auto");

  const nonMac = mountCard({}, false).wrapper;
  await nonMac.get('[data-testid="advanced-toggle"]').trigger("click");
  expect(nonMac.find('[data-testid="rex-optimize"]').exists()).toBe(false);
});

it.each(["en", "zh"] as const)("keeps the default child permission independent of the YOLO switch in %s", async locale => {
  i18n.global.locale.value = locale;
  const { wrapper, config } = mountCard();
  await wrapper.get('[data-testid="advanced-toggle"]').trigger("click");
  const toggle = wrapper.get<HTMLInputElement>('[data-testid="allowYoloSpawn"]');
  const row = "#agent-collaboration-spawn-permission";
  expect(wrapper.find(row).exists()).toBe(false);
  await toggle.setValue(true);
  const buttons = wrapper.get(row).findAll(".seg");
  expect(buttons.map(button => button.text())).toEqual(locale === "en"
    ? ["Inherit parent YOLO", "Use Agent defaults"]
    : ["继承父会话权限（YOLO）", "遵循 Agent 默认权限"]);
  expect(buttons[0].attributes("aria-pressed")).toBe("true");
  await buttons[1].trigger("click");
  expect(config.value.agentCollaboration.defaultSpawnPermission).toBe("agent-default");
  await toggle.setValue(false);
  expect(wrapper.find(row).exists()).toBe(false);
  await toggle.setValue(true);
  expect(wrapper.get(row).get('[aria-pressed="true"]').text()).toBe(i18n.global.t("settings.agentCollaboration.agentDefault"));
  await wrapper.get(row).get(".seg").trigger("click");
  expect(config.value.agentCollaboration.defaultSpawnPermission).toBe("inherit");
});

it("saves each auto-close preset in seconds, including off", async () => {
  const { wrapper, config } = mountCard();
  await wrapper.get('[data-testid="advanced-toggle"]').trigger("click");
  const buttons = wrapper.findAll("#agent-collaboration-autoclose .seg");
  expect(buttons.map(button => button.text())).toEqual(["Off", "1m", "5m", "10m"]);
  for (const [index, secs] of [[1, 60], [2, 300], [3, 600], [0, 0]]) {
    const previous = config.value.agentCollaboration;
    await buttons[index].trigger("click");
    expect(save).toHaveBeenLastCalledWith({ ...previous, autoCloseGraceSecs: secs }, previous);
    expect(config.value.agentCollaboration.autoCloseGraceSecs).toBe(secs);
    expect(buttons[index].attributes("aria-pressed")).toBe("true");
  }
});

it.each(["en", "zh"] as const)("keeps a custom auto-close value selected across unrelated saves in %s", async locale => {
  i18n.global.locale.value = locale;
  const { wrapper } = mountCard({ autoCloseGraceSecs: 180 });
  await wrapper.get('[data-testid="advanced-toggle"]').trigger("click");
  const row = wrapper.get("#agent-collaboration-autoclose");
  expect(row.findAll(".seg")).toHaveLength(5);
  expect(row.get('[aria-pressed="true"]').text()).toBe(locale === "en" ? "180s" : "180 秒");
  expect(save).not.toHaveBeenCalled();
  await wrapper.get('[data-testid="defaultPolicy-allow"]').trigger("click");
  expect(save).toHaveBeenCalledWith(
    makeConfig({ autoCloseGraceSecs: 180, defaultPolicy: "allow" }),
    makeConfig({ autoCloseGraceSecs: 180 }),
  );
  await row.get(".seg").trigger("click");
  expect(row.findAll(".seg")).toHaveLength(4);
});

it("shows remembered pair rules only when present and lets users inspect or clear them in a sheet", async () => {
  const { wrapper, config } = mountCard({
    pairs: { "claude->codex": "allow", "pi->dsh": "deny" },
  });
  await wrapper.get('[data-testid="pairs-manage"]').trigger("click");
  expect(wrapper.get('[role="dialog"]').text()).toContain("Claude Code to Codex");
  expect(wrapper.get('[role="dialog"]').text()).toContain("Pi to DeepSeek Harness");
  await wrapper.findAll('[data-testid="pair-remove"]')[0].trigger("click");
  expect(config.value.agentCollaboration.pairs).toEqual({ "pi->dsh": "deny" });
  await wrapper.get('[data-testid="pair-remove"]').trigger("click");
  expect(config.value.agentCollaboration.pairs).toEqual({});
  expect(wrapper.find('[role="dialog"]').exists()).toBe(false);
  expect(wrapper.find('[data-testid="pairs-manage"]').exists()).toBe(false);
});
