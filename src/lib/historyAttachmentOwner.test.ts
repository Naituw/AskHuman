import { describe, expect, it } from "vitest";
import {
  ATTACHMENTS_EXIST_BATCH_SIZE,
  fileNameOfPath,
  historyOwnerId,
  historyReplyOwnerId,
  parseHistoryReplyOwner,
  parsePopupHistoryOwner,
  popupHistoryOwnerId,
  popupHistoryReplyOwnerId,
  probeMissingPaths,
  replyPathAt,
} from "./historyAttachmentOwner";
import type { HistoryEntry } from "./types";

function sampleEntry(): HistoryEntry {
  return {
    id: "entry:with:colons",
    timestampMs: 1,
    project: "/work/app",
    source: "Agent",
    channel: "popup",
    action: "cancel",
    isMarkdown: false,
    message: { text: "", files: [] },
    questions: [{ message: "Q1", predefinedOptions: [] }],
    answers: [{ selectedOptions: [], userInput: null, images: ["/tmp/ans.png"], files: ["/tmp/ans.md"] }],
    draft: {
      answers: [{ selectedOptions: [], userInput: null, images: ["/tmp/draft.png"], files: ["/tmp/draft.txt"] }],
      annotations: [],
    },
  };
}

describe("historyAttachmentOwner", () => {
  it("builds and parses History window reply owner ids with opaque entry ids", () => {
    expect(historyOwnerId("e1")).toBe("history:e1");
    const owner = historyReplyOwnerId("entry:with:colons", "draft", "file", 2);
    expect(owner).toBe("history:reply:draft:file:2::entry:with:colons");
    expect(parseHistoryReplyOwner(owner)).toEqual({
      entryId: "entry:with:colons",
      scope: "draft",
      kind: "file",
      questionIndex: 2,
    });
    expect(parseHistoryReplyOwner("history:plain-entry")).toBeNull();
    expect(parseHistoryReplyOwner("history:reply:bad:file:0::e1")).toBeNull();
    expect(parseHistoryReplyOwner("history:reply:answer:file:NaN::e1")).toBeNull();
    expect(parseHistoryReplyOwner("history:reply:answer:file:0::")).toBeNull();
  });

  it("builds and parses Popup session-history main and reply owner ids", () => {
    const mainOwner = popupHistoryOwnerId("req-1", "entry:1");
    expect(mainOwner).toBe("popup-history:req-1::entry:1");
    expect(parsePopupHistoryOwner(mainOwner)).toEqual({
      parentRequestId: "req-1",
      target: "attachments",
      entryId: "entry:1",
    });

    const replyOwner = popupHistoryReplyOwnerId("req-1", "entry:with:colons", "answer", "image", 1);
    expect(replyOwner).toBe("popup-history:req-1::reply:answer:image:1::entry:with:colons");
    expect(parsePopupHistoryOwner(replyOwner)).toEqual({
      parentRequestId: "req-1",
      target: "reply",
      entryId: "entry:with:colons",
      scope: "answer",
      kind: "image",
      questionIndex: 1,
    });

    expect(parsePopupHistoryOwner("popup-history:req-1::reply:answer:bad:0::e1")).toBeNull();
    expect(parsePopupHistoryOwner("popup-remote-history:req-1::asset-1")).toBeNull();
  });

  it("resolves recorded answer and draft paths and normalizes basenames", () => {
    const entry = sampleEntry();
    expect(replyPathAt(entry, "answer", "image", 0, 0)).toBe("/tmp/ans.png");
    expect(replyPathAt(entry, "answer", "file", 0, 0)).toBe("/tmp/ans.md");
    expect(replyPathAt(entry, "draft", "image", 0, 0)).toBe("/tmp/draft.png");
    expect(replyPathAt(entry, "draft", "file", 0, 0)).toBe("/tmp/draft.txt");
    expect(replyPathAt(entry, "answer", "file", 4, 0)).toBeNull();

    expect(fileNameOfPath("/tmp/docs/")).toBe("docs");
    expect(fileNameOfPath("C:\\work\\notes.md")).toBe("notes.md");
  });

  it("chunks existence probes to stay within the backend 256-path cap", async () => {
    const paths = Array.from({ length: ATTACHMENTS_EXIST_BATCH_SIZE + 5 }, (_, i) => `/tmp/f-${i}.txt`);
    const batches: number[] = [];
    const missing = await probeMissingPaths(paths, async (batch) => {
      batches.push(batch.length);
      return batch.map((p) => p !== `/tmp/f-${ATTACHMENTS_EXIST_BATCH_SIZE + 3}.txt`);
    });
    expect(batches).toEqual([ATTACHMENTS_EXIST_BATCH_SIZE, 5]);
    expect(missing).toEqual(new Set([`/tmp/f-${ATTACHMENTS_EXIST_BATCH_SIZE + 3}.txt`]));
  });
});
