import type { PageRow } from "./noteGroups";

export function reconcileVisitKeys(
  previous: ReadonlyMap<string, string>, mounted: readonly string[], rows: readonly Pick<PageRow, "memberIds">[],
): Map<string, string> {
  const keys = new Map(previous);
  const mountedIds = new Set(mounted);
  for (const { memberIds } of rows) {
    // The key identifies the visit, so it can outlive the note that supplied it.
    const oldestRegistered = memberIds.find(id => previous.has(id));
    const key = oldestRegistered === undefined ? memberIds.find(id => mountedIds.has(id)) : previous.get(oldestRegistered)!;
    if (key === undefined) continue;
    for (const id of memberIds) {
      if (previous.has(id) || mountedIds.has(id)) keys.set(id, key);
    }
  }
  for (const id of mounted) {
    if (!keys.has(id)) keys.set(id, id);
  }
  return keys;
}
