// The `@` that offers the project's todos while a reply is typed (docs/specs/todo-collaboration.md D9, element
// `todo-ref` of docs/message-elements.json): which word the caret is at the end of, which todos it offers, and what
// takes its place. Pure, so the rules can be tried apart from the field that uses them.
import type { TodoEntry } from "../../lib/types";

/** The longest word after `@` that still counts as a search: beyond it the person is writing something else. */
export const MENTION_QUERY_MAX = 40;
/** How many todos the menu lists at once; the rest are reached by typing more of the todo. */
export const MENTION_ROWS_MAX = 50;

/** The word being typed: where its `@` is, and what follows it. */
export interface MentionToken {
  /** Index of the `@` in the text. */
  start: number;
  /** What was typed after the `@`. */
  query: string;
}

// An `@` opens a mention at the start of a line, after white space, or after punctuation or CJK text. It does not
// open one inside an address (`me@host`, `a@b@c`): a letter, a digit or one of `._%+@-` before it makes it part of
// that word. Brackets and parentheses cannot be in the word, so the inside of a link that is already written never
// counts.
const MENTION_BEFORE_CARET = /(^|[^A-Za-z0-9._%+@-])@([^\s@\[\]()]*)$/u;

/** The mention the caret is at the end of (the field holds `text`, the caret is before index `caret`), or null. */
export function mentionTokenBefore(text: string, caret: number): MentionToken | null {
  const before = text.slice(0, Math.max(0, Math.min(caret, text.length)));
  // A mention never spans lines, so only the line the caret is on has to be looked at.
  const lineStart = before.lastIndexOf("\n") + 1;
  const found = MENTION_BEFORE_CARET.exec(before.slice(lineStart));
  if (!found) return null;
  const query = found[2];
  if ([...query].length > MENTION_QUERY_MAX) return null;
  return { start: lineStart + found.index + found[1].length, query };
}

/** The todos whose words contain what was typed, in the order of the queue. Nothing typed offers them all. */
export function mentionMatches(todos: readonly TodoEntry[], query: string): TodoEntry[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return [...todos];
  return todos.filter((todo) => todo.text.toLowerCase().includes(needle));
}

/** The first line of a todo's words: what a row of the menu shows. */
export function mentionRowText(todo: TodoEntry): string {
  const line = todo.text.split(/\r?\n/).find((candidate) => candidate.trim() !== "");
  return (line ?? todo.text).trim();
}

/** A replacement in the field: `[start, end)` becomes `insert`. */
export interface MentionEdit {
  start: number;
  end: number;
  insert: string;
}

/**
 * What replaces the `@word` before the caret when a todo is picked: the link to the todo. A space follows it so the
 * person can carry on typing, unless one is already there.
 */
export function mentionEdit(text: string, token: MentionToken, caret: number, link: string): MentionEdit {
  const after = text.slice(caret);
  const spaced = after === "" || !/^\s/u.test(after);
  return { start: token.start, end: caret, insert: spaced ? `${link} ` : link };
}
