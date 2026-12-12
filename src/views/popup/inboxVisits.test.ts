// @vitest-environment node
import { describe, expect, it } from "vitest";
import { emptyVisitRegistry, reconcileVisitKeys, type VisitRegistry } from "./inboxVisits";

const keys = (...entries: [string, string][]) => new Map(entries);
const group = (...memberIds: string[]) => [{ memberIds }];
const row = (representativeId: string, ...memberIds: string[]) => ({ representativeId, memberIds: memberIds.length ? memberIds : [representativeId] });

function registry(byMember: ReadonlyMap<string, string>, representatives: ReadonlyMap<string, string> = new Map()): VisitRegistry {
  const members = new Map<string, string[]>();
  for (const [id, key] of byMember) {
    if (!members.has(key)) members.set(key, []);
    members.get(key)!.push(id);
  }
  return { byMember, serial: 0, byKey: new Map(Array.from(members, ([key, ids]) => [key, row(representatives.get(key) ?? ids[0], ...ids)])) };
}

function reconcileMounted(previous: ReadonlyMap<string, string>, mounted: string[], groups: { memberIds: string[] }[]) {
  const rows = groups.map(({ memberIds }) => row(memberIds[0], ...memberIds));
  for (const id of mounted) if (!rows.some(({ memberIds }) => memberIds.includes(id))) rows.push(row(id));
  const { byMember } = reconcileVisitKeys(registry(previous), rows, new Set(mounted), null, new Set());
  return new Map(mounted.map(id => [id, byMember.get(id)!]));
}

describe("reconcileVisitKeys", () => {
  it("creates separate visits for newly mounted single requests", () => {
    expect(reconcileMounted(keys(), ["a", "b"], [])).toEqual(keys(["a", "a"], ["b", "b"]));
  });

  it("creates one visit for a group mounted together, keyed by its oldest member", () => {
    expect(reconcileMounted(keys(), ["n2", "n1"], group("n1", "n2", "n3")))
      .toEqual(keys(["n1", "n1"], ["n2", "n1"]));
  });

  it("adds a new member to the already registered singleton's visit", () => {
    expect(reconcileMounted(keys(["n2", "n2"]), ["n1", "n2"], group("n1", "n2")))
      .toEqual(keys(["n1", "n2"], ["n2", "n2"]));
  });

  it("keeps the visit when the oldest member leaves or the group dissolves", () => {
    const remaining = reconcileMounted(keys(["n2", "n1"], ["n3", "n1"]), ["n2", "n3"], group("n2", "n3"));
    expect(remaining).toEqual(keys(["n2", "n1"], ["n3", "n1"]));
    remaining.delete("n2");
    expect(reconcileMounted(remaining, ["n3"], [])).toEqual(keys(["n3", "n1"]));
  });

  it("merges separate visits into the oldest registered member's visit and leaves the previous registry intact", () => {
    const previous = keys(["n2", "n2"], ["n1", "former"]);
    expect(reconcileMounted(previous, ["n2", "n1", "n3"], group("n1", "n2", "n3")))
      .toEqual(keys(["n1", "former"], ["n2", "former"], ["n3", "former"]));
    expect(previous).toEqual(keys(["n2", "n2"], ["n1", "former"]));
  });

  const separate = registry(keys(["q1", "Q"], ["n1", "N"], ["n2", "N"], ["b", "B"]));
  const held = registry(keys(["n1", "V"], ["n2", "V"], ["q1", "V"], ["q2", "Q2"]), keys(["V", "q1"]));
  const mixed = row("q1", "n1", "n2", "q1");
  const notes = row("n1", "n1", "n2");

  it.each([
    { name: "visible question wins the merge", previous: separate, rows: [mixed, row("b")], visible: "Q",
      expected: keys(["n1", "Q"], ["n2", "Q"], ["q1", "Q"], ["b", "B"]) },
    { name: "visible notes win the merge", previous: separate, rows: [mixed, row("b")], visible: "N",
      expected: keys(["n1", "N"], ["n2", "N"], ["q1", "N"], ["b", "B"]) },
    { name: "background merge keeps the earliest registered member's key", previous: separate, rows: [mixed, row("b")], visible: "B",
      expected: keys(["n1", "N"], ["n2", "N"], ["q1", "N"], ["b", "B"]) },
    { name: "background split keeps the old representative's key", previous: held, rows: [notes, row("q1"), row("q2")], visible: null,
      expected: keys(["n1", "n1"], ["n2", "n1"], ["q1", "V"], ["q2", "Q2"]) },
    { name: "background split uses row order after the representative leaves", previous: held, rows: [row("n2"), row("n1"), row("q2")], visible: null,
      expected: keys(["n2", "V"], ["n1", "n1"], ["q2", "Q2"]) },
    { name: "split and merge remove stale members and assign each historical key once", previous: held,
      rows: [row("q2", "n2", "q2"), row("q1"), row("new")], visible: null,
      expected: keys(["n2", "Q2"], ["q2", "Q2"], ["q1", "V"], ["new", "new"]) },
  ])("$name", ({ previous, rows, visible, expected }) => {
    const before = new Map(previous.byMember);
    const result = reconcileVisitKeys(previous, rows, new Set(rows.map(({ representativeId }) => representativeId)), visible, new Set());
    expect(result.byMember).toEqual(expected);
    expect(result.byKey.size).toBe(rows.length);
    expect(previous.byMember).toEqual(before);
  });

  it("records all aliases once a logical row mounts", () => {
    const result = reconcileVisitKeys(emptyVisitRegistry, [mixed, row("b")], new Set(["q1"]), null, new Set());
    expect(result.byMember).toEqual(keys(["n1", "q1"], ["n2", "q1"], ["q1", "q1"]));
  });

  it("never reallocates an in-use or departing historical key to a new singleton", () => {
    const previous = registry(keys(["n2", "n1"]));
    const result = reconcileVisitKeys(previous, [row("n1"), row("n2")], new Set(["n2", "n1"]), "n1", new Set(["visit:1"]));
    expect(result.byMember).toEqual(keys(["n2", "n1"], ["n1", "visit:2"]));
  });

  it("keeps the visible edited member's part on a split", () => {
    const result = reconcileVisitKeys(held, [notes, row("q1"), row("q2")], new Set(), "V", new Set(), "n2");
    expect(result.byMember).toEqual(keys(["n1", "V"], ["n2", "V"], ["q1", "q1"], ["q2", "Q2"]));
  });
});
