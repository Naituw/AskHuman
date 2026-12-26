import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import zh from "../../i18n/zh";
import type { PopupInboxRequest } from "../../lib/types";
import { createCascade, styleBlock } from "./cssCascade.testkit";
import InboxSidebar from "./InboxSidebar.vue";
import sidebarSource from "./InboxSidebar.vue?raw";
import { PREVIEW_LINE_MAX } from "../../lib/previewLine";
import { groupPages } from "./requestPageProjection";

// A session's notes as one row of the list (docs/specs/agent-note-groups.md H3), through the real Sidebar.
const PROJECT = "/work/app";

function request(id: string, sequence: number, patch: Partial<PopupInboxRequest> = {}, text = `Note ${id}`): PopupInboxRequest {
  return {
    requestId: id, sequence, project: PROJECT, source: "Codex", lang: "en", createdAtMs: 1,
    agentKind: "codex", agentSessionId: "s1", agentSessionTitle: null,
    interaction: { type: "ask", request: {
      id, isMarkdown: true, async: true, replyMode: "interject", selectOnly: true, single: true, outputFormat: "json",
      message: { text, files: [] }, questions: [{ message: "", predefinedOptions: [{ text: "Received", recommended: false }] }],
    } },
    ...patch,
  };
}
/** The report an Agent left when it ended its turn while the user was away: a note the daemon marked. */
function report(id: string, sequence: number, patch: Partial<PopupInboxRequest> = {}): PopupInboxRequest {
  const base = request(id, sequence, patch, `Report ${id}`);
  if (base.interaction.type !== "ask") throw new Error("Expected an ask interaction");
  return { ...base, interaction: { type: "ask", request: { ...base.interaction.request, awayReport: true } } };
}
function question(id: string, sequence: number): PopupInboxRequest {
  const base = request(id, sequence);
  if (base.interaction.type !== "ask") throw new Error("Expected an ask interaction");
  return { ...base, agentSessionId: "other", interaction: { type: "ask", request: { ...base.interaction.request, async: false, questions: [{ message: `Question ${id}`, predefinedOptions: [] }] } } };
}

interface Options {
  persistent?: boolean;
  requests?: PopupInboxRequest[];
  visited?: string[];
  drafts?: string[];
  secondary?: string[];
  arriving?: string[];
  flashed?: string[];
  selectedId?: string | null;
  grouped?: boolean;
  view?: "expanded" | "collapsed";
  locale?: "en" | "zh";
}

describe("a session's notes as one row of the Sidebar", () => {
  const wrappers: VueWrapper[] = [];
  const roots: HTMLElement[] = [];
  afterEach(() => {
    wrappers.splice(0).forEach(w => w.unmount());
    roots.splice(0).forEach(root => root.remove());
  });

  const defaults = () => [question("q1", 1), request("n1", 2), request("n2", 3), request("n3", 4, { agentSessionTitle: "Fix the cache" }, "Third note: the rollback script is ready")];

  const mixedRequests = () => [request("n1", 1), request("n2", 2), { ...question("q1", 3), agentSessionId: "s1" }];
  function projectsFor(requests: PopupInboxRequest[], options: Options = {}) {
    const pending = options.grouped === false ? requests.map(r => ({ ...r, agentSessionId: null })) : requests;
    return groupPages(pending, [PROJECT], null, {
      visited: new Set(options.visited), drafts: new Set(options.drafts), secondary: new Set(options.secondary),
    }).projects;
  }
  function sidebar(options: Options = {}) {
    const requests = options.requests ?? defaults();
    const root = document.body.appendChild(document.createElement("div"));
    roots.push(root);
    root.className = "inbox-root";
    root.dataset.view = options.view ?? "expanded";
    const wrapper = mount(InboxSidebar, {
      attachTo: root,
      props: {
        projects: projectsFor(requests, options),
        persistent: options.persistent,
        selectedId: options.selectedId ?? null,
        arriving: new Set(options.arriving ?? []),
        flashed: new Set(options.flashed ?? []),
        blocked: false,
        motion: null,
        collapsingGroup: null,
      },
      global: { plugins: [createI18n({ legacy: false, locale: options.locale ?? "en", messages: { en, zh } })] },
    });
    wrappers.push(wrapper);
    return wrapper;
  }
  const rows = (w: VueWrapper) => w.findAll(".inbox-row").map(row => row.attributes("data-inbox-row"));
  const entry = (w: VueWrapper, id: string) => w.get(`[data-inbox-row="${id}"]`).element.closest(".inbox-entry")!;

  describe("persistent workspace rows", () => {
    it("lets Tauri drag blank list space but leaves scrollbar presses to the webview", () => {
      const w = sidebar({ persistent: true });
      const nav = w.get(".inbox-navigation").element;
      const drag = vi.fn();
      w.element.addEventListener("mousedown", drag);
      Object.defineProperties(nav, {
        clientWidth: { value: 245 }, clientHeight: { value: 400 },
        scrollHeight: { value: 650, configurable: true },
      });
      const press = (offsetX: number) => {
        const event = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
        Object.defineProperty(event, "offsetX", { value: offsetX });
        expect(nav.dispatchEvent(event)).toBe(true);
      };
      press(250);
      expect(drag).not.toHaveBeenCalled();
      press(4);
      expect(drag).toHaveBeenCalledTimes(1);
      Object.defineProperty(nav, "scrollHeight", { value: 400 });
      press(250);
      expect(drag).toHaveBeenCalledTimes(2);
    });

    it("waits for pointer motion or a press after switching back to the title buttons", async () => {
      const w = sidebar({ persistent: true });
      const buttons = w.findAll(".workspace-chrome > button");
      expect(buttons).toHaveLength(2);
      const focused = vi.spyOn(document, "hasFocus").mockReturnValue(true);
      try {
        for (const button of buttons) {
          const move = async (movementX: number) => {
            button.get("svg").element.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, movementX }));
            await flushPromises();
          };
          await move(2);
          expect(button.classes()).toContain("is-pointed");
          focused.mockReturnValue(false);
          window.dispatchEvent(new Event("blur"));
          await move(1);
          expect(button.classes()).not.toContain("is-pointed");
          focused.mockReturnValue(true);
          window.dispatchEvent(new Event("focus"));
          await button.trigger("pointerenter");
          await move(0);
          expect(button.classes()).not.toContain("is-pointed");
          await button.trigger("pointerdown");
          expect(button.classes()).toContain("is-pointed");
          await button.trigger("pointerleave");
          expect(button.classes()).not.toContain("is-pointed");
        }
      } finally {
        focused.mockRestore();
      }
    });

    it("drops the hidden window's initial menu focus but keeps keyboard focus and Escape return", async () => {
      const w = sidebar({ persistent: true, requests: [request("note", 1)] });
      const menu = w.get<HTMLButtonElement>(".workspace-chrome [aria-haspopup='menu']");
      const focused = vi.spyOn(document, "hasFocus").mockReturnValue(false);
      try {
        menu.element.focus();
        expect(document.activeElement).not.toBe(menu.element);
        focused.mockReturnValue(true);
        menu.element.focus();
        expect(document.activeElement).toBe(menu.element);
        await menu.trigger("click");
        await flushPromises();
        expect(document.activeElement?.getAttribute("role")).toBe("menuitem");
        window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
        await flushPromises();
        expect(menu.attributes("aria-expanded")).toBe("false");
        expect(document.activeElement).toBe(menu.element);
      } finally {
        focused.mockRestore();
      }
    });

    it.each([
      ["en", "Asks 12", "Notes 3"],
      ["zh", "待答 12", "留言 3"],
    ] as const)("keeps both workspace counts in words in %s", (locale, asks, notes) => {
      const requests = [
        ...Array.from({ length: 12 }, (_, i) => question("q" + i, i)),
        ...Array.from({ length: 3 }, (_, i) => request("n" + i, i + 12)),
      ];
      const w = sidebar({ persistent: true, locale, requests, grouped: false });
      expect(w.findAll(".workspace-counts span").map(el => el.text())).toEqual([asks, notes]);
      expect(w.find(".workspace-counts b").exists()).toBe(false);
    });

    it("adds and removes the draft pencil without changing the question's summary or inserting a tag row", async () => {
      const requests = [{ ...question("q1", 1), agentSessionTitle: "Plan the release" }];
      const w = sidebar({ persistent: true, requests, selectedId: "q1" });
      const row = w.get(".inbox-row");
      expect(row.get(".inbox-session-title").text()).toBe("Plan the release");
      expect(row.get("time").text()).not.toBe("");
      const summary = row.get(".inbox-summary").element;
      for (const drafts of [[], ["q1"], []]) {
        await w.setProps({ projects: projectsFor(requests, { drafts }) });
        expect(row.get(".inbox-summary.two-lines").element).toBe(summary);
        expect(summary.textContent).toBe("Question q1");
        expect(row.find(".inbox-tags").exists()).toBe(false);
        expect(row.find(".inbox-row-meta .inbox-draft").exists()).toBe(!!drafts.length);
        if (drafts.length) expect(row.get(".inbox-draft").attributes("aria-label")).toBe("Draft");
      }
    });

    it("keeps mixed counts in the header and uses the agent name when a session has no title", () => {
      const requests = [report("r1", 0), ...mixedRequests()];
      const w = sidebar({ persistent: true, requests, drafts: ["n1"] });
      const row = w.get('[data-inbox-row="q1"]');
      expect(row.get(".inbox-session-title").text()).toBe("Codex");
      expect(row.get('.inbox-row-meta [data-kind="report"]').text()).toBe("1");
      expect(row.get('.inbox-row-meta [data-kind="note"]').text()).toBe("2");
      expect(row.get(".inbox-combined-count").text()).toBe("+3");
      expect(row.get(".inbox-summary.two-lines").text()).toBe("Question q1");
      expect(row.find(".inbox-tags").exists()).toBe(false);
      expect(row.find(".inbox-draft").exists()).toBe(true);
    });

    it("keeps the same single-line preview and type tags as the group action gives way to a draft", async () => {
      const requests = [request("n1", 1), report("r1", 2), request("n2", 3)];
      const w = sidebar({ persistent: true, requests });
      expect(w.find(".flag-ack").exists()).toBe(true);
      const preview = w.get(".inbox-summary").element;
      const tags = w.get(".inbox-tags").element;
      expect(tags.textContent).toContain("Away report");
      expect(w.get('.inbox-tag[data-kind="note"] b').text()).toBe("2");
      await w.setProps({ projects: projectsFor(requests, { drafts: ["n1"] }) });
      expect(w.find(".flag-ack").exists()).toBe(false);
      expect(w.find(".inbox-draft").exists()).toBe(true);
      expect(w.get(".inbox-summary:not(.two-lines)").element).toBe(preview);
      expect(w.get(".inbox-tags").element).toBe(tags);
    });

    it.each(["permission", "stop"] as const)("labels %s requests separately from their summaries", kind => {
      const w = sidebar({ persistent: true, requests: [{ ...question("q1", 1), kind }] });
      expect(w.get(".inbox-tag").attributes("data-kind")).toBe(kind);
      expect(w.get(".inbox-summary").classes()).not.toContain("two-lines");
    });

    it("keeps author punctuation and omits only the cut marker from the fading preview", () => {
      const cut = "a".repeat(PREVIEW_LINE_MAX);
      const w = sidebar({ persistent: true, grouped: false, requests: [
        request("n1", 1, {}, cut + "more"), request("n2", 2, {}, "Wait…"),
      ] });
      expect(w.get('[data-inbox-row="n1"] .inbox-summary').text()).toBe(cut);
      expect(w.get('[data-inbox-row="n1"]').attributes("title")).toBe(cut + "…");
      expect(w.get('[data-inbox-row="n2"] .inbox-summary').text()).toBe("Wait…");
    });
  });

  describe("what the row shows", () => {
    it("is one row for the session, standing at its oldest note, next to the rows that are not notes", () => {
      const w = sidebar();
      expect(rows(w)).toEqual(["q1", "n1"]);
      expect(w.find('[data-inbox-row="n2"]').exists()).toBe(false);
      expect(w.find('[data-inbox-row="n3"]').exists()).toBe(false);
      expect(entry(w, "n1").classList.contains("is-group")).toBe(true);
      expect(entry(w, "n1").getAttribute("data-note-group")).toBe("3");
      expect(entry(w, "q1").classList.contains("is-group")).toBe(false);
      expect(entry(w, "q1").hasAttribute("data-note-group")).toBe(false);
    });

    it("says how many notes it stands for where a note's label stands, in the language of the window", () => {
      const label = (w: VueWrapper) => w.get('[data-inbox-row="n1"] .inbox-kind');
      expect(label(sidebar()).text()).toBe("Notes ×3");
      expect(label(sidebar()).attributes("data-kind")).toBe("note");
      expect(label(sidebar({ locale: "zh" })).text()).toBe("留言 ×3");
    });

    it("gives a screen reader the count in words, and keeps the \"×3\" the eye reads out of what it hears", () => {
      const row = (w: VueWrapper, id = "n1") => w.get(`[data-inbox-row="${id}"]`);
      expect(row(sidebar()).get(".inbox-kind").attributes("aria-hidden")).toBe("true");
      expect(row(sidebar()).get(".inbox-sr-only").text()).toBe("3 notes:");
      expect(row(sidebar({ locale: "zh" })).get(".inbox-sr-only").text()).toBe("共 3 条留言：");
      // The words stand where the label stands, before the title, so they are read first.
      expect(row(sidebar()).get("strong").element.firstElementChild!.getAttribute("data-kind")).toBe("note");
      expect(row(sidebar()).get("strong").element.children[1].className).toBe("inbox-sr-only");
      // A row that stands for one request has none of it.
      expect(row(sidebar(), "q1").find(".inbox-sr-only").exists()).toBe(false);
    });

    it("takes its words from the newest note, and the session's title from the newest note that has one", () => {
      const w = sidebar();
      const row = w.get('[data-inbox-row="n1"]');
      expect(row.get("strong").text()).toContain("Third note: the rollback script is ready");
      expect(row.get("strong").text()).not.toContain("Note n1");
      expect(row.attributes("title")).toBe("Third note: the rollback script is ready");
      expect(row.get(".inbox-session-title").text()).toBe("Fix the cache");
    });

    it("gives the long report of a whats-next card one short line, on the row and in its tooltip", () => {
      const base = question("wn", 1);
      if (base.interaction.type !== "ask") throw new Error("Expected an ask interaction");
      const text = Array.from({ length: 400 }, (_, i) => `Step ${i} is done and checked`).join("\n");
      const card: PopupInboxRequest = { ...base, interaction: { type: "ask", request: { ...base.interaction.request, whatsNext: true, message: { text, files: [] } } } };
      const row = sidebar({ requests: [card] }).get('[data-inbox-row="wn"]');
      const tooltip = row.attributes("title")!;
      expect(Array.from(tooltip).length).toBeLessThanOrEqual(PREVIEW_LINE_MAX + 1);
      expect(tooltip.endsWith("…")).toBe(true);
      expect(tooltip.startsWith("Step 0 is done and checked Step 1 is done")).toBe(true);
      expect(row.get("strong").text()).toBe(tooltip);
    });

    it("counts the folded notes once in the heading and project, keeping their actual size on the row", () => {
      const w = sidebar();
      expect(w.get(".inbox-group h2 span").text()).toBe("2");
      expect(w.get(".inbox-note-count").text()).toContain("Notes 1");
    });

    it("lists notes one by one when nothing groups them", () => {
      const w = sidebar({ grouped: false });
      expect(rows(w)).toEqual(["q1", "n1", "n2", "n3"]);
      expect(w.findAll(".is-group")).toHaveLength(0);
      expect(w.get('[data-inbox-row="n2"] .inbox-kind').text()).toBe("Note");
    });

    it("projects only the requests actually listed when one note remains", () => {
      const w = sidebar({ requests: defaults().filter(r => r.requestId !== "n1" && r.requestId !== "n3") });
      expect(rows(w)).toEqual(["q1", "n2"]);
      expect(w.findAll(".is-group")).toHaveLength(0);
    });

    describe("a question that came with notes", () => {
      it.each([
        ["en", 1, "+1 note", "1 note and 1 question:"],
        ["en", 2, "+2 notes", "2 notes and 1 question:"],
        ["zh", 1, "+1 留言", "共 1 条留言和 1 个提问："],
        ["zh", 2, "+2 留言", "共 2 条留言和 1 个提问："],
      ] as const)("is a question's row in %s, with the %i notes counted on its second line", (locale, count, hover, spoken) => {
        const requests = mixedRequests().filter(request => count === 2 || request.requestId !== "n2");
        const w = sidebar({ requests, locale });
        expect(rows(w)).toEqual(["q1"]);
        const row = w.get('[data-inbox-row="q1"]');
        // No tag leads the title: that place is for a note's own row, and a question must not be taken for one.
        expect(row.find(".inbox-kind").exists()).toBe(false);
        const chip = row.get('.inbox-row-count[data-kind="note"]');
        expect(chip.text()).toBe(String(count));
        expect(chip.attributes("title")).toBe(hover);
        expect(row.get(".inbox-row-counts").attributes("aria-hidden")).toBe("true");
        expect(row.get(".inbox-row-meta").element.contains(chip.element)).toBe(true);
        // The words are still the first thing a screen reader hears, before the title.
        expect(row.get("strong").element.firstElementChild!.className).toBe("inbox-sr-only");
        expect(row.get(".inbox-sr-only").text()).toBe(spoken);
        expect(row.attributes("title")).toBe("Question q1");
      });

      it("has its second line for the counts even when nothing else would", () => {
        const w = sidebar({ requests: mixedRequests(), locale: "en" });
        // The Agent is known and no title is set: a question alone has no such line, a question with notes has.
        expect(w.find('[data-inbox-row="q1"] .inbox-row-meta').exists()).toBe(true);
        expect(sidebar({ requests: [question("q2", 1)], locale: "en" }).find(".inbox-row-meta").exists()).toBe(false);
      });

      it("keeps the draft marker after the counts, and the note's own tag out of the second line", () => {
        const w = sidebar({ requests: mixedRequests(), drafts: ["q1"], locale: "en" });
        const meta = w.get('[data-inbox-row="q1"] .inbox-row-meta');
        expect(Array.from(meta.element.children).map(child => child.className || child.tagName)).toEqual(["inbox-row-counts", "EM"]);
        expect(meta.get("em").text()).toBe("Draft");
        expect(meta.find(".inbox-kind").exists()).toBe(false);
      });
    });

    describe("an Agent's away report among them", () => {
      const tags = (w: VueWrapper, id: string) => w.findAll(`[data-inbox-row="${id}"] .inbox-kind`).map(tag => [tag.attributes("data-kind"), tag.text()]);
      const counts = (w: VueWrapper, id: string) => w.findAll(`[data-inbox-row="${id}"] .inbox-row-count`).map(chip => [chip.attributes("data-kind"), chip.attributes("title"), chip.text()]);
      const solo = (w: VueWrapper, id: string) => w.get(`[data-inbox-row="${id}"]`);
      const row = (...requests: PopupInboxRequest[]) => sidebar({ requests, locale: "en" });

      it("has a tag of its own beside the one that counts the ordinary notes, which leaves it out", () => {
        const w = row(request("n1", 1), request("n2", 2), report("r3", 3));
        expect(rows(w)).toEqual(["n1"]);
        expect(tags(w, "n1")).toEqual([["report", "Away report"], ["note", "Notes ×2"]]);
        expect(sidebar({ requests: [request("n1", 1), request("n2", 2), report("r3", 3)], locale: "zh" })
          .findAll('[data-inbox-row="n1"] .inbox-kind').map(tag => tag.text())).toEqual(["离开汇报", "留言 ×2"]);
        // Both are for the eye; a screen reader hears them once, in words, before the title.
        for (const tag of w.findAll('[data-inbox-row="n1"] .inbox-kind')) expect(tag.attributes("aria-hidden")).toBe("true");
        expect(solo(w, "n1").get(".inbox-sr-only").text()).toBe("Away report Notes ×2:");
      });

      it("stands alone as the row's tag when it is a note's only company or the only note", () => {
        expect(tags(row(report("r1", 1)), "r1")).toEqual([["report", "Away report"]]);
        expect(tags(row(report("r1", 1), report("r2", 2)), "r1")).toEqual([["report", "Away reports ×2"]]);
        // An ordinary note beside one report is "Note", not "Notes ×1".
        expect(tags(row(request("n1", 1), report("r2", 2)), "n1")).toEqual([["report", "Away report"], ["note", "Note"]]);
      });

      it("is a lone row's tag with the moon, and a plain note keeps the tag it had", () => {
        const w = sidebar({ requests: [report("r1", 1), request("n9", 2, { agentSessionId: "s2" })], locale: "zh" });
        expect(tags(w, "r1")).toEqual([["report", "离开汇报"]]);
        expect(solo(w, "r1").find(".inbox-kind svg").exists()).toBe(true);
        expect(tags(w, "n9")).toEqual([["note", "留言"]]);
        expect(solo(w, "n9").find(".inbox-kind svg").exists()).toBe(false);
      });

      it("rides with a question as a count of its own, beside the count of the notes that come with it", () => {
        const askOf = (id: string, sequence: number) => ({ ...question(id, sequence), agentSessionId: "s1" });
        expect(counts(row(report("r1", 1), askOf("q1", 2)), "q1")).toEqual([["report", "+1 away report", "1"]]);
        expect(counts(row(request("n1", 1), report("r2", 2), askOf("q1", 3)), "q1"))
          .toEqual([["report", "+1 away report", "1"], ["note", "+1 note", "1"]]);
        expect(counts(row(report("r1", 1), report("r2", 2), askOf("q1", 3)), "q1")).toEqual([["report", "+2 away reports", "2"]]);
        // The question leads with no tag, whatever came with it, and a screen reader still hears the tags in words.
        const both = row(request("n1", 1), report("r2", 2), askOf("q1", 3));
        expect(tags(both, "q1")).toEqual([]);
        expect(solo(both, "q1").get(".inbox-sr-only").text()).toBe("+1 away report +1 note:");
      });
    });

    it("keeps the same Vue row when a first note folds and unfolds", async () => {
      const pending = defaults();
      const singles = pending.slice(0, 2);
      const w = sidebar({ requests: singles });
      const firstNote = entry(w, "n1");
      await w.setProps({ projects: projectsFor(pending) });
      expect(rows(w)).toEqual(["q1", "n1"]);
      expect(entry(w, "n1")).toBe(firstNote);
      expect(firstNote.getAttribute("data-note-group")).toBe("3");
      await w.setProps({ projects: projectsFor(singles) });
      expect(entry(w, "n1")).toBe(firstNote);
      expect(firstNote.hasAttribute("data-note-group")).toBe(false);
    });

    it("keeps the question's Vue row when its last older note leaves", async () => {
      const pending = mixedRequests();
      const w = sidebar({ requests: pending });
      const mixed = entry(w, "q1");
      await w.setProps({ projects: projectsFor(pending.filter(r => r.requestId === "q1")) });
      expect(rows(w)).toEqual(["q1"]);
      expect(entry(w, "q1")).toBe(mixed);
      expect(entry(w, "q1").classList.contains("is-group")).toBe(false);
    });

  });

  describe("what the row says for the whole group", () => {
    it("is unread while any note has not been seen, and quiet once all have", () => {
      const row = (w: VueWrapper) => w.get('[data-inbox-row="n1"]');
      const some = sidebar({ visited: ["q1", "n1", "n2"] });
      expect(row(some).classes()).toContain("unread");
      expect(row(some).find(".inbox-dot.unread").exists()).toBe(true);
      const all = sidebar({ visited: ["q1", "n1", "n2", "n3"] });
      expect(row(all).classes()).not.toContain("unread");
      expect(row(all).find(".inbox-dot.unread").exists()).toBe(false);
    });

    it("keeps the arrival's dot and flash for a note that is still on its way to the row", () => {
      const arriving = sidebar({ visited: ["q1", "n1", "n2"], arriving: ["n3"] });
      expect(arriving.get('[data-inbox-row="n1"]').find(".inbox-dot.unread").exists()).toBe(false);
      const flashed = sidebar({ visited: ["q1", "n1", "n2"], flashed: ["n3"] });
      expect(flashed.get('[data-inbox-row="n1"]').classes()).toContain("flash");
    });

    it("shows the draft marker when any note holds unsent content", () => {
      expect(sidebar().find('[data-inbox-row="n1"] em').exists()).toBe(false);
      expect(sidebar({ drafts: ["n2"] }).get('[data-inbox-row="n1"] em').text()).toBe("Draft");
    });

    it("is set aside only once every note is, so one note that came later brings the row back", () => {
      const row = (w: VueWrapper) => w.get('[data-inbox-row="n1"]');
      const flag = (w: VueWrapper) => entry(w, "n1").querySelector<HTMLElement>(".flag-archive")!;
      const mixed = sidebar({ secondary: ["n1", "n2"] });
      expect(row(mixed).classes()).not.toContain("secondary");
      expect(flag(mixed).classList.contains("is-secondary")).toBe(false);
      const all = sidebar({ secondary: ["n1", "n2", "n3"] });
      expect(row(all).classes()).toContain("secondary");
      expect(flag(all).classList.contains("is-secondary")).toBe(true);
    });

    it("is the open row whichever of its notes is the open one", () => {
      const w = sidebar({ selectedId: "n2" });
      expect(w.get('[data-inbox-row="n1"]').classes()).toContain("selected");
      expect(w.get('[data-inbox-row="n1"]').attributes("aria-current")).toBe("true");
      expect(entry(w, "n1").classList.contains("is-selected")).toBe(true);
      expect(w.get('[data-inbox-row="q1"]').classes()).not.toContain("selected");
    });
  });

  describe("what can be done with the row", () => {
    const flags = (w: VueWrapper) => entry(w, "n1").querySelectorAll<HTMLElement>(".row-flag");

    it("opens the group page from a click, by the id that stands for the row", async () => {
      const w = sidebar();
      await w.get('[data-inbox-row="n1"]').trigger("click");
      expect(w.emitted("choose")).toEqual([["n1"]]);
    });

    it("offers answer later for the whole row and all received, later being the last icon as it is on every row", () => {
      const w = sidebar();
      const [ack, later] = Array.from(flags(w));
      expect(flags(w)).toHaveLength(2);
      expect(ack.classList.contains("flag-ack")).toBe(true);
      expect(ack.getAttribute("aria-label")).toBe("All received");
      expect(later.classList.contains("flag-archive")).toBe(true);
      expect(later.getAttribute("title")).toContain("these notes");
    });

    it("sets the whole group aside and brings it back by the id that stands for the row", async () => {
      const w = sidebar();
      await entry(w, "n1").querySelector<HTMLElement>(".flag-archive")!.click();
      expect(w.emitted("mark")).toEqual([["n1"]]);
      const away = sidebar({ secondary: ["n1", "n2", "n3"] });
      await entry(away, "n1").querySelector<HTMLElement>(".flag-archive")!.click();
      expect(away.emitted("unmark")).toEqual([["n1"]]);
    });

    it("clears every note with one click on all received", async () => {
      const w = sidebar();
      await entry(w, "n1").querySelector<HTMLElement>(".flag-ack")!.click();
      expect(w.emitted("acknowledge")).toEqual([["n1"]]);
    });

    it("does not offer all received once any note holds content, so a click cannot lose a reply", () => {
      const w = sidebar({ drafts: ["n3"] });
      expect(entry(w, "n1").querySelector(".flag-ack")).toBeNull();
      expect(flags(w)).toHaveLength(1);
    });

    it("gives a row that is not a group the one icon it always had", () => {
      const w = sidebar();
      expect(entry(w, "q1").querySelectorAll(".row-flag")).toHaveLength(1);
      expect(entry(w, "q1").querySelector(".flag-ack")).toBeNull();
      expect(entry(w, "q1").querySelector(".flag-archive")!.getAttribute("title")).not.toContain("these notes");
    });
  });

  describe("the right-click menu", () => {
    const menu = () => document.querySelector<HTMLElement>(".inbox-row-menu");
    // The row's own actions; the items of the session's mark come before them (InboxSidebar.marks.test.ts).
    const items = () => Array.from(document.querySelectorAll<HTMLButtonElement>(".inbox-row-menu [role='menuitem']:not([data-mark-item])"));
    const everyItem = () => Array.from(document.querySelectorAll<HTMLButtonElement>(".inbox-row-menu [role='menuitem'], .inbox-row-menu [role='menuitemradio']"));
    const labels = () => items().map(item => item.textContent!.trim());
    function rightClick(target: Element, init: MouseEventInit = {}) {
      const event = new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 40, clientY: 50, ...init });
      target.dispatchEvent(event);
      return event;
    }
    const open = async (options: Options = {}) => {
      const w = sidebar(options);
      const event = rightClick(w.get('[data-inbox-row="n1"]').element);
      await w.vm.$nextTick();
      return { w, event };
    };

    it("opens at the pointer on a folded row, with the actions of the hover icons, and keeps the browser's own menu away", async () => {
      const { event } = await open();
      expect(event.defaultPrevented).toBe(true);
      expect(menu()).not.toBeNull();
      expect(menu()!.getAttribute("role")).toBe("menu");
      expect(labels()).toEqual(["Answer later", "All received"]);
      expect(menu()!.style.left).toBe("40px");
      expect(menu()!.style.top).toBe("50px");
      expect(menu()!.contains(document.activeElement)).toBe(true);
    });

    it("answers a row that is not a folded group and has no session to mark with the reason alone, not with the browser's menu", async () => {
      const w = sidebar({ grouped: false });
      const event = rightClick(w.get('[data-inbox-row="q1"]').element);
      await w.vm.$nextTick();
      expect(event.defaultPrevented).toBe(true);
      expect(menu()).not.toBeNull();
      expect(everyItem().map(item => [item.textContent!.trim(), item.disabled])).toEqual([["This request belongs to no Agent session, so it cannot carry a mark", true]]);
    });

    it("shows only Later for a mixed row in either window form", async () => {
      for (const view of ["expanded", "collapsed"] as const) {
        const requests = mixedRequests();
        const options = { view, visited: ["q1", "n1"], drafts: ["n2"], secondary: ["q1", "n1"] };
        const w = sidebar({ requests, ...options });
        expect(w.get(".inbox-group h2 span").text()).toBe("1");
        expect(w.get(".inbox-count").text()).toBe("1");
        expect(w.find(".inbox-note-count").exists()).toBe(false);
        const row = w.get('[data-inbox-row="q1"]');
        expect(row.classes()).toContain("unread");
        expect(row.get("em").text()).toBe("Draft");
        expect(row.classes()).not.toContain("secondary");

        await w.setProps({ projects: projectsFor(requests, { ...options, drafts: [] }) });
        const flags = entry(w, "q1").querySelectorAll<HTMLButtonElement>(".row-flag");
        expect(Array.from(flags, flag => flag.getAttribute("aria-label"))).toEqual(["Answer later"]);
        flags[0].click();
        expect(w.emitted("mark")).toEqual([["q1"]]);

        expect(rightClick(row.element).defaultPrevented).toBe(true);
        await w.vm.$nextTick();
        expect(labels()).toEqual(["Answer later"]);
        items()[0].click();
        await w.vm.$nextTick();
        expect(w.emitted("mark")).toEqual([["q1"], ["q1"]]);
        await row.trigger("click");
        expect(w.emitted("choose")).toEqual([["q1"]]);
        expect(w.emitted("acknowledge")).toBeUndefined();
      }
    });

    it("keeps counts, arrival marks, selection and menus on their own row in a split session", async () => {
      const requests = [...mixedRequests(), request("n3", 4), request("n4", 5)];
      const w = sidebar({ requests, locale: "zh", visited: ["n1", "n2", "q1"], selectedId: "n2",
        arriving: ["n4"], flashed: ["n4"] });
      expect(rows(w)).toEqual(["q1", "n3"]);
      expect(w.get(".inbox-group h2 span").text()).toBe("2");
      expect(w.get(".inbox-count").text()).toBe("1");
      expect(w.get(".inbox-note-count").text()).toContain("留言 1");
      const q = w.get('[data-inbox-row="q1"]'), late = w.get('[data-inbox-row="n3"]');
      // The question has the notes before it as a count, and the later notes are a row of notes with the tag that says so.
      expect(q.find(".inbox-kind").exists()).toBe(false);
      expect(q.get(".inbox-row-count").text()).toBe("2");
      expect(q.get(".inbox-row-count").attributes("title")).toBe("+2 留言");
      expect(late.get(".inbox-kind").text()).toBe("留言 ×2");
      expect(q.attributes("aria-current")).toBe("true");
      expect(q.classes()).not.toContain("flash");
      expect(late.classes()).toContain("flash");
      expect(late.attributes("aria-current")).toBeUndefined();
      expect(late.find(".inbox-dot.unread").exists()).toBe(false);
      await w.setProps({ arriving: new Set() });
      expect(late.find(".inbox-dot.unread").exists()).toBe(true);
      rightClick(late.element);
      await w.vm.$nextTick();
      expect(items()).toHaveLength(2);
      items()[1].click();
      await w.vm.$nextTick();
      expect(w.emitted("acknowledge")).toEqual([["n3"]]);
      rightClick(q.element);
      await w.vm.$nextTick();
      expect(items()).toHaveLength(1);
      items()[0].click();
      expect(w.emitted("mark")).toEqual([["q1"]]);
    });

    it("sets the group aside by the id that stands for the row, and closes", async () => {
      const { w } = await open();
      items()[0].click();
      await w.vm.$nextTick();
      expect(w.emitted("mark")).toEqual([["n1"]]);
      expect(menu()).toBeNull();
    });

    it("offers to undo for a group that is set aside", async () => {
      const { w } = await open({ secondary: ["n1", "n2", "n3"] });
      expect(labels()[0]).toBe("Undo answer later");
      items()[0].click();
      await w.vm.$nextTick();
      expect(w.emitted("unmark")).toEqual([["n1"]]);
    });

    it("clears every note by the id that stands for the row", async () => {
      const { w } = await open();
      items()[1].click();
      await w.vm.$nextTick();
      expect(w.emitted("acknowledge")).toEqual([["n1"]]);
      expect(menu()).toBeNull();
    });

    it("does not offer all received once a note holds content", async () => {
      await open({ drafts: ["n2"] });
      expect(labels()).toEqual(["Answer later"]);
    });

    it("goes with Esc, and the page behind does not see that key", async () => {
      const behind = vi.fn();
      window.addEventListener("keydown", behind);
      try {
        const { w } = await open();
        const esc = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
        document.body.dispatchEvent(esc);
        await w.vm.$nextTick();
        expect(menu()).toBeNull();
        expect(behind).not.toHaveBeenCalled();
        // With no menu open the key reaches the page again.
        document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
        expect(behind).toHaveBeenCalledTimes(1);
      } finally { window.removeEventListener("keydown", behind); }
    });

    it("moves between its items with the arrow keys", async () => {
      await open();
      const arrow = (key: string) => document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
      const all = everyItem();
      expect(document.activeElement).toBe(all[0]);
      arrow("ArrowDown");
      expect(document.activeElement).toBe(all[1]);
      arrow("ArrowUp");
      expect(document.activeElement).toBe(all[0]);
      arrow("ArrowUp");
      expect(document.activeElement).toBe(all[all.length - 1]);
      arrow("ArrowDown");
      expect(document.activeElement).toBe(all[0]);
    });

    it("goes when something else is pressed, and stays for a press inside it", async () => {
      const { w } = await open();
      menu()!.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
      await w.vm.$nextTick();
      expect(menu()).not.toBeNull();
      document.body.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
      await w.vm.$nextTick();
      expect(menu()).toBeNull();
    });

    it("goes when the list scrolls, the window is resized, or the window loses focus", async () => {
      for (const [target, type] of [[document, "scroll"], [window, "resize"], [window, "blur"]] as const) {
        const { w } = await open();
        target.dispatchEvent(new Event(type, { bubbles: false }));
        await w.vm.$nextTick();
        expect(menu(), type).toBeNull();
        w.unmount();
        wrappers.splice(wrappers.indexOf(w), 1);
      }
    });

    it("goes with its row, and when the window is busy", async () => {
      const { w } = await open();
      await w.setProps({ blocked: true });
      expect(menu()).toBeNull();
      await w.setProps({ blocked: false });
      expect(menu()).toBeNull();
      rightClick(w.get('[data-inbox-row="n1"]').element);
      await w.vm.$nextTick();
      expect(menu()).not.toBeNull();
      await w.setProps({ projects: projectsFor([question("q1", 1)]) });
      expect(menu()).toBeNull();
    });

    it("slides back inside a small window when the pointer was near its edge", async () => {
      const box = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({ x: 0, y: 0, left: 0, top: 0, right: 150, bottom: 80, width: 150, height: 80, toJSON: () => ({}) });
      vi.stubGlobal("innerWidth", 240);
      vi.stubGlobal("innerHeight", 140);
      try {
        const w = sidebar();
        rightClick(w.get('[data-inbox-row="n1"]').element, { clientX: 230, clientY: 130 });
        await flushPromises();
        expect(menu()!.style.left).toBe("82px");
        expect(menu()!.style.top).toBe("52px");
      } finally { box.mockRestore(); vi.unstubAllGlobals(); }
    });
  });

  describe("how the row is drawn", () => {
    let css: string;
    let cascade: ReturnType<typeof createCascade>;
    beforeAll(async () => {
      const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
      css = readFileSync("src/views/popup/inboxRow.css", "utf8") + styleBlock(sidebarSource);
      cascade = createCascade(css, { ":hover": ".is-hovered" });
    });
    function drawn(form: "expanded" | "collapsed" | "measuring", kind: "group" | "single" = "group") {
      const attributes = form === "measuring" ? 'data-view="expanded" data-measure' : `data-view="${form}"`;
      document.body.innerHTML = `
        <div class="inbox-root" ${attributes} data-primary="yes" data-sidebar="on">
          <div class="inbox-entry${kind === "group" ? " is-group" : ""}"><button class="inbox-row"><strong>Title</strong></button></div>
        </div>`;
      return { entry: document.querySelector(".inbox-entry")!, title: document.querySelector("strong")! };
    }
    afterEach(() => { document.body.innerHTML = ""; });

    it("keeps the words for a screen reader out of the row's layout", () => {
      expect(css).toMatch(/\.inbox-sr-only\s*\{[^}]*position:\s*absolute[^}]*width:\s*1px[^}]*height:\s*1px[^}]*overflow:\s*hidden[^}]*clip-path:\s*inset\(50%\)/);
    });

    it("does not draw stacked card edges or extra bottom spacing under a folded note row", () => {
      expect(css).not.toMatch(/\.inbox-entry\.is-group(?:\.is-selected)?::(?:before|after)/);
      for (const form of ["expanded", "collapsed", "measuring"] as const) {
        expect(cascade(drawn(form).entry, "margin-bottom"), form).toBeUndefined();
      }
    });

    it("keeps its title clear of two icons, in the small window's measuring pass as in the small window", () => {
      const padding = (form: "expanded" | "collapsed" | "measuring") => cascade(drawn(form).title, "padding-right");
      expect(padding("collapsed")).toBe("46px");
      expect(padding("measuring")).toBe(padding("collapsed"));
      expect(cascade(drawn("expanded", "single").title, "padding-right")).toBe("18px");
    });

    describe("the counts of a question that came with notes", () => {
      function counted(form: "expanded" | "collapsed" | "measuring") {
        const attributes = form === "measuring" ? 'data-view="expanded" data-measure' : `data-view="${form}"`;
        document.body.innerHTML = `
          <div class="inbox-root" ${attributes} data-primary="yes" data-sidebar="on">
            <div class="inbox-entry is-group"><button class="inbox-row"><span class="inbox-row-meta">
              <span class="inbox-row-counts"><span class="inbox-row-count" data-kind="note"></span><span class="inbox-row-count" data-kind="report"></span></span><em>Draft</em>
            </span></button></div>
          </div>`;
        const query = (selector: string) => document.querySelector(selector)!;
        return { meta: query(".inbox-row-meta"), counts: query(".inbox-row-counts"), note: query('[data-kind="note"]'), report: query('[data-kind="report"]'), draft: query("em") };
      }

      it("sit at the end of the second line, with the draft marker right after them", () => {
        const { counts, draft } = counted("expanded");
        expect(cascade(counts, "margin-left")).toBe("auto");
        expect(cascade(draft, "margin-left")).toBe("0");
      });

      it("are no tag: they have no frame or fill, only the colour of the tag they stand for", () => {
        const { note, report } = counted("expanded");
        for (const chip of [note, report]) {
          expect(cascade(chip, "border"), chip.getAttribute("data-kind")!).toBeUndefined();
          expect(cascade(chip, "background"), chip.getAttribute("data-kind")!).toBeUndefined();
        }
        expect(cascade(note, "color")).toBe("var(--note-ink)");
        expect(cascade(report, "color")).toBe("var(--away-ink)");
      });

      it("go with the second line, which the small window and its measuring pass do not have", () => {
        for (const form of ["collapsed", "measuring"] as const) {
          expect(cascade(counted(form).meta, "max-height"), form).toBe("0");
        }
        expect(cascade(counted("expanded").meta, "max-height")).toBe("20px");
      });
    });

    // In the small window a row is its title alone, and the avatar and the title are level with each other: both at the middle
    // of the row, for one line of title and for two. Beside a second line they hang from the top, as they always did.
    describe("the avatar, the title and the flags of a row in the small window", () => {
      function aligned(form: "expanded" | "collapsed", secondLine = false) {
        document.body.innerHTML = `
          <div class="inbox-root" data-view="${form}" data-primary="yes" data-sidebar="on">
            <div class="inbox-entry">
              <button class="inbox-row"><span class="inbox-avatar-slot${secondLine ? " has-meta" : ""}"><span class="inbox-avatar"></span></span><span class="inbox-row-content"><strong>Title</strong></span></button>
              <div class="row-flags"><button class="row-flag"></button></div>
            </div>
          </div>`;
        const query = (selector: string) => document.querySelector(selector)!;
        return { slot: query(".inbox-avatar-slot"), content: query(".inbox-row-content"), flags: query(".row-flags"), flag: query(".row-flag") };
      }

      it("stands every row's avatar in a column of its own beside the title, and says whether the row has a second line", () => {
        const rows = sidebar().findAll(".inbox-row");
        expect(rows.length).toBeGreaterThan(1);
        const withLine = rows.map(row => {
          const slot = row.element.querySelector(":scope > .inbox-avatar-slot")!;
          expect(slot, row.attributes("data-inbox-row")).not.toBeNull();
          expect([...slot.children].map(child => child.classList.contains("inbox-avatar"))).toEqual([true]);
          expect(slot.nextElementSibling?.classList.contains("inbox-row-content")).toBe(true);
          const hasSecondLine = row.element.querySelector(".inbox-row-meta") !== null;
          expect(slot.classList.contains("has-meta"), row.attributes("data-inbox-row")).toBe(hasSecondLine);
          return hasSecondLine;
        });
        // Both kinds are among the rows, or the check above says nothing about one of them.
        expect(withLine).toContain(true);
        expect(withLine).toContain(false);
      });

      it("keeps the avatar's column and the title's column as tall as the row, with room to share between two spacers", () => {
        for (const form of ["expanded", "collapsed"] as const) {
          const { slot, content } = aligned(form);
          for (const [name, column] of [["avatar", slot], ["title", content]] as const) {
            const label = `${form} ${name}`;
            expect(cascade(column, "display"), label).toBe("flex");
            expect(cascade(column, "flex-direction"), label).toBe("column");
            expect(cascade(column, "align-self"), label).toBe("stretch");
            for (const spacer of ["::before", "::after"] as const) expect(cascade(column, "content", spacer), `${label} ${spacer}`).toBe('""');
            expect(cascade(column, "flex-grow", "::after"), label).toBe("1");
          }
        }
      });

      it("hangs both from the top in the Sidebar and sits both at the middle in the small window", () => {
        const sidebarColumns = aligned("expanded");
        const smallColumns = aligned("collapsed");
        for (const name of ["slot", "content"] as const) {
          expect(cascade(sidebarColumns[name], "flex-grow", "::before"), `Sidebar ${name}`).toBe("0");
          expect(cascade(smallColumns[name], "flex-grow", "::before"), `small window ${name}`).toBe("1");
        }
      });

      it("glides between the two, instead of jumping", () => {
        for (const form of ["expanded", "collapsed"] as const) {
          const { slot, content } = aligned(form);
          for (const column of [slot, content]) expect(cascade(column, "transition", "::before"), form).toContain("flex-grow");
        }
        expect(cascade(aligned("collapsed").slot, "transition-duration", "::before")).toContain("--ms");
      });

      it("keeps the avatar waiting for a second line that is going, and the title not: the room around it only appears with the line's going", () => {
        const delay = (form: "expanded" | "collapsed", secondLine: boolean) => cascade(aligned(form, secondLine).slot, "transition-delay", "::before");
        expect(delay("collapsed", true)).toContain("--ms");
        expect(delay("expanded", true)).toBeUndefined();
        // Without a second line there is nothing to wait for.
        expect(delay("collapsed", false)).toBeUndefined();
        for (const form of ["expanded", "collapsed"] as const) expect(cascade(aligned(form, true).content, "transition-delay", "::before"), form).toBeUndefined();
      });

      it("keeps the flags level with the first line in the Sidebar and with the middle of the row in the small window", () => {
        const { flags: sidebarFlags } = aligned("expanded");
        expect(cascade(sidebarFlags, "top")).toBe("7px");
        const { flags, flag } = aligned("collapsed");
        // The middle of the row, less half the flag: the flag is 22px tall.
        const half = /^calc\(50% - (\d+)px\)$/.exec(cascade(flags, "top") ?? "")?.[1];
        expect(Number(half) * 2).toBe(Number.parseInt(cascade(flag, "height")!, 10));
        expect(cascade(flags, "transition")).toContain("top");
      });
    });

    it("keeps the masked workspace navigation on a steady compositing layer in both stylesheet orders", async () => {
      const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
      const workspaceCss = readFileSync("src/views/popup/workspace.css", "utf8");
      const orders = [
        ["sidebar before workspace", `${css}\n${workspaceCss}`],
        ["workspace before sidebar", `${workspaceCss}\n${css}`],
      ] as const;
      for (const [label, sheet] of orders) {
        const both = createCascade(sheet);
        document.body.innerHTML = `
          <div class="inbox-root inbox-workspace inbox-native inbox-expanded">
            <aside class="inbox-sidebar"><div class="sb-lift"><nav class="inbox-navigation"></nav></div></aside>
          </div>
          <div class="inbox-root inbox-native inbox-expanded">
            <aside class="inbox-sidebar"><div class="sb-lift"><nav class="inbox-navigation"></nav></div></aside>
          </div>`;
        const workspaceNav = document.querySelector(".inbox-workspace .inbox-navigation")!;
        const classicNav = document.querySelector(".inbox-root:not(.inbox-workspace) .inbox-navigation")!;
        expect(both(workspaceNav, "isolation"), label).toBe("isolate");
        expect(both(workspaceNav, "mask-image"), label).toContain("linear-gradient(");
        expect(both(workspaceNav, "transform"), label).toBe("translateZ(0)");
        expect(both(classicNav, "transform"), label).toBeUndefined();
      }
    });
  });
});
