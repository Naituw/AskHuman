import { computed, nextTick, shallowRef, type Ref } from "vue";
import { confirmPopupReady, popupInboxActivate, popupShowWindow } from "../../lib/ipc";
import type { PopupInboxRequest } from "../../lib/types";
import type { View } from "./inboxCollapse";
import { emptyVisitRegistry, reconcileVisitKeys, type VisitRegistry } from "./inboxVisits";
import type { HeldPage, PageProjection, PageRow } from "./requestPageProjection";

export interface HostDeclaration {
  visitKey: string;
  representativeId: string;
  orderedPendingIds: readonly string[];
}
export const supersededActivation = Symbol("superseded popup activation");
type Activation = Promise<void | typeof supersededActivation>;

export function sameDeclaration(a: HostDeclaration | null, b: HostDeclaration) {
  return a !== null && a.visitKey === b.visitKey && a.representativeId === b.representativeId
    && a.orderedPendingIds.length === b.orderedPendingIds.length
    && a.orderedPendingIds.every((id, i) => id === b.orderedPendingIds[i]);
}

export function createDeclarationLedger() {
  let completed: HostDeclaration | null = null;
  return {
    invalidate() { completed = null; },
    async declare(wanted: HostDeclaration, expect: () => HostDeclaration | null,
      activate: (id: string, page?: readonly string[]) => Promise<void>, force: boolean) {
      if (!force && sameDeclaration(completed, wanted)) return true;
      completed = null;
      const { representativeId, orderedPendingIds } = wanted;
      const current = () => sameDeclaration(expect(), wanted);
      // In a mixed row all non-representatives are notes. A note-only successor
      // uses the same order while it takes over from a mixed row.
      for (const id of orderedPendingIds) {
        if (id === representativeId) continue;
        await activate(id);
        if (!current()) return false;
      }
      await activate(representativeId, orderedPendingIds.length === 1 ? undefined : orderedPendingIds);
      if (!current()) return false;
      completed = wanted;
      return true;
    },
  };
}

const mixed = (row: PageRow | undefined) => row !== undefined && row.askId !== null && row.noteIds.length > 0;

export function holdVisiblePage(row: PageRow | undefined, arriving: PageRow | undefined, visibleKey: string | undefined): HeldPage | null {
  if (!row || row.askId === null || !row.noteIds.length || row.sessionKey === null || visibleKey === undefined) return null;
  if (!arriving || arriving.askId === null || arriving.askId === row.askId || arriving.sessionKey !== row.sessionKey) return null;
  return { visitKey: visibleKey, sessionKey: row.sessionKey, askId: row.askId, memberIds: row.memberIds };
}

export function retainHeldPage(held: HeldPage, live: PageProjection, target: string | null, expanded: boolean) {
  if (!expanded || target === null || live.byMember.get(target) !== live.byMember.get(held.askId)) return false;
  const row = live.byMember.get(held.askId);
  if (!row || !row.noteIds.some(id => held.memberIds.includes(id))) return false;
  return Array.from(live.byRowKey.values()).some(other => other.sessionKey === held.sessionKey && other.askId !== null && other.askId !== held.askId);
}

type Intent =
  | { kind: "registry" | "idle" | "advance" | "collapsed" }
  | { kind: "snapshot"; requests: readonly PopupInboxRequest[]; focused?: string | null;
      insert: (requests: readonly PopupInboxRequest[]) => void;
      open: (requests: readonly PopupInboxRequest[], id: string, hasQuestionAndNotes: boolean) => Promise<void> }
  | { kind: "snapshotFocus"; id: string; open: (id: string) => Promise<void> }
  | { kind: "beforeAdd"; show: PopupInboxRequest }
  | { kind: "add"; id: string; previousRow: PageRow | undefined; fresh: boolean }
  | { kind: "arrivalShown"; id: string; mark: () => void }
  | { kind: "factsChanged"; previousRow: PageRow | undefined }
  | { kind: "removed" | "rest" | "ready" | "showReady"; id: string }
  | { kind: "activate" | "browsed"; id: string; requested?: string }
  | { kind: "leave" | "claimLeave"; previousRow: PageRow; staying: readonly string[]; reanchor: boolean }
  | { kind: "foreground"; returned: boolean };

export function useInboxPresentation(deps: {
  requests: Readonly<Ref<PopupInboxRequest[]>>;
  view: Readonly<Ref<View>>;
  look: Readonly<Ref<View>>;
  visible: () => boolean;
  selection: (active: string | null) => string | null;
  projection: () => PageProjection;
  project: (pending: readonly PopupInboxRequest[], order?: readonly string[], lock?: HeldPage | null) => PageProjection;
  mounted: () => readonly PopupInboxRequest[];
  reservedKeys: () => ReadonlySet<string>;
  editingMember: () => string | null;
  bindVisits: (keys: ReadonlyMap<string, string>, mounted: readonly PopupInboxRequest[]) => void;
  terminal: (id: string) => boolean;
  ready: (id: string) => boolean;
  removeEnded: (id: string) => void;
  markSeen: (id: string) => void;
  enqueue: (work: () => Promise<unknown>) => Promise<void>;
  nativeActivation: (activate: () => Promise<void>) => Promise<void>;
  syncPreview: (id: string) => Promise<void> | undefined;
  foreground: () => boolean;
}) {
  const state = shallowRef<{
    active: string | null;
    lastBrowsed: string | null;
    registry: VisitRegistry;
    held: HeldPage | null;
  }>({ active: null, lastBrowsed: null, registry: emptyVisitRegistry, held: null });
  const active = computed(() => state.value.active);
  const visitKeys = computed(() => state.value.registry.byMember);
  const held = computed(() => state.value.held);
  const lastBrowsed = computed(() => state.value.lastBrowsed);
  const selected = computed(() => deps.selection(active.value));
  const ledger = createDeclarationLedger();
  const reportedReady = new Set<string>();
  const awaitingCore = new Map<string, PopupInboxRequest["interaction"]["type"]>();
  let pendingRepresentative: string | null = null;
  // Live facts include terminal notifications received during a native call,
  // while the paint projection can still retain cards for an outgoing motion.
  const live = (lock = held.value) => deps.project(deps.requests.value.filter(({ requestId }) => !deps.terminal(requestId)), undefined, lock);
  const rowFor = (id: string | null, projection = deps.projection()) => id === null ? undefined : projection.byMember.get(id);
  const representativeOf = (id: string) => rowFor(id)!.representativeId;
  const membersOf = (id: string) => (rowFor(id)?.memberIds ?? [id]).filter(member => member === id || !deps.terminal(member));
  const exists = (id: string) => deps.requests.value.some(r => r.requestId === id);
  const pending = (id: string) => !deps.terminal(id) && exists(id);
  const noLongerPending = (e: unknown) => String(e).includes("no longer pending");

  async function reportReady(id: string, confirm: boolean, show: boolean) {
    if (confirm) {
      // A confirmation can expire before its terminal event reaches the inbox.
      try { await confirmPopupReady(id); } catch { /* The receipt is best effort. */ }
    }
    if (show && !deps.terminal(id)) {
      await popupShowWindow(id);
      reportedReady.add(id);
    }
  }

  // The committed list is sufficient for unopened rows. A page already preparing
  // its core owes a readiness report even if another page takes focus first.
  function reportListed(show: PopupInboxRequest, preparing: boolean) {
    const { requestId: id, interaction } = show;
    if (deps.terminal(id)) return;
    if (preparing) {
      awaitingCore.set(id, interaction.type);
      return;
    }
    return reportReady(id, interaction.type === "confirm", !reportedReady.has(id));
  }

  function registry(target?: string, followVisible = false) {
    const mounted = deps.mounted();
    const previous = state.value;
    // The mini window will reopen the last browsed visit, even if its row has merged in the meantime.
    const preferred = deps.visible() ? previous.active : deps.view.value === "collapsed" ? previous.lastBrowsed : null;
    const key = preferred === null ? null : visitKeys.value.get(preferred) ?? null;
    const rows = deps.projection().projects.flatMap(project => project.rows);
    const keys = reconcileVisitKeys(previous.registry, rows, new Set(mounted.map(req => req.requestId)), key, deps.reservedKeys(), deps.editingMember());
    const survivor = followVisible && key !== null ? keys.byKey.get(key)?.representativeId : undefined;
    const representative = target === undefined ? previous.active : survivor ?? representativeOf(target);
    state.value = { ...previous, active: representative, registry: keys,
      lastBrowsed: target === undefined || (followVisible && representative === previous.active) ? previous.lastBrowsed : representative };
    deps.bindVisits(keys.byMember, mounted);
    return representative;
  }

  function publish(id: string | null, browse: boolean) {
    const previous = state.value;
    if (previous.active === id && (!browse || previous.lastBrowsed === id)) return;
    state.value = { ...previous, active: id, lastBrowsed: browse ? id : previous.lastBrowsed };
  }

  function releaseHold(target: string | null, expanded = deps.view.value === "expanded") {
    if (!held.value || retainHeldPage(held.value, live(), target, expanded)) return false;
    state.value = { ...state.value, held: null };
    return true;
  }

  function activateHost(id: string, page?: readonly string[]) {
    return deps.nativeActivation(() => popupInboxActivate(id, page));
  }

  async function legacyNotes(id: string) {
    ledger.invalidate();
    for (const member of membersOf(id)) {
      if (member === id || deps.terminal(member)) continue;
      try { await activateHost(member); }
      catch (e) {
        if (!noLongerPending(e)) throw e;
        deps.removeEnded(member);
      }
    }
    await activateHost(id, membersOf(id));
  }

  function legacyClaim(id: string, page?: readonly string[]) {
    ledger.invalidate();
    return activateHost(id, page);
  }

  // Vue can switch representatives while native is still preparing a layout.
  // Whichever runs first, the replacement layout or the queued ready event, owns the claim.
  function claimReadyRepresentative() {
    const id = pendingRepresentative;
    pendingRepresentative = null;
    if (id !== null && active.value === id && pending(id)) return legacyClaim(id, membersOf(id));
  }

  function desired(id: string, lock?: HeldPage | null): HostDeclaration | null {
    const row = rowFor(id, live(lock));
    if (!row) return null;
    // Opening a singleton can precede its first mount. Mixed rows are prepared,
    // or already overlap the displayed visit.
    const key = row.memberIds.map(member => visitKeys.value.get(member)).find(key => key !== undefined) ?? id;
    return { visitKey: key, representativeId: row.representativeId, orderedPendingIds: row.memberIds };
  }

  async function declarePage(id: string, force: boolean, lock?: null): Activation {
    const target = desired(id, lock);
    if (target === null) return supersededActivation;
    try {
      const declared = await ledger.declare(target, () => desired(id, lock), activateHost, force);
      if (!declared) return supersededActivation;
    } catch (e) {
      if (!noLongerPending(e)) throw e;
      // The terminal event owns request removal and supplies the winner.
      return supersededActivation;
    }
  }

  // During cold start no outgoing page owns a terminal transition. If native
  // already lost a member, drop it and let the snapshot choose a live successor.
  async function activateInitial(id: string) {
    const target = desired(id);
    if (!target) return false;
    return ledger.declare(target, () => desired(id), async (member, page) => {
      try { await activateHost(member, page); }
      catch (e) {
        if (!noLongerPending(e)) throw e;
        deps.removeEnded(member);
      }
    }, true);
  }

  async function refresh(visit: string | undefined, declaration: Activation, checkPending: boolean) {
    const result = await declaration;
    await nextTick();
    const id = active.value;
    if (result !== supersededActivation && id !== null && (!checkPending || pending(id))
      && deps.foreground() && deps.view.value === "expanded" && visitKeys.value.get(id) === visit) await deps.syncPreview(id);
  }

  function reconcilePresentation(intent: Intent): Activation | undefined {
    const current = active.value;
    const leaving = intent.kind === "leave" || intent.kind === "claimLeave";
    const before = intent.kind === "add" || intent.kind === "factsChanged" || leaving ? intent.previousRow : rowFor(current);
    const next = rowFor(intent.kind === "activate" ? intent.requested ?? intent.id : leaving ? intent.staying[0] : current);
    const mixedChange = mixed(before) || mixed(next);
    switch (intent.kind) {
      case "registry": registry(); break;
      case "snapshot": {
        if (current !== null || deps.requests.value.length) break;
        const pending = intent.requests.filter(({ requestId }) => !deps.terminal(requestId));
        if (!pending.length) break;
        intent.insert(pending);
        const full = deps.projection();
        const rows = [...full.byRowKey.values()];
        const notes = new Set(rows.filter(row => row.noteCount > 0).map(row => row.sessionKey));
        // A session with both notes and a question opens as a unit, without replaying bystander arrivals.
        const hasQuestionAndNotes = rows.some(row => row.askId !== null && row.sessionKey !== null && notes.has(row.sessionKey));
        const focused = intent.focused && full.byMember.has(intent.focused) ? intent.focused : null;
        return intent.open(pending, focused ?? pending[0].requestId, hasQuestionAndNotes);
      }
      case "snapshotFocus":
        // Folding a snapshot into the visible visit preserves its current input focus.
        if (!mixedChange || next !== rowFor(intent.id)) return intent.open(intent.id);
        break;
      case "beforeAdd": {
        if (held.value || !deps.visible() || !mixed(before)) break;
        const { show } = intent;
        const candidate = deps.project([...deps.requests.value, show], deps.projection().projects.map(project => project.path).concat(show.project));
        const lock = holdVisiblePage(before, candidate.byMember.get(show.requestId), visitKeys.value.get(current!));
        if (lock) state.value = { ...state.value, held: lock };
        break;
      }
      case "add":
      case "factsChanged": {
        releaseHold(current);
        if (current === null || !exists(current) || deps.look.value !== "expanded") break;
        const row = rowFor(current)!;
        const arriving = intent.kind === "add" && intent.fresh && !deps.terminal(intent.id) ? intent.id : null;
        const joining = (page: PageRow) => page.memberIds.length > 1 && arriving !== null && page.memberIds.includes(arriving) ? arriving : null;
        const joined = joining(row);
        const changed = before?.representativeId !== row.representativeId || before.memberIds.length !== row.memberIds.length
          || before.memberIds.some((id, index) => id !== row.memberIds[index]);
        if (mixed(before) || mixed(row) || (changed && (intent.kind === "factsChanged" || (arriving !== null && joined === null)))) {
          if (!changed || !pending(current)) break;
          // The old visit can follow the edited note when that note and the old representative split.
          const id = registry(current, true)!;
          const member = joining(rowFor(id)!);
          if (member !== null) deps.markSeen(member);
          return declarePage(id, false);
        }
        if (joined !== null) {
          deps.markSeen(joined);
          return legacyNotes(current);
        }
        break;
      }
      case "arrivalShown":
        if (current === intent.id || (mixedChange && next!.memberIds.includes(intent.id))) intent.mark();
        break;
      case "activate": {
        const requested = intent.requested ?? intent.id;
        if (held.value && !retainHeldPage(held.value, live(), requested, deps.view.value === "expanded")) {
          return declarePage(requested, true, null);
        }
        if (mixedChange) return declarePage(representativeOf(requested), true);
        return membersOf(intent.id).length > 1 ? legacyNotes(intent.id) : legacyClaim(intent.id);
      }
      case "browsed": {
        const requested = intent.requested ?? intent.id;
        if (releaseHold(requested)) registry(requested);
        else publish(intent.id, true);
        break;
      }
      case "rest": publish(intent.id, false); break;
      case "removed": {
        releaseHold(current);
        reportedReady.delete(intent.id);
        awaitingCore.delete(intent.id);
        if (pendingRepresentative === intent.id) pendingRepresentative = null;
        if (lastBrowsed.value === intent.id) {
          const visit = visitKeys.value.get(intent.id)!;
          const survivor = state.value.registry.byKey.get(visit)?.memberIds.find(pending);
          state.value = { ...state.value, lastBrowsed: survivor ?? null };
        }
        break;
      }
      case "collapsed": releaseHold(current, false); break;
      case "idle":
        publish(null, true);
        releaseHold(null);
        ledger.invalidate();
        break;
      case "advance": publish(null, false); break;
      case "leave": {
        releaseHold(intent.staying[0]);
        const id = representativeOf(intent.staying[0]);
        if (mixedChange) registry(id, true);
        else if (intent.reanchor) publish(id, true);
        break;
      }
      case "claimLeave":
        if (mixedChange) return declarePage(active.value!, false);
        if (intent.reanchor) return legacyClaim(intent.staying[0], intent.staying);
        break;
      case "ready": {
        const { id } = intent;
        const takesOver = !mixedChange && current !== id && deps.look.value === "expanded"
          && next && next.memberIds.length > 1 && next.representativeId === id && !deps.terminal(id);
        if (takesOver) {
          pendingRepresentative = id;
          publish(id, true);
        }
        void deps.enqueue(async () => {
          if (takesOver && pendingRepresentative === id) {
            const claim = claimReadyRepresentative();
            if (claim) {
              await claim;
              await deps.syncPreview(id);
            }
          }
          // A core may mount before a layout that ultimately fails. Only a
          // committed page can have reported readiness or be waiting for it.
          if (!awaitingCore.has(id) && (takesOver || active.value !== id || !reportedReady.has(id))) return;
          if (!pending(id)) return;
          await reconcilePresentation({ kind: "showReady", id });
        });
        break;
      }
      case "showReady": {
        const { id } = intent;
        if (!deps.ready(id) || deps.terminal(id) || (mixedChange && reportedReady.has(id))) break;
        const confirm = awaitingCore.get(id) === "confirm";
        awaitingCore.delete(id);
        return reportReady(id, confirm, true);
      }
      case "foreground": {
        if (current === null || deps.view.value !== "expanded" || !deps.foreground() || !pending(current) || !next!.noteIds.length) break;
        const visit = visitKeys.value.get(current);
        const claim = mixedChange ? intent.returned && declarePage(current, true)
          : membersOf(current).length > 1 ? legacyNotes(current) : legacyClaim(current);
        if (claim) return refresh(visit, claim, mixedChange);
        break;
      }
    }
  }

  return { active, selected, lastBrowsed, visitKeys, held, reconcilePresentation, activateInitial, claimReadyRepresentative, reportListed };
}
