import { describe, expect, it } from "vitest";
import { reconcileVisitKeys } from "./inboxVisits";

const keys = (...entries: [string, string][]) => new Map(entries);
const group = (...members: string[]) => [{ key: "session", anchor: members[0], members }];

describe("reconcileVisitKeys", () => {
  it("creates separate visits for newly mounted single requests", () => {
    expect(reconcileVisitKeys(keys(), ["a", "b"], [])).toEqual(keys(["a", "a"], ["b", "b"]));
  });

  it("creates one visit for a group mounted together, keyed by its oldest member", () => {
    expect(reconcileVisitKeys(keys(), ["n2", "n1"], group("n1", "n2", "n3")))
      .toEqual(keys(["n1", "n1"], ["n2", "n1"]));
  });

  it("adds a new member to the already registered singleton's visit", () => {
    expect(reconcileVisitKeys(keys(["n2", "n2"]), ["n1", "n2"], group("n1", "n2")))
      .toEqual(keys(["n1", "n2"], ["n2", "n2"]));
  });

  it("keeps the visit when the oldest member leaves or the group dissolves", () => {
    const remaining = reconcileVisitKeys(keys(["n2", "n1"], ["n3", "n1"]), ["n2", "n3"], group("n2", "n3"));
    expect(remaining).toEqual(keys(["n2", "n1"], ["n3", "n1"]));
    remaining.delete("n2");
    expect(reconcileVisitKeys(remaining, ["n3"], [])).toEqual(keys(["n3", "n1"]));
  });

  it("merges separate visits into the oldest registered member's visit and leaves the previous registry intact", () => {
    const previous = keys(["n2", "n2"], ["n1", "former"]);
    expect(reconcileVisitKeys(previous, ["n2", "n1", "n3"], group("n1", "n2", "n3")))
      .toEqual(keys(["n1", "former"], ["n2", "former"], ["n3", "former"]));
    expect(previous).toEqual(keys(["n2", "n2"], ["n1", "former"]));
  });
});
