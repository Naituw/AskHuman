import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { SessionMark, StoredSessionMark } from "./sessionMarks";

const listeners: Array<{ handler: () => void; off: ReturnType<typeof vi.fn> }> = [];
let loads = 0;
let stored: Record<string, StoredSessionMark> = {};
const edits: Array<[string, string, SessionMark | null]> = [];
let editAnswer: (mark: SessionMark | null) => { mark: SessionMark | null } = (mark) => ({ mark });

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (_event: string, handler: () => void) => {
    const off = vi.fn();
    listeners.push({ handler, off });
    return off;
  }),
}));
vi.mock("./ipc", () => ({
  sessionMarksLoad: vi.fn(async () => {
    loads += 1;
    return structuredClone(stored);
  }),
  sessionEditMark: vi.fn(async (agent: string, sessionId: string, mark: SessionMark | null) => {
    edits.push([agent, sessionId, mark]);
    return editAnswer(mark);
  }),
}));

const mark = (glyph: string, color: SessionMark["color"], label = "", updatedAtMs = 1): StoredSessionMark => ({ glyph, color, label, updatedAtMs });

async function load() {
  vi.resetModules();
  return import("./sessionMarkStore");
}

describe("sessionMarkStore", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    listeners.length = 0;
    edits.length = 0;
    loads = 0;
    stored = { "claude:s1": mark("F", "blue", "前端") };
    editAnswer = (answer) => ({ mark: answer });
  });
  afterEach(() => vi.useRealTimers());

  it("reads the marks once for every window part that starts following them at the same moment", async () => {
    const { watchSessionMarks, markOf } = await load();
    watchSessionMarks();
    watchSessionMarks();
    await vi.advanceTimersByTimeAsync(0);
    expect(loads).toBe(1);
    expect(listeners).toHaveLength(1);
    expect(markOf("claude", "s1")).toEqual({ glyph: "F", color: "blue", label: "前端" });
  });

  it("knows no mark for a blank or an unknown session", async () => {
    const { watchSessionMarks, markOf } = await load();
    watchSessionMarks();
    await vi.advanceTimersByTimeAsync(0);
    expect(markOf("claude", "  ")).toBeNull();
    expect(markOf(null, "s1")).toBeNull();
    expect(markOf("claude", "nobody")).toBeNull();
    expect(markOf("codex", "s1")).toBeNull();
    // The key is trimmed the way the daemon trims it.
    expect(markOf("claude", " s1 ")?.glyph).toBe("F");
  });

  it("reads again when the file changed, once for a burst of events", async () => {
    const { watchSessionMarks, markOf } = await load();
    watchSessionMarks();
    await vi.advanceTimersByTimeAsync(0);
    stored = { "claude:s1": mark("G", "green") };
    for (let i = 0; i < 5; i++) listeners[0].handler();
    await vi.advanceTimersByTimeAsync(200);
    expect(loads).toBe(2);
    expect(markOf("claude", "s1")?.glyph).toBe("G");
  });

  it("stops listening when the last window part is gone, and listens again for the next", async () => {
    const { watchSessionMarks } = await load();
    const first = watchSessionMarks();
    const second = watchSessionMarks();
    await vi.advanceTimersByTimeAsync(0);
    first();
    first();
    expect(listeners[0].off).not.toHaveBeenCalled();
    second();
    expect(listeners[0].off).toHaveBeenCalledTimes(1);
    watchSessionMarks();
    await vi.advanceTimersByTimeAsync(0);
    expect(listeners).toHaveLength(2);
  });

  it("shows the daemon's answer to a change at once, and a read that began earlier cannot bring the old mark back", async () => {
    const { watchSessionMarks, setSessionMark, markOf } = await load();
    watchSessionMarks();
    await vi.advanceTimersByTimeAsync(0);
    // A read is under way (it will bring the old file) when the change is answered.
    const ipc = await import("./ipc");
    let finishRead!: (value: Record<string, StoredSessionMark>) => void;
    vi.mocked(ipc.sessionMarksLoad).mockImplementationOnce(() => new Promise((resolve) => (finishRead = resolve)));
    listeners[0].handler();
    await vi.advanceTimersByTimeAsync(200);
    await setSessionMark("claude", "s1", { glyph: "B", color: "red", label: "" });
    expect(markOf("claude", "s1")).toEqual({ glyph: "B", color: "red", label: "" });
    expect(edits).toEqual([["claude", "s1", { glyph: "B", color: "red", label: "" }]]);
    finishRead({ "claude:s1": mark("F", "blue", "前端") });
    await vi.advanceTimersByTimeAsync(0);
    expect(markOf("claude", "s1")?.glyph).toBe("B");
    // The file is read again after the change: it holds what the daemon wrote.
    stored = { "claude:s1": mark("B", "red") };
    listeners[0].handler();
    await vi.advanceTimersByTimeAsync(200);
    expect(markOf("claude", "s1")?.glyph).toBe("B");
  });

  it("takes a mark off when the daemon says none is left", async () => {
    const { watchSessionMarks, setSessionMark, markOf } = await load();
    watchSessionMarks();
    await vi.advanceTimersByTimeAsync(0);
    await setSessionMark("claude", "s1", null);
    expect(markOf("claude", "s1")).toBeNull();
  });

  it("leaves what it shows alone when the daemon refuses a change", async () => {
    const { watchSessionMarks, setSessionMark, markOf } = await load();
    watchSessionMarks();
    await vi.advanceTimersByTimeAsync(0);
    const ipc = await import("./ipc");
    vi.mocked(ipc.sessionEditMark).mockRejectedValueOnce(new Error("the glyph is not a single character"));
    await expect(setSessionMark("claude", "s1", { glyph: "ab", color: "red", label: "" })).rejects.toThrow("the glyph");
    expect(markOf("claude", "s1")?.glyph).toBe("F");
  });

  it("keeps the marks it has when a read fails", async () => {
    const { watchSessionMarks, markOf } = await load();
    watchSessionMarks();
    await vi.advanceTimersByTimeAsync(0);
    const ipc = await import("./ipc");
    vi.mocked(ipc.sessionMarksLoad).mockRejectedValueOnce(new Error("the daemon is gone"));
    listeners[0].handler();
    await vi.advanceTimersByTimeAsync(200);
    expect(markOf("claude", "s1")?.glyph).toBe("F");
  });

  it("offers the marks in use, most used first, and a colour nobody wears yet", async () => {
    stored = {
      "claude:a": mark("F", "blue", "前端", 10),
      "cursor:b": mark("F", "blue", "前端", 20),
      "codex:c": mark("i:bug", "red", "", 30),
    };
    const { watchSessionMarks, commonSessionMarks, freeMarkColor } = await load();
    watchSessionMarks();
    await vi.advanceTimersByTimeAsync(0);
    expect(commonSessionMarks().map((m) => m.glyph)).toEqual(["F", "i:bug"]);
    expect(commonSessionMarks({ glyph: "F", color: "blue", label: "前端" }).map((m) => m.glyph)).toEqual(["i:bug"]);
    expect(["blue", "red"]).not.toContain(freeMarkColor());
  });
});
