import { describe, expect, it } from "vitest";
import { compactList } from "./inboxWorkspace";
import { miniFace, type MiniRow } from "./inboxMiniFaces";
import { groupPages } from "./requestPageProjection";
import { note, permission, PROJECT, question } from "./pageProjection.testkit";

const sample = question("ask", 2, { agentSessionTitle: "Route" });
if (sample.interaction.type !== "ask") throw new Error("Expected a form");
sample.interaction.request.message.text = "**Adds** half an hour.";
sample.interaction.request.questions = ["Which road?", "Which day?"].map((message, i) => ({
  message, predefinedOptions: (i ? ["Monday"] : ["Lake", "Highway"]).map(text => ({ text, recommended: false })),
}));
const { projects } = groupPages([note("n", 1), sample, permission("p", 3), note("last", 4)], [PROJECT], null,
  { visited: new Set(), drafts: new Set(), secondary: new Set() });
const [base, approval, message] = compactList(projects, new Set()).rows;
function faces(patch: Partial<MiniRow>, card = true) {
  return [0, 1].map(side => {
    const { top, title } = miniFace({ ...base, ...patch }, card, side, n => n + " options", "1m ago");
    return top ? top + ": " + title : title;
  });
}

describe("single reminder", () => {
  it("keeps the real body distinct from the list summary and pairs only the first question with its options", () => {
    expect(base).toMatchObject({ id: "ask", sequence: 2, members: ["n", "ask"], title: "Which road?", arrived: 1 });
    expect(faces({})).toEqual(["Route: Adds half an hour.", "Which road?: Lake / Highway"]);
    expect(faces({}, false)).toEqual(["Route", "Adds half an hour."]);
    expect(faces({ answers: ["Near the lake with a scenic stop", "Highway"] })[1]).toBe("Which road?: 2 options");
  });

  it("handles missing session, body and free text questions independently", () => {
    expect(faces({ session: "" }, false)).toEqual(["Which road?", "Adds half an hour."]);
    expect(faces({ body: "" }, false)).toEqual(["Route", "Which road?"]);
    expect(faces({ body: "" })).toEqual(["Route: Which road?", "Which road?: Lake / Highway"]);
    expect(faces({ answers: [] })[1]).toBe("Route: Which road?");
    expect(faces({ session: "", body: "" })).toEqual(["Which road?: Lake / Highway", "Codex · 1m ago: Which road?"]);
    expect(faces({ session: "", body: "" }, false)).toEqual(["Which road?", "2 options"]);
    expect(faces({ session: "", body: "", answers: ["A", "B"] }, false)).toEqual(["Which road?", "A / B"]);
  });

  it("uses time and source for notes and approvals without offering hidden actions", () => {
    expect(message).toMatchObject({ sequence: 4, question: "", answers: [] });
    expect(faces(message)).toEqual(["app: Note last", "Codex · 1m ago: Note last"]);
    expect(faces({ ...message, host: "mini" }, false)).toEqual(["Note last", "mini · 1m ago"]);
    expect(faces(approval)).toEqual(["app: Run it?", "Codex · 1m ago: Run it?"]);
  });
});
