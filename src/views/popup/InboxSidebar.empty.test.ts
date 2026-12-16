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
const rows = () => groupPages([ask("a", 1), ask("b", 2)], ["/work/app"], null, { visited: new Set(), drafts: new Set(), secondary: new Set() }).projects;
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
    const note = w.get(".inbox-navigation .workspace-list-empty");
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
    const css = { workspace: "" };
    beforeAll(async () => {
      // Vitest hands CSS imports an empty string, so the source is read from disk.
      const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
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

    it("lays the column out as one only while it holds this note, so the rows' layout is untouched", () => {
      expect(rule(".inbox-workspace .inbox-navigation:has(> .workspace-list-empty)")).toContain("flex-direction:column");
      expect(css.workspace).not.toMatch(/\.inbox-workspace \.inbox-navigation \{[^}]*display:\s*flex/);
    });

    it("fades in, and not under reduced motion", () => {
      expect(rule(".workspace-list-empty")).toContain("animation:workspace-list-empty-in");
      expect(css.workspace).toMatch(/@media \(prefers-reduced-motion:reduce\) \{ \.workspace-list-empty \{ animation:none; \} \}/);
    });
  });
});
