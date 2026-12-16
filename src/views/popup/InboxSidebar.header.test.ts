import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { PopupInboxRequest } from "../../lib/types";
import InboxSidebar from "./InboxSidebar.vue";
import { groupPages } from "./requestPageProjection";

// The header of the persistent Sidebar is laid out by platform (docs/specs/persistent-popup-inbox.md D133): a Mac draws the
// window's title bar itself and keeps the wordmark row; anywhere else the system's title already names the window.
const platform = vi.hoisted(() => ({ isMac: false }));
vi.mock("../../lib/platform", async importOriginal => ({
  ...(await importOriginal<typeof import("../../lib/platform")>()),
  get isMac() { return platform.isMac; },
}));

function ask(id: string, sequence: number): PopupInboxRequest {
  return {
    requestId: id, sequence, project: "/work/app", source: "Codex", lang: "en", createdAtMs: 1,
    agentKind: "codex", agentSessionId: id, agentSessionTitle: id,
    interaction: { type: "ask", request: {
      id, isMarkdown: true, selectOnly: false, single: false, outputFormat: "json",
      message: { text: `Body ${id}`, files: [] }, questions: [{ message: `Question ${id}`, predefinedOptions: [] }],
    } },
  };
}

const MAC_FILTERS = [
  { id: "all", label: "All", count: 2 },
  { id: "local", label: "This Mac", count: 1 },
  { id: "mac-a", label: "Studio Mac", count: 1 },
];

describe("the header of the persistent Sidebar", () => {
  const wrappers: VueWrapper[] = [];
  afterEach(() => {
    wrappers.splice(0).forEach(w => w.unmount());
    platform.isMac = false;
  });

  function sidebar(mac: boolean, props: Record<string, unknown> = {}) {
    platform.isMac = mac;
    const requests = [ask("a", 1), ask("b", 2)];
    const { projects } = groupPages(requests, ["/work/app"], null, { visited: new Set(), drafts: new Set(), secondary: new Set() });
    const wrapper = mount(InboxSidebar, {
      attachTo: document.body,
      props: {
        persistent: true, projects, selectedId: "a", arriving: new Set<string>(), flashed: new Set<string>(),
        blocked: false, motion: null, collapsingGroup: null, ...props,
      },
      global: { plugins: [createI18n({ legacy: false, locale: "en", fallbackLocale: "en", messages: { en } })] },
    });
    wrappers.push(wrapper);
    return wrapper;
  }

  it("keeps the wordmark above the counts on a Mac, whose title bar the app draws", () => {
    const w = sidebar(true);
    expect(w.get(".workspace-wordmark .workspace-brand").text()).toBe("AskHuman");
    expect(w.get(".workspace-wordmark .workspace-counts").text()).toBe("Asks 2");
    expect(w.find(".workspace-chrome-start").exists()).toBe(false);
    expect(w.find(".workspace-chrome .workspace-counts").exists()).toBe(false);
    expect(w.get(".workspace-chrome").classes()).not.toContain("with-counts");
  });

  it("does not repeat the window's name where the system's title already writes it", () => {
    const w = sidebar(false);
    expect(w.find(".workspace-wordmark").exists()).toBe(false);
    expect(w.find(".workspace-brand").exists()).toBe(false);
    expect(w.get(".workspace-list-head").text()).not.toContain("AskHuman");
    // The counts are in the row of the window controls, ahead of them.
    const row = w.get(".workspace-chrome");
    expect(row.classes()).toContain("with-counts");
    expect(row.get(".workspace-chrome-start .workspace-counts").text()).toBe("Asks 2");
    expect((row.element.firstElementChild as HTMLElement).classList.contains("workspace-chrome-start")).toBe(true);
    expect(w.findAll(".workspace-chrome > button")).toHaveLength(2);
  });

  it("counts asks and notes alike in either layout", async () => {
    for (const mac of [true, false]) {
      const w = sidebar(mac);
      expect(w.findAll(".workspace-counts span").map(span => span.text())).toEqual(["Asks 2"]);
      await w.setProps({ projects: [] });
      expect(w.findAll(".workspace-counts span").map(span => span.text())).toEqual(["Asks 0"]);
    }
  });

  it("leads the focus order with the device filter where it leads the row", () => {
    const order = (w: VueWrapper) => w.findAll(".workspace-list-head button")
      .map(button => button.classes().includes("workspace-counts") ? "counts" : button.attributes("aria-haspopup") ? "menu" : "toggle");
    // Visual order, top to bottom and left to right: the controls, then the counts under them on a Mac, and the counts then the controls off it.
    expect(order(sidebar(true, { macFilters: MAC_FILTERS, macFilter: "all" }))).toEqual(["menu", "toggle", "counts"]);
    expect(order(sidebar(false, { macFilters: MAC_FILTERS, macFilter: "all" }))).toEqual(["counts", "menu", "toggle"]);
  });

  it.each([["a Mac", true], ["another platform", false]])("opens the device list from the counts and narrows the list on %s", async (_name, mac) => {
    const w = sidebar(mac, { macFilters: MAC_FILTERS, macFilter: "all", filterDots: new Set(["mac-a"]) });
    const counts = w.get("button.workspace-counts");
    expect(counts.attributes("aria-haspopup")).toBe("menu");
    expect(counts.attributes("aria-expanded")).toBe("false");
    expect(counts.classes()).toContain("unread");
    await counts.trigger("click");
    await flushPromises();
    expect(counts.attributes("aria-expanded")).toBe("true");
    const menu = document.querySelector<HTMLElement>(".device-menu")!;
    expect(menu.querySelector('[aria-checked="true"]')?.getAttribute("data-mac-filter")).toBe("all");
    expect(menu.querySelector('[data-mac-filter="mac-a"] i')).toBeTruthy();
    menu.querySelector<HTMLButtonElement>('[data-mac-filter="mac-a"]')!.click();
    await flushPromises();
    expect(w.emitted("filterMac")).toEqual([["mac-a"]]);
    expect(document.querySelector(".device-menu")).toBeNull();
    expect(counts.attributes("aria-expanded")).toBe("false");
  });

  it("closes the device list when the sources are no longer worth choosing from", async () => {
    const w = sidebar(false, { macFilters: MAC_FILTERS, macFilter: "all" });
    await w.get("button.workspace-counts").trigger("click");
    await flushPromises();
    expect(document.querySelector(".device-menu")).not.toBeNull();
    await w.setProps({ macFilters: MAC_FILTERS.slice(0, 2) });
    await flushPromises();
    expect(document.querySelector(".device-menu")).toBeNull();
    expect(w.find("button.workspace-counts").exists()).toBe(false);
    expect(w.get("div.workspace-counts").text()).toBe("Asks 2");
  });
});

describe("the height of the header", () => {
  const css = { shared: "", workspace: "" };
  beforeAll(async () => {
    // Vitest hands CSS imports an empty string, so the sources are read from disk.
    const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
    css.shared = readFileSync("src/styles/workspace-shared.css", "utf8");
    css.workspace = readFileSync("src/views/popup/workspace.css", "utf8");
  });
  const rule = (source: string, selector: string) => {
    const start = source.indexOf(`${selector} {`);
    expect(start, `${selector} is in the stylesheet`).toBeGreaterThanOrEqual(0);
    return source.slice(start, source.indexOf("}", start));
  };

  it("is the row of the controls alone off a Mac, so the list starts right below it", () => {
    // `--ws-list-head` is what the list pads and fades by: it must not count a wordmark row that is not drawn.
    expect(css.shared).toMatch(/--ws-list-head:\s*calc\(var\(--ws-heading\) \+ var\(--ws-wordmark\)\)/);
    expect(rule(css.shared, ":root:not(.macos) .inbox-workspace")).toMatch(/--ws-wordmark:\s*0px/);
    expect(rule(css.workspace, ".workspace-wordmark")).toContain("height:var(--ws-wordmark)");
  });
});
