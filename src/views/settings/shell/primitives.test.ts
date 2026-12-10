// The shell's small parts: a row's "i", and a group that is not a card.
import { mount } from "@vue/test-utils";
import { describe, expect, it } from "vitest";
import SGroup from "./SGroup.vue";
import SInfo from "./SInfo.vue";
import SRow from "./SRow.vue";

describe("SInfo", () => {
  it("carries its text for the window's floating tip, and for a screen reader", () => {
    const wrapper = mount(SInfo, { props: { text: "The long print" } });
    const info = wrapper.get(".sx-info");
    expect(info.attributes("data-tip")).toBe("The long print");
    expect(info.attributes("aria-label")).toBe("The long print");
    expect(info.attributes("role")).toBe("img");
    // Reachable by keyboard, so the tip shows on focus too.
    expect(info.attributes("tabindex")).toBe("0");
    // The floating tip is the only bubble: no second, native one.
    expect(info.attributes("title")).toBeUndefined();
  });
});

describe("SRow", () => {
  it("puts the long print behind an \"i\" after the title, not in the text of the row", () => {
    const wrapper = mount(SRow, {
      props: { title: "Lifecycle", desc: "One line", tip: "The paragraph that would crowd the row" },
    });
    expect(wrapper.get(".sx-row-label .sx-info").attributes("data-tip")).toBe("The paragraph that would crowd the row");
    expect(wrapper.get(".sx-row-label").text()).toBe("Lifecycle");
    expect(wrapper.get(".sx-row-sub").text()).toBe("One line");
    expect(wrapper.text()).not.toContain("paragraph");
  });

  it("has no \"i\" without a tip", () => {
    const wrapper = mount(SRow, { props: { title: "Plain", desc: "Only a line" } });
    expect(wrapper.find(".sx-info").exists()).toBe(false);
  });

  it("puts the \"i\" after a title given as a slot as well", () => {
    const wrapper = mount(SRow, {
      props: { tip: "Explained" },
      slots: { title: '<b class="custom">Custom title</b>' },
    });
    const label = wrapper.get(".sx-row-label");
    expect(label.get(".custom").text()).toBe("Custom title");
    expect(label.get(".sx-info").attributes("data-tip")).toBe("Explained");
  });
});

describe("SGroup", () => {
  it("holds its rows in one card", () => {
    const wrapper = mount(SGroup, { props: { title: "Group" }, slots: { default: '<div class="in">row</div>' } });
    expect(wrapper.find(".sx-card .in").exists()).toBe(true);
    expect(wrapper.find(".sx-bare").exists()).toBe(false);
  });

  it("is not a card when bare: what it holds are cards themselves", () => {
    const wrapper = mount(SGroup, {
      props: { title: "Status", bare: true },
      slots: { default: '<div class="tile">tile</div><div class="tile">tile</div>' },
    });
    expect(wrapper.get("h2").text()).toBe("Status");
    expect(wrapper.find(".sx-card").exists()).toBe(false);
    expect(wrapper.findAll(".sx-bare .tile")).toHaveLength(2);
  });

  it("still carries a footnote when bare", () => {
    const wrapper = mount(SGroup, { props: { bare: true, footer: "Under the tiles" } });
    expect(wrapper.get(".sx-group-footer").text()).toBe("Under the tiles");
  });
});
