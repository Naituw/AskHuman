import { describe, expect, it, vi } from "vitest";
import { mount } from "@vue/test-utils";
import { i18n } from "../../i18n";
import AgentProfilesSection from "./AgentProfilesSection.vue";
import type { DiscoveredProfileInfo, ExtraProfileStatus } from "../../lib/types";

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(async () => "/tmp/picked-dir"),
}));

describe("AgentProfilesSection", () => {
  it("renders discovered isolated homes and emits explicit enable / ignore actions", async () => {
    i18n.global.locale.value = "en";
    const discovered: DiscoveredProfileInfo[] = [
      {
        agent: "antigravity",
        root: "/Users/test/host-data/providers/antigravity/ac0a3dfd",
        displayRoot: "~/host-data/providers/antigravity/ac0a3dfd",
        label: "antigravity",
        source: "discovered",
      },
    ];
    const wrapper = mount(AgentProfilesSection, {
      props: { agent: "antigravity", profiles: [], discovered, busy: false },
      global: { plugins: [i18n] },
    });

    const row = wrapper.get(`[data-testid="discovered-profile-${discovered[0].root}"]`);
    expect(row.text()).toContain("antigravity");
    const pathEl = row.get(".agent-path");
    expect(pathEl.text()).toBe("~/host-data/providers/antigravity/ac0a3dfd");
    expect(pathEl.attributes("title")).toBe(discovered[0].root);

    const buttons = row.findAll("button");
    await buttons[0].trigger("click");
    expect(wrapper.emitted("add")?.[0]).toEqual([
      discovered[0].root,
      "antigravity",
      "discovered",
    ]);

    await buttons[1].trigger("click");
    expect(wrapper.emitted("dismiss")?.[0]).toEqual([discovered[0].root]);
  });

  it("shows conflict detach action, sync button, and manual add form", async () => {
    i18n.global.locale.value = "en";
    const profiles: ExtraProfileStatus[] = [
      {
        id: "antigravity-1234",
        agent: "antigravity",
        root: "/tmp/ag-alt",
        label: "Alt AG",
        source: "manual",
        enabled: true,
        state: "conflict",
        mode: "mcp",
        needsUpdate: false,
        error: "rules/AGENTS.md was changed outside AskHuman",
        hostPluginDisabled: false,
        mcpGrant: null,
      },
    ];
    const wrapper = mount(AgentProfilesSection, {
      props: { agent: "antigravity", profiles, discovered: [], busy: false },
      global: { plugins: [i18n] },
    });

    const item = wrapper.get('[data-testid="extra-profile-antigravity-1234"]');
    expect(item.text()).toContain("rules/AGENTS.md was changed outside AskHuman");
    expect(item.text()).toContain("Forget without deleting");

    // When an enabled extra Antigravity profile lacks an MCP grant, its hint points to that
    // profile's own antigravity-cli/settings.json rather than ~/.gemini.
    const grantWrapper = mount(AgentProfilesSection, {
      props: {
        agent: "antigravity",
        profiles: [
          {
            ...profiles[0],
            state: "synced",
            error: null,
            displayRoot: "~/alt-gemini",
            mcpGrant: false,
          },
        ],
        discovered: [],
        busy: false,
      },
      global: { plugins: [i18n] },
    });
    const grantText = grantWrapper.get('[data-testid="extra-profile-antigravity-1234"]').text();
    expect(grantText).toContain("~/alt-gemini/antigravity-cli/settings.json");
    expect(grantText).not.toContain("~/.gemini/antigravity-cli/settings.json");

    const detachBtn = item.findAll("button").find((b) => b.text().includes("Forget without deleting"))!;
    await detachBtn.trigger("click");
    expect(wrapper.emitted("remove")?.[0]).toEqual(["antigravity-1234", true]);

    await wrapper.get('[data-testid="agent-profile-add-toggle-antigravity"]').trigger("click");
    const form = wrapper.get('[data-testid="profile-add-form-antigravity"]');
    const inputs = form.findAll("input");
    await inputs[0].setValue("/tmp/custom-ag");
    await inputs[1].setValue("Custom");
    const confirmBtn = form.findAll("button").find((b) => b.text() === "Add")!;
    await confirmBtn.trigger("click");
    expect(wrapper.emitted("add")?.[0]).toEqual(["/tmp/custom-ag", "Custom", "manual"]);
  });

  describe("as a group of its own", () => {
    it("has a title with its explanation behind an \"i\", an add button beside it, and no footer", () => {
      i18n.global.locale.value = "en";
      const wrapper = mount(AgentProfilesSection, {
        props: { agent: "claude", profiles: [], discovered: [], busy: false },
        global: { plugins: [i18n] },
      });
      const group = wrapper.get("#agent-profiles-claude");
      expect(group.classes()).toContain("sx-group");
      expect(group.get("h2").text()).toBe("Extra config directories");
      expect(group.get("h2 .sx-info").attributes("data-tip")).toBe(i18n.global.t("settings.integration.profiles.hint"));
      expect(group.get(".sx-group-act").find('[data-testid="agent-profile-add-toggle-claude"]').exists()).toBe(true);
      expect(group.find(".sx-group-footer").exists()).toBe(false);
    });
  });

  describe("bare, inside a card that already exists", () => {
    function mountBare(over: Partial<{ busy: boolean }> = {}) {
      return mount(AgentProfilesSection, {
        props: { agent: "claude", profiles: [], discovered: [], busy: false, bare: true, ...over },
        global: { plugins: [i18n] },
      });
    }

    it("is a row with the add button, and no card or title of its own", () => {
      i18n.global.locale.value = "en";
      const wrapper = mountBare();
      expect(wrapper.find(".sx-group").exists()).toBe(false);
      expect(wrapper.find(".sx-card").exists()).toBe(false);
      const row = wrapper.get("#agent-profiles-claude");
      expect(row.classes()).toContain("sx-row");
      expect(row.get(".sx-row-label").text()).toBe("Extra config directories");
      expect(row.find('[data-testid="agent-profile-add-toggle-claude"]').exists()).toBe(true);
    });

    it("is its name with what it is for behind an \"i\", and no line under it", () => {
      i18n.global.locale.value = "en";
      const row = mountBare().get("#agent-profiles-claude");
      expect(row.find(".sx-row-sub").exists()).toBe(false);
      expect(row.get(".sx-info").attributes("data-tip")).toBe(i18n.global.t("settings.integration.profiles.hint"));
    });

    it("explains an isolated Antigravity directory differently", () => {
      i18n.global.locale.value = "en";
      const wrapper = mount(AgentProfilesSection, {
        props: { agent: "antigravity", profiles: [], discovered: [], busy: false, bare: true },
        global: { plugins: [i18n] },
      });
      expect(wrapper.get(".sx-info").attributes("data-tip")).toBe(
        i18n.global.t("settings.integration.profiles.antigravityHint"),
      );
    });

    it("opens the add form from the row's button and closes it again", async () => {
      i18n.global.locale.value = "en";
      const wrapper = mountBare();
      const toggle = wrapper.get('[data-testid="agent-profile-add-toggle-claude"]');
      expect(wrapper.find('[data-testid="profile-add-form-claude"]').exists()).toBe(false);
      await toggle.trigger("click");
      expect(wrapper.find('[data-testid="profile-add-form-claude"]').exists()).toBe(true);
      expect(toggle.text()).toBe("Cancel");
      await toggle.trigger("click");
      expect(wrapper.find('[data-testid="profile-add-form-claude"]').exists()).toBe(false);
    });

    it("locks the add button while the Agent is busy", () => {
      i18n.global.locale.value = "en";
      const toggle = mountBare({ busy: true }).get('[data-testid="agent-profile-add-toggle-claude"]');
      expect(toggle.attributes("disabled")).toBeDefined();
    });
  });
});
