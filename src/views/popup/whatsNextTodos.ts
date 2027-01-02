import type { OptionItem, TodoEntry } from "../../lib/types";

/** Number of todos a live queue lists before "Show all" (matches iOS `RequestTodoPicker.collapsedCount`). */
export const LIVE_TODO_COLLAPSED_COUNT = 5;

/**
 * How the options of a live todo queue are laid out (docs/specs/todo-list-actions.md D9–D10).
 * What's next: the suggestions, the todos, then the final end option. Stop confirmation: the todos, then its two
 * fixed options ("continue" and "end").
 */
export type LiveTodoLayout = "whatsNext" | "stop";

export interface RefreshedWhatsNextTodos {
  options: OptionItem[];
  selectedOptions: string[];
}

/**
 * Number of fixed trailing choices at the end of a live todo queue.
 * What's next keeps 1 ("End this turn"), or 2 ("Approve & Hand Off" + "End this turn").
 */
export function trailingFixedCount(
  options: OptionItem[],
  layout: LiveTodoLayout = "whatsNext",
): number {
  if (layout === "stop") return options.filter((option) => !option.todoId).length;
  if (options.length >= 2 && options[options.length - 2]?.handoff) return 2;
  return options.length >= 1 ? 1 : 0;
}

/**
 * True when `text` matches a terminal choice on a `whatsNext` question ("End this turn" or
 * "Approve & Hand Off"), which is mutually exclusive with tasks and with the other terminal choice.
 */
export function isWhatsNextTerminalOption(options: OptionItem[], text: string): boolean {
  if (options.length === 0) return false;
  if (text === options[options.length - 1]?.text) return true;
  return options.some((option) => option.handoff && option.text === text);
}

/**
 * Rebuild the local TODO slice of a live todo queue while keeping the question's own options (`staticOptions`:
 * the options without a todo, as the Mac made them). Serves What's next and, with `layout: "stop"`, Stop confirmations.
 * When `showsAll` is false, lists the first `LIVE_TODO_COLLAPSED_COUNT` todos plus any selected or kept-visible ones.
 */
export function refreshWhatsNextTodos(
  currentOptions: OptionItem[],
  staticOptions: OptionItem[],
  latestTodos: TodoEntry[],
  selectedOptions: string[],
  todoPrefix: string,
  attachmentBadge: (count: number) => string,
  layout: LiveTodoLayout = "whatsNext",
  showsAll = false,
  keepVisibleIds?: ReadonlySet<string>,
): RefreshedWhatsNextTodos {
  const trailingCount = trailingFixedCount(staticOptions, layout);
  if (trailingCount === 0) {
    return { options: currentOptions, selectedOptions };
  }

  let leading: OptionItem[];
  let trailing: OptionItem[];
  if (layout === "stop") {
    leading = [];
    trailing = staticOptions;
  } else {
    leading = staticOptions.slice(0, staticOptions.length - trailingCount);
    trailing = staticOptions.slice(staticOptions.length - trailingCount);
  }

  const selectedTodoIds = new Set(
    currentOptions
      .filter((option) => option.todoId && selectedOptions.includes(option.text))
      .map((option) => option.todoId as string),
  );
  const selectedStaticTexts = new Set(
    currentOptions
      .filter((option) => !option.todoId && selectedOptions.includes(option.text))
      .map((option) => option.text),
  );

  const visibleTodos = showsAll
    ? latestTodos
    : latestTodos.filter(
        (todo, index) =>
          index < LIVE_TODO_COLLAPSED_COUNT ||
          selectedTodoIds.has(todo.id) ||
          !!keepVisibleIds?.has(todo.id),
      );
  const todoOptions: OptionItem[] = visibleTodos.map((todo) => {
    const frozen = currentOptions.find(
      (option) => option.todoId === todo.id && selectedOptions.includes(option.text),
    );
    if (frozen) return frozen;
    return {
      text: `${todoPrefix}${todo.text}${
        todo.attachments?.length
          ? ` ${attachmentBadge(todo.attachments.length)}`
          : ""
      }`,
      recommended: false,
      todoId: todo.id,
      todoText: todo.text,
      todoAttachments: (todo.attachments ?? []).map((attachment) => ({
        id: attachment.id,
        name: attachment.name,
        path: attachment.path,
        sourcePath: attachment.sourcePath,
        storage: attachment.storage,
      })),
    };
  });
  const options = [...leading, ...todoOptions, ...trailing];

  const reconciledSelection = options
    .filter((option) =>
      option.todoId
        ? selectedTodoIds.has(option.todoId)
        : selectedStaticTexts.has(option.text),
    )
    .map((option) => option.text);

  return {
    options,
    selectedOptions: reconciledSelection,
  };
}

/**
 * Where the add row sits among the options of a live todo queue: right after the last todo, before the options that
 * follow the queue (What's next: the end option; Stop: "continue" and "end"). It is also the index to draw the row
 * before when the queue is empty, so a project without todos still has its add row.
 */
export function addRowPosition(options: OptionItem[], layout: LiveTodoLayout = "whatsNext"): number {
  if (layout === "stop") return options.filter((option) => option.todoId).length;
  return Math.max(0, options.length - trailingFixedCount(options, layout));
}

export interface SelectedWhatsNextTodo {
  id: string;
  text: string;
  optionText: string;
}

/** Resolve a locally refreshed TODO selection without relying on the daemon's request snapshot. */
export function selectedWhatsNextTodos(
  options: OptionItem[],
  selectedOptions: string[],
  latestTodos: TodoEntry[],
  todoPrefix: string,
): SelectedWhatsNextTodo[] {
  return options
    .filter((candidate) => candidate.todoId && selectedOptions.includes(candidate.text))
    .map((option) => {
      const latest = latestTodos.find((todo) => todo.id === option.todoId);
      const fallbackText = option.text.startsWith(todoPrefix)
        ? option.text.slice(todoPrefix.length)
        : option.text;
      return {
        id: option.todoId!,
        text: option.todoText ?? latest?.text ?? fallbackText,
        optionText: option.text,
      };
    });
}
