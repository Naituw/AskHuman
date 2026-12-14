// The parts a mark is drawn with (docs/specs/session-marks.md D8–D10): the glyph, the corner chip on an avatar and the label pill.
import { mount } from "@vue/test-utils";
import { describe, expect, it } from "vitest";
import BrandBadge from "../views/setup/BrandBadge.vue";
import { MARK_ICON_SHAPES } from "../lib/sessionMarkIcons";
import { MARK_COLOR_HEX, type SessionMark } from "../lib/sessionMarks";
import MarkGlyph from "./MarkGlyph.vue";
import MarkLabelPill from "./MarkLabelPill.vue";

const mark = (glyph: string, color: SessionMark["color"] = "blue", label = ""): SessionMark => ({ glyph, color, label });

describe("MarkGlyph", () => {
  it("draws a text character in its one-colour text form, so no system turns a symbol into a colour emoji", () => {
    const text = mount(MarkGlyph, { props: { glyph: "§" } }).get("i.mark-char").text();
    expect(text).toBe("§\uFE0E");
  });

  it("paints a built-in icon as a mask, not as an <svg> that a window's own svg rules would reach", () => {
    // A window sizes and strokes the `svg` in its header for its own buttons; an icon drawn as one of them overflowed its chip.
    const wrapper = mount(MarkGlyph, { props: { glyph: "i:rocket" } });
    expect(wrapper.find("svg").exists()).toBe(false);
    const style = wrapper.get("i.mark-icon").attributes("style") ?? "";
    expect(style).toContain("--mark-icon: url(");
    const svg = decodeURIComponent(/data:image\/svg\+xml,([^")]*)/.exec(style)![1]);
    const parsed = new DOMParser().parseFromString(svg, "image/svg+xml");
    expect(parsed.getElementsByTagName("parsererror")).toHaveLength(0);
    expect(parsed.documentElement.getAttribute("viewBox")).toBe(MARK_ICON_SHAPES.rocket.viewBox);
    expect(parsed.querySelector("path")!.getAttribute("d")).toBe(MARK_ICON_SHAPES.rocket.d);
  });

  it("draws the plain dot for an icon name the library does not have", () => {
    const wrapper = mount(MarkGlyph, { props: { glyph: "i:nope" } });
    expect(wrapper.find("i.mark-char").exists()).toBe(false);
    const dot = mount(MarkGlyph, { props: { glyph: "i:circle" } });
    expect(wrapper.get("i.mark-icon").attributes("style")).toBe(dot.get("i.mark-icon").attributes("style"));
  });
});

describe("the corner chip of a BrandBadge", () => {
  it("is drawn only for a marked session, in the colour of the mark", () => {
    const plain = mount(BrandBadge, { props: { id: "claude", size: "list" } });
    expect(plain.find(".session-mark-chip").exists()).toBe(false);
    expect(plain.attributes("data-marked")).toBeUndefined();

    const marked = mount(BrandBadge, { props: { id: "claude", size: "list", mark: mark("F", "orange", "前端") } });
    expect(marked.attributes("data-marked")).toBe("");
    expect(marked.attributes("style")).toContain(`--mk: ${MARK_COLOR_HEX.orange}`);
    const chip = marked.get(".session-mark-chip");
    expect(chip.text()).toBe("F\uFE0E");
    expect(chip.attributes("aria-hidden")).toBe("true");
  });

  it("carries an icon mark as a mask and keeps the avatar's own mark", () => {
    const wrapper = mount(BrandBadge, { props: { id: "cursor", size: "row", mark: mark("i:bolt", "red") } });
    expect(wrapper.find(".session-mark-chip i.mark-icon").exists()).toBe(true);
    expect(wrapper.find(".session-mark-chip svg").exists()).toBe(false);
    expect(wrapper.find(".brand-mark").exists()).toBe(true);
  });

  it("marks an avatar that has no logo of its own too", () => {
    const wrapper = mount(BrandBadge, { props: { id: "nobody", label: "Nobody", mark: mark("N", "slate") } });
    expect(wrapper.find(".brand-glyph").exists()).toBe(true);
    expect(wrapper.find(".session-mark-chip").exists()).toBe(true);
  });
});

describe("MarkLabelPill", () => {
  it("shows the label in the colour of the mark, with the whole label as its tooltip", () => {
    const pill = mount(MarkLabelPill, { props: { mark: mark("F", "green", "iOS发版") } }).get(".mark-pill");
    expect(pill.text()).toBe("iOS发版");
    expect(pill.attributes("title")).toBe("iOS发版");
    expect(pill.attributes("style")).toContain("--mk");
  });

  it("is nothing for a mark without a label, or no mark at all", () => {
    expect(mount(MarkLabelPill, { props: { mark: mark("F") } }).find(".mark-pill").exists()).toBe(false);
    expect(mount(MarkLabelPill, { props: { mark: null } }).find(".mark-pill").exists()).toBe(false);
    expect(mount(MarkLabelPill, { props: { mark: undefined } }).find(".mark-pill").exists()).toBe(false);
  });
});
