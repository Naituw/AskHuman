import { mount } from "@vue/test-utils";
import { reactive, ref } from "vue";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../../i18n";
import AwayPage from "./AwayPage.vue";

const useSettingsContext = vi.hoisted(() => vi.fn());

vi.mock("../context", () => ({ useSettingsContext }));

describe("AwayPage", () => {
  const persist = vi.fn(async () => {});
  const goTo = vi.fn();

  function setup(opts: { mac: boolean; pushAfterSecs?: number }) {
    const config = ref({
      general: reactive({
        away: { capsule: true, welcomeBack: true, pushAfterSecs: opts.pushAfterSecs ?? 60 },
      }),
    });
    useSettingsContext.mockReturnValue({ config, persist, goTo, isMac: opts.mac });
    return { config, wrapper: mount(AwayPage, { global: { plugins: [i18n] } }) };
  }

  const waitOptions = (wrapper: ReturnType<typeof setup>["wrapper"]) =>
    wrapper.findAll('[data-testid="away-push-after"] option').map((o) => o.text());

  beforeEach(() => {
    i18n.global.locale.value = "en";
    persist.mockClear();
    goTo.mockClear();
  });

  it("is named after the mode, with a line on what it is for", () => {
    const { wrapper } = setup({ mac: true });
    expect(wrapper.get("h1").text()).toBe("Away mode");
    expect(wrapper.get(".sx-head-sub").text()).toContain("AskHuman answers for you");
  });

  it("on a Mac shows the capsule and welcome-back switches and the push wait", () => {
    const { wrapper } = setup({ mac: true });
    expect(wrapper.find('[data-testid="away-card"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="away-capsule"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="away-welcome-back"]').exists()).toBe(true);
    expect(waitOptions(wrapper)).toEqual([
      "Immediately",
      "After the Mac is idle for 1 min",
      "After the Mac is idle for 5 min",
    ]);
    expect((wrapper.get('[data-testid="away-push-after"]').element as HTMLSelectElement).value).toBe("60");
  });

  it("says what the capsule and the push wait are in one line each, with the long print behind an \"i\"", () => {
    const { wrapper } = setup({ mac: true });
    const capsule = wrapper.get("#away-capsule");
    expect(capsule.get(".sx-row-sub").text()).toBe(i18n.global.t("settings.ui.brief.capsule"));
    expect(capsule.get(".sx-row-label .sx-info").attributes("data-tip")).toBe(
      i18n.global.t("settings.away.capsuleHint"),
    );
    const welcomeBack = wrapper.get("#away-welcome-back");
    expect(welcomeBack.get(".sx-row-sub").text()).toBe(i18n.global.t("settings.ui.brief.welcomeBack"));
    expect(welcomeBack.get(".sx-row-label .sx-info").attributes("data-tip")).toBe(
      i18n.global.t("settings.away.welcomeBackHint"),
    );
    const wait = wrapper.get("#away-push-after");
    expect(wait.get(".sx-row-sub").text()).toBe(i18n.global.t("settings.ui.brief.pushWait"));
    expect(wait.get(".sx-row-label .sx-info").attributes("data-tip")).toBe(i18n.global.t("settings.away.pushHint"));
  });

  it("lists a hand-edited wait in its place, marked as custom", () => {
    const { wrapper } = setup({ mac: true, pushAfterSecs: 120 });
    const options = waitOptions(wrapper);
    expect(options).toHaveLength(4);
    expect(options[2]).toBe("After the Mac is idle for 2 min (custom)");
  });

  it("off a Mac has only what applies there: the push wait", () => {
    const { wrapper } = setup({ mac: false });
    expect(wrapper.find('[data-testid="away-card"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="away-capsule"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="away-welcome-back"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="away-push-after"]').exists()).toBe(true);
  });

  it("saves when a switch or the wait changes", async () => {
    const { wrapper, config } = setup({ mac: true });
    await wrapper.get('[data-testid="away-capsule"]').setValue(false);
    expect(config.value.general.away.capsule).toBe(false);
    expect(persist).toHaveBeenCalledTimes(1);
    await wrapper.get('[data-testid="away-welcome-back"]').setValue(false);
    expect(config.value.general.away.welcomeBack).toBe(false);
    expect(persist).toHaveBeenCalledTimes(2);
    await wrapper.get('[data-testid="away-push-after"]').setValue("300");
    expect(config.value.general.away.pushAfterSecs).toBe(300);
    expect(persist).toHaveBeenCalledTimes(3);
  });

  it("leads from the push wait to the phone page, where the wait outside away mode is set", async () => {
    const { wrapper } = setup({ mac: true });
    const link = wrapper.get('[data-testid="away-push-timing-link"]');
    expect(link.text()).toContain("shorter of the two applies");
    await link.trigger("click");
    expect(goTo).toHaveBeenCalledWith("remote/ios#ios-timing");
  });

  it("says how away mode starts and ends, and that only the person can end it", () => {
    const { wrapper } = setup({ mac: true });
    const how = wrapper.get("#away-howto").text();
    expect(how).toContain("AskHuman away on");
    expect(how).toContain("/away");
    expect(how).toContain("Only you can end it");
    expect(how).toContain("/back");
  });

  it("speaks Chinese when the interface is Chinese", () => {
    i18n.global.locale.value = "zh";
    const { wrapper } = setup({ mac: true });
    expect(wrapper.get("h1").text()).toBe("离开模式");
    expect(wrapper.get("#away-desktop").text()).toContain("桌面胶囊");
    expect(wrapper.get("#away-phone").text()).toContain("推送到手机的等待时间");
  });
});
