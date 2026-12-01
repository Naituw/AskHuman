import type { NoteGroup } from "./noteGroups";

export function reconcileVisitKeys(
  previous: ReadonlyMap<string, string>, mounted: readonly string[], groups: readonly NoteGroup[],
): Map<string, string> {
  const keys = new Map(previous);
  const mountedIds = new Set(mounted);
  for (const { members } of groups) {
    // The key identifies the visit, so it can outlive the note that supplied it.
    const oldestRegistered = members.find(id => previous.has(id));
    const key = oldestRegistered === undefined ? members.find(id => mountedIds.has(id)) : previous.get(oldestRegistered)!;
    if (key === undefined) continue;
    for (const id of members) {
      if (previous.has(id) || mountedIds.has(id)) keys.set(id, key);
    }
  }
  for (const id of mounted) {
    if (!keys.has(id)) keys.set(id, id);
  }
  return keys;
}
