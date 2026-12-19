// @vitest-environment node
import { describe, expect, it, vi } from "vitest";
import { shallowRef } from "vue";
import { indexHistorySessions } from "../../lib/history";
import type { HistoryEntry, HistoryTitleTimeline } from "../../lib/types";
import { highlightPattern, highlightText } from "./historyRows";
import { useHistoryTitles } from "./useHistoryTitles";

const ipc = vi.hoisted(() => ({
  resolveHistorySessionTitles: vi.fn<() => Promise<{ token: string; title: string }[]>>(),
  resolveHistoryTitleTimelines: vi.fn<() => Promise<HistoryTitleTimeline[]>>(),
}));
vi.mock("../../lib/ipc", () => ipc);

describe("history highlighting", () => {
  it("shares one literal pattern across fields and escapes both matching and surrounding HTML", () => {
    const pattern = highlightPattern(["a", "a.b", "<tag>", "+", "&"]);
    expect(highlightText("A.B + axb <tag> &", pattern))
      .toBe("<mark>A.B</mark> <mark>+</mark> <mark>a</mark>xb <mark>&lt;tag&gt;</mark> <mark>&amp;</mark>");
    expect(highlightText('a"b', pattern)).toBe("<mark>a</mark>&quot;b");
    expect(highlightText("<>&", highlightPattern(["amp", "lt"]))).toBe("&lt;&gt;&amp;");
    expect(highlightText("<i>body</i>", highlightPattern([]))).toBe("&lt;i&gt;body&lt;/i&gt;");
  });
});

it("coalesces concurrent title changes and retains the references of equal title snapshots", async () => {
  const entry: HistoryEntry = {
    id: "entry", project: "/work", timestampMs: 1, source: "Codex", agentKind: "codex", agentSessionId: "s",
    isMarkdown: false, channel: "popup", action: "send", message: { text: "", files: [] }, answers: [], questions: [],
  };
  const sessions = shallowRef(indexHistorySessions([entry]));
  const { token } = sessions.value.requests[0];
  const { sessionTitles, titleTimelines, refreshTitles } = useHistoryTitles(sessions);
  ipc.resolveHistorySessionTitles.mockImplementation(async () => [{ token, title: "Current" }]);
  ipc.resolveHistoryTitleTimelines.mockImplementation(async () => [
    { token, periods: [{ title: "First", src: "agent", fromMs: 0, toMs: null }] },
  ]);

  await refreshTitles("entries");
  const initial = sessionTitles.value;
  const timeline = titleTimelines.value;
  expect(initial[token]).toBe("Current");
  expect(timeline[token][0].title).toBe("First");
  await refreshTitles("change");
  expect(sessionTitles.value).toBe(initial);
  expect(titleTimelines.value).toBe(timeline);

  ipc.resolveHistorySessionTitles.mockResolvedValueOnce([{ token, title: "Stale" }])
    .mockResolvedValueOnce([{ token, title: "Latest" }]);
  const read = refreshTitles("change");
  void refreshTitles("focus");
  void refreshTitles("change");
  void refreshTitles("change");
  expect(ipc.resolveHistorySessionTitles).toHaveBeenCalledTimes(3);
  await read;
  expect(ipc.resolveHistorySessionTitles).toHaveBeenCalledTimes(4);
  expect(ipc.resolveHistoryTitleTimelines).toHaveBeenCalledTimes(4);
  expect(sessionTitles.value[token]).toBe("Latest");
  expect(titleTimelines.value).toBe(timeline);
  sessions.value = indexHistorySessions([]);
  await refreshTitles("entries");
  expect(sessionTitles.value).toEqual({});
  expect(titleTimelines.value).toEqual({});
});
