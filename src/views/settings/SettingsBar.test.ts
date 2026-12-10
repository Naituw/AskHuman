// SettingsBar: the bar over the page: where we are (with the way back), its name once the page's own
// head has scrolled away, and the quiet "saved" after a change.
import { mount } from "@vue/test-utils";
import { ref } from "vue";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import type { SettingsRoute } from "./nav";
import SettingsBar from "./SettingsBar.vue";

const useSettingsContext = vi.hoisted(() => vi.fn());

vi.mock("./context", () => ({ useSettingsContext }));

const navigate = vi.fn();

function mountBar(
  route: SettingsRoute,
  props: Partial<{ scrolled: boolean; saved: boolean; searching: boolean; dragRegion: "" | null }> = {},
) {
  useSettingsContext.mockReturnValue({ route: ref(route), navigate });
  return mount(SettingsBar, {
    props: { scrolled: false, saved: false, searching: false, dragRegion: null, ...props },
    global: { plugins: [i18n] },
  });
}

beforeEach(() => {
  i18n.global.locale.value = "en";
  navigate.mockReset();
});

describe("SettingsBar: where we are", () => {
  it("shows a sub-page as its parent and itself, with the way back one click away", async () => {
    const wrapper = mountBar({ page: "agents", child: "claude" });
    const crumb = wrapper.get(".sx-crumb");
    expect(crumb.get('[data-testid="crumb-parent"]').text()).toBe("Agents");
    expect(crumb.get(".sx-crumb-current").text()).toBe("Claude Code");
    expect(wrapper.find('[data-testid="bar-title"]').exists()).toBe(false);

    await wrapper.get('[data-testid="crumb-parent"]').trigger("click");
    expect(navigate).toHaveBeenCalledTimes(1);
    expect(navigate).toHaveBeenCalledWith({ page: "agents", child: "" });
  });

  it("goes back to the hub of the section the sub-page is in", async () => {
    const wrapper = mountBar({ page: "remote", child: "tasks" });
    expect(wrapper.get(".sx-crumb-current").text()).toBe("Agent tasks");
    await wrapper.get('[data-testid="crumb-parent"]').trigger("click");
    expect(navigate).toHaveBeenCalledWith({ page: "remote", child: "" });
  });

  it("names a page without a parent in the bar, there for when its own head has scrolled away", () => {
    const wrapper = mountBar({ page: "general", child: "" });
    expect(wrapper.find(".sx-crumb").exists()).toBe(false);
    expect(wrapper.get('[data-testid="bar-title"]').text()).toBe("General");
    // The page's own head says it too, so a screen reader hears it once.
    expect(wrapper.get('[data-testid="bar-title"]').attributes("aria-hidden")).toBe("true");
  });

  it("speaks Chinese when the interface is Chinese", () => {
    i18n.global.locale.value = "zh";
    const wrapper = mountBar({ page: "away", child: "" });
    expect(wrapper.get('[data-testid="bar-title"]').text()).not.toBe("Away");
    expect(wrapper.get('[data-testid="bar-title"]').text()).toBe("离开模式");
  });

  it("says it is showing search results, whatever page is behind them", () => {
    const wrapper = mountBar({ page: "agents", child: "claude" }, { searching: true });
    expect(wrapper.find(".sx-crumb").exists()).toBe(false);
    const title = wrapper.get('[data-testid="bar-title"]');
    expect(title.text()).toBe("Search results");
    expect(title.classes()).toContain("always");
  });

  it("only shows a page's name in the bar once it may, and a search's name at once", () => {
    const wrapper = mountBar({ page: "general", child: "" });
    expect(wrapper.get('[data-testid="bar-title"]').classes()).not.toContain("always");
  });
});

describe("SettingsBar: scrolling and dragging", () => {
  it("marks the bar once the page has scrolled under it", () => {
    expect(mountBar({ page: "general", child: "" }).get("header").classes()).not.toContain("scrolled");
    expect(mountBar({ page: "general", child: "" }, { scrolled: true }).get("header").classes()).toContain("scrolled");
  });

  it("is where a macOS window is dragged by, and nothing elsewhere", () => {
    const mac = mountBar({ page: "general", child: "" }, { dragRegion: "" });
    expect(mac.get("header").attributes("data-tauri-drag-region")).toBe("");
    const other = mountBar({ page: "general", child: "" }, { dragRegion: null });
    expect(other.get("header").attributes("data-tauri-drag-region")).toBeUndefined();
  });
});

describe("SettingsBar: saved", () => {
  it("is quiet until something was saved", () => {
    const note = mountBar({ page: "general", child: "" }).get('[data-testid="saved-note"]');
    expect(note.classes()).not.toContain("on");
    expect(note.attributes("aria-hidden")).toBe("true");
  });

  it("says so for a change that was saved, as a status for a screen reader too", () => {
    const note = mountBar({ page: "general", child: "" }, { saved: true }).get('[data-testid="saved-note"]');
    expect(note.classes()).toContain("on");
    expect(note.attributes("aria-hidden")).toBe("false");
    expect(note.attributes("role")).toBe("status");
    expect(note.text()).toBe("Saved");
  });

  it("speaks Chinese when the interface is Chinese", () => {
    i18n.global.locale.value = "zh";
    const note = mountBar({ page: "general", child: "" }, { saved: true }).get('[data-testid="saved-note"]');
    expect(note.text()).toBe("已自动保存");
  });
});
