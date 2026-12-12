// The "Session titles" group on the Agents page: what each switch shows, what it asks the context to
// save, that the sync switches wait on the master switch while the history switch does not, the
// two-step clear, and how a failed refresh of an Agent's instructions is told and retried.
import { mount } from "@vue/test-utils";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import type { SessionTitleConfig } from "../../lib/types";
import { AGENT_DEFINITIONS, sessionTitleContext, sessionTitleSettings } from "./integration.testkit";
import SessionTitleCard from "./SessionTitleCard.vue";

const useSettingsContext = vi.hoisted(() => vi.fn());

vi.mock("./context", () => ({ useSettingsContext }));

const t = (key: string, params?: Record<string, unknown>) => i18n.global.t(key, params ?? {});

function mountCard(
  overrides: Partial<SessionTitleConfig> = {},
  state: Parameters<typeof sessionTitleContext>[1] = {},
) {
  const context = { AGENTS: AGENT_DEFINITIONS, ...sessionTitleContext(overrides, state) };
  useSettingsContext.mockReturnValue(context);
  const wrapper = mount(SessionTitleCard, { global: { plugins: [i18n] } });
  return { wrapper, context };
}

/** What a switch's change asks to save, applied to the settings it started from. */
function savedBy(context: ReturnType<typeof mountCard>["context"], from = sessionTitleSettings()) {
  const change = context.saveSessionTitle.mock.calls[0][0] as (draft: SessionTitleConfig) => void;
  const draft = { ...from, perAgent: { ...from.perAgent } };
  change(draft);
  return draft;
}

const switchOf = (wrapper: ReturnType<typeof mountCard>["wrapper"], testid: string) =>
  wrapper.get<HTMLInputElement>(`[data-testid="${testid}"]`);

describe("SessionTitleCard", () => {
  beforeEach(() => {
    i18n.global.locale.value = "en";
    useSettingsContext.mockReset();
  });

  it("is a group of its own with one row per switch and the history clearing", () => {
    const { wrapper } = mountCard();
    expect(wrapper.get("#session-title h2").text()).toBe(t("settings.sessionTitle.title"));
    expect(wrapper.findAll("#session-title .sx-row-label").map((label) => label.text())).toEqual([
      t("settings.sessionTitle.enabledTitle"),
      t("settings.sessionTitle.terminalTitle"),
      t("settings.sessionTitle.nativeTitle"),
      t("settings.sessionTitle.historyTitle"),
      t("settings.sessionTitle.clearTitle"),
    ]);
  });

  it("shows every switch on by default", () => {
    const { wrapper } = mountCard();
    for (const id of ["enabled", "terminal", "native", "history"]) {
      expect(switchOf(wrapper, `session-title-${id}-switch`).element.checked).toBe(true);
    }
  });

  it("asks to save the master switch alone when it is turned off", async () => {
    const { wrapper, context } = mountCard();
    await switchOf(wrapper, "session-title-enabled-switch").setValue(false);
    expect(context.saveSessionTitle).toHaveBeenCalledTimes(1);
    expect(savedBy(context)).toEqual({ ...sessionTitleSettings(), enabled: false });
  });

  it("asks to save each sync switch and the history switch by itself", async () => {
    const { wrapper, context } = mountCard();
    await switchOf(wrapper, "session-title-terminal-switch").setValue(false);
    await switchOf(wrapper, "session-title-native-switch").setValue(false);
    await switchOf(wrapper, "session-title-history-switch").setValue(false);
    const applied = context.saveSessionTitle.mock.calls.map(([change]) => {
      const draft = sessionTitleSettings();
      (change as (draft: SessionTitleConfig) => void)(draft);
      return draft;
    });
    expect(applied).toEqual([
      { ...sessionTitleSettings(), syncTerminal: false },
      { ...sessionTitleSettings(), syncNative: false },
      { ...sessionTitleSettings(), recordHistory: false },
    ]);
  });

  it("holds the sync switches while the master switch is off, but not the history switch", () => {
    const { wrapper } = mountCard({ enabled: false });
    expect(switchOf(wrapper, "session-title-enabled-switch").attributes("disabled")).toBeUndefined();
    expect(switchOf(wrapper, "session-title-terminal-switch").attributes("disabled")).toBeDefined();
    expect(switchOf(wrapper, "session-title-native-switch").attributes("disabled")).toBeDefined();
    expect(switchOf(wrapper, "session-title-history-switch").attributes("disabled")).toBeUndefined();
  });

  it("holds every switch while a save is under way", () => {
    const { wrapper } = mountCard({}, { busy: true });
    for (const id of ["enabled", "terminal", "native", "history"]) {
      expect(switchOf(wrapper, `session-title-${id}-switch`).attributes("disabled")).toBeDefined();
    }
  });

  describe("clearing the history", () => {
    it("asks once, on the row, before it clears anything", async () => {
      const { wrapper, context } = mountCard();
      await wrapper.get('[data-testid="session-title-clear"]').trigger("click");
      expect(context.clearSessionTitles).not.toHaveBeenCalled();
      expect(wrapper.find('[data-testid="session-title-clear"]').exists()).toBe(false);

      await wrapper.get('[data-testid="session-title-clear-confirm"]').trigger("click");
      expect(context.clearSessionTitles).toHaveBeenCalledTimes(1);
      expect(wrapper.find('[data-testid="session-title-clear"]').exists()).toBe(true);
    });

    it("lets the person change their mind", async () => {
      const { wrapper, context } = mountCard();
      await wrapper.get('[data-testid="session-title-clear"]').trigger("click");
      await wrapper.get('[data-testid="session-title-clear-cancel"]').trigger("click");
      expect(context.clearSessionTitles).not.toHaveBeenCalled();
      expect(wrapper.find('[data-testid="session-title-clear"]').exists()).toBe(true);
    });
  });

  describe("what a save says", () => {
    it("says nothing before anything was saved", () => {
      const { wrapper } = mountCard();
      expect(wrapper.find('[data-testid="session-title-message"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="session-title-error"]').exists()).toBe(false);
    });

    it("confirms a save that went through", () => {
      const { wrapper } = mountCard({}, { message: t("settings.sessionTitle.saved") });
      expect(wrapper.get('[data-testid="session-title-message"]').text()).toBe(t("settings.sessionTitle.saved"));
    });

    it("shows an error as it came", () => {
      const { wrapper } = mountCard({}, { error: "Error: the config is read-only" });
      expect(wrapper.get('[data-testid="session-title-error"]').text()).toContain("the config is read-only");
    });

    it("names an Agent whose instructions could not be updated and offers a retry", async () => {
      const { wrapper, context } = mountCard(
        {},
        {
          message: t("settings.sessionTitle.saved"),
          results: [
            { agent: "claude", applied: true, error: null },
            { agent: "codex", applied: false, error: "the rule file is read-only" },
          ],
        },
      );
      const failure = wrapper.get('[data-testid="session-title-failure-codex"]');
      expect(failure.text()).toContain("Codex");
      expect(failure.text()).toContain("the rule file is read-only");
      expect(wrapper.find('[data-testid="session-title-failure-claude"]').exists()).toBe(false);
      // The failure is what to read; "saved" would sit next to it as if all had gone well.
      expect(wrapper.find('[data-testid="session-title-message"]').exists()).toBe(false);

      await wrapper.get('[data-testid="session-title-retry"]').trigger("click");
      expect(context.retrySessionTitle).toHaveBeenCalledTimes(1);
    });
  });
});
