// How the todos window was left: the project that was selected, or the "All todos" aggregate. A window opened
// without a project of its own (the persistent window's sidebar button) comes back to this instead of to the
// project of whoever opened it.

import { readViewMemory, writeViewMemory } from "../../lib/viewMemory";

const STORAGE_KEY = "askhuman.todos.view";

export interface TodosViewMemory {
  /** The "All todos" aggregate was showing. */
  all: boolean;
  /** The selected project; while the aggregate shows, the last project that was. */
  project: string;
}

/** Whatever was stored, read back as a memory; `null` when it is not one. */
export function parseTodosMemory(raw: unknown): TodosViewMemory | null {
  if (!raw || typeof raw !== "object") return null;
  const value = raw as Record<string, unknown>;
  if (typeof value.project !== "string" || typeof value.all !== "boolean") return null;
  return { all: value.all, project: value.project };
}

export function readTodosMemory(): TodosViewMemory | null {
  return parseTodosMemory(readViewMemory(STORAGE_KEY));
}

export function writeTodosMemory(memory: TodosViewMemory): void {
  writeViewMemory(STORAGE_KEY, memory);
}
