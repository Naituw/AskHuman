import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TodoRefStateEntry } from "./types";

const listeners: Array<{ handler: () => void; off: ReturnType<typeof vi.fn> }> = [];
const lookups: string[][] = [];
let answer: (ids: string[]) => TodoRefStateEntry[] = () => [];

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (_event: string, handler: () => void) => {
    const off = vi.fn();
    listeners.push({ handler, off });
    return off;
  }),
}));
vi.mock("./ipc", () => ({
  todosRefStates: vi.fn(async (ids: string[]) => {
    lookups.push([...ids]);
    return answer(ids);
  }),
}));

const entry = (id: string, state: TodoRefStateEntry["state"]): TodoRefStateEntry => ({ id, state, project: "/p" });

async function load() {
  vi.resetModules();
  return import("./todoRefStates");
}

describe("todoRefStates", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    listeners.length = 0;
    lookups.length = 0;
    answer = (ids) => ids.map((id) => entry(id, "pending"));
  });
  afterEach(() => vi.useRealTimers());

  it("looks the watched todos up once for every message that asks at the same moment", async () => {
    const { watchTodoRefs, todoRefStates } = await load();
    watchTodoRefs(["a", "b"]);
    watchTodoRefs(["b", "c"]);
    await vi.advanceTimersByTimeAsync(0);
    expect(lookups).toEqual([["a", "b", "c"]]);
    expect(todoRefStates.value.get("b")?.state).toBe("pending");
    expect(listeners).toHaveLength(1);
  });

  it("looks again when the todo files changed, once for a burst of events", async () => {
    const { watchTodoRefs, todoRefStates } = await load();
    watchTodoRefs(["a"]);
    await vi.advanceTimersByTimeAsync(0);
    answer = () => [entry("a", "claimed")];
    for (let i = 0; i < 5; i++) listeners[0].handler();
    await vi.advanceTimersByTimeAsync(200);
    expect(lookups).toHaveLength(2);
    expect(todoRefStates.value.get("a")?.state).toBe("claimed");
  });

  it("does not replace the map when nothing it holds changed", async () => {
    const { watchTodoRefs, todoRefStates } = await load();
    watchTodoRefs(["a"]);
    await vi.advanceTimersByTimeAsync(0);
    const first = todoRefStates.value;
    listeners[0].handler();
    await vi.advanceTimersByTimeAsync(200);
    expect(todoRefStates.value).toBe(first);
  });

  it("stops listening when the last message lets go, and not before", async () => {
    const { watchTodoRefs } = await load();
    const first = watchTodoRefs(["a"]);
    const second = watchTodoRefs(["a"]);
    await vi.advanceTimersByTimeAsync(0);
    first();
    first();
    expect(listeners[0].off).not.toHaveBeenCalled();
    second();
    expect(listeners[0].off).toHaveBeenCalledTimes(1);
  });

  it("keeps what it knew when a look-up fails, and ignores a message with no reference", async () => {
    const { watchTodoRefs, todoRefStates } = await load();
    watchTodoRefs([]);
    await vi.advanceTimersByTimeAsync(0);
    expect(lookups).toEqual([]);
    expect(listeners).toHaveLength(0);

    watchTodoRefs(["a"]);
    await vi.advanceTimersByTimeAsync(0);
    answer = () => {
      throw new Error("backend gone");
    };
    listeners[0].handler();
    await vi.advanceTimersByTimeAsync(200);
    expect(todoRefStates.value.get("a")?.state).toBe("pending");
  });
});
