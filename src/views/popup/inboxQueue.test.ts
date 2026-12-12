// @vitest-environment node
import { describe, expect, it } from "vitest";
import type { AskRequest, PopupInboxRequest } from "../../lib/types";
import { PREVIEW_LINE_MAX } from "../../lib/previewLine";
import { compareInboxRequests, inboxGroups, inboxKind, inboxTitle, isAwayReport, nextInboxRequest } from "./inboxQueue";
import { groupPages } from "./requestPageProjection";
import { awayReport, note, permission, question, PROJECT } from "./pageProjection.testkit";
function request(id: string, project: string, sequence: number): PopupInboxRequest {
  return { requestId: id, project, sequence, lang: "en", source: "Codex", createdAtMs: 1,
    interaction: { type: "ask", request: { id, isMarkdown: true, selectOnly: false, single: false, outputFormat: "text",
      message: { text: "context", files: [] }, questions: [{ message: "**Choose**\n a layout", predefinedOptions: [] }] } } };
}
describe("request inbox navigation", () => {
  const a = request("a", "/one/app", 2), b = request("b", "/two/app", 1), c = request("c", "/one/app", 3), d = request("d", "/three", 4);
  it("keeps exact project identities and stable first-arrival group order", () => {
    const groups = inboxGroups([c, a, d, b], [a.project, b.project, d.project], compareInboxRequests);
    expect(groups.map(g => g.requests.map(r => r.requestId))).toEqual([["a", "c"], ["b"], ["d"]]);
  });
  it("orders rows with tied sequences by request ID code point", () => {
    const items = ["b", "a1", "B", "a"].map(id => question(id, 1, { agentSessionId: id }));
    const projection = groupPages(items, [PROJECT], null, { visited: new Set(), drafts: new Set(), secondary: new Set() });
    expect(projection.projects[0].rows.map(row => row.representativeId)).toEqual(["B", "a", "a1", "b"]);
  });
  it("continues within the current project before moving to the next group", () => {
    const ordered = [a, c, b, d];
    expect(nextInboxRequest(ordered, "a", new Set(["a"]))).toBe("c");
    expect(nextInboxRequest(ordered, "c", new Set(["c"]))).toBe("a");
    expect(nextInboxRequest(ordered, "c", new Set(["a", "c"]))).toBe("b");
    expect(nextInboxRequest(ordered, "d", new Set(["d"]))).toBe("a");
  });
  it("does not select a removed request after a cancellation snapshot", () => {
    expect(nextInboxRequest([a, c, b, d], "a", new Set(["a", "c", "b"]))).toBe("d");
    expect(nextInboxRequest([a], "a", new Set(["a"]))).toBeNull();
  });
  it("uses a readable question summary instead of raw Markdown", () => { expect(inboxTitle(a)).toBe("Choose a layout"); });
  it("leads whats-next and stop rows with the report message, falling back to attachment name then question", () => {
    const wn = request("wn", a.project, 5);
    if (wn.interaction.type !== "ask") throw new Error("Expected an ask interaction");
    wn.interaction.request.whatsNext = true;
    wn.interaction.request.questions[0].message = "接下来做什么？";
    wn.interaction.request.message.text = "### 结论先说\n\n---\n\n- 已完成 [`whats_next`](file:///tmp/spec.md) 修复，见 IMG_0036.MOV";
    expect(inboxTitle(wn)).toBe("结论先说 已完成 whats_next 修复，见 IMG_0036.MOV");

    wn.interaction.request.message.text = "";
    wn.interaction.request.message.files = [{ name: "report_v1.md", path: "/tmp/report_v1.md", size: 1, isImage: false }];
    expect(inboxTitle(wn)).toBe("report_v1.md");

    wn.interaction.request.message.files = [];
    expect(inboxTitle(wn)).toBe("接下来做什么？");

    const stop = request("stop", a.project, 6);
    if (stop.interaction.type !== "ask") throw new Error("Expected an ask interaction");
    stop.kind = "stop";
    stop.interaction.request.questions[0].message = "Agent 准备结束本轮对话，接下来怎么做？";
    stop.interaction.request.message.text = "> 已完成全部回归测试。\n- [x] 构建通过";
    expect(inboxTitle(stop)).toBe("已完成全部回归测试。 构建通过");
  });
  it("strips Markdown formatting while preserving underscores in identifiers and numbered lists", () => {
    const md = request("md", a.project, 7);
    if (md.interaction.type !== "ask") throw new Error("Expected an ask interaction");
    md.interaction.request.questions[0].message = "";
    md.interaction.request.message.text = [
      "## Summary",
      "```ts",
      "const feature_flag = true;",
      "```",
      "| Col A | Col B |",
      "| --- | --- |",
      "1. Check **`Link Speed`** and ![shot](/tmp/a.png) _really_ fast",
    ].join("\n");
    expect(inboxTitle(md)).toBe("Summary const feature_flag = true; | Col A | Col B | 1. Check Link Speed and shot really fast");
  });
  describe("a title is one short line, because the row's tooltip shows all of it", () => {
    // An ask that says `text` in its message, adjusted by `patch`.
    const saying = (text: string, patch: (ask: AskRequest) => void = () => {}) => {
      const r = request("long", a.project, 8);
      if (r.interaction.type !== "ask") throw new Error("Expected an ask interaction");
      r.interaction.request.message.text = text;
      patch(r.interaction.request);
      return r;
    };
    // A note has no question of its own.
    const asNote = (ask: AskRequest) => { ask.async = true; ask.questions[0].message = ""; };
    const length = (text: string) => Array.from(text).length;
    const report = ["## Done", ...Array.from({ length: 300 }, (_, i) => `- step ${i} finished and checked`)].join("\n");

    const whatsNext = () => saying(report, ask => { ask.whatsNext = true; ask.questions[0].message = "What should we do next?"; });

    it("cuts the report of a whats-next card after the limit and marks the cut", () => {
      const title = inboxTitle(whatsNext());
      // A cut that lands on a space does not leave the space in front of the ellipsis, so the title can be one shorter.
      expect(length(title)).toBeGreaterThanOrEqual(PREVIEW_LINE_MAX);
      expect(length(title)).toBeLessThanOrEqual(PREVIEW_LINE_MAX + 1);
      expect(title.startsWith("Done step 0 finished and checked step 1 finished")).toBe(true);
      expect(title.endsWith("…")).toBe(true);
      expect(title).not.toMatch(/\s…$/);
    });

    it("cuts a note, a Stop card and a question the same way", () => {
      const stop = saying(report, ask => { ask.questions[0].message = "The Agent is about to stop. What next?"; });
      stop.kind = "stop";
      const titles = [saying(report, asNote), stop, saying("context", ask => { ask.questions[0].message = report; })].map(inboxTitle);
      for (const title of titles) {
        expect(length(title)).toBeLessThanOrEqual(PREVIEW_LINE_MAX + 1);
        expect(title.endsWith("…")).toBe(true);
      }
      // What the card says is what leads the title, whichever kind of card it is.
      expect(titles).toEqual([inboxTitle(whatsNext()), inboxTitle(whatsNext()), inboxTitle(whatsNext())]);
    });

    it("does not leave a space in front of the ellipsis", () => {
      const head = "a".repeat(PREVIEW_LINE_MAX - 1);
      expect(inboxTitle(saying(`${head} ${"b".repeat(10)}`, asNote))).toBe(`${head}…`);
    });

    it("cuts a permission title and an attachment name too", () => {
      const card = permission("perm", 9);
      if (card.interaction.type !== "confirm") throw new Error("Expected a confirm interaction");
      card.interaction.request.title = "x".repeat(500);
      expect(length(inboxTitle(card))).toBe(PREVIEW_LINE_MAX + 1);
      const file = saying("", ask => { asNote(ask); ask.message.files = [{ name: `${"n".repeat(300)}.md`, path: "/tmp/n.md", size: 1, isImage: false }]; });
      expect(length(inboxTitle(file))).toBe(PREVIEW_LINE_MAX + 1);
    });

    it("leaves a title that fits as it is, down to the last character", () => {
      const exact = "a".repeat(PREVIEW_LINE_MAX);
      expect(inboxTitle(saying(exact, asNote))).toBe(exact);
      expect(inboxTitle(saying(`${exact}b`, asNote))).toBe(`${exact}…`);
    });

    it("counts characters rather than UTF-16 units, so an emoji is never left in half", () => {
      const fits = "😀".repeat(PREVIEW_LINE_MAX);
      expect(fits.length).toBe(PREVIEW_LINE_MAX * 2);
      expect(inboxTitle(saying(fits, asNote))).toBe(fits);
      const title = inboxTitle(saying(`${fits}😀`, asNote));
      expect(title).toBe(`${fits}…`);
      // `encodeURIComponent` throws on a lone surrogate.
      expect(() => encodeURIComponent(title)).not.toThrow();
    });
  });
  it("derives the Note kind from the async request and keeps it in arrival order", () => {
    const note = request("note", a.project, 2.5);
    if (note.interaction.type !== "ask") throw new Error("Expected an ask interaction");
    note.kind = "ask";
    note.interaction.request.async = true;
    note.interaction.request.questions[0].message = "";
    expect(inboxKind(note)).toBe("note");
    expect(inboxKind(a)).toBe("ask");
    expect(inboxTitle(note)).toBe("context");
    expect(inboxGroups([c, note, a], [a.project], compareInboxRequests)[0].requests).toEqual([a, note, c]);
  });
});

describe("an Agent's away report", () => {
  it("is a note the daemon marked, and nothing else: not an ordinary note, not a question, not a card that is not a note", () => {
    expect(isAwayReport(awayReport("r", 1))).toBe(true);
    expect(inboxKind(awayReport("r", 1))).toBe("note");
    expect(isAwayReport(note("n", 1))).toBe(false);
    expect(isAwayReport(question("q", 1))).toBe(false);
    // The mark means something only on a note: the "Unread report" card of the legacy path is not async and carries none.
    const legacy = awayReport("l", 1);
    if (legacy.interaction.type !== "ask") throw new Error("Expected an ask interaction");
    legacy.interaction.request.async = false;
    expect(isAwayReport(legacy)).toBe(false);
  });
});

describe("navigation by projected row", () => {
  const marks = { visited: new Set<string>(), drafts: new Set<string>(), secondary: new Set<string>() };
  const outside = question("outside", 0, { project: "/outside" });
  const n1 = note("a-note", 2), n2 = note("n2", 5);
  const q = question("z-question", 3);
  const other = question("b-next", 2, { agentSessionId: "other" });
  const projectOrder = ["/outside", PROJECT];
  const project = (pending: PopupInboxRequest[]) =>
    groupPages(pending, projectOrder, null, marks);
  const queue = (projection: ReturnType<typeof groupPages>) => projection.projects.flatMap(group =>
    group.rows.map(row => ({ requestId: row.representativeId, project: row.project })));

  it("continues from the oldest member position", () => {
    const ordered = queue(project([q, other, outside, n2, n1]));
    expect(ordered.map(r => r.requestId)).toEqual(["outside", "z-question", "b-next", "n2"]);
    expect(nextInboxRequest(ordered, "z-question", new Set(["z-question"]))).toBe("b-next");
    expect(nextInboxRequest(ordered, "b-next", new Set(["b-next"]))).toBe("n2");
    expect(nextInboxRequest(ordered, "n2", new Set(["b-next", "z-question", "n2"]))).toBe("outside");
  });

  it("uses a frozen outgoing row as a cursor only", () => {
    const outgoing = question("outgoing", 1, { agentSessionId: "outgoing" });
    const frozen = project([outgoing]).byMember.get("outgoing")!;
    const live = queue(project([q, outside, n2, n1, other]));
    const before = [live[0], { requestId: frozen.representativeId, project: frozen.project }, ...live.slice(1)];
    const terminal = new Set(["outgoing"]);
    expect(nextInboxRequest(before, "outgoing", terminal)).toBe("z-question");
    expect(nextInboxRequest(before, "b-next", new Set(["outgoing", "b-next", "z-question"]))).toBe("n2");
    expect(live.map(r => r.requestId)).not.toContain("outgoing");
  });
});
