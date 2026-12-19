import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { SessionMark, StoredSessionMark } from "./sessionMarks";

const listeners: Array<{ handler: () => void; off: ReturnType<typeof vi.fn> }> = [];
let loads = 0;
let stored: Record<string, StoredSessionMark> = {};
let storedRemote: Record<string, Record<string, StoredSessionMark>> = {};
let remoteLoads = 0;
const edits: Array<[string, string, SessionMark | null] | [string, string, SessionMark | null, string]> = [];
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
  sessionMarksRemoteLoad: vi.fn(async () => {
    remoteLoads += 1;
    return structuredClone(storedRemote);
  }),
  sessionEditMark: vi.fn(async (agent: string, sessionId: string, mark: SessionMark | null, hostId?: string | null) => {
    edits.push(hostId ? [agent, sessionId, mark, hostId] : [agent, sessionId, mark]);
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
    remoteLoads = 0;
    stored = { "claude:s1": mark("F", "blue", "前端") };
    storedRemote = {};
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

  it("shares a single load pair with subscribers arriving during and after the initial read", async () => {
    const { watchSessionMarks, markOf } = await load();
    const ipc = await import("./ipc");
    let finish!: (value: typeof storedRemote) => void;
    vi.mocked(ipc.sessionMarksRemoteLoad).mockImplementationOnce(() => {
      remoteLoads++;
      return new Promise(resolve => { finish = resolve; });
    });
    const first = watchSessionMarks();
    await vi.advanceTimersByTimeAsync(0);
    const second = watchSessionMarks();
    await vi.advanceTimersByTimeAsync(0);
    finish({ studio: { "claude:s1": mark("S", "teal") } });
    await vi.advanceTimersByTimeAsync(0);
    const third = watchSessionMarks();
    await vi.advanceTimersByTimeAsync(0);
    expect([loads, remoteLoads]).toEqual([1, 1]);
    expect(markOf("claude", "s1", "studio")?.glyph).toBe("S");
    first();
    second();
    third();
    const stop = watchSessionMarks();
    await vi.advanceTimersByTimeAsync(0);
    expect([loads, remoteLoads]).toEqual([2, 2]);
    stop();
  });

  it.each(["sessionMarksLoad", "sessionMarksRemoteLoad"] as const)(
    "retries an initial %s failure once when more subscribers arrive",
    async failed => {
      const { watchSessionMarks, markOf } = await load();
      const ipc = await import("./ipc");
      storedRemote = { studio: { "claude:s1": mark("S", "teal") } };
      const read = vi.mocked(ipc[failed]);
      read.mockClear().mockRejectedValueOnce(new Error("not ready"));
      const first = watchSessionMarks();
      await vi.advanceTimersByTimeAsync(0);
      expect(read).toHaveBeenCalledTimes(1);
      expect(markOf("claude", "s1", "studio")).toBeNull();
      const second = watchSessionMarks();
      const third = watchSessionMarks();
      await vi.advanceTimersByTimeAsync(0);
      expect(markOf("claude", "s1")?.glyph).toBe("F");
      expect(markOf("claude", "s1", "studio")?.glyph).toBe("S");
      const fourth = watchSessionMarks();
      await vi.advanceTimersByTimeAsync(0);
      expect(read).toHaveBeenCalledTimes(2);
      expect(listeners).toHaveLength(1);
      for (const stop of [first, second, third, fourth]) stop();
    },
  );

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

  describe("the marks of other Macs", () => {
    beforeEach(() => {
      storedRemote = { mac2: { "claude:s1": mark("S", "green", "Studio", 5), "codex:x": mark("i:bug", "red", "", 6) } };
    });

    it("reads this Mac's marks and the copy of the other Macs' together, and keeps the two apart", async () => {
      const { watchSessionMarks, markOf } = await load();
      watchSessionMarks();
      await vi.advanceTimersByTimeAsync(0);
      expect(loads).toBe(1);
      expect(remoteLoads).toBe(1);
      // The same session id on two Macs is two sessions.
      expect(markOf("claude", "s1")?.glyph).toBe("F");
      expect(markOf("claude", "s1", "mac2")).toEqual({ glyph: "S", color: "green", label: "Studio" });
      expect(markOf("claude", "s1", "mac3")).toBeNull();
      expect(markOf("codex", "x")).toBeNull();
      expect(markOf("codex", "x", "mac2")?.glyph).toBe("i:bug");
      // `local` and no host are this Mac.
      expect(markOf("claude", "s1", "local")?.glyph).toBe("F");
      expect(markOf("claude", "s1", null)?.glyph).toBe("F");
    });

    it("replaces the copy of a Mac when the file changes, and drops a Mac that is gone", async () => {
      const { watchSessionMarks, markOf } = await load();
      watchSessionMarks();
      await vi.advanceTimersByTimeAsync(0);
      storedRemote = { mac2: { "claude:s1": mark("T", "teal") } };
      listeners[0].handler();
      await vi.advanceTimersByTimeAsync(200);
      expect(markOf("claude", "s1", "mac2")?.glyph).toBe("T");
      expect(markOf("codex", "x", "mac2")).toBeNull();
      storedRemote = {};
      listeners[0].handler();
      await vi.advanceTimersByTimeAsync(200);
      expect(markOf("claude", "s1", "mac2")).toBeNull();
      expect(markOf("claude", "s1")?.glyph).toBe("F");
    });

    it("keeps the copy it has when the copy cannot be read, and still takes this Mac's marks", async () => {
      const { watchSessionMarks, markOf } = await load();
      watchSessionMarks();
      await vi.advanceTimersByTimeAsync(0);
      const ipc = await import("./ipc");
      vi.mocked(ipc.sessionMarksRemoteLoad).mockRejectedValueOnce(new Error("unreadable"));
      stored = { "claude:s1": mark("G", "green") };
      listeners[0].handler();
      await vi.advanceTimersByTimeAsync(200);
      expect(markOf("claude", "s1", "mac2")?.glyph).toBe("S");
      expect(markOf("claude", "s1")?.glyph).toBe("G");
    });

    it("counts the marks and the colours on every Mac for the quick lists and the free colour", async () => {
      stored = { "claude:s1": mark("F", "blue", "前端", 10) };
      storedRemote = { mac2: { "cursor:a": mark("F", "blue", "前端", 20), "codex:x": mark("i:bug", "red", "", 30) } };
      const { watchSessionMarks, commonSessionMarks, freeMarkColor, colorsInUse } = await load();
      watchSessionMarks();
      await vi.advanceTimersByTimeAsync(0);
      expect(commonSessionMarks().map((m) => m.glyph)).toEqual(["F", "i:bug"]);
      expect(["blue", "red"]).not.toContain(freeMarkColor());
      // A session's own colour is not taken, on its own Mac; the same key on another Mac is another session.
      expect([...colorsInUse({ agentKind: "claude", sessionId: "s1" })].sort()).toEqual(["blue", "red"]);
      expect([...colorsInUse({ agentKind: "codex", sessionId: "x", hostId: "mac2" })].sort()).toEqual(["blue"]);
      expect([...colorsInUse({ agentKind: "codex", sessionId: "x" })].sort()).toEqual(["blue", "red"]);
      expect([...colorsInUse()].sort()).toEqual(["blue", "red"]);
    });

    it("has the Mac apply a change, shows its answer at once and leaves this Mac's own marks alone", async () => {
      const { watchSessionMarks, setSessionMark, markOf, sessionMarks } = await load();
      watchSessionMarks();
      await vi.advanceTimersByTimeAsync(0);
      await setSessionMark("claude", "s1", { glyph: "B", color: "red", label: "" }, "mac2");
      expect(edits).toEqual([["claude", "s1", { glyph: "B", color: "red", label: "" }, "mac2"]]);
      expect(markOf("claude", "s1", "mac2")).toEqual({ glyph: "B", color: "red", label: "" });
      expect(markOf("claude", "s1")?.glyph).toBe("F");
      expect(sessionMarks.value["claude:s1"].glyph).toBe("F");
      // A Mac that sent no table yet gets one with this mark.
      await setSessionMark("cursor", "new", { glyph: "N", color: "gold", label: "" }, "mac3");
      expect(markOf("cursor", "new", "mac3")?.glyph).toBe("N");
      await setSessionMark("claude", "s1", null, "mac2");
      expect(markOf("claude", "s1", "mac2")).toBeNull();
    });

    it("asks for no Mac when the session is this one's, however it is named", async () => {
      const { watchSessionMarks, setSessionMark } = await load();
      watchSessionMarks();
      await vi.advanceTimersByTimeAsync(0);
      await setSessionMark("claude", "s1", null, "local");
      await setSessionMark("claude", "s1", null, null);
      expect(edits).toEqual([["claude", "s1", null], ["claude", "s1", null]]);
    });

    it("leaves the copy alone when the Mac refuses, and shows the Mac's reason", async () => {
      const { watchSessionMarks, setSessionMark, markOf } = await load();
      watchSessionMarks();
      await vi.advanceTimersByTimeAsync(0);
      const ipc = await import("./ipc");
      vi.mocked(ipc.sessionEditMark).mockRejectedValueOnce(new Error("That Mac is offline"));
      await expect(setSessionMark("claude", "s1", { glyph: "B", color: "red", label: "" }, "mac2")).rejects.toThrow("That Mac is offline");
      expect(markOf("claude", "s1", "mac2")?.glyph).toBe("S");
    });

    it("keeps a mark the Mac just applied when a read that began before it ends after", async () => {
      const { watchSessionMarks, setSessionMark, markOf } = await load();
      watchSessionMarks();
      await vi.advanceTimersByTimeAsync(0);
      const ipc = await import("./ipc");
      let finishRead!: (value: Record<string, Record<string, StoredSessionMark>>) => void;
      vi.mocked(ipc.sessionMarksRemoteLoad).mockImplementationOnce(() => new Promise((resolve) => (finishRead = resolve)));
      listeners[0].handler();
      await vi.advanceTimersByTimeAsync(200);
      await setSessionMark("claude", "s1", { glyph: "B", color: "red", label: "" }, "mac2");
      finishRead({ mac2: { "claude:s1": mark("S", "green", "Studio") } });
      await vi.advanceTimersByTimeAsync(0);
      expect(markOf("claude", "s1", "mac2")?.glyph).toBe("B");
    });
  });
});
