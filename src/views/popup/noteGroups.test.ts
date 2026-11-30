import { describe, expect, it } from "vitest";
import type { PopupInboxRequest } from "../../lib/types";
import { groupNotes, noteGroupKey } from "./noteGroups";

const PROJECT = "/work/app";

function note(id: string, sequence: number, patch: Partial<PopupInboxRequest> = {}): PopupInboxRequest {
  return {
    requestId: id, sequence, project: PROJECT, source: "Codex", lang: "en", createdAtMs: 1,
    agentKind: "codex", agentSessionId: "s1",
    interaction: { type: "ask", request: {
      id, isMarkdown: true, async: true, replyMode: "interject", selectOnly: true, single: true, outputFormat: "json",
      message: { text: `Note ${id}`, files: [] }, questions: [{ message: "", predefinedOptions: [] }],
    } },
    ...patch,
  };
}
function question(id: string, sequence: number): PopupInboxRequest {
  const base = note(id, sequence);
  if (base.interaction.type !== "ask") throw new Error("Expected an ask interaction");
  return { ...base, interaction: { type: "ask", request: { ...base.interaction.request, async: false, questions: [{ message: "Which?", predefinedOptions: [] }] } } };
}
function permission(id: string, sequence: number): PopupInboxRequest {
  return { ...note(id, sequence), kind: "permission", interaction: { type: "confirm", request: { id, title: "Run it?", message: "", options: [] } as never } };
}
const ids = (groups: ReturnType<typeof groupNotes>) => groups.map(g => g.members);

describe("which notes form a group (docs/specs/agent-note-groups.md H1)", () => {
  it("joins two notes of one session, oldest first, and the oldest stands for the group", () => {
    const groups = groupNotes([note("n3", 3), note("n1", 1), note("n2", 2)]);
    expect(ids(groups)).toEqual([["n1", "n2", "n3"]]);
    expect(groups[0].anchor).toBe("n1");
  });

  it("orders notes that arrived together by their id", () => {
    expect(ids(groupNotes([note("b", 5), note("a", 5)]))).toEqual([["a", "b"]]);
  });

  it("does not group a single note: the page stays the single-note page", () => {
    expect(groupNotes([note("n1", 1)])).toEqual([]);
    expect(groupNotes([])).toEqual([]);
  });

  it("keeps different sessions apart, whichever of the three identifiers differs", () => {
    const requests = [
      note("a1", 1), note("a2", 2),
      note("b1", 3, { agentSessionId: "s2" }), note("b2", 4, { agentSessionId: "s2" }),
      note("c1", 5, { agentKind: "claude" }), note("c2", 6, { agentKind: "claude" }),
      note("d1", 7, { project: "/work/other" }), note("d2", 8, { project: "/work/other" }),
    ];
    expect(ids(groupNotes(requests))).toEqual([["a1", "a2"], ["b1", "b2"], ["c1", "c2"], ["d1", "d2"]]);
  });

  it("leaves a note alone when its project, Agent or session id cannot be told", () => {
    for (const patch of [{ agentSessionId: null }, { agentSessionId: "  " }, { agentKind: null }, { agentKind: "" }, { project: "" }] as const) {
      const requests = [note("a", 1, patch), note("b", 2, patch), note("c", 3)];
      expect(groupNotes(requests), JSON.stringify(patch)).toEqual([]);
      expect(noteGroupKey(requests[0]), JSON.stringify(patch)).toBeNull();
    }
    const missing = note("m", 4);
    delete missing.agentSessionId;
    expect(noteGroupKey(missing)).toBeNull();
  });

  it("takes only notes: a question or a permission request of the same session stands apart", () => {
    const requests = [note("n1", 1), question("q", 2), permission("p", 3), note("n2", 4)];
    expect(ids(groupNotes(requests))).toEqual([["n1", "n2"]]);
    expect(noteGroupKey(requests[1])).toBeNull();
    expect(noteGroupKey(requests[2])).toBeNull();
  });

  it("has no say about reading, setting aside or age: it looks at the requests it is given, nothing else", () => {
    // `groupNotes` takes requests only, so a mark or a read state has nowhere to enter (G2); a set aside note is just a note.
    const old = note("old", 1, { createdAtMs: 1 }), fresh = note("fresh", 2, { createdAtMs: 9_999_999_999_999 });
    expect(ids(groupNotes([fresh, old]))).toEqual([["old", "fresh"]]);
  });

  it("keeps the anchor when a newer note arrives, and hands it to the next oldest when the anchor leaves", () => {
    const first = [note("n1", 1), note("n2", 2)];
    expect(groupNotes(first)[0].anchor).toBe("n1");
    expect(groupNotes([...first, note("n3", 3)])[0].anchor).toBe("n1");
    expect(groupNotes([note("n2", 2), note("n3", 3)])[0].anchor).toBe("n2");
  });

  it("grows and shrinks with the requests: the group is gone once one note is left", () => {
    expect(ids(groupNotes([note("n1", 1), note("n2", 2), note("n3", 3)]))).toEqual([["n1", "n2", "n3"]]);
    expect(ids(groupNotes([note("n1", 1), note("n3", 3)]))).toEqual([["n1", "n3"]]);
    expect(groupNotes([note("n3", 3)])).toEqual([]);
  });

  it("trims the identifiers, so a stray space does not split a session", () => {
    expect(ids(groupNotes([note("a", 1, { agentSessionId: " s1 " }), note("b", 2)]))).toEqual([["a", "b"]]);
  });

  it("is a pure function of its input", () => {
    const requests = [note("n2", 2), note("n1", 1)];
    const before = JSON.stringify(requests);
    groupNotes(requests);
    expect(JSON.stringify(requests)).toBe(before);
  });
});
