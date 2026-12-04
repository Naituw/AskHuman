import type { PageRow } from "./requestPageProjection";

type VisitRow = Pick<PageRow, "memberIds" | "representativeId">;

export interface VisitRegistry {
  byMember: ReadonlyMap<string, string>;
  byKey: ReadonlyMap<string, VisitRow>;
  serial: number;
}

export const emptyVisitRegistry: VisitRegistry = { byMember: new Map(), byKey: new Map(), serial: 0 };

export function reconcileVisitKeys(
  previous: VisitRegistry, rows: readonly VisitRow[], mounted: ReadonlySet<string>, visibleKey: string | null,
  reservedKeys: ReadonlySet<string>, editingId: string | null = null,
): VisitRegistry {
  // Each old key first picks the one part of its old membership it can follow after a split.
  const survivors = new Map<string, { row: VisitRow; priority: number }>();
  const visibleOwner = editingId === null ? undefined : previous.byMember.get(editingId);
  for (const row of rows) {
    for (const id of row.memberIds) {
      const key = previous.byMember.get(id);
      if (key === undefined) continue;
      const priority = key === visibleKey && key === visibleOwner && id === editingId ? 2
        : previous.byKey.get(key)!.representativeId === id ? 1 : 0;
      const prior = survivors.get(key);
      if (!prior || priority > prior.priority) survivors.set(key, { row, priority });
    }
  }

  const byMember = new Map<string, string>();
  const byKey = new Map<string, VisitRow>();
  let serial = previous.serial;
  const unavailable = new Set([...previous.byKey.keys(), ...reservedKeys]);
  for (const row of rows) {
    const candidates = row.memberIds.map(id => previous.byMember.get(id));
    const mountedMember = row.memberIds.find(id => mounted.has(id));
    if (mountedMember === undefined && candidates.every(key => key === undefined)) continue;
    let key = visibleKey !== null && survivors.get(visibleKey)?.row === row ? visibleKey
      : candidates.find(key => key !== undefined && survivors.get(key)!.row === row);
    if (key === undefined) {
      key = mountedMember ?? row.memberIds[0];
      while (unavailable.has(key)) key = `visit:${++serial}`;
    }
    unavailable.add(key);
    byKey.set(key, row);
    for (const id of row.memberIds) byMember.set(id, key);
  }
  return { byMember, byKey, serial };
}
