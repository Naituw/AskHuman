// Keys typed into a field of the todo panel beside the message (docs/message-elements.json, `todo-ref`) are that
// panel's own. The popup's window-wide handler runs after the field's, so without this an Enter that sends a note
// would also send the answer, and ⌘1–9 would pick an option while a note is being written.
import { primaryModifierPressed } from "../../lib/platform";

const FIELD = ".todo-ref-panel textarea, .todo-ref-panel input";

/**
 * Whether `event` was typed into a field of the todo panel and so must not reach the popup's shortcuts. Esc only
 * leaves the field (a second one closes the panel, like Esc in the reply box). The window-wide ⌘/Ctrl+W (close) and
 * ⌘/Ctrl+F (find) still go through.
 */
export function todoPanelOwnsKey(event: KeyboardEvent): boolean {
  const target = event.target;
  const field = target instanceof Element ? target.closest<HTMLElement>(FIELD) : null;
  if (!field) return false;
  if (event.isComposing || event.keyCode === 229) return true;
  const key = event.key.length === 1 ? event.key.toLowerCase() : event.key;
  if (primaryModifierPressed(event) && !event.altKey && (key === "w" || key === "f")) return false;
  if (key === "Escape" && !event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey) {
    field.blur();
    event.preventDefault();
  }
  return true;
}
