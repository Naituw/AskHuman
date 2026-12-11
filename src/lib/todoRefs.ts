// References to a todo inside message text: `[label](askhuman://todo/<id>)` (element `todo-ref` of
// docs/message-elements.json). The Rust twin is src-tauri/src/todo_refs.rs; both pass the cases of
// ios/Fixtures/wire-v1/todo_refs.json.

export const TODO_REF_PREFIX = "askhuman://todo/";
/** Characters of a todo id (a UUID today, but a sync from a newer build may hand out another shape). */
const MAX_ID_CHARS = 64;
/** Characters of the label the tool writes for a todo. */
export const TODO_LABEL_CHARS = 30;

/** The ASCII letters of `text` in lower case: the scheme and host match without regard to case, and nothing else does. */
function asciiLower(text: string): string {
  return text.replace(/[A-Z]/g, (c) => String.fromCharCode(c.charCodeAt(0) + 32));
}

export function isTodoId(id: string): boolean {
  return id.length > 0 && id.length <= MAX_ID_CHARS && /^[A-Za-z0-9_-]+$/.test(id);
}

/** The link target that names the todo `id`. */
export function todoHref(id: string): string {
  return `${TODO_REF_PREFIX}${id}`;
}

/** The id a link target names, or null when the target is not a reference to a todo. */
export function todoIdOfHref(target: string): string | null {
  const value = target.trim();
  if (value.length < TODO_REF_PREFIX.length) return null;
  if (asciiLower(value.slice(0, TODO_REF_PREFIX.length)) !== TODO_REF_PREFIX) return null;
  const id = value.slice(TODO_REF_PREFIX.length);
  return isTodoId(id) ? id : null;
}

/** What Rust's `char::is_whitespace` calls white space (Unicode White_Space), which is not what `\s` does. */
function isWhitespace(point: number): boolean {
  return (
    (point >= 0x09 && point <= 0x0d) ||
    point === 0x20 ||
    point === 0x85 ||
    point === 0xa0 ||
    point === 0x1680 ||
    (point >= 0x2000 && point <= 0x200a) ||
    point === 0x2028 ||
    point === 0x2029 ||
    point === 0x202f ||
    point === 0x205f ||
    point === 0x3000
  );
}

/**
 * What a label shows in place of a character that could change how the link parses: a bracket would end the
 * label early, a backslash could escape the bracket that closes it, and a lone backtick could pair with one
 * further on in the message and swallow the target.
 */
const LABEL_SUBSTITUTES: ReadonlyMap<string, string> = new Map([
  ["[", "("],
  ["]", ")"],
  ["\\", "/"],
  ["`", "'"],
]);

/** The label the tool writes for a todo: its text on one line, cut after {@link TODO_LABEL_CHARS} characters. */
export function todoLabelFor(text: string): string {
  let label = "";
  let chars = 0;
  let pendingSpace = false;
  for (const c of text) {
    if (isWhitespace(c.codePointAt(0)!)) {
      pendingSpace = label.length > 0;
      continue;
    }
    if (chars + (pendingSpace ? 1 : 0) + 1 > TODO_LABEL_CHARS) return `${label}…`;
    if (pendingSpace) {
      label += " ";
      chars += 1;
      pendingSpace = false;
    }
    label += LABEL_SUBSTITUTES.get(c) ?? c;
    chars += 1;
  }
  return label === "" ? "todo" : label;
}

/** The reference of the todo `id` whose text is `text`: `[label](askhuman://todo/<id>)`. */
export function todoLink(text: string, id: string): string {
  return `[${todoLabelFor(text)}](${todoHref(id)})`;
}
