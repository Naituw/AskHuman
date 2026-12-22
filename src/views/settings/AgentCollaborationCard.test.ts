import { flushPromises, mount } from "@vue/test-utils";
import { ref } from "vue";
import { beforeEach, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import { saveAgentCollaborationSettings } from "../../lib/ipc";
import type { AgentCollaborationConfig } from "../../lib/types";
import AgentCollaborationCard from "./AgentCollaborationCard.vue";
import { AGENT_IDS } from "./nav";

const useSettingsContext = vi.hoisted(() => vi.fn());
vi.mock("./context", () => ({ useSettingsContext }));
vi.mock("./TodoSyncCard.vue", () => ({ default: { template: "<div data-testid='todo-sync' />" } }));
vi.mock("../../lib/ipc", () => ({ saveAgentCollaborationSettings: vi.fn() }));

const save = vi.mocked(saveAgentCollaborationSettings);

function mountCard() {
  const agentCollaboration: AgentCollaborationConfig = {
    enabled: true,
    defaultPolicy: "ask",
    adoptPolicy: "ask",
    targets: {},
    pairs: {},
    maxDepth: 4,
    maxChildrenPerParent: 16,
    allowYoloSpawn: false,
    rexPlacement: "auto",
  };
  const config = ref({ agentCollaboration });
  useSettingsContext.mockReturnValue({ config });
  const wrapper = mount(AgentCollaborationCard, { global: { plugins: [i18n] } });
  const control = (id: string) => wrapper.get<HTMLInputElement>(`[data-testid="${id}"]`);
  return { wrapper, control, config };
}

beforeEach(() => {
  i18n.global.locale.value = "en";
  save.mockReset().mockImplementation(async settings => settings);
});

it.each(["en", "zh"] as const)("renders all seven targets uniformly without emoji in %s", locale => {
  i18n.global.locale.value = locale;
  const { wrapper, control } = mountCard();
  expect(wrapper.get("h2").text()).toContain(locale === "en" ? "Agent Collaboration" : "Agent 协作");
  expect(wrapper.get("h2 .sx-badge").text()).toBe(i18n.global.t("settings.ui.common.experimental"));
  expect(wrapper.text()).not.toMatch(/\p{Extended_Pictographic}|\p{Regional_Indicator}|\uFE0F|\u20E3/u);
  expect(wrapper.text()).not.toContain("settings.agentCollaboration.");
  expect(control("defaultPolicy").element.value).toBe("ask");
  expect(control("adoptPolicy").element.value).toBe("ask");
  expect(wrapper.findAll('[data-testid^="target-"]')).toHaveLength(7);
  for (const id of AGENT_IDS) {
    const select = control(`target-${id}`);
    expect(select.element.value).toBe("");
    expect(select.findAll("option").map(option => option.element.value)).toEqual(["", "ask", "allow", "deny"]);
  }
});

it("hides policy controls when off by default", () => {
  const agentCollaboration: AgentCollaborationConfig = {
    enabled: false,
    defaultPolicy: "ask",
    adoptPolicy: "ask",
    targets: {},
    pairs: {},
    maxDepth: 4,
    maxChildrenPerParent: 16,
    allowYoloSpawn: false,
    rexPlacement: "auto",
  };
  useSettingsContext.mockReturnValue({ config: ref({ agentCollaboration }) });
  const wrapper = mount(AgentCollaborationCard, { global: { plugins: [i18n] } });
  expect(wrapper.get<HTMLInputElement>('[data-testid="collaboration-enabled"]').element.checked).toBe(false);
  expect(wrapper.find('[data-testid="defaultPolicy"]').exists()).toBe(false);
});

it("lives in Labs and appears when experimental features are listed", async () => {
  const { default: LabsPage } = await import("./pages/LabsPage.vue");
  const config = ref({
    experimental: { enabled: false },
    agentCollaboration: {
      enabled: false,
      defaultPolicy: "ask",
      adoptPolicy: "ask",
      targets: {},
      pairs: {},
      maxDepth: 4,
      maxChildrenPerParent: 16,
      allowYoloSpawn: false,
      rexPlacement: "auto",
    },
  });
  useSettingsContext.mockReturnValue({ config, persist: vi.fn(), jumpElement: ref("") });
  const hidden = mount(LabsPage, { global: { plugins: [i18n] } });
  expect(hidden.find("#agent-collaboration").exists()).toBe(false);
  config.value.experimental.enabled = true;
  const shown = mount(LabsPage, { global: { plugins: [i18n] } });
  expect(shown.find("#agent-collaboration").exists()).toBe(true);
  expect(shown.get<HTMLInputElement>('[data-testid="collaboration-enabled"]').element.checked).toBe(false);
});

it("hides controls immediately and rolls back a failed save inline", async () => {
  let reject!: (reason: Error) => void;
  save.mockReturnValueOnce(new Promise((_, fail) => { reject = fail; }));
  const { wrapper, control } = mountCard();
  await control("collaboration-enabled").setValue(false);
  expect(save).toHaveBeenCalledWith(expect.objectContaining({ enabled: false }), expect.objectContaining({ enabled: true }));
  expect(wrapper.find('[data-testid="defaultPolicy"]').exists()).toBe(false);
  expect(control("collaboration-enabled").element.disabled).toBe(true);
  reject(new Error("Cannot write settings"));
  await flushPromises();
  expect(control("collaboration-enabled").element.checked).toBe(true);
  expect(wrapper.get('[role="alert"]').text()).toContain("Cannot write settings");
  await control("collaboration-enabled").setValue(false);
  await control("collaboration-enabled").setValue(true);
  expect(control("defaultPolicy").element.value).toBe("ask");
  expect(wrapper.find('[role="alert"]').exists()).toBe(false);
});

it("keeps default, takeover and target policies independent and removes inherited overrides", async () => {
  const { control } = mountCard();
  await control("defaultPolicy").setValue("allow");
  await control("adoptPolicy").setValue("deny");
  for (const id of AGENT_IDS) {
    await control(`target-${id}`).setValue("ask");
    expect(save).toHaveBeenLastCalledWith(expect.objectContaining({
      defaultPolicy: "allow", adoptPolicy: "deny", targets: { [id]: "ask" },
    }), expect.objectContaining({ targets: {} }));
    await control(`target-${id}`).setValue("");
    expect(save).toHaveBeenLastCalledWith(expect.objectContaining({ targets: {} }), expect.objectContaining({ targets: { [id]: "ask" } }));
  }
});

it("adds and removes a directed pair without changing the target policy", async () => {
  const { control, wrapper } = mountCard();
  await control("target-dsh").setValue("deny");
  await control("pair-from").setValue("pi");
  await control("pair-to").setValue("dsh");
  await control("pair-policy").setValue("allow");
  await control("pair-add").trigger("click");
  expect(save).toHaveBeenLastCalledWith(expect.objectContaining({ pairs: { "pi->dsh": "allow" } }), expect.objectContaining({ pairs: {} }));
  expect(wrapper.text()).toContain("Pi to DeepSeek Harness");
  await control("pair-remove").trigger("click");
  expect(save).toHaveBeenLastCalledWith(expect.objectContaining({ pairs: {}, targets: { dsh: "deny" } }), expect.objectContaining({ pairs: { "pi->dsh": "allow" } }));
  expect(wrapper.find('[data-testid="pair-remove"]').exists()).toBe(false);
});

it("saves guardrails and placement and rejects invalid limits", async () => {
  const { control, config } = mountCard();
  await control("maxDepth").setValue("17");
  await control("maxChildrenPerParent").setValue("0");
  expect(save).not.toHaveBeenCalled();
  expect(control("maxDepth").element.value).toBe("4");
  expect(control("maxChildrenPerParent").element.value).toBe("16");
  await control("maxDepth").setValue("16");
  await control("maxChildrenPerParent").setValue("64");
  await control("allowYoloSpawn").setValue(true);
  await control("rexPlacement").setValue("float");
  expect(config.value.agentCollaboration).toMatchObject({
    maxDepth: 16, maxChildrenPerParent: 64, allowYoloSpawn: true, rexPlacement: "float",
  });
  expect(save).toHaveBeenCalledTimes(4);
});
