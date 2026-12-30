import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createI18n } from "vue-i18n";
import en from "../../i18n/en";
import type { AgentMentionItem, TodoEntry } from "../../lib/types";
import type { MentionItem } from "./todoMention";
import TodoMentionMenu from "./TodoMentionMenu.vue";

const todo = (id: string, text: string, attachments = 0): TodoEntry => ({
  id,
  text,
  createdAtMs: 1,
  attachments: Array.from({ length: attachments }, (_, i) => ({ id: `${id}-${i}`, name: `f${i}` })) as never,
});

describe("the menu of todos an @ offers", () => {
  const wrappers: VueWrapper[] = [];
  let field: HTMLTextAreaElement;
  const items = [
    todo("a", "Add a draft migration test"),
    todo("b", "Update the release notes\nsecond line stays out of the row", 2),
    todo("c", "补上草稿迁移测试"),
  ];

  function rect(init: Partial<DOMRect>): DOMRect {
    const box = { left: 0, top: 0, width: 0, height: 0, right: 0, bottom: 0, x: 0, y: 0, ...init };
    return { ...box, toJSON: () => box } as DOMRect;
  }

  function mountMenu(props: Record<string, unknown> = {}) {
    const wrapper = mount(TodoMentionMenu, {
      props: { listId: "tm-test", items, index: 0, hidden: 0, field, ...props },
      attachTo: document.body,
      global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] },
    });
    wrappers.push(wrapper);
    return wrapper;
  }
  const menu = () => document.body.querySelector<HTMLElement>("[data-testid='todo-mention']")!;
  const rows = () => [...document.body.querySelectorAll<HTMLElement>(".tm-item")];

  beforeEach(() => {
    field = document.createElement("textarea");
    document.body.append(field);
    Object.defineProperty(window, "innerHeight", { value: 600, configurable: true });
    Object.defineProperty(window, "innerWidth", { value: 800, configurable: true });
  });
  afterEach(() => {
    wrappers.splice(0).forEach((w) => w.unmount());
    document.body.innerHTML = "";
    vi.restoreAllMocks();
  });

  it("draws in the body, as a list that says what it is for and what picking sends", () => {
    mountMenu();
    expect(menu().parentElement).toBe(document.body);
    expect(menu().getAttribute("role")).toBe("listbox");
    expect(menu().getAttribute("id")).toBe("tm-test");
    expect(menu().querySelector(".tm-head")?.textContent).toContain("Mention a todo");
    expect(menu().querySelector(".tm-head")?.textContent).toContain("Sends only a link");
  });

  it("shows the first line of each todo, and how many files it has", () => {
    mountMenu();
    expect(rows().map((row) => row.querySelector(".tm-text")?.textContent)).toEqual([
      "Add a draft migration test",
      "Update the release notes",
      "补上草稿迁移测试",
    ]);
    expect(rows()[0].querySelector(".tm-files")).toBeNull();
    expect(rows()[1].querySelector(".tm-files")?.textContent).toContain("2 attachments");
    // The whole text is there on hover.
    expect(rows()[1].querySelector(".tm-text")?.getAttribute("title")).toContain("second line");
  });

  it("marks the highlighted row for the screen reader, and points each row at an id the field can name", () => {
    mountMenu({ index: 1 });
    expect(rows().map((row) => row.getAttribute("aria-selected"))).toEqual(["false", "true", "false"]);
    expect(rows().map((row) => row.id)).toEqual(["tm-test-0", "tm-test-1", "tm-test-2"]);
    expect(rows()[1].classList.contains("hover")).toBe(true);
  });

  it("reports a click as a choice and a move of the mouse as a highlight", async () => {
    const wrapper = mountMenu({ index: 0 });
    rows()[2].dispatchEvent(new MouseEvent("mousemove", { bubbles: true }));
    expect(wrapper.emitted("hover")).toEqual([[2]]);
    // Moving over the row that is already highlighted says nothing.
    rows()[0].dispatchEvent(new MouseEvent("mousemove", { bubbles: true }));
    expect(wrapper.emitted("hover")).toEqual([[2]]);
    rows()[1].click();
    expect(wrapper.emitted("choose")).toEqual([[1]]);
  });

  it("does not take the focus from the field when it is pressed", () => {
    mountMenu();
    field.focus();
    const press = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
    rows()[0].dispatchEvent(press);
    expect(press.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(field);
  });

  it("keeps a paste inside it out of the popup's own paste handler", () => {
    mountMenu();
    const seen = vi.fn();
    window.addEventListener("paste", seen);
    menu().dispatchEvent(new Event("paste", { bubbles: true }));
    window.removeEventListener("paste", seen);
    expect(seen).not.toHaveBeenCalled();
  });

  it("says how many more todos match than are listed", () => {
    mountMenu({ hidden: 7 });
    expect(menu().querySelector(".tm-more")?.textContent).toBe("7 more · keep typing to narrow down");
    wrappers.pop()!.unmount();
    mountMenu({ hidden: 0 });
    expect(menu().querySelector(".tm-more")).toBeNull();
  });

  describe("where it hangs", () => {
    function place(box: Partial<DOMRect>) {
      vi.spyOn(field, "getBoundingClientRect").mockReturnValue(rect(box));
      // The list is 150px tall at its natural size.
      vi.spyOn(Element.prototype, "scrollHeight", "get").mockReturnValue(150);
    }

    it("sits above the field when there is room, its bottom edge just over the field's top", async () => {
      place({ left: 40, top: 400, width: 360, height: 60, bottom: 460 });
      mountMenu();
      await flushPromises();
      const style = menu().style;
      expect(style.left).toBe("40px");
      expect(style.width).toBe("360px");
      expect(style.bottom).toBe(`${600 - 400 + 6}px`);
      expect(style.top).toBe("");
      expect(style.visibility).toBe("");
    });

    it("goes below the field when there is no room above and more below", async () => {
      place({ left: 40, top: 30, width: 360, height: 60, bottom: 90 });
      mountMenu();
      await flushPromises();
      const style = menu().style;
      expect(style.top).toBe("96px");
      expect(style.bottom).toBe("");
    });

    it("stays inside the window sideways, and no narrower than a row can be read", async () => {
      place({ left: 700, top: 400, width: 120, height: 60, bottom: 460 });
      mountMenu();
      await flushPromises();
      const style = menu().style;
      expect(style.width).toBe("260px");
      expect(style.left).toBe(`${800 - 260 - 8}px`);
    });

    it("never gets more room than its tallest size, nor less than a heading and a row", async () => {
      place({ left: 0, top: 590, width: 360, height: 5, bottom: 595 });
      mountMenu();
      await flushPromises();
      expect(menu().style.maxHeight).toBe("232px");
      wrappers.pop()!.unmount();

      place({ left: 0, top: 20, width: 360, height: 560, bottom: 580 });
      mountMenu();
      await flushPromises();
      expect(menu().style.maxHeight).toBe("72px");
    });
  });

  describe("grouped Agent sessions and todos", () => {
    const agent = (overrides: Partial<AgentMentionItem> & { sessionId: string }): AgentMentionItem => ({
      kind: "codex",
      shortId: overrides.sessionId.slice(0, 8),
      ref: `[${overrides.title ?? "session"}](askhuman://agent/${overrides.kind ?? "codex"}:${overrides.shortId ?? overrides.sessionId.slice(0, 8)})`,
      title: "Session",
      state: "working",
      parentSessionId: null,
      supervisorSessionId: null,
      spawnLabel: null,
      cwd: "/work/repo",
      lastActivity: 100,
      ...overrides,
    });

    it("renders group headers with role=presentation and keeps option indices contiguous across groups", () => {
      const unified: MentionItem[] = [
        {
          kind: "agent",
          id: "antigravity:child-1",
          group: "children",
          agent: agent({ sessionId: "child-1", kind: "antigravity", title: "Desktop UI", state: "working" }),
        },
        {
          kind: "agent",
          id: "codex:other-1",
          group: "sessions",
          agent: agent({ sessionId: "other-1", kind: "codex", title: "API refactor", state: "ended" }),
        },
        {
          kind: "todo",
          id: "a",
          group: "todos",
          todo: items[0],
        },
      ];

      const wrapper = mountMenu({ items: unified, index: 1 });
      expect(menu().querySelector(".tm-head")?.textContent).toContain("Mention");

      const headers = [...document.body.querySelectorAll<HTMLElement>(".tm-group-head")];
      expect(headers.map((h) => [h.getAttribute("role"), h.textContent?.trim()])).toEqual([
        ["presentation", "Child sessions"],
        ["presentation", "Sessions"],
        ["presentation", "Todos"],
      ]);

      const options = [...document.body.querySelectorAll<HTMLElement>('[role="option"]')];
      expect(options.map((o) => o.id)).toEqual(["tm-test-0", "tm-test-1", "tm-test-2"]);
      expect(options[0].querySelector(".brand-badge")?.getAttribute("data-badge")).toBe("antigravity");
      expect(options[0].querySelector(".tm-agent-dot")?.classList.contains("working")).toBe(true);
      expect(options[1].classList.contains("hover")).toBe(true);
      expect(options[1].classList.contains("is-ended")).toBe(true);
      expect(options[1].querySelector(".tm-state-tag")?.textContent?.trim()).toBe("Ended");

      options[2].click();
      expect(wrapper.emitted("choose")).toEqual([[2]]);
    });
  });
});
