import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, describe, expect, it } from "vitest";
import { i18n } from "../../i18n";
import type { ConsoleFilter } from "./model";
import SidebarHead from "./SidebarHead.vue";
import type { MacOption } from "./sidebarTypes";

const COUNTS: Record<ConsoleFilter, number> = { all: 11, working: 4, idle: 6 };
const MACS: MacOption[] = [
  { id: "mac-a", label: "Studio Mac", count: 2, status: "online" },
  { id: "mac-b", label: "Laptop Mac", count: 0, status: "offline" },
];

const wrappers: VueWrapper[] = [];
afterEach(() => {
  wrappers.splice(0).forEach((w) => w.unmount());
});

function mountHead(props: Record<string, unknown> = {}) {
  const w = mount(SidebarHead, {
    props: {
      filter: "all",
      counts: COUNTS,
      hostFilter: "all",
      macs: [],
      newTaskSupported: true,
      newTaskActive: false,
      awayScope: false,
      ...props,
    },
    global: { plugins: [i18n] },
  });
  wrappers.push(w);
  return w;
}

/** The menu is drawn in the body, away from the sidebar. */
const menuItem = (selector: string) => document.body.querySelector<HTMLButtonElement>(`.inbox-row-menu ${selector}`);

async function openMenu(w: VueWrapper): Promise<void> {
  await w.get('[data-testid="console-filter"]').trigger("click");
  await flushPromises();
}

describe("Agent sidebar head", () => {
  it("has three bare icons: the filter, the new task and the sidebar toggle", () => {
    const w = mountHead();
    expect(w.findAll(".ws-chrome > button").map((b) => b.attributes("data-testid"))).toEqual([
      "console-filter",
      "new-task-button",
      "sidebar-toggle",
    ]);
    // The state filter is a menu now: nothing else sits under the icons.
    expect(w.find(".ws-filterbar").exists()).toBe(false);
    expect(w.find('[data-filter="working"]').exists()).toBe(false);
  });

  it("leaves out the new task icon where no terminal can be launched", () => {
    const w = mountHead({ newTaskSupported: false });
    expect(w.find('[data-testid="new-task-button"]').exists()).toBe(false);
  });

  it("marks the new task icon while its page is open", () => {
    const w = mountHead({ newTaskActive: true });
    const button = w.get('[data-testid="new-task-button"]');
    expect(button.attributes("aria-pressed")).toBe("true");
    expect(button.classes()).toContain("active");
  });

  it("narrows the list by state from the menu, with the count of each state", async () => {
    const w = mountHead({ filter: "working" });
    await openMenu(w);

    const items = [...document.body.querySelectorAll<HTMLElement>('.inbox-row-menu [data-filter]')];
    expect(items.map((item) => item.getAttribute("data-filter"))).toEqual(["all", "working", "idle"]);
    expect(items.map((item) => item.querySelector("small")?.textContent)).toEqual(["11", "4", "6"]);
    expect(items.map((item) => item.getAttribute("aria-checked"))).toEqual(["false", "true", "false"]);
    // Without a second Mac the menu has no Mac section.
    expect(menuItem("[data-host-tab]")).toBeNull();

    menuItem('[data-filter="idle"]')!.click();
    await flushPromises();
    expect(w.emitted("update:filter")).toEqual([["idle"]]);
    expect(menuItem('[data-filter="idle"]')).toBeNull();
  });

  it("puts a dot on the filter icon while the list is narrowed", async () => {
    const plain = mountHead();
    expect(plain.get('[data-testid="console-filter"]').classes()).not.toContain("narrowed");

    const byState = mountHead({ filter: "idle" });
    expect(byState.get('[data-testid="console-filter"]').classes()).toContain("narrowed");

    const byMac = mountHead({ hostFilter: "mac-a", macs: MACS });
    const button = byMac.get('[data-testid="console-filter"]');
    expect(button.classes()).toContain("narrowed");
    expect(button.attributes("title")).toContain("Studio Mac");
  });

  it("chooses a Mac from the same menu, and says which Macs cannot be reached", async () => {
    const w = mountHead({ macs: MACS });
    await openMenu(w);

    expect(menuItem('[data-host-tab="all"]')!.querySelector("small")?.textContent).toBe("2");
    expect(menuItem('[data-host-tab="mac-a"]')!.getAttribute("data-host-status")).toBe("online");
    expect(menuItem('[data-host-tab="mac-b"]')!.getAttribute("data-host-status")).toBe("offline");

    menuItem('[data-host-tab="mac-a"]')!.click();
    await flushPromises();
    expect(w.emitted("update:hostFilter")).toEqual([["mac-a"]]);
  });

  it("offers the scope of away and mute only when asked to", async () => {
    const without = mountHead({ macs: MACS });
    await openMenu(without);
    expect(menuItem('[data-testid="cross-away-trigger"]')).toBeNull();
    document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    await flushPromises();

    const w = mountHead({ macs: MACS, awayScope: true });
    await openMenu(w);
    menuItem('[data-testid="cross-away-trigger"]')!.click();
    await flushPromises();
    expect(w.emitted("awayScope")).toHaveLength(1);
  });
});
