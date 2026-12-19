import { mount } from "@vue/test-utils";
import { ref } from "vue";
import { beforeEach, expect, it, vi } from "vitest";
import { i18n } from "../../../i18n";
import { settings } from "../../setup/setup.testkit";
import { sessionTitleContext } from "../integration.testkit";
import AgentBehaviorPage from "./AgentBehaviorPage.vue";

const useSettingsContext = vi.hoisted(() => vi.fn());
vi.mock("../context", () => ({ useSettingsContext }));

function mountBehavior() {
  const config = settings().config;
  config.experimental.agentNotes = true;
  config.experimental.noteAlert = false;
  const context = {
    config: ref(config),
    persist: vi.fn(),
    collabBusy: ref({}),
    collabError: ref({}),
    collabMessage: ref({}),
    collabResults: ref({}),
    collabDefaults: ref({ aligned: "aligned body", autonomous: "autonomous body" }),
    saveAgentCollaborationStyle: vi.fn(),
    retryCollaborationStyle: vi.fn(),
    ...sessionTitleContext(),
  };
  useSettingsContext.mockReturnValue(context);
  const wrapper = mount(AgentBehaviorPage, { global: { plugins: [i18n] } });
  return { wrapper, context };
}

beforeEach(() => {
  i18n.global.locale.value = "en";
});

it("groups collaboration, notes and session titles in order", () => {
  const { wrapper } = mountBehavior();
  expect(wrapper.get("h1").text()).toBe("Behavior");
  const groups = wrapper.findAll(".sx-group");
  expect(groups).toHaveLength(3);
  expect(groups[0].find("#collaboration-default").exists()).toBe(true);
  expect(groups[1].get("#agent-notes .sx-row-label").text()).toContain("Agent notes");
  expect(groups[1].find("h2, .sx-badge").exists()).toBe(false);
  expect(groups[2].attributes("id")).toBe("session-title");
});

it("immediately saves the default collaboration style for Agents without their own", async () => {
  const { wrapper, context } = mountBehavior();
  const editor = wrapper.get("#collaboration-default");
  expect(editor.get(".seg.active").text()).toBe(i18n.global.t("settings.integration.collabAligned"));
  const autonomous = editor.findAll(".seg").find((seg) => seg.text() === i18n.global.t("settings.integration.collabAutonomous"))!;
  await autonomous.trigger("click");
  expect(context.saveAgentCollaborationStyle).toHaveBeenCalledWith(null, "autonomous", null);
});

it("saves notes and alerts independently while Labs is off", async () => {
  const { wrapper, context } = mountBehavior();
  const notes = wrapper.get<HTMLInputElement>('[data-testid="agent-notes-switch"]');
  const alerts = wrapper.get<HTMLInputElement>('[data-testid="note-alert-switch"]');
  expect(notes.element.checked).toBe(true);
  expect(alerts.element.checked).toBe(false);
  await alerts.setValue(true);
  await notes.setValue(false);
  expect(wrapper.find('[data-testid="note-alert-switch"]').exists()).toBe(false);
  expect(context.config.value.experimental).toMatchObject({ enabled: false, agentNotes: false, noteAlert: true });
  expect(context.persist).toHaveBeenCalledTimes(2);
});

it("saves session title changes through the title settings", async () => {
  const { wrapper, context } = mountBehavior();
  await wrapper.get('[data-testid="session-title-enabled-switch"]').setValue(false);
  expect(context.saveSessionTitle).toHaveBeenCalledOnce();
  expect(context.persist).not.toHaveBeenCalled();
});
