// The live state of the todos that messages on show refer to (element `todo-ref` of docs/message-elements.json).
// Every message that holds a reference asks to watch its todos; one shared look-up serves them all and is
// repeated when `todos-updated` says the todo files changed. No polling: the event is the only trigger.
import { shallowRef } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { todosRefStates } from "./ipc";
import type { TodoRefStateEntry } from "./types";

/** What was last heard about each watched todo; a todo not in the map has not been looked up yet. */
export const todoRefStates = shallowRef<ReadonlyMap<string, TodoRefStateEntry>>(new Map());

/** The todos being watched, with how many messages watch each. */
const watched = new Map<string, number>();
/** `todos-updated` comes in bursts while a file is rewritten: one look-up serves the burst. */
const BURST_MS = 120;
let unlisten: UnlistenFn | null = null;
let listening: Promise<void> | null = null;
let burst: ReturnType<typeof setTimeout> | undefined;
let lookup = 0;

function same(a: TodoRefStateEntry | undefined, b: TodoRefStateEntry): boolean {
  return !!a && a.state === b.state && a.project === b.project;
}

async function refresh(): Promise<void> {
  const ids = [...watched.keys()];
  if (!ids.length) return;
  const token = ++lookup;
  let entries: TodoRefStateEntry[];
  try {
    entries = await todosRefStates(ids);
  } catch {
    // The look-up failed: the chips keep what they showed.
    return;
  }
  // An answer to an older question says nothing about the todos asked since.
  if (token !== lookup || !Array.isArray(entries)) return;
  let changed = false;
  const next = new Map(todoRefStates.value);
  for (const entry of entries) {
    if (same(next.get(entry.id), entry)) continue;
    next.set(entry.id, entry);
    changed = true;
  }
  if (changed) todoRefStates.value = next;
}

function schedule(delayMs: number): void {
  clearTimeout(burst);
  burst = setTimeout(() => void refresh(), delayMs);
}

function startListening(): void {
  if (listening) return;
  const mine: Promise<void> = listen("todos-updated", () => schedule(BURST_MS)).then((off) => {
    // Nobody watches any more, or a newer listener took over while this one was being set up.
    if (watched.size === 0 || listening !== mine) off();
    else unlisten = off;
  });
  listening = mine;
}

function stopListening(): void {
  clearTimeout(burst);
  unlisten?.();
  unlisten = null;
  listening = null;
}

/** Keep the state of these todos up to date until the returned function is called. */
export function watchTodoRefs(ids: Iterable<string>): () => void {
  const mine = [...new Set(ids)];
  if (!mine.length) return () => {};
  for (const id of mine) watched.set(id, (watched.get(id) ?? 0) + 1);
  startListening();
  schedule(0);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    for (const id of mine) {
      const left = (watched.get(id) ?? 1) - 1;
      if (left > 0) watched.set(id, left);
      else watched.delete(id);
    }
    if (watched.size === 0) stopListening();
  };
}
