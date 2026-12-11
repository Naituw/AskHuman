import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../i18n/en";
import type { SessionTitlePeriod } from "../lib/types";

const mocks = vi.hoisted(() => ({ open: vi.fn() }));
vi.mock("../lib/ipc", () => ({ openHistorySession: mocks.open }));
import TitleHistoryMenu from "./TitleHistoryMenu.vue";

const periods: SessionTitlePeriod[] = [
  { title: "Fix popup", src: "agent", fromMs: 1_000, toMs: 2_000 },
  { title: "Hopper analysis", src: "manual", fromMs: 2_000, toMs: 3_000 },
  { title: "Ship it", src: "agent", fromMs: 3_000, toMs: null },
];

let wrapper: VueWrapper | undefined;

function mountMenu(list: SessionTitlePeriod[] = periods) {
  wrapper = mount(TitleHistoryMenu, {
    props: { periods: list, agentKind: "codex", sessionId: "s1" },
    attachTo: document.body,
    global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] },
  });
  return wrapper;
}

const panel = () => document.body.querySelector<HTMLElement>("[data-testid=title-history-panel]");
const button = () => wrapper!.get("[data-testid=title-history-button]");

async function openMenu() {
  await button().trigger("click");
  await nextTick();
}

describe("TitleHistoryMenu", () => {
  beforeEach(() => {
    mocks.open.mockReset();
    mocks.open.mockResolvedValue(undefined);
  });

  afterEach(() => {
    wrapper?.unmount();
    wrapper = undefined;
  });

  it("is a button with the number of titles the session has had", () => {
    mountMenu();
    expect(button().text()).toBe("3");
    expect(button().attributes("aria-label")).toBe("Title history (3)");
    expect(button().attributes("aria-expanded")).toBe("false");
    expect(panel()).toBeNull();
  });

  it("opens the timeline in a panel on the page and closes it with the button", async () => {
    mountMenu();
    await openMenu();
    expect(button().attributes("aria-expanded")).toBe("true");
    expect(panel()?.querySelectorAll("[data-testid=session-title-row]")).toHaveLength(3);
    await openMenu();
    expect(panel()).toBeNull();
    expect(button().attributes("aria-expanded")).toBe("false");
  });

  it("closes on Escape and gives the focus back to the button", async () => {
    mountMenu();
    await openMenu();
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await nextTick();
    expect(panel()).toBeNull();
    expect(document.activeElement).toBe(button().element);
  });

  it("closes on a press outside it, not on one inside it", async () => {
    mountMenu();
    await openMenu();
    panel()!.querySelector(".stl-title")!.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    await nextTick();
    expect(panel()).not.toBeNull();
    document.body.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    await nextTick();
    expect(panel()).toBeNull();
  });

  it("closes when the window loses focus", async () => {
    mountMenu();
    await openMenu();
    window.dispatchEvent(new Event("blur"));
    await nextTick();
    expect(panel()).toBeNull();
  });

  it("closes once it has opened History", async () => {
    mountMenu();
    await openMenu();
    panel()!.querySelector<HTMLButtonElement>("[data-testid=session-title-open-session]")!.click();
    await flushPromises();
    expect(mocks.open).toHaveBeenCalledWith("codex", "s1", undefined, undefined);
    expect(panel()).toBeNull();
  });

  it("closes when the list no longer holds a choice, and for another session", async () => {
    const view = mountMenu();
    await openMenu();
    await view.setProps({ periods: periods.slice(0, 1) });
    expect(panel()).toBeNull();
    await view.setProps({ periods });
    await openMenu();
    expect(panel()).not.toBeNull();
    await view.setProps({ sessionId: "s2" });
    expect(panel()).toBeNull();
  });

  it("lets go of the window once it is gone", async () => {
    const remove = vi.spyOn(window, "removeEventListener");
    mountMenu();
    await openMenu();
    wrapper!.unmount();
    wrapper = undefined;
    expect(remove.mock.calls.map(([name]) => name)).toEqual(
      expect.arrayContaining(["pointerdown", "keydown", "resize", "blur"]),
    );
    remove.mockRestore();
  });
});
