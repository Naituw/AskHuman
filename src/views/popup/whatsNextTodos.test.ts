// @vitest-environment node
import { describe, expect, it } from "vitest";
import { createI18n } from "vue-i18n";
import en from "../../i18n/en";
import zh from "../../i18n/zh";
import type { OptionItem, TodoEntry } from "../../lib/types";
import {
  LIVE_TODO_COLLAPSED_COUNT,
  addRowPosition,
  isWhatsNextTerminalOption,
  refreshWhatsNextTodos,
  selectedWhatsNextTodos,
  trailingFixedCount,
} from "./whatsNextTodos";

const suggestion: OptionItem = {
  text: "Add tests",
  recommended: true,
};
const end: OptionItem = { text: "End this turn", recommended: false };

function todo(id: string, text = `task ${id}`): TodoEntry {
  return { id, text, createdAtMs: 1 };
}

describe("refreshWhatsNextTodos", () => {
  it("folds to the first five todos by default and lists every todo when expanded", () => {
    const latest = Array.from({ length: 12 }, (_, index) => todo(`${index}`));
    const collapsed = refreshWhatsNextTodos(
      [suggestion, end],
      [suggestion, end],
      latest,
      [],
      "Run todo: ",
      (count) => `【${count} attachments】`,
    );

    expect(collapsed.options).toHaveLength(LIVE_TODO_COLLAPSED_COUNT + 2);
    expect(collapsed.options[0]).toEqual(suggestion);
    expect(collapsed.options[collapsed.options.length - 1]).toEqual(end);
    expect(collapsed.options[1]).toMatchObject({
      text: "Run todo: task 0",
      todoId: "0",
    });

    const expanded = refreshWhatsNextTodos(
      collapsed.options,
      [suggestion, end],
      latest,
      [],
      "Run todo: ",
      (count) => `【${count} attachments】`,
      "whatsNext",
      true,
    );
    expect(expanded.options).toHaveLength(14);
    expect(expanded.options.filter((option) => option.todoId)).toHaveLength(12);
    expect(expanded.options[12]).toMatchObject({
      text: "Run todo: task 11",
      todoId: "11",
    });
  });

  it("keeps a picked or completing todo beyond the collapsed slice visible when folded", () => {
    const latest = Array.from({ length: 8 }, (_, index) => todo(`${index}`));
    const picked: OptionItem = {
      text: "Run todo: task 6",
      recommended: false,
      todoId: "6",
      todoText: "task 6",
    };
    const refreshed = refreshWhatsNextTodos(
      [suggestion, picked, end],
      [suggestion, end],
      latest,
      [picked.text],
      "Run todo: ",
      (count) => `【${count} attachments】`,
      "whatsNext",
      false,
      new Set(["7"]),
    );
    expect(refreshed.options.filter((option) => option.todoId).map((option) => option.todoId)).toEqual([
      "0",
      "1",
      "2",
      "3",
      "4",
      "6",
      "7",
    ]);
    expect(refreshed.selectedOptions).toEqual(["Run todo: task 6"]);
  });

  it.each([
    ["en", 1, "【1 attachment】"],
    ["en", 2, "【2 attachments】"],
    ["zh", 1, "【1 个附件】"],
    ["zh", 2, "【2 个附件】"],
  ] as const)("uses the localized bracket badge in %s for %i attachments", (locale, count, badge) => {
    const { global: { t } } = createI18n({ legacy: false, locale, messages: { en, zh } });
    const entry = todo("todo-1", "review brief");
    entry.attachments = Array.from({ length: count }, (_, i) => ({
      id: `attachment-${i}`,
      name: `brief-${i}.md`,
      size: 1,
      isImage: false,
      sourcePath: `/tmp/brief-${i}.md`,
      path: `/tmp/brief-${i}.md`,
      storage: "reference",
      available: true,
    }));
    const refreshed = refreshWhatsNextTodos(
      [end],
      [end],
      [entry],
      [],
      "Run todo: ",
      (n) => t("common.attachmentBadge", { n }),
    );
    expect(refreshed.options[0]).toMatchObject({
      text: `Run todo: review brief ${badge}`,
      todoText: "review brief",
    });
    expect(refreshed.options[0].text).not.toContain("📎");
  });

  it.each([
    ["en", 7, "Show all 7 todos", "Show less"],
    ["zh", 7, "显示全部 7 条待办", "收起"],
  ] as const)("labels the fold toggle in %s", (locale, n, showAll, showLess) => {
    const { global: { t } } = createI18n({ legacy: false, locale, messages: { en, zh } });
    expect(t("popup.todos.showAll", { n })).toBe(showAll);
    expect(t("popup.todos.showLess")).toBe(showLess);
  });

  it("freezes a selected TODO snapshot across edits and clears removed selections", () => {
    const oldTodo: OptionItem = {
      text: "Run todo: old text",
      recommended: false,
      todoId: "todo-1",
    };
    const kept = refreshWhatsNextTodos(
      [suggestion, oldTodo, end],
      [suggestion, end],
      [todo("todo-1", "new text")],
      [oldTodo.text],
      "Run todo: ",
      (count) => `【${count} attachments】`,
    );
    expect(kept.selectedOptions).toEqual(["Run todo: old text"]);

    const removed = refreshWhatsNextTodos(
      kept.options,
      [suggestion, end],
      [],
      kept.selectedOptions,
      "Run todo: ",
      (count) => `【${count} attachments】`,
    );
    expect(removed.selectedOptions).toEqual([]);
  });

  it("preserves a static suggestion selection", () => {
    const refreshed = refreshWhatsNextTodos(
      [suggestion, end],
      [suggestion, end],
      [todo("todo-1")],
      [suggestion.text],
      "Run todo: ",
      (count) => `【${count} attachments】`,
    );
    expect(refreshed.selectedOptions).toEqual([suggestion.text]);
  });

  it("still lists project todos even when nine suggestions are present", () => {
    const suggestions = Array.from({ length: 9 }, (_, index) => ({
      text: `suggestion ${index}`,
      recommended: false,
    }));
    const refreshed = refreshWhatsNextTodos(
      [...suggestions, end],
      [...suggestions, end],
      [todo("todo-1")],
      [],
      "Run todo: ",
      (count) => `【${count} attachments】`,
    );
    expect(refreshed.options).toHaveLength(11);
    expect(refreshed.options[9]).toMatchObject({ todoId: "todo-1", todoText: "task todo-1" });
    expect(refreshed.options[10]).toEqual(end);
  });
});

describe("a Stop confirmation's live queue", () => {
  const keepGoing: OptionItem = { text: "Continue conversation", recommended: true };
  const stopEnd: OptionItem = { text: "End conversation", recommended: false };
  const badge = (count: number) => `【${count} attachments】`;

  it("lists the todos first and keeps its two fixed options last", () => {
    const refreshed = refreshWhatsNextTodos(
      [keepGoing, stopEnd],
      [keepGoing, stopEnd],
      [todo("a"), todo("b")],
      [],
      "Run todo: ",
      badge,
      "stop",
    );
    expect(refreshed.options.map((option) => option.text)).toEqual([
      "Run todo: task a",
      "Run todo: task b",
      keepGoing.text,
      stopEnd.text,
    ]);
    expect(refreshed.options[0]).toMatchObject({ todoId: "a", todoText: "task a" });
  });

  it("folds at five by default and lists every todo when expanded", () => {
    const latest = Array.from({ length: 13 }, (_, index) => todo(`${index}`));
    const collapsed = refreshWhatsNextTodos(
      [keepGoing, stopEnd],
      [keepGoing, stopEnd],
      latest,
      [],
      "Run todo: ",
      badge,
      "stop",
    );
    expect(collapsed.options).toHaveLength(LIVE_TODO_COLLAPSED_COUNT + 2);
    expect(collapsed.options.filter((option) => option.todoId)).toHaveLength(LIVE_TODO_COLLAPSED_COUNT);

    const expanded = refreshWhatsNextTodos(
      collapsed.options,
      [keepGoing, stopEnd],
      latest,
      [],
      "Run todo: ",
      badge,
      "stop",
      true,
    );
    expect(expanded.options).toHaveLength(15);
    expect(expanded.options.filter((option) => option.todoId)).toHaveLength(13);
  });

  it("keeps the selection of a todo and of a fixed option, and drops a todo that is gone", () => {
    const picked: OptionItem = { text: "Run todo: old", recommended: false, todoId: "a", todoText: "old" };
    const kept = refreshWhatsNextTodos(
      [picked, keepGoing, stopEnd],
      [keepGoing, stopEnd],
      [todo("a", "new"), todo("b")],
      [picked.text],
      "Run todo: ",
      badge,
      "stop",
    );
    expect(kept.selectedOptions).toEqual(["Run todo: old"]);
    const gone = refreshWhatsNextTodos(
      kept.options,
      [keepGoing, stopEnd],
      [todo("b")],
      kept.selectedOptions,
      "Run todo: ",
      badge,
      "stop",
    );
    expect(gone.selectedOptions).toEqual([]);
    const fixed = refreshWhatsNextTodos(
      [keepGoing, stopEnd],
      [keepGoing, stopEnd],
      [todo("b")],
      [stopEnd.text],
      "Run todo: ",
      badge,
      "stop",
    );
    expect(fixed.selectedOptions).toEqual([stopEnd.text]);
  });

  it("is an empty list of todos when the project has none", () => {
    const refreshed = refreshWhatsNextTodos(
      [{ text: "Run todo: stale", recommended: false, todoId: "x" }, keepGoing, stopEnd],
      [keepGoing, stopEnd],
      [],
      [],
      "Run todo: ",
      badge,
      "stop",
    );
    expect(refreshed.options).toEqual([keepGoing, stopEnd]);
  });
});

describe("addRowPosition", () => {
  const todoOption = (id: string): OptionItem => ({ text: `Run todo: ${id}`, recommended: false, todoId: id });

  it("sits before the end option in What's next, with or without todos", () => {
    expect(addRowPosition([suggestion, todoOption("a"), todoOption("b"), end])).toBe(3);
    expect(addRowPosition([suggestion, end])).toBe(1);
    expect(addRowPosition([end])).toBe(0);
    expect(addRowPosition([])).toBe(0);
  });

  it("keeps both Approve & Hand Off and End this turn pinned after todos", () => {
    const handoff: OptionItem = { text: "Approve & Hand Off", recommended: false, handoff: true };
    const refreshed = refreshWhatsNextTodos(
      [suggestion, handoff, end],
      [suggestion, handoff, end],
      [todo("a"), todo("b")],
      [handoff.text],
      "Run todo: ",
      (count) => `【${count} attachments】`,
    );
    expect(refreshed.options.map((option) => option.text)).toEqual([
      "Add tests",
      "Run todo: task a",
      "Run todo: task b",
      "Approve & Hand Off",
      "End this turn",
    ]);
    expect(refreshed.selectedOptions).toEqual(["Approve & Hand Off"]);
    expect(trailingFixedCount(refreshed.options)).toBe(2);
    expect(addRowPosition(refreshed.options)).toBe(3);
    expect(isWhatsNextTerminalOption(refreshed.options, "Approve & Hand Off")).toBe(true);
    expect(isWhatsNextTerminalOption(refreshed.options, "End this turn")).toBe(true);
    expect(isWhatsNextTerminalOption(refreshed.options, "Add tests")).toBe(false);
    expect(isWhatsNextTerminalOption(refreshed.options, "Run todo: a")).toBe(false);
  });

  it("sits after the last todo and before the fixed options on a Stop card", () => {
    const keepGoing: OptionItem = { text: "Continue conversation", recommended: true };
    const stopEnd: OptionItem = { text: "End conversation", recommended: false };
    expect(addRowPosition([todoOption("a"), todoOption("b"), keepGoing, stopEnd], "stop")).toBe(2);
    expect(addRowPosition([keepGoing, stopEnd], "stop")).toBe(0);
  });
});

describe("selectedWhatsNextTodos", () => {
  it("returns the frozen label and stable id without copying attachments", () => {
    const option: OptionItem = {
      text: "Run todo: old text 【1 attachment】",
      recommended: false,
      todoId: "todo-1",
      todoText: "old text",
      todoAttachments: [
        {
          id: "attachment-1",
          name: "brief.md",
          path: "/tmp/brief.md",
          sourcePath: "/source/brief.md",
          storage: "managed",
        },
      ],
    };
    expect(
      selectedWhatsNextTodos(
        [option, end],
        [option.text],
        [todo("todo-1", "new text")],
        "Run todo: ",
      ),
    ).toEqual([{
      id: "todo-1",
      text: "old text",
      optionText: option.text,
    }]);
  });
});
