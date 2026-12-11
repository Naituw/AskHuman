import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { nextTick, ref } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { SessionTitlePeriod } from "../../lib/types";

const mocks = vi.hoisted(() => ({ setTitle: vi.fn(), timeline: vi.fn(), open: vi.fn() }));
vi.mock("../../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/ipc")>()),
  popupSetSessionTitle: mocks.setTitle,
  sessionTitleTimeline: mocks.timeline,
  openHistorySession: mocks.open,
}));
vi.mock("../../lib/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/platform")>()),
  isMac: true,
}));
import PopupNavbar from "./PopupNavbar.vue";
import { PopupCtxKey, type PopupContext } from "./context";

// The titles a session has had, behind a button in the popup's title strip (docs/specs/session-title-sync.md §7.2).

const two: SessionTitlePeriod[] = [
  { title: "Fix popup", src: "agent", fromMs: 1_000, toMs: 2_000 },
  { title: "Ship it", src: "agent", fromMs: 2_000, toMs: null },
];

let wrapper: VueWrapper | undefined;

function navbar(
  options: { periods?: SessionTitlePeriod[]; remote?: boolean; development?: boolean; unreadable?: boolean } = {},
) {
  if (options.unreadable) mocks.timeline.mockRejectedValue(new Error("daemon unavailable"));
  else mocks.timeline.mockResolvedValue(options.periods ?? two);
  const agentSessionTitle = ref("Ship it");
  const popupActive = ref(true);
  const request = ref<{ message: { development?: { worktree: string } } } | null>(
    options.development ? { message: { development: { worktree: "/work/tree-a" } } } : null,
  );
  const context = {
    request,
    agentSessionTitle,
    popupActive,
    agentKind: ref("codex"),
    agentSessionId: ref("s1"),
    isRemote: ref(!!options.remote),
    agentLabel: "",
    projectName: "",
  } as unknown as PopupContext;
  wrapper = mount(PopupNavbar, {
    props: { grouped: false },
    attachTo: document.body,
    global: {
      plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })],
      provide: { [PopupCtxKey as symbol]: context },
      stubs: { transition: false },
    },
  });
  return { wrapper, agentSessionTitle, popupActive };
}

describe("the title history button in the popup's title strip", () => {
  beforeEach(() => {
    mocks.setTitle.mockReset();
    mocks.setTitle.mockResolvedValue(undefined);
    mocks.timeline.mockReset();
    mocks.open.mockReset();
    mocks.open.mockResolvedValue(undefined);
  });

  afterEach(() => {
    wrapper?.unmount();
    wrapper = undefined;
  });

  it("sits beside the title once the session has had two, and counts them", async () => {
    const { wrapper: view } = navbar();
    await flushPromises();
    expect(mocks.timeline).toHaveBeenCalledWith("codex", "s1");
    const button = view.get(".session-strip [data-testid=title-history-button]");
    expect(button.text()).toBe("2");
    const children = [...view.get(".session-strip").element.children];
    expect(children.map((child) => child.tagName.toLowerCase())).toEqual(["svg", "span", "button"]);
    expect(children[1].classList.contains("session-strip-title")).toBe(true);
    expect(children[2].classList.contains("thm-btn")).toBe(true);
  });

  it("is the only part of the strip that takes a click, and does not make the navbar undraggable", async () => {
    const { wrapper: view } = navbar();
    await flushPromises();
    const strip = view.get(".session-strip");
    expect(strip.findAll("button, a, [role=button]")).toHaveLength(1);
    expect(strip.attributes("data-tauri-drag-region")).toBeUndefined();
    expect(view.get("[data-testid=title-history-button]").attributes("data-tauri-drag-region")).toBeUndefined();
    expect(view.get(".navbar").attributes("data-tauri-drag-region")).toBeDefined();
  });

  it("opens the titles in a panel", async () => {
    const { wrapper: view } = navbar();
    await flushPromises();
    await view.get("[data-testid=title-history-button]").trigger("click");
    await nextTick();
    const rows = document.body.querySelectorAll("[data-testid=title-history-panel] [data-testid=session-title-row] .stl-title");
    expect([...rows].map((row) => row.textContent)).toEqual(["Ship it", "Fix popup"]);
  });

  it("is not there for a session with one title", async () => {
    const { wrapper: view } = navbar({ periods: two.slice(1) });
    await flushPromises();
    expect(view.find("[data-testid=title-history-button]").exists()).toBe(false);
    expect(view.get(".session-strip").findAll("button, a, [role=button]")).toHaveLength(0);
  });

  it("looks nothing up for a request another Mac asked or a Dev verification popup", async () => {
    for (const options of [{ remote: true }, { development: true }]) {
      const { wrapper: view } = navbar(options);
      await flushPromises();
      expect(view.find("[data-testid=title-history-button]").exists()).toBe(false);
      view.unmount();
      wrapper = undefined;
    }
    expect(mocks.timeline).not.toHaveBeenCalled();
  });

  it("reads the history again when the Agent renames the session", async () => {
    const { wrapper: view, agentSessionTitle } = navbar();
    await flushPromises();
    expect(mocks.timeline).toHaveBeenCalledTimes(1);
    mocks.timeline.mockResolvedValue([...two, { title: "Wrap up", src: "agent", fromMs: 3_000, toMs: null }]);
    agentSessionTitle.value = "Wrap up";
    await flushPromises();
    expect(mocks.timeline).toHaveBeenCalledTimes(2);
    expect(view.get("[data-testid=title-history-button]").text()).toBe("3");
  });

  it("keeps the navbar working when the history cannot be read", async () => {
    const { wrapper: view } = navbar({ unreadable: true });
    await flushPromises();
    expect(view.get(".session-strip-title").text()).toBe("Ship it");
    expect(view.find("[data-testid=title-history-button]").exists()).toBe(false);
  });
});
