import { mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import zh from "../../i18n/zh";
import type { PopupInboxRequest } from "../../lib/types";
import InboxSidebar from "./InboxSidebar.vue";
import { groupPages } from "./requestPageProjection";

// The persistent Sidebar's list while nothing waits (docs/specs/persistent-popup-inbox.md D136): the column says what it is for.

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
const rows = (items = [ask("a", 1), ask("b", 2)]) => groupPages(items, ["/work/app"], null, { visited: new Set(), drafts: new Set(), secondary: new Set() }).projects;
const MAC_FILTERS = [
  { id: "all", label: "All", count: 1 },
  { id: "mac-a", label: "Studio Mac", count: 1 },
];
const HINT = "Questions and notes from your agents will show up here.";

describe("the list of the persistent Sidebar while nothing waits", () => {
  const wrappers: VueWrapper[] = [];
  afterEach(() => { wrappers.splice(0).forEach(w => w.unmount()); });

  function sidebar(props: Record<string, unknown> = {}, locale: "en" | "zh" = "en") {
    const wrapper = mount(InboxSidebar, {
      attachTo: document.body,
      props: {
        persistent: true, projects: [], selectedId: null, arriving: new Set<string>(), flashed: new Set<string>(),
        blocked: false, motion: null, collapsingGroup: null, ...props,
      },
      global: { plugins: [createI18n({ legacy: false, locale, fallbackLocale: "en", messages: { en, zh } })] },
    });
    wrappers.push(wrapper);
    return wrapper;
  }

  it("says what the list is for, and shows no stand-in for a request", () => {
    const w = sidebar();
    const note = w.get(".inbox-sidebar .workspace-list-empty");
    expect(note.attributes("data-empty-phase")).toBeUndefined();
    expect(note.element.nextElementSibling).toBe(w.get(".inbox-navigation").element);
    expect(w.find(".inbox-navigation .workspace-list-empty").exists()).toBe(false);
    expect(note.text()).toBe(HINT);
    expect(note.get("svg").attributes("aria-hidden")).toBe("true");
    // The blank part of the column still drags the window, as the page beside it does (R7).
    expect(note.attributes("data-tauri-drag-region")).toBe("deep");
    // The page's own message is the one that says everything is handled; the list holds nothing that looks like a row.
    expect(w.find(".inbox-group").exists()).toBe(false);
    expect(w.find(".inbox-row").exists()).toBe(false);
    expect(w.get(".workspace-counts").text()).toBe("Asks 0");
    expect(w.findAll(".workspace-tools button")).toHaveLength(4);
  });

  it("gives way to the rows when a request arrives and returns when the last one goes", async () => {
    const w = sidebar();
    expect(w.find(".workspace-list-empty").exists()).toBe(true);
    await w.setProps({ projects: rows() });
    expect(w.find(".workspace-list-empty").exists()).toBe(false);
    expect(w.findAll(".inbox-row")).toHaveLength(2);
    await w.setProps({ projects: [] });
    expect(w.get(".workspace-list-empty").text()).toBe(HINT);
  });

  it("shows zero while the last row is still collapsing", () => {
    const projects = rows([ask("a", 1)]);
    const w = sidebar({ projects, listEmptyPhase: "in", collapsingGroup: projects[0].path });
    expect(w.get(".inbox-group-collapse").findAll(".inbox-row")).toHaveLength(1);
    expect(w.get('.workspace-list-empty[data-empty-phase="in"]').text()).toBe(HINT);
    expect(w.get(".workspace-counts").text()).toBe("Asks 0");
  });

  it("hides the outgoing hint from assistive technology while the first group arrives", () => {
    const projects = groupPages([ask("a", 1), { ...ask("b", 2), project: "/work/other" }], ["/work/app", "/work/other"], null,
      { visited: new Set(), drafts: new Set(), secondary: new Set() }).projects;
    const w = sidebar({ projects, listEmptyPhase: "out", arrivingGroup: "/work/app" });
    expect(w.get('.workspace-list-empty[data-empty-phase="out"][aria-hidden="true"]').text()).toBe(HINT);
    expect(w.findAll(".inbox-group-arrive")).toHaveLength(1);
    expect(w.get(".inbox-group-arrive .inbox-row").attributes("data-inbox-row")).toBe("a");
  });

  it("clears the batch as a group without collapsing the active row separately", () => {
    const w = sidebar({ projects: rows(), motion: { from: "a", phase: "out", batch: true, reduced: false } });
    expect(w.get(".inbox-group-batch-clear").findAll(".inbox-row")).toHaveLength(2);
    expect(w.find(".inbox-entry-collapse").exists()).toBe(false);
  });

  it("leaves a filter that hides every request to its own message", () => {
    const w = sidebar({ macFilters: MAC_FILTERS, macFilter: "mac-a" });
    expect(w.get(".workspace-filtered").text()).toContain("No requests match this filter");
    expect(w.find(".workspace-list-empty").exists()).toBe(false);
  });

  it("belongs to the persistent window alone", () => {
    const w = sidebar({ persistent: false });
    expect(w.find(".workspace-list-empty").exists()).toBe(false);
  });

  describe("in the stylesheet", () => {
    const css = { workspace: "", sidebar: "" };
    beforeAll(async () => {
      // Vitest hands CSS imports an empty string, so the source is read from disk.
      const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
      css.sidebar = readFileSync("src/views/popup/InboxSidebar.vue", "utf8");
      css.workspace = readFileSync("src/views/popup/workspace.css", "utf8");
    });
    const rule = (selector: string) => {
      const start = css.workspace.indexOf(`${selector} {`);
      expect(start, `${selector} is in the stylesheet`).toBeGreaterThanOrEqual(0);
      return css.workspace.slice(start, css.workspace.indexOf("}", start));
    };

    it("shows the line break that the Chinese text carries, so no line is cut inside a word", () => {
      expect(sidebar({}, "zh").get(".workspace-list-empty p").text()).toBe("Agent 的提问和留言\n会出现在这里");
      expect(rule(".workspace-list-empty")).toContain("white-space:pre-line");
    });

    it("centers the hint independently of the scrolling rows", () => {
      expect(rule(".inbox-workspace .sb-lift")).toContain("position:relative");
      expect(rule(".workspace-list-empty")).toContain("position:absolute");
      expect(rule(".workspace-list-empty")).toContain("pointer-events:none");
      expect(css.workspace).not.toContain(".inbox-navigation:has(> .workspace-list-empty)");
      expect(css.workspace).not.toMatch(/\.inbox-workspace \.inbox-navigation \{[^}]*display:\s*flex/);
      expect(css.sidebar).toContain(".inbox-group-collapse > h2 { animation: inbox-group-heading-complete");
      expect(css.sidebar).not.toContain(".inbox-group-collapse .inbox-entry-collapse");
      expect(css.sidebar.split("@keyframes inbox-group-complete")[1].split("@keyframes")[0]).not.toContain("opacity");
    });

    it("animates only explicit phases and keeps the avatar fixed during arrival", () => {
      expect(rule(".workspace-list-empty")).not.toContain("animation:");
      const phases = {
        '.workspace-list-empty[data-empty-phase="in"] svg': "empty-icon-in",
        '.workspace-list-empty[data-empty-phase="in"] p': "empty-text-in",
        '.workspace-list-empty[data-empty-phase="out"]': "empty-out",
        ".inbox-workspace .inbox-group-batch-clear": "batch-clear",
        ".inbox-workspace .inbox-group-arrive": "arrive-fade",
        ".inbox-workspace .inbox-group-arrive :is(h2, .inbox-row-content)": "arrive-shift",
      };
      const reduced = css.workspace.match(/@media \(prefers-reduced-motion: reduce\) \{([^{}]+)\{ animation:none; \}/)?.[1];
      for (const [selector, name] of Object.entries(phases)) {
        expect(rule(selector)).toContain(`animation:workspace-list-${name}`);
        expect(css.workspace).toContain(`@keyframes workspace-list-${name}`);
        expect(reduced).toContain(selector);
      }
      expect(css.workspace.split("@keyframes workspace-list-arrive-fade")[1].split("@keyframes")[0]).not.toContain("transform");
    });
  });
});
