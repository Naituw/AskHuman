import { describe, expect, it, vi } from "vitest";
import { ref } from "vue";
import type { PopupInboxRequest } from "../../lib/types";
import { groupPages } from "./noteGroups";
import { note, PROJECT, question } from "./pageProjection.testkit";
import { createDeclarationLedger, holdVisiblePage, retainHeldPage, sameDeclaration, useInboxPresentation, type HostDeclaration } from "./useInboxPresentation";

const mixed = { visitKey: "v", representativeId: "q", orderedPendingIds: ["n1", "n2", "q"] };
const notes = { visitKey: "v", representativeId: "n1", orderedPendingIds: ["n1", "n2"] };

describe("host declarations", () => {
  it("uses the full ordered value tuple and keeps forced opens explicit", async () => {
    const ledger = createDeclarationLedger();
    const activate = vi.fn(async (_id: string, _page?: readonly string[]) => {});
    const equal = { ...mixed, orderedPendingIds: [...mixed.orderedPendingIds] };
    expect(sameDeclaration(mixed, equal)).toBe(true);
    expect(sameDeclaration(mixed, { ...equal, visitKey: "other" })).toBe(false);
    expect(sameDeclaration(mixed, { ...equal, representativeId: "other" })).toBe(false);
    expect(sameDeclaration(mixed, { ...equal, orderedPendingIds: ["n2", "n1", "q"] })).toBe(false);
    expect(await ledger.declare(mixed, () => mixed, activate, false)).toBe(true);
    expect(activate.mock.calls).toEqual([["n1"], ["n2"], ["q", ["n1", "n2", "q"]]]);
    activate.mockClear();
    expect(await ledger.declare(equal, () => equal, activate, false)).toBe(true);
    expect(activate).not.toHaveBeenCalled();
    await ledger.declare(equal, () => equal, activate, true);
    expect(activate.mock.calls).toEqual([["n1"], ["n2"], ["q", ["n1", "n2", "q"]]]);
  });

  it.each(["n1", "q"])("rechecks live facts after %s resolves", async stopped => {
    const ledger = createDeclarationLedger();
    let expected: HostDeclaration = mixed;
    let release!: () => void;
    const gate = new Promise<void>(resolve => { release = resolve; });
    const activate = vi.fn(async (id: string, _page?: readonly string[]) => { if (id === stopped) await gate; });
    const declaration = ledger.declare(mixed, () => expected, activate, false);
    if (stopped === "q") { await Promise.resolve(); await Promise.resolve(); }
    expect(activate.mock.lastCall?.[0]).toBe(stopped);
    expected = notes;
    release();
    expect(await declaration).toBe(false);
    expect(activate.mock.calls).toEqual(stopped === "n1" ? [["n1"]] : [["n1"], ["n2"], ["q", ["n1", "n2", "q"]]]);
    activate.mockClear();
    expect(await ledger.declare(notes, () => expected, activate, false)).toBe(true);
    expect(activate.mock.calls).toEqual([["n2"], ["n1", ["n1", "n2"]]]);
    activate.mockClear();
    // An obsolete final reply never registers the abandoned declaration as complete.
    expected = mixed;
    expect(await ledger.declare(mixed, () => expected, activate, false)).toBe(true);
    expect(activate.mock.lastCall).toEqual(["q", ["n1", "n2", "q"]]);
  });

  it("omits page from a singleton declaration", async () => {
    const singleton = { visitKey: "v", representativeId: "q", orderedPendingIds: ["q"] };
    const activate = vi.fn(async (_id: string, _page?: readonly string[]) => {});
    await createDeclarationLedger().declare(singleton, () => singleton, activate, false);
    expect(activate.mock.calls).toEqual([["q", undefined]]);
  });
});

describe("the visible composition hold", () => {
  const n = note("n1", 1), q1 = question("q1", 2), q2 = question("q2", 3), fresh = note("n3", 4);
  const marks = { visited: new Set<string>(), drafts: new Set<string>(), secondary: new Set<string>() };
  const existing = groupPages([n, q1], [PROJECT], { includeAsk: true, held: null }, marks).byMember.get("q1");
  const incoming = groupPages([n, q1, q2], [PROJECT], { includeAsk: true, held: null }, marks).byMember.get("q2");

  it("captures the old composition before the competing ask is inserted", () => {
    expect(holdVisiblePage(existing, incoming, undefined)).toBeNull();
    const held = holdVisiblePage(existing, incoming, "v")!;
    expect(held).toEqual({ visitKey: "v", sessionKey: existing!.sessionKey, askId: "q1", memberIds: ["n1", "q1"] });
    const project = (requests: (typeof n)[]) => groupPages(requests, [PROJECT], { includeAsk: true, held }, marks);
    expect(project([n, q1, q2]).byMember.get("q1")?.memberIds).toEqual(["n1", "q1"]);
    const locked = project([n, q1, q2, fresh]);
    expect(locked.byMember.get("n3")?.memberIds).toEqual(["n3"]);
    expect(retainHeldPage(held, locked, "q1", true)).toBe(true);
    expect(retainHeldPage(held, locked, "q2", true)).toBe(false);
    expect(retainHeldPage(held, locked, "q1", false)).toBe(false);
    expect(retainHeldPage(held, project([n, q2, fresh]), "q1", true)).toBe(false);
    expect(retainHeldPage(held, project([n, q1, fresh]), "q1", true)).toBe(false);
    expect(retainHeldPage(held, project([q1, q2, fresh]), "q1", true)).toBe(false);
  });
});

it("readiness does not publish a mixed representative before the facts transaction", () => {
  const requests = ref([note("n1", 1)]);
  const marks = { visited: new Set<string>(), drafts: new Set<string>(), secondary: new Set<string>() };
  const project = (pending: readonly PopupInboxRequest[]) => groupPages(pending, [PROJECT], { includeAsk: true, held: null }, marks);
  const enqueue = vi.fn(async (_work: () => Promise<unknown>) => {});
  const presentation = useInboxPresentation({
    requests, view: ref("expanded"), look: ref("expanded"), visible: () => true, selection: id => id,
    projection: () => project(requests.value), project, mounted: () => requests.value, reservedKeys: () => new Set(), editingMember: () => null,
    bindVisits: vi.fn(), terminal: () => false, ready: () => true, removeEnded: vi.fn(), markSeen: vi.fn(), enqueue,
    nativeActivation: activate => activate(), syncPreview: vi.fn(), foreground: () => true,
  });
  presentation.reconcilePresentation({ kind: "browsed", id: "n1" });
  // An arrival during completion can enter the request facts before its queued add runs.
  requests.value.push(question("q", 2));
  presentation.reconcilePresentation({ kind: "ready", id: "q" });
  expect(presentation.active.value).toBe("n1");
  expect(presentation.lastBrowsed.value).toBe("n1");
  expect(enqueue).toHaveBeenCalledOnce();
});
