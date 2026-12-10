// SAdvanced: the rows most people never need, folded under one line at the foot of a card.
import { mount } from "@vue/test-utils";
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { i18n } from "../../../i18n";
import { revealSettingsTarget } from "../targetAction";
import SAdvanced from "./SAdvanced.vue";

const t = (key: string) => i18n.global.t(key);

function mountFold(props: { title?: string } = {}) {
  return mount(SAdvanced, {
    props,
    slots: { default: '<div id="folded-row" class="folded-row">A rarely used row</div>' },
    attachTo: document.body,
    global: { plugins: [i18n] },
  });
}

beforeEach(() => {
  i18n.global.locale.value = "en";
});

afterEach(() => {
  document.body.innerHTML = "";
});

describe("SAdvanced", () => {
  it("starts folded: the toggle says so and the rows under it cannot be reached", () => {
    const wrapper = mountFold();
    const toggle = wrapper.get('[data-testid="advanced-toggle"]');
    expect(toggle.text()).toBe("Advanced options");
    expect(toggle.attributes("aria-expanded")).toBe("false");
    expect(wrapper.get(".sx-adv-wrap").classes()).not.toContain("open");
    expect(wrapper.get(".sx-adv").attributes("inert")).toBeDefined();
  });

  it("keeps the folded rows in the page, so what they hold survives the fold being closed", () => {
    const wrapper = mountFold();
    expect(wrapper.find("#folded-row").exists()).toBe(true);
  });

  it("opens and closes with its toggle", async () => {
    const wrapper = mountFold();
    const toggle = wrapper.get('[data-testid="advanced-toggle"]');

    await toggle.trigger("click");
    expect(toggle.attributes("aria-expanded")).toBe("true");
    expect(toggle.classes()).toContain("open");
    expect(wrapper.get(".sx-adv-wrap").classes()).toContain("open");
    expect(wrapper.get(".sx-adv").attributes("inert")).toBeUndefined();

    await toggle.trigger("click");
    expect(toggle.attributes("aria-expanded")).toBe("false");
    expect(wrapper.get(".sx-adv-wrap").classes()).not.toContain("open");
    expect(wrapper.get(".sx-adv").attributes("inert")).toBeDefined();
  });

  it("names its toggle as it is asked to, and in the language of the window", async () => {
    expect(mountFold({ title: "Max mode" }).get('[data-testid="advanced-toggle"]').text()).toBe("Max mode");

    i18n.global.locale.value = "zh";
    const wrapper = mountFold();
    expect(wrapper.get('[data-testid="advanced-toggle"]').text()).toBe(t("settings.ui.advanced"));
    expect(wrapper.get('[data-testid="advanced-toggle"]').text()).not.toBe("Advanced options");
  });

  it("opens at once, without its slide, when a jump reveals a row inside it", async () => {
    const wrapper = mountFold();
    revealSettingsTarget(wrapper.get("#folded-row").element);
    await nextTick();
    // The scroll that follows a jump measures the rows where they will stay, so they do not slide in.
    expect(wrapper.get(".sx-adv-wrap").classes()).toEqual(expect.arrayContaining(["open", "instant"]));
    expect(wrapper.get('[data-testid="advanced-toggle"]').attributes("aria-expanded")).toBe("true");
    expect(wrapper.get(".sx-adv").attributes("inert")).toBeUndefined();

    await nextTick();
    expect(wrapper.get(".sx-adv-wrap").classes()).toContain("open");
    expect(wrapper.get(".sx-adv-wrap").classes()).not.toContain("instant");
  });

  it("is left open by a jump to a row of a fold that is already open", async () => {
    const wrapper = mountFold();
    await wrapper.get('[data-testid="advanced-toggle"]').trigger("click");
    revealSettingsTarget(wrapper.get("#folded-row").element);
    await nextTick();
    expect(wrapper.get(".sx-adv-wrap").classes()).toContain("open");
    expect(wrapper.get(".sx-adv-wrap").classes()).not.toContain("instant");
  });

  it("slides again when it is closed and opened by hand after a jump", async () => {
    const wrapper = mountFold();
    revealSettingsTarget(wrapper.get("#folded-row").element);
    await nextTick();
    await nextTick();
    await wrapper.get('[data-testid="advanced-toggle"]').trigger("click");
    await wrapper.get('[data-testid="advanced-toggle"]').trigger("click");
    expect(wrapper.get(".sx-adv-wrap").classes()).toContain("open");
    expect(wrapper.get(".sx-adv-wrap").classes()).not.toContain("instant");
  });
});
