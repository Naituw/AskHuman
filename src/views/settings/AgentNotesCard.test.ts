import { mount } from "@vue/test-utils";
import { reactive, ref } from "vue";
import { beforeEach, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import AgentNotesCard from "./AgentNotesCard.vue";

const useSettingsContext = vi.hoisted(() => vi.fn());
vi.mock("./context", () => ({ useSettingsContext }));
// The Labs page also holds the todo storage card, which has its own tests and talks to the backend.
vi.mock("./TodoSyncCard.vue", () => ({ default: { template: "<div data-testid='todo-sync' />" } }));

const persist = vi.fn(async () => {});

function mountCard(agentNotes: boolean) {
  const config = ref({ experimental: reactive({ enabled: true, verticalQuestions: true, agentNotes, noteAlert: false }) });
  useSettingsContext.mockReturnValue({ config, persist });
  return { config, wrapper: mount(AgentNotesCard, { global: { plugins: [i18n] } }) };
}

beforeEach(() => {
  persist.mockClear();
  i18n.global.locale.value = "en";
});

function switchOf(wrapper: ReturnType<typeof mountCard>["wrapper"]) {
  return wrapper.get("[data-testid=agent-notes-switch]");
}

it("shows the switch off for a config that never set it", () => {
  const { wrapper } = mountCard(false);
  expect((switchOf(wrapper).element as HTMLInputElement).checked).toBe(false);
});

it("turning it on is saved at once and leaves the other experimental switches alone", async () => {
  const { config, wrapper } = mountCard(false);
  await switchOf(wrapper).setValue(true);
  expect(config.value.experimental.agentNotes).toBe(true);
  expect(config.value.experimental.enabled).toBe(true);
  expect(config.value.experimental.verticalQuestions).toBe(true);
  expect(persist).toHaveBeenCalledTimes(1);
});

it("shows question-level alerts only for enabled notes and remembers the opt-in", async () => {
  const { config, wrapper } = mountCard(false);
  const alerts = () => wrapper.find("[data-testid=note-alert-switch]");
  expect(alerts().exists()).toBe(false);
  await switchOf(wrapper).setValue(true);
  expect((alerts().element as HTMLInputElement).checked).toBe(false);
  await alerts().setValue(true);
  expect(config.value.experimental.noteAlert).toBe(true);
  expect(persist).toHaveBeenCalledTimes(2);
  await switchOf(wrapper).setValue(false);
  expect(alerts().exists()).toBe(false);
  await switchOf(wrapper).setValue(true);
  expect((alerts().element as HTMLInputElement).checked).toBe(true);
});

it("turning it off is saved too", async () => {
  const { config, wrapper } = mountCard(true);
  expect((switchOf(wrapper).element as HTMLInputElement).checked).toBe(true);
  await switchOf(wrapper).setValue(false);
  expect(config.value.experimental.agentNotes).toBe(false);
  expect(persist).toHaveBeenCalledTimes(1);
});

it.each([
  ["en", "Agent notes", "Off by default; while off, Cursor away reports keep their previous card"],
  ["zh", "Agent 留言", "默认关闭；关闭时 Cursor 离开汇报沿用之前的卡片"],
])("is a titled row, with what off means behind the \"i\", in %s", (locale, title, off) => {
  i18n.global.locale.value = locale as "en" | "zh";
  const { wrapper } = mountCard(false);
  expect(wrapper.get(".sx-row-label").text()).toContain(title);
  expect(wrapper.find(".sx-row-sub").exists()).toBe(false);
  expect(wrapper.get(".sx-info").attributes("data-tip")).toContain(off);
});

it("is a row with the id search and links jump to", () => {
  const { wrapper } = mountCard(false);
  expect(wrapper.get(".sx-row").attributes("id")).toBe("agent-notes");
});

it("sits on the Labs page next to the todo storage card", async () => {
  const { default: LabsPage } = await import("./pages/LabsPage.vue");
  useSettingsContext.mockReturnValue({
    config: ref({ experimental: reactive({ enabled: true, verticalQuestions: true, agentNotes: false }) }),
    persist,
    jumpElement: ref(""),
  });
  const wrapper = mount(LabsPage, { global: { plugins: [i18n] } });
  expect(wrapper.find("[data-testid=agent-notes-switch]").exists()).toBe(true);
  expect(wrapper.find("[data-testid=todo-sync]").exists()).toBe(true);
});

it("keeps just the three reminder styles under the enabled inbox and remembers the choice", async () => {
  const { default: LabsPage } = await import("./pages/LabsPage.vue");
  const config = ref({ experimental: { enabled: true, persistentInbox: false, inboxMiniStyle: "card", inboxRaiseOnAsk: false } });
  useSettingsContext.mockReturnValue({ config, persist, jumpElement: ref("") });
  const wrapper = mount(LabsPage, { global: { plugins: [i18n] } });
  const toggle = wrapper.get("[data-testid=persistent-inbox]");
  expect(wrapper.find(".inbox-option").exists()).toBe(false);
  await toggle.setValue(true);
  const buttons = wrapper.findAll(".inbox-option button.seg");
  expect(buttons.map(button => button.attributes("aria-pressed"))).toEqual(["false", "true", "false"]);
  await buttons[2].trigger("click");
  expect(persist).toHaveBeenCalledTimes(2);
  await wrapper.get("[data-testid=inbox-raise-on-ask]").setValue(true);
  expect(persist).toHaveBeenCalledTimes(3);
  await toggle.setValue(false);
  expect(wrapper.find(".inbox-option").exists()).toBe(false);
  await toggle.setValue(true);
  expect(config.value.experimental.inboxRaiseOnAsk).toBe(true);
  expect(config.value.experimental.inboxMiniStyle).toBe("line");
  expect(wrapper.get(".inbox-option .active").text()).toContain("Pill");
});
