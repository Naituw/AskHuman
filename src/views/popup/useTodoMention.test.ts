import { effectScope, nextTick, ref } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentMentionItem, TodoEntry } from "../../lib/types";
import { useTodoMention } from "./useTodoMention";

const ID_A = "00000000-0000-4000-8000-00000000000a";
const ID_B = "00000000-0000-4000-8000-00000000000b";
const ID_C = "00000000-0000-4000-8000-00000000000c";
const todo = (id: string, text: string): TodoEntry => ({ id, text, createdAtMs: 1 });

describe("the todos an @ offers while a reply is typed", () => {
  let field: HTMLTextAreaElement;
  let other: HTMLTextAreaElement;
  let todos = ref<TodoEntry[]>([]);
  let gate = ref(true);
  let scope = effectScope();
  let mention: ReturnType<typeof useTodoMention>;

  beforeEach(() => {
    field = document.createElement("textarea");
    other = document.createElement("textarea");
    document.body.append(field, other);
    field.focus();
    todos = ref([todo(ID_A, "Add a draft migration test"), todo(ID_B, "Update the release notes"), todo(ID_C, "补上草稿迁移测试")]);
    gate = ref(true);
    scope = effectScope();
    mention = scope.run(() =>
      useTodoMention({ todos, available: () => gate.value, field: (q) => (q === 0 ? field : q === 1 ? other : null) }),
    )!;
  });

  afterEach(() => {
    scope.stop();
    document.body.innerHTML = "";
  });

  /** Types `text` at the caret like the person would: the field changes, then the host looks at the word. */
  function type(text: string, el = field, q = 0) {
    el.focus();
    const start = el.selectionStart ?? el.value.length;
    el.value = el.value.slice(0, start) + text + el.value.slice(el.selectionEnd ?? start);
    el.setSelectionRange(start + text.length, start + text.length);
    mention.refreshTodoMention(q, true);
  }
  const key = (name: string, init: KeyboardEventInit = {}, target: EventTarget = field) => {
    const event = new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true, ...init });
    Object.defineProperty(event, "target", { value: target });
    return { event, consumed: mention.handleTodoMentionKeydown(event) };
  };
  const rows = () => mention.todoMentionItems.value.map((t) => t.id);

  describe("opening and narrowing", () => {
    it("lists the todos at once when a lone @ is typed", () => {
      type("@");
      expect(mention.todoMentionOpen.value).toBe(true);
      expect(mention.todoMentionQ.value).toBe(0);
      expect(rows()).toEqual([ID_A, ID_B, ID_C]);
      expect(mention.todoMentionField.value).toBe(field);
    });

    it("narrows the list as the word grows, whatever the case, and widens it again as it shrinks", () => {
      type("look at @");
      type("RE");
      expect(rows()).toEqual([ID_B]);
      field.value = "look at @";
      field.setSelectionRange(9, 9);
      mention.refreshTodoMention(0, true);
      expect(rows()).toEqual([ID_A, ID_B, ID_C]);
      type("草稿");
      expect(rows()).toEqual([ID_C]);
    });

    it("stays shut for a word nothing matches, and for the stuff of an address", () => {
      type("@zzz");
      expect(mention.todoMentionOpen.value).toBe(false);
      // The word came back to something that matches: it is there again.
      field.value = "@";
      field.setSelectionRange(1, 1);
      mention.refreshTodoMention(0, true);
      expect(mention.todoMentionOpen.value).toBe(true);

      field.value = "";
      field.setSelectionRange(0, 0);
      mention.refreshTodoMention(0, true);
      type("me@host");
      expect(mention.todoMentionOpen.value).toBe(false);
    });

    it("closes when the word ends, the caret leaves it, or something is selected", () => {
      type("@re");
      expect(mention.todoMentionOpen.value).toBe(true);
      type(" ");
      expect(mention.todoMentionOpen.value).toBe(false);

      field.value = "@re";
      field.setSelectionRange(3, 3);
      mention.refreshTodoMention(0, true);
      expect(mention.todoMentionOpen.value).toBe(true);
      field.setSelectionRange(0, 3);
      mention.refreshTodoMention(0, false);
      expect(mention.todoMentionOpen.value).toBe(false);

      field.setSelectionRange(3, 3);
      mention.refreshTodoMention(0, true);
      expect(mention.todoMentionOpen.value).toBe(true);
      // Inside the word it goes on offering what the part before the caret asks for; before the `@` it is over.
      field.setSelectionRange(1, 1);
      mention.refreshTodoMention(0, false);
      expect(rows()).toEqual([ID_A, ID_B, ID_C]);
      field.setSelectionRange(0, 0);
      mention.refreshTodoMention(0, false);
      expect(mention.todoMentionOpen.value).toBe(false);
    });

    it("is opened by typing only: a caret that lands on a word, or a click into one, opens nothing", () => {
      field.value = "see @re";
      field.setSelectionRange(7, 7);
      mention.refreshTodoMention(0, false);
      expect(mention.todoMentionOpen.value).toBe(false);
      // Once typing opened it, the caret moving inside the same word keeps it.
      mention.refreshTodoMention(0, true);
      expect(mention.todoMentionOpen.value).toBe(true);
      field.setSelectionRange(6, 6);
      mention.refreshTodoMention(0, false);
      expect(mention.todoMentionOpen.value).toBe(true);
      expect(rows()).toEqual([ID_A, ID_B]);
    });

    it("is closed when the field has lost the focus", () => {
      type("@");
      expect(mention.todoMentionOpen.value).toBe(true);
      other.focus();
      mention.refreshTodoMention(0, false);
      expect(mention.todoMentionOpen.value).toBe(false);
    });

    it("is not offered while the popup cannot take input", () => {
      gate.value = false;
      type("@");
      expect(mention.todoMentionOpen.value).toBe(false);
      expect(key("Enter").consumed).toBe(false);
      gate.value = true;
      type("r");
      expect(mention.todoMentionOpen.value).toBe(true);
    });

    it("lists nothing for a project without todos", () => {
      todos.value = [];
      type("@");
      expect(mention.todoMentionOpen.value).toBe(false);
      // The todos arrive afterwards: the menu appears for the word that is still being typed.
      todos.value = [todo(ID_A, "Add a draft migration test")];
      expect(mention.todoMentionOpen.value).toBe(true);
    });

    it("keeps to the question the word is in", () => {
      type("@", other, 1);
      expect(mention.todoMentionQ.value).toBe(1);
      expect(mention.todoMentionField.value).toBe(other);
      mention.closeTodoMention(0);
      expect(mention.todoMentionOpen.value).toBe(true);
      mention.closeTodoMention(1);
      expect(mention.todoMentionOpen.value).toBe(false);
    });

    it("caps the list and says how many more there are", () => {
      todos.value = Array.from({ length: 53 }, (_, i) => todo(`id-${i}`, `todo ${i}`));
      type("@");
      expect(mention.todoMentionItems.value).toHaveLength(50);
      expect(mention.todoMentionHidden.value).toBe(3);
      type("5");
      expect(mention.todoMentionItems.value).toHaveLength(8);
      expect(mention.todoMentionHidden.value).toBe(0);
    });

    it("lets go of the word when the popup is taken over, and does not bring it back by itself", async () => {
      type("@");
      expect(mention.todoMentionOpen.value).toBe(true);
      gate.value = false;
      await nextTick();
      expect(mention.todoMentionOpen.value).toBe(false);
      gate.value = true;
      await nextTick();
      expect(mention.todoMentionOpen.value).toBe(false);
      expect(mention.todoMentionQ.value).toBe(-1);
    });
  });

  describe("the keys of the list", () => {
    it("takes none while it is shut", () => {
      expect(key("Enter").consumed).toBe(false);
      type("plain words");
      expect(key("Enter").consumed).toBe(false);
      expect(key("Escape").consumed).toBe(false);
    });

    it("moves the highlight with the arrows, round the ends", () => {
      type("@");
      expect(mention.todoMentionIndex.value).toBe(0);
      const down = key("ArrowDown");
      expect(down.consumed).toBe(true);
      expect(down.event.defaultPrevented).toBe(true);
      expect(mention.todoMentionIndex.value).toBe(1);
      key("ArrowDown");
      key("ArrowDown");
      expect(mention.todoMentionIndex.value).toBe(0);
      key("ArrowUp");
      expect(mention.todoMentionIndex.value).toBe(2);
    });

    it("starts again from the first row whenever the word changes", () => {
      type("@");
      key("ArrowDown");
      expect(mention.todoMentionIndex.value).toBe(1);
      type("e");
      expect(mention.todoMentionIndex.value).toBe(0);
    });

    it("follows the mouse, and never points past the end of a list that shrank", () => {
      type("@");
      mention.setTodoMentionIndex(2);
      expect(mention.todoMentionIndex.value).toBe(2);
      todos.value = todos.value.slice(0, 1);
      expect(mention.todoMentionIndex.value).toBe(0);
    });

    it("leaves the keys of an input method, a modified key and a key typed elsewhere to the popup", () => {
      type("@");
      expect(key("Enter", { isComposing: true }).consumed).toBe(false);
      expect(key("Enter", { keyCode: 229 }).consumed).toBe(false);
      expect(key("Enter", { metaKey: true }).consumed).toBe(false);
      expect(key("Enter", { ctrlKey: true }).consumed).toBe(false);
      expect(key("Enter", { shiftKey: true }).consumed).toBe(false);
      expect(key("ArrowDown", { altKey: true }).consumed).toBe(false);
      expect(key("Tab", { shiftKey: true }).consumed).toBe(false);
      expect(key("Enter", {}, other).consumed).toBe(false);
      expect(key("a").consumed).toBe(false);
      expect(key("ArrowLeft").consumed).toBe(false);
      expect(mention.todoMentionOpen.value).toBe(true);
    });

    it("closes on Esc and keeps closed while the same word is typed on", () => {
      type("see @r");
      const esc = key("Escape");
      expect(esc.consumed).toBe(true);
      expect(esc.event.defaultPrevented).toBe(true);
      expect(mention.todoMentionOpen.value).toBe(false);

      // The caret moving, and more of the word being typed, do not bring it back ...
      mention.refreshTodoMention(0, false);
      type("e");
      expect(mention.todoMentionOpen.value).toBe(false);
      expect(key("Enter").consumed).toBe(false);

      // ... a new word does.
      type(" and @");
      expect(mention.todoMentionOpen.value).toBe(true);
      // Esc holds for the word it was given on only: once the person has been on another word, the first one
      // (here the same place in the text) offers the todos again.
      field.value = "see @r";
      field.setSelectionRange(6, 6);
      mention.refreshTodoMention(0, true);
      expect(mention.todoMentionOpen.value).toBe(true);
    });
  });

  describe("picking a todo", () => {
    const link = (id: string, label: string) => `[${label}](askhuman://todo/${id})`;

    it("writes the link in place of the word, with a space to go on typing, and tells the host's field", () => {
      type("please look at @re");
      const input = vi.fn();
      field.addEventListener("input", input);
      const { consumed, event } = key("Enter");
      expect(consumed).toBe(true);
      expect(event.defaultPrevented).toBe(true);
      expect(field.value).toBe(`please look at ${link(ID_B, "Update the release notes")} `);
      expect(field.selectionStart).toBe(field.value.length);
      expect(field.selectionEnd).toBe(field.value.length);
      expect(input).toHaveBeenCalledTimes(1);
      expect(mention.todoMentionOpen.value).toBe(false);
    });

    it("picks the highlighted row, with Enter or Tab", () => {
      type("@");
      key("ArrowDown");
      key("Tab");
      expect(field.value).toBe(`${link(ID_B, "Update the release notes")} `);

      field.value = "";
      field.setSelectionRange(0, 0);
      type("@");
      key("ArrowUp");
      key("Enter");
      expect(field.value).toBe(`${link(ID_C, "补上草稿迁移测试")} `);
    });

    it("picks the row that was clicked", () => {
      type("@");
      expect(mention.chooseTodoMention(todos.value[2])).toBe(true);
      expect(field.value).toBe(`${link(ID_C, "补上草稿迁移测试")} `);
    });

    it("labels a long todo with the start of its words, as the tool does", () => {
      todos.value = [todo(ID_A, "Elide long sidebar paths in the middle instead of cutting the end")];
      type("@");
      key("Enter");
      expect(field.value).toBe(`${link(ID_A, "Elide long sidebar paths in th…")} `);
    });

    it("writes only the pointer: nothing of the todo's words, files or state", () => {
      todos.value = [{ ...todo(ID_A, "secret details"), attachments: [{ id: "x", name: "a.png" }] } as unknown as TodoEntry];
      type("@");
      key("Enter");
      expect(field.value).toBe(`${link(ID_A, "secret details")} `);
      expect(field.value).not.toContain("a.png");
    });

    it("does not double the space that follows, and carries the text after the caret along", () => {
      field.value = "see @re and more";
      field.setSelectionRange(7, 7);
      mention.refreshTodoMention(0, true);
      key("Enter");
      expect(field.value).toBe(`see ${link(ID_B, "Update the release notes")} and more`);
      expect(field.selectionStart).toBe(`see ${link(ID_B, "Update the release notes")}`.length);
    });

    it("reads the word again from the field: a word that has since gone is not replaced", () => {
      type("@re");
      field.value = "changed under it";
      field.setSelectionRange(0, 0);
      expect(mention.chooseTodoMention()).toBe(false);
      expect(field.value).toBe("changed under it");
      expect(mention.todoMentionOpen.value).toBe(false);
    });

    it("does nothing without a word or a field", () => {
      expect(mention.chooseTodoMention(todos.value[0])).toBe(false);
      type("@");
      expect(mention.chooseTodoMention(undefined)).toBe(true);
      expect(field.value).toContain(ID_A);
    });

    it("keeps the field's undo history where the browser can type text in", () => {
      type("@re");
      const exec = vi.fn((_command: string, _ui: boolean, text: string) => {
        field.value = field.value.slice(0, field.selectionStart ?? 0) + text + field.value.slice(field.selectionEnd ?? 0);
        return true;
      });
      Object.defineProperty(document, "execCommand", { value: exec, configurable: true });
      try {
        key("Enter");
      } finally {
        delete (document as unknown as Record<string, unknown>).execCommand;
      }
      expect(exec).toHaveBeenCalledWith("insertText", false, `${link(ID_B, "Update the release notes")} `);
      // The browser's own write was the only one: nothing more was set or sent by hand.
      expect(field.value).toBe(`${link(ID_B, "Update the release notes")} `);
    });

    it("falls back to setting the value where typing the text in is refused", () => {
      type("@re");
      const exec = vi.fn(() => false);
      Object.defineProperty(document, "execCommand", { value: exec, configurable: true });
      const input = vi.fn();
      field.addEventListener("input", input);
      try {
        key("Enter");
      } finally {
        delete (document as unknown as Record<string, unknown>).execCommand;
      }
      expect(exec).toHaveBeenCalled();
      expect(field.value).toBe(`${link(ID_B, "Update the release notes")} `);
      expect(input).toHaveBeenCalledTimes(1);
    });

    it("forgets the word when the request changes", () => {
      type("@");
      mention.resetTodoMention();
      expect(mention.todoMentionOpen.value).toBe(false);
      expect(mention.todoMentionQ.value).toBe(-1);
      expect(mention.todoMentionField.value).toBeNull();
    });
  });

  describe("lazy Agent session loading and unified group navigation", () => {
    const makeAgent = (overrides: Partial<AgentMentionItem> & { sessionId: string }): AgentMentionItem => ({
      kind: "codex",
      shortId: overrides.sessionId.slice(0, 8),
      ref: `[${overrides.title ?? "session"}](askhuman://agent/${overrides.kind ?? "codex"}:${overrides.shortId ?? overrides.sessionId.slice(0, 8)})`,
      title: null,
      state: "working",
      parentSessionId: null,
      supervisorSessionId: null,
      spawnLabel: null,
      cwd: null,
      lastActivity: 100,
      ...overrides,
    });

    it("calls loadAgents lazily when @ opens, traverses across groups with keyboard, and inserts agent-ref pointer", async () => {
      scope.stop();
      todos.value = [todo(ID_A, "Add a draft migration test")];
      const currentSessionId = ref("lead-sess");
      const child = makeAgent({
        sessionId: "0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
        shortId: "0195a1b2-3c4d-7e8f",
        kind: "antigravity",
        title: "Desktop Track",
        supervisorSessionId: "lead-sess",
        lastActivity: 300,
      });
      const sibling = makeAgent({
        sessionId: "abcd1234-0000-4000-8000-000000000001",
        shortId: "abcd1234",
        kind: "claude",
        title: "iOS Track",
        lastActivity: 200,
      });
      const loadAgents = vi.fn(async () => [sibling, child]);

      scope = effectScope();
      mention = scope.run(() =>
        useTodoMention({
          todos,
          loadAgents,
          currentSessionId,
          available: () => gate.value,
          field: (q) => (q === 0 ? field : q === 1 ? other : null),
        }),
      )!;

      // Not called until `@` is typed.
      expect(loadAgents).not.toHaveBeenCalled();

      type("see @");
      expect(loadAgents).toHaveBeenCalledTimes(1);
      await Promise.resolve();
      await nextTick();

      // Order: child session -> other session -> todo.
      expect(mention.todoMentionItems.value.map((i) => [i.group, i.id])).toEqual([
        ["children", `antigravity:${child.sessionId}`],
        ["sessions", `claude:${sibling.sessionId}`],
        ["todos", ID_A],
      ]);

      // ArrowDown moves smoothly from children -> sessions -> todos -> wraps to children.
      expect(mention.todoMentionIndex.value).toBe(0);
      key("ArrowDown");
      expect(mention.todoMentionIndex.value).toBe(1);
      key("ArrowDown");
      expect(mention.todoMentionIndex.value).toBe(2);
      key("ArrowDown");
      expect(mention.todoMentionIndex.value).toBe(0);

      // Typing narrows without re-calling loadAgents for the same word.
      type("ios");
      expect(loadAgents).toHaveBeenCalledTimes(1);
      expect(mention.todoMentionItems.value.map((i) => i.id)).toEqual([`claude:${sibling.sessionId}`]);

      // Enter inserts pointer-only agent-ref link with trailing space.
      key("Enter");
      expect(field.value).toBe(`see [iOS Track](askhuman://agent/claude:abcd1234) `);
      expect(mention.todoMentionOpen.value).toBe(false);
    });

    it("opens for Agent sessions even when project has zero todos, and drops stale loads on reset", async () => {
      scope.stop();
      todos.value = [];
      let resolveFirst!: (items: AgentMentionItem[]) => void;
      const loadAgents = vi.fn(
        () =>
          new Promise<AgentMentionItem[]>((resolve) => {
            resolveFirst = resolve;
          }),
      );
      scope = effectScope();
      mention = scope.run(() =>
        useTodoMention({
          todos,
          loadAgents,
          available: () => gate.value,
          field: (q) => (q === 0 ? field : null),
        }),
      )!;

      type("@");
      expect(mention.todoMentionOpen.value).toBe(false);
      resolveFirst([makeAgent({ sessionId: "sess-only", title: "Only session" })]);
      await Promise.resolve();
      await nextTick();
      expect(mention.todoMentionOpen.value).toBe(true);
      expect(mention.todoMentionItems.value).toHaveLength(1);

      // Reset clears cached agents and drops any subsequent stale resolution.
      mention.resetTodoMention();
      expect(mention.todoMentionOpen.value).toBe(false);
    });
  });
});
