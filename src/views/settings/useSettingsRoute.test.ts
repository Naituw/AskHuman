// useSettingsRoute: the one place the window is, the limits it keeps, and a jump to an element
// (scroll, light up for a moment, hand over the action of `place#element#action`).
import { mount } from "@vue/test-utils";
import { defineComponent, h, nextTick, ref } from "vue";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SETTINGS_ACTION_EVENT, SETTINGS_REVEAL_EVENT } from "./targetAction";
import { initialRoute, useSettingsRoute } from "./useSettingsRoute";

function mountRoute(readOnly = false, initial = { page: "overview", child: "" } as const) {
  const everydayIntegrationsReadOnly = ref(readOnly);
  let api!: ReturnType<typeof useSettingsRoute>;
  const wrapper = mount(
    defineComponent({
      setup() {
        api = useSettingsRoute(everydayIntegrationsReadOnly, { ...initial });
        return () => h("div");
      },
    }),
  );
  return { wrapper, api, everydayIntegrationsReadOnly };
}

/** Put an element with `id` in the document; it records the scroll it gets. */
function addTarget(id: string) {
  const el = document.createElement("div");
  el.id = id;
  const scrollIntoView = vi.fn();
  el.scrollIntoView = scrollIntoView;
  document.body.appendChild(el);
  return { el, scrollIntoView };
}

afterEach(() => {
  document.body.innerHTML = "";
  vi.useRealTimers();
});

describe("initialRoute", () => {
  it("opens at the overview without an address", () => {
    expect(initialRoute("")).toEqual({ page: "overview", child: "" });
  });

  it.each([
    ["?tab=popup", { page: "popup", child: "" }],
    ["?tab=remote/ios", { page: "remote", child: "ios" }],
    ["?tab=agents/claude#lifecycle-claude", { page: "agents", child: "claude" }],
    ["?tab=channel", { page: "remote", child: "" }],
    ["?tab=advanced", { page: "remote", child: "tasks" }],
  ])("opens %s where it lives now", (search, route) => {
    expect(initialRoute(search)).toEqual(route);
  });

  it("opens at the overview for an address that names nothing", () => {
    expect(initialRoute("?tab=nowhere")).toEqual({ page: "overview", child: "" });
  });
});

describe("the route", () => {
  it("is where the last navigation went", () => {
    const { api } = mountRoute();
    api.navigate({ page: "remote", child: "slack" });
    expect(api.route.value).toEqual({ page: "remote", child: "slack" });
  });

  it("falls back to the overview for an Agents page the window must not have, and returns when that lifts", () => {
    const { api, everydayIntegrationsReadOnly } = mountRoute();
    api.navigate({ page: "agents", child: "cursor" });
    everydayIntegrationsReadOnly.value = true;
    expect(api.route.value).toEqual({ page: "overview", child: "" });
    everydayIntegrationsReadOnly.value = false;
    expect(api.route.value).toEqual({ page: "agents", child: "cursor" });
  });

  it("forgets the element a jump asked for once the window moves to another place", async () => {
    const { api } = mountRoute();
    api.jumpElement.value = "about-version";
    api.navigate({ page: "about", child: "" });
    expect(api.jumpElement.value).toBe("");
  });
});

describe("gotoSettingsTarget", () => {
  it("waits for the destination mount before choosing a fallback or running an action", async () => {
    const { api } = mountRoute();
    api.navigate({ page: "agents", child: "pi" });
    api.beginPageMount();
    const fallback = addTarget("integration-pi");
    const jump = api.gotoSettingsTarget("lifecycle-pi", "integration-pi", "open");
    api.pageMounted("overview");
    await nextTick();
    expect(api.settingsTargetHighlight.value).toBe("");
    const row = addTarget("lifecycle-pi");
    const action = vi.fn();
    row.el.addEventListener(SETTINGS_ACTION_EVENT, action);
    api.pageMounted("agents/pi");
    await jump;
    expect(row.scrollIntoView).toHaveBeenCalledOnce();
    expect(action).toHaveBeenCalledOnce();
    expect(fallback.scrollIntoView).not.toHaveBeenCalled();
  });

  it("drops a pending jump when navigation supersedes its mount", async () => {
    const { api } = mountRoute();
    api.beginPageMount();
    const jump = api.gotoSettingsTarget("old-target");
    api.navigate({ page: "about", child: "" });
    api.beginPageMount();
    api.pageMounted("about");
    await jump;
    expect(api.settingsTargetHighlight.value).toBe("");
  });

  it("scrolls to the element and lights it up", async () => {
    const { api } = mountRoute();
    const row = addTarget("lifecycle-claude");

    await api.gotoSettingsTarget("lifecycle-claude");

    expect(row.scrollIntoView).toHaveBeenCalledTimes(1);
    expect(api.settingsTargetHighlight.value).toBe("lifecycle-claude");
  });

  it("goes to the fallback when the target is not on the page", async () => {
    const { api } = mountRoute();
    // Only an integrated Agent has a lifecycle row; a card that is not integrated has just its group.
    const group = addTarget("integration-codex");

    await api.gotoSettingsTarget("lifecycle-codex", "integration-codex");

    expect(group.scrollIntoView).toHaveBeenCalledTimes(1);
    expect(api.settingsTargetHighlight.value).toBe("integration-codex");
  });

  it("keeps a missing target without a fallback as it was: nothing to scroll to", async () => {
    const { api } = mountRoute();

    await expect(api.gotoSettingsTarget("lifecycle-nobody")).resolves.toBeUndefined();

    expect(api.settingsTargetHighlight.value).toBe("lifecycle-nobody");
  });

  it("lets whatever folds the target away open before it scrolls there", async () => {
    const { api } = mountRoute();
    const row = addTarget("profiles-claude");
    const order: string[] = [];
    row.el.addEventListener(SETTINGS_REVEAL_EVENT, () => order.push("reveal"));
    row.el.scrollIntoView = vi.fn(() => {
      order.push("scroll");
    });

    await api.gotoSettingsTarget("profiles-claude");

    expect(order).toEqual(["reveal", "scroll"]);
  });

  it("asks for the fallback to be revealed when that is what the jump landed on", async () => {
    const { api } = mountRoute();
    const group = addTarget("integration-codex");
    const heard = vi.fn();
    group.el.addEventListener(SETTINGS_REVEAL_EVENT, heard);

    await api.gotoSettingsTarget("lifecycle-codex", "integration-codex");

    expect(heard).toHaveBeenCalledTimes(1);
  });

  it("asks for nothing when the target is not there", async () => {
    const { api } = mountRoute();
    const heard = vi.fn();
    document.addEventListener(SETTINGS_REVEAL_EVENT, heard);

    await api.gotoSettingsTarget("lifecycle-nobody");
    document.removeEventListener(SETTINGS_REVEAL_EVENT, heard);

    expect(heard).not.toHaveBeenCalled();
  });

  it("clears the highlight a moment after the jump", async () => {
    vi.useFakeTimers();
    const { api } = mountRoute();
    addTarget("integration-pi");

    await api.gotoSettingsTarget("lifecycle-pi", "integration-pi");
    await nextTick();
    expect(api.settingsTargetHighlight.value).toBe("integration-pi");

    vi.advanceTimersByTime(2300);
    expect(api.settingsTargetHighlight.value).toBe("");
  });
});

describe("the action of a jump (place#element#action)", () => {
  it("hands the action to the target only after the target is on screen", async () => {
    const { api } = mountRoute();
    const card = addTarget("channel-ios");
    const order: string[] = [];
    card.el.scrollIntoView = vi.fn(() => {
      order.push("scroll");
    });
    card.el.addEventListener(SETTINGS_ACTION_EVENT, (event) => {
      order.push(`act ${(event as CustomEvent<{ action: string }>).detail.action}`);
    });

    await api.gotoSettingsTarget("channel-ios", undefined, "start");

    expect(order).toEqual(["scroll", "act start"]);
  });

  it("hands over nothing when the link has no action", async () => {
    const { api } = mountRoute();
    const card = addTarget("channel-ios");
    const heard = vi.fn();
    card.el.addEventListener(SETTINGS_ACTION_EVENT, heard);

    await api.gotoSettingsTarget("channel-ios");

    expect(heard).not.toHaveBeenCalled();
    expect(card.scrollIntoView).toHaveBeenCalledTimes(1);
  });

  it("hands over nothing when the target is not there", async () => {
    const { api } = mountRoute();
    const heard = vi.fn();
    document.addEventListener(SETTINGS_ACTION_EVENT, heard);

    await api.gotoSettingsTarget("channel-nobody", undefined, "start");
    document.removeEventListener(SETTINGS_ACTION_EVENT, heard);

    expect(heard).not.toHaveBeenCalled();
  });

  it("hands the action to the fallback when that is what the jump landed on", async () => {
    const { api } = mountRoute();
    const card = addTarget("integration-pi");
    const heard = vi.fn();
    card.el.addEventListener(SETTINGS_ACTION_EVENT, heard);

    await api.gotoSettingsTarget("lifecycle-pi", "integration-pi", "open");

    expect(heard).toHaveBeenCalledTimes(1);
  });
});
