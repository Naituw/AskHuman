// @vitest-environment node
import { describe, expect, it, vi } from "vitest";
import { shallowRef } from "vue";
import { indexHistorySessions } from "../../lib/history";
import { attachmentFactsFromSummary, NO_ATTACHMENTS } from "../../lib/historyAttachments";
import type { HistoryListEntry, HistoryTitleTimeline } from "../../lib/types";
import { buildHistoryRows, highlightPattern, highlightText } from "./historyRows";
import { useHistoryTitles } from "./useHistoryTitles";

const ipc = vi.hoisted(() => ({
  resolveHistorySessionTitles: vi.fn<() => Promise<{ token: string; title: string }[]>>(),
  resolveHistoryTitleTimelines: vi.fn<() => Promise<HistoryTitleTimeline[]>>(),
}));
vi.mock("../../lib/ipc", () => ipc);

it("uses the projected summary verbatim and indexes metadata separately from body text", () => {
  const entry: HistoryListEntry = {
    id: "a", project: "/Work/Folder", timestampMs: 1, source: "Codex", mcpInstanceId: "M1",
    channel: "popup", action: "cancel", summary: "**Projected**", draftClaimed: false,
    remote: { hostId: "h", hostName: "Studio", outcome: "answeredElsewhere", by: "Phone" },
    attachments: { question: 3, reply: 2, questionExts: ["pdf", "png"], replyExts: ["png", ""] },
  };
  const row = buildHistoryRows([entry]).get("a")!;
  expect(row.summary).toBe("**Projected**");
  expect(row.meta.split("\n")).toEqual(["/work/folder", "folder", "codex", "codex", "popup", "m1", "/work/folder", "mcp", "studio", "phone"]);
  expect(row.hasDraft).toBe(true);
  expect(row.draftClaimed).toBe(false);
  expect(row.attachmentCount).toBe(5);
  expect(row.facts.allExts).toEqual(["pdf", "png", ""]);
  expect(attachmentFactsFromSummary()).toBe(NO_ATTACHMENTS);
  expect(attachmentFactsFromSummary({ question: 0, reply: 0, questionExts: [], replyExts: [] })).toBe(NO_ATTACHMENTS);
});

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
  const entry: HistoryListEntry = {
    id: "entry", project: "/work", timestampMs: 1, source: "Codex", agentKind: "codex", agentSessionId: "s",
    channel: "popup", action: "send", summary: "",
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
