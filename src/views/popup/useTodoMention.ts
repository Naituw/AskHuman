// Offers the project's todos while a reply is typed after an `@` (docs/specs/todo-collaboration.md D9, element
// `todo-ref` of docs/message-elements.json): the state of the menu, the keys it owns while it is open, and the
// write of the link into the reply. What counts as an `@word` and which todos it offers is todoMention.ts; the menu
// itself is TodoMentionMenu.vue.
//
// Picking a todo writes the same link an Agent pastes into a message, `[label](askhuman://todo/<id>)`: a pointer
// only, with no words of the todo and no files, and it changes nothing about the todo. The Agent reads it with
// `todo get`.
//
// The menu is KEYBOARD-MODAL like the quick-reply menu: while it is open `handleTodoMentionKeydown` takes the keys
// that choose a row (↑ ↓ Enter Tab Esc) before any other shortcut of the popup, so an Enter meant for the menu can
// never send the answer.
import { computed, ref, watch, type Ref } from "vue";
import { todoLink } from "../../lib/todoRefs";
import type { TodoEntry } from "../../lib/types";
import { MENTION_ROWS_MAX, mentionEdit, mentionMatches, mentionTokenBefore } from "./todoMention";

export interface TodoMentionDeps {
  /** The todos of the request's project, in the order of the queue. */
  todos: Ref<readonly TodoEntry[]>;
  /** The popup can take what is typed: no dialog or other menu is over it, and the reply is not switched off. */
  available: () => boolean;
  /** The reply field of question `q`, once it is on screen. */
  field: (q: number) => HTMLTextAreaElement | null;
}

/** Replaces `[start, end)` of the field with `text` and leaves the caret after it. */
function replaceRange(field: HTMLTextAreaElement, start: number, end: number, text: string): void {
  field.focus({ preventScroll: true });
  field.setSelectionRange(start, end);
  // Typing the text in keeps the field's own undo history (⌘Z gives the `@word` back) and sends the input event
  // itself. Where the browser cannot, the value is set directly and the event is sent here.
  let typed = false;
  try {
    typed = typeof document.execCommand === "function" && document.execCommand("insertText", false, text);
  } catch {
    typed = false;
  }
  if (typed) return;
  const next = field.value.slice(0, start) + text + field.value.slice(end);
  // The native setter, so that the framework's own bookkeeping of the value sees the change.
  const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
  if (setter) setter.call(field, next);
  else field.value = next;
  field.setSelectionRange(start + text.length, start + text.length);
  field.dispatchEvent(new Event("input", { bubbles: true }));
}

let nextListId = 0;

export function useTodoMention(deps: TodoMentionDeps) {
  /** The word the menu is open on: its question, the index of its `@`, and what was typed after it. */
  const token = ref<{ q: number; start: number; query: string } | null>(null);
  const index = ref(0);
  /** Esc closes the menu for the word it was on: typing on in that word does not bring it back. */
  let dismissed: { q: number; start: number } | null = null;
  const listId = `todo-mention-${++nextListId}`;

  const matches = computed(() => (token.value ? mentionMatches(deps.todos.value, token.value.query) : []));
  const items = computed(() => matches.value.slice(0, MENTION_ROWS_MAX));
  /** Todos that match but are not listed; typing more of the word brings them within reach. */
  const hidden = computed(() => matches.value.length - items.value.length);
  /** Shown only when there is something to pick: a word nothing matches leaves the keys to the popup. */
  const open = computed(() => token.value !== null && items.value.length > 0 && deps.available());
  const active = computed(() => Math.min(Math.max(index.value, 0), Math.max(items.value.length - 1, 0)));
  const field = computed(() => (token.value ? deps.field(token.value.q) : null));

  /** Closes the menu; with `q`, only when it is the one of that question. */
  function close(q?: number): void {
    if (q !== undefined && token.value?.q !== q) return;
    token.value = null;
  }

  function dismiss(): void {
    if (token.value) dismissed = { q: token.value.q, start: token.value.start };
    token.value = null;
  }

  /**
   * Looks at the word the caret of question `q`'s field is at the end of. `typed` is true when the text just changed
   * (the only thing that opens the menu); a caret that merely moved keeps the menu on the word it was on or closes it.
   * The caller leaves input-method composition alone and calls this when it ends.
   */
  function refresh(q: number, typed: boolean): void {
    const el = deps.field(q);
    if (!el || !deps.available() || document.activeElement !== el || el.selectionStart !== el.selectionEnd) {
      close();
      return;
    }
    const found = mentionTokenBefore(el.value, el.selectionStart ?? el.value.length);
    if (!found) {
      dismissed = null;
      close();
      return;
    }
    const current = token.value;
    const same = current !== null && current.q === q && current.start === found.start;
    if (!same && !typed) {
      close();
      return;
    }
    // Esc holds only while the person stays on the word it closed the menu for.
    if (dismissed && dismissed.q === q && dismissed.start === found.start) {
      close();
      return;
    }
    dismissed = null;
    if (!same || current?.query !== found.query) index.value = 0;
    token.value = { q, start: found.start, query: found.query };
  }

  // A dialog or another menu coming up takes the popup's keys: the word is let go of, not kept for later.
  watch(
    () => deps.available(),
    (ready) => {
      if (!ready) close();
    },
  );

  function move(delta: number): void {
    const count = items.value.length;
    if (count > 0) index.value = (active.value + delta + count) % count;
  }

  /** Writes the link to `item` (the highlighted row by default) in place of the word. Returns whether it did. */
  function choose(item?: TodoEntry): boolean {
    const word = token.value;
    const picked = item ?? items.value[active.value];
    const el = word ? deps.field(word.q) : null;
    if (!word || !picked || !el) {
      close();
      return false;
    }
    // The word is read again from the field: the text may have changed since the menu last looked.
    const caret = el.selectionStart ?? el.value.length;
    const live = mentionTokenBefore(el.value, caret);
    if (!live || live.start !== word.start) {
      close();
      return false;
    }
    const edit = mentionEdit(el.value, live, caret, todoLink(picked.text, picked.id));
    // Closed first: the input event of the write must find no word to look at.
    close();
    dismissed = null;
    replaceRange(el, edit.start, edit.end, edit.insert);
    return true;
  }

  /** Forget the word (the core is initialised once per request). */
  function reset(): void {
    token.value = null;
    dismissed = null;
    index.value = 0;
  }

  /**
   * Returns true when the event was consumed (the caller must stop handling it). Call it before any other popup
   * shortcut.
   */
  function handleKeydown(event: KeyboardEvent): boolean {
    if (!open.value) return false;
    // The keys of the input method (choosing a candidate, committing) are its own.
    if (event.isComposing || event.keyCode === 229) return false;
    // Only keys typed in the field the menu is open on are the menu's.
    if (token.value && event.target !== deps.field(token.value.q)) return false;
    // A modified key is the popup's: ⌘/Ctrl+Enter sends, Shift+Enter breaks the line, ⌘1–9 picks an option.
    if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return false;
    switch (event.key) {
      case "ArrowDown":
      case "ArrowUp":
        event.preventDefault();
        move(event.key === "ArrowDown" ? 1 : -1);
        return true;
      case "Enter":
      case "Tab":
        event.preventDefault();
        choose();
        return true;
      case "Escape":
        event.preventDefault();
        dismiss();
        return true;
      default:
        return false;
    }
  }

  return {
    todoMentionListId: listId,
    todoMentionOpen: open,
    /** The question whose field the menu is open on; -1 when none. */
    todoMentionQ: computed(() => token.value?.q ?? -1),
    todoMentionItems: items,
    todoMentionHidden: hidden,
    todoMentionIndex: active,
    todoMentionField: field,
    setTodoMentionIndex: (i: number) => {
      index.value = i;
    },
    chooseTodoMention: choose,
    closeTodoMention: close,
    refreshTodoMention: refresh,
    resetTodoMention: reset,
    handleTodoMentionKeydown: handleKeydown,
  };
}
