<script setup lang="ts">
import { provide, watchEffect, computed, markRaw, nextTick, onBeforeUnmount, onMounted, reactive, ref, shallowReactive, shallowRef, watch } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useI18n } from "vue-i18n";
import { pendingLocalePromise } from "../i18n";
import PopupMember from "./popup/PopupMember.vue";
import { attachmentPanelReady, preloadAttachmentPanel } from "./popup/useAttachmentPreview";
import PopupRegions from "./popup/PopupRegions.vue";
import PopupHostNotice, { type HostNoticeKind } from "./popup/PopupHostNotice.vue";
import type { PopupMemberEntry } from "./popup/context";
import { usePopupAgentStatus } from "./popup/usePopupAgentStatus";
import InboxSidebar, { type DeviceAction, type MacFilterOption } from "./popup/InboxSidebar.vue";
import InboxArrivalNotice from "./popup/InboxArrivalNotice.vue";
import { resolveAgentBadgeId } from "./setup/brandBadges";
import { arrivalTiming, type ArrivalEnd, type ArrivalGeometry } from "./popup/inboxArrival";
import type { DropAim, DropReceiver, PopupScope, InboxLayout } from "./popup/usePopupCore";
import { copyToClipboard } from "../lib/clipboard";
import { isOtherMac } from "../lib/sessionMarkStore";
import type { AgentRecord, DraftSave, DropLogEntry, DropLogTarget, PopupInboxRequest, ReloadCardSnapshot, ReloadSnapshotInput } from "../lib/types";
import { cancelPopup, iosOp, openAgentConsole, openConsoleTarget, openHistory, openHistoryAsLeft, openHistorySession, openNewTask, openPath, openSettings, openTerminalPath, openTodos, openTodosAsLeft, popupDropLog, popupInboxDraft, popupInboxIdle, popupInboxInit, popupInboxReload, popupInboxReloadCommit, popupOpenTerminal, popupRemoteSeen, submitPopup } from "../lib/ipc";
import { isMac, primaryModifierPressed, primaryShortcutLabel } from "../lib/platform";
import { compareInboxRequests, inboxGroups, inboxKind, inboxTitle, nextInboxRequest, originHostKey } from "./popup/inboxQueue";
import { supersededActivation, useInboxPresentation } from "./popup/useInboxPresentation";
import { createNoteVisitFind, type NoteVisitFind } from "./popup/noteVisitFind";
import type { FindParticipant } from "./popup/useFindSession";
import { groupPages, type HeldPage, type PageRow } from "./popup/requestPageProjection";
import type { SessionTool } from "./popup/sessionTools";
import type { NativePreviewDispatch } from "./popup/useNativeAttachmentPreview";
import { useRequestPage } from "./popup/useRequestPage";
import type { MixedSendPlan } from "./popup/useMixedPageSend";
import { cancelMembers, discardCategories, totalDiscard, type PageCancelTarget } from "./popup/mixedPageCancel";
import InboxSettings from "./popup/InboxSettings.vue";
import InboxNotificationHint from "./popup/InboxNotificationHint.vue";
import { noteAcknowledgement } from "./popup/noteAcknowledgement";
import * as model from "./popup/inboxCollapse";
import type { InboxState, View } from "./popup/inboxCollapse";
import { answerTransition, listEmptyTransition, transitionClock, type CompletionFeedback, type InboxMotion, type ListEmptyPhase } from "./popup/inboxTransition";
import { formAnimation, measureMini, type FormAnimation, type FormChange } from "./popup/inboxMini";
import { acceptsFiles, DRAG, type DropReport } from "./popup/inboxDrop";
import { addedCount, createDragLog, describeIgnored, describeResult, NOTICE_MS, resultLog, type DropWords } from "./popup/dropFeedback";
import { inboxVisibleLeft } from "./popup/inboxCoordinates";
import { bodyWidthOf, previewLayoutOf, usedWidths } from "./popup/inboxPreviewLayout";
import { useInboxDrop, type DropDestination } from "./popup/useInboxDrop";
import { type Delivery, compactList, workspace, workspaceKey, workspaceTitleDrag } from "./popup/inboxWorkspace";
import { underlyingPopupOwnerId } from "./popup/usePopupSessionHistory";
import "./popup/workspace.css";

const { t } = useI18n();
const layoutReview = new URLSearchParams(location.search).get("layoutReview") === "1";
const allocation = ref<InboxLayout | null>(null);
const nativeCanvas = computed(() => !!allocation.value?.canvas);
const frozenCanvas = computed(() => !!allocation.value?.canvas && allocation.value.canvas.frozen !== false);
const rootStyle = computed(() => {
  const a = allocation.value;
  const c = a?.canvas;
  return { '--inbox-sidebar': `${listWidth.value}px`,
    '--ms': `${motionMs.value}ms`, '--mini-w': `${mini.value.width}px`, '--mini-h': `${mini.value.height}px`, '--mini-nav-h': `${mini.value.navHeight}px`,
    '--inbox-canvas-left': `${c?.left ?? 0}px`,
    // A drawer takes no column: the answer is the whole body, flexible like a window without a preview.
    '--inbox-main': c && !frozenCanvas.value && (!a?.previewWidth || a.overlay) ? 'calc(100vw - var(--inbox-canvas-left))' : `${a?.mainWidth ?? 560}px`,
    '--inbox-body-width': `${a ? bodyWidthOf(a) : 560}px`,
    '--inbox-preview': `${a?.overlay ? a.previewWidth : 0}px`,
    '--inbox-visible-left': `${inboxVisibleLeft(a)}px`,
    '--inbox-visible-width': c && !frozenCanvas.value ? 'calc(100vw - var(--inbox-visible-left))' : `${a?.frame?.width ?? 560}px`,
  };
});
const requests = ref<PopupInboxRequest[]>([]);
const sessionTitles = new Map<string, string>();
const pendingBodyStates = new Map<string, { status: string; show?: PopupInboxRequest | null }>();
const groupOrder = ref<string[]>([]);
const persistent = ref(false);
const raiseOnAsk = ref(false);
const systemNotifications = ref(false);
const newTaskSupported = ref(false);
provide(workspaceKey, persistent);
const mainOpen = ref(false);
const minimized = ref(false);
const agentStatusActive = computed(() => persistent.value && mainOpen.value && !minimized.value);
const agentStatus = usePopupAgentStatus(agentStatusActive);
const inboxSidebar = ref<InstanceType<typeof InboxSidebar> | null>(null);
watch(agentStatusActive, active => {
  if (!active) inboxSidebar.value?.closeAgentPopover();
});
const tucked = ref(false);
const drawer = ref(false);
const sidebar = ref(false);
const sidebarWidth = ref(0);
const pin = ref<boolean | null>(null);
let pinPreference = false;
let deferredPin = false;
// A manual pin ends the quiet opening even if the user unpins again later.
watch(pin, value => { if (value) deferredPin = false; }, { flush: "sync" });
// A single request has no Sidebar column, but its small window is the list: before it shrinks the list is laid out
// hidden (to be measured) and after it expanded the list fades out, both at this width.
const loneList = ref(0);
const listWidth = computed(() => sidebarWidth.value || loneList.value);
const renderedSidebar = computed(() => listWidth.value > 0);
watch(renderedSidebar, expanded => {
  if (expanded) drawer.value = false;
});
interface PreviewIntent { ownerId: string | null }
const previewIntents = shallowReactive(new Map<string, PreviewIntent>());
const holdSwitchPreview = ref<string | null>(null);
const nativePreviewSync = new Map<string, () => Promise<void>>();
const visited = ref(new Set<string>());
// "Answer later" (secondary) marks, and whether the window is the small one (docs/specs/popup-inbox-collapse.md).
const secondary = ref(new Set<string>());
const view = ref<View>("expanded");
const shifting = ref(false);
// What is painted. `view` is what the page asks of the window; `look` follows it when the native change starts, so
// the cross-fade runs with the window instead of ahead of it. The rest describes the small window's layout.
const look = ref<View>("expanded");
const settled = ref(false);
const mini = ref({ width: 0, height: 0, navHeight: 0 });
// How long the page's cross-fade takes, for the duration of a window form change only: anything else that changes the
// layout (a Sidebar appearing, a resize) happens at once, together with the native commit.
const motionMs = ref(0);
// Whether the user is in AskHuman right now; the native app-activation event keeps it current.
const appActive = ref(true);
const drafts = ref(new Set<string>());
const flashed = ref(new Set<string>());
const arriving = ref(new Set<string>());
const arrivalNotice = ref<InstanceType<typeof InboxArrivalNotice> | null>(null);
const pendingArrivals = new Set<string>();
// Readiness belongs to the request, even when another layout replaces its transaction.
const deferredArrivals = new Map<string, { show: PopupInboxRequest; strong: boolean }>();
// Newcomers whose bubble plays although their body is already open: the small window opened onto them (C4).
const shownArrivals = new Set<string>();
let hostPresented = false;
const recovered = ref(false);
const updating = ref(false);
const hostOutdated = ref(false);
const outdatedDismissed = ref(false);
const preferredPersistent = ref<boolean | null>(null);
const modeSwitchDismissed = ref(false);
const modeSwitchPending = computed(() =>
  preferredPersistent.value !== null && preferredPersistent.value !== persistent.value && requests.value.length > 0,
);
const settings = ref<InstanceType<typeof InboxSettings>>();
const settingsTarget = ref<{ address: string } | null>(null);
const settingsArrivals = ref(new Set<string>());
const newInSettings = computed(() => requests.value.filter(r => settingsArrivals.value.has(r.requestId) && !terminals.has(r.requestId)));
const reloading = ref(false);
const reloadBusy = ref(false);
const reloadFailure = ref<string | null>(null);
const showReloaded = ref(false);
// Each mounted card already receives the same daemon update state, including its initial snapshot.
const updatePending = computed(() => {
  for (const member of members.values()) {
    if (member.contexts.ctx.updatePending.value) return true;
  }
  return false;
});
const hostNotice = computed<HostNoticeKind | null>(() => {
  if (reloading.value || (persistent.value && reloadBusy.value)) return "reloading";
  if (updating.value) return "updating";
  if (persistent.value && reloadFailure.value !== null) return "reloadFailed";
  if (persistent.value && showReloaded.value) return "reloaded";
  if (hostOutdated.value && !outdatedDismissed.value) return "outdated";
  if (modeSwitchPending.value && !modeSwitchDismissed.value) return "modeSwitch";
  if (recovered.value) return "recovered";
  if (persistent.value && !hostOutdated.value && !modeSwitchPending.value && updatePending.value) return "pending";
  return null;
});
const dockedNotice = computed(() => persistent.value && (renderedSidebar.value || drawer.value) ? hostNotice.value : null);
const briefKind = computed(() => {
  const kind = hostNotice.value;
  return kind === "outdated" || kind === "modeSwitch" || kind === "pending" || kind === "reloadFailed" ? kind : null;
});
const briefTitle = computed(() => {
  if (!briefKind.value) return undefined;
  if (briefKind.value === "modeSwitch") {
    return t(persistent.value ? "popup.inbox.notice.switchClassicReady" : "popup.inbox.notice.switchNewReady");
  }
  return t(`popup.inbox.notice.${briefKind.value}`);
});
const showBriefUpdate = ref(false);
// Opening and closing the drawer must not restart the transient prompt.
watch(() => persistent.value && mainOpen.value && briefKind.value,
  (kind, _, onCleanup) => {
    showBriefUpdate.value = !!kind && !dockedNotice.value;
    if (!showBriefUpdate.value) return;
    const timer = setTimeout(() => { showBriefUpdate.value = false; }, NOTICE_MS.warn);
    onCleanup(() => clearTimeout(timer));
  });
const bodyNotice = computed(() => {
  if (dockedNotice.value) return null;
  if (persistent.value && briefKind.value && !showBriefUpdate.value) return null;
  return hostNotice.value;
});
function dismissHostNotice() {
  if (persistent.value && briefKind.value && !dockedNotice.value) showBriefUpdate.value = false;
  else if (hostNotice.value === "outdated") outdatedDismissed.value = true;
  else if (hostNotice.value === "modeSwitch") modeSwitchDismissed.value = true;
  else if (hostNotice.value === "reloadFailed") reloadFailure.value = null;
  else if (hostNotice.value === "recovered") recovered.value = false;
}
const reloadedFromHandoff = ref(false);
const error = ref("");
const notice = ref("");
// A warning (files that did not get attached, and why) stays longer and is marked; a plain notice just informs.
const noticeLevel = ref<"info" | "warn">("info");
// What happened to the request the user was on when it ended elsewhere, said on the card that took its place (spec D13).
// `placed` is where that card's title bar ends, measured when the hint appears; without a layout the CSS position holds.
const endedHint = ref<{ serial: number; id: string; source: string; placed: { left: number; top: number } | null } | null>(null);
let hintSerial = 0;
const modal = ref<{ ids: string[]; current: string | null } | null>(null);
const cancelBusy = ref(false);
const advancing = ref(false);
const continueButton = ref<HTMLButtonElement | null>(null);
const root = ref<HTMLElement | null>(null);
const scopes = new Map<string, PopupScope>();
const members = shallowReactive(new Map<string, PopupMemberEntry>());
function registerMember(member: PopupMemberEntry) {
  members.set(member.id, member);
  return () => { members.delete(member.id); };
}
// Reactive: a note that arrives while a group page is open joins it once its core can show its card.
const readyIds = reactive(new Set<string>());
const failedIds = new Set<string>();
const preparedIds = ref(new Set<string>());
const readyWaiters = new Map<string, Set<() => void>>();
const focusRestorers = new Map<string, () => void>();
// What each form holds, readable while the form exists (spec popup-draft-on-cancel D5).
const draftReaders = new Map<string, () => DraftSave | null>();
// Complete card snapshot readers for explicit lossless Popup Host reloads.
const reloadReaders = new Map<string, () => ReloadCardSnapshot | null>();
const earlyArrivals = new Set<string>();
const motion = ref<(InboxMotion & { fromVisit: string; incomingVisit: string | undefined }) | null>(null);
// Switching between requests in an expanded window (C17): the body being left fades out, then the next one fades in.
const swap = ref<{ fromVisit: string; incoming: string; incomingVisit: string | undefined; phase: "out" | "prepare" | "in" } | null>(null);
let clock: ReturnType<typeof transitionClock> | null = null;
const terminals = new Set<string>();
// Bulk cancellations ("Cancel all" / draftless close) clear the queue at once without running per-card exit motion.
const silentTerminals = new Set<string>();
// The notes of a group page that is being sent (docs/specs/agent-note-groups.md H7). Their cards stay on the page until the
// last of them has gone, so that the page leaves as one; `submitted` says every note of the page has been handed to the host.
interface BatchOrigin {
  id: string;
  visitKey: string;
  ids: readonly string[];
}
interface BatchTerminal { winner: string; completion?: CompletionFeedback }
interface CancelPlan {
  id: string;
  visitKey: string;
  order: Pick<PageRow, "sortSequence" | "sortId">;
  targets: readonly PageCancelTarget[];
}
type PageCancel = { plan: CancelPlan } & ({ phase: "confirming" } | { phase: "executing"; settled: Promise<void> }
  | { phase: "partial"; failures: Map<string, string> });
const pageCancel = shallowRef<PageCancel | null>(null);
const cancelDialog = ref<HTMLElement | null>(null);
const pageCancelCovered = computed(() => pageCancel.value !== null);
type Paging = BatchOrigin & { submitted: boolean } & ({
  kind: "notes";
} | {
  kind: "mixed";
  order: Pick<PageRow, "sortSequence" | "sortId">;
  facts: Map<string, BatchTerminal>;
} | {
  kind: "cancel";
  plan: CancelPlan;
  order: CancelPlan["order"];
  facts: Map<string, BatchTerminal>;
  result: Awaited<ReturnType<typeof cancelMembers>>;
  settle: () => void;
});
const paging = shallowRef<Paging | null>(null);
let pagingCompletion: CompletionFeedback | null = null;
const batchErrors = shallowReactive(new Map<string, string>());
const listeners: UnlistenFn[] = [];
const timers = new Set<ReturnType<typeof setTimeout>>();
const remembered = new Map<string, { element: HTMLElement; start?: number; end?: number; direction?: "forward" | "backward" | "none" }>();
let disposed = false;
let tail = Promise.resolve();
let nativePaused = false;
const ordered = computed(() => inboxGroups(requests.value, groupOrder.value, compareInboxRequests).flatMap(group => group.requests));
const { active, selected: selectedId, lastBrowsed, visitKeys, held, reconcilePresentation,
  activateInitial, claimReadyRepresentative, reportListed } = useInboxPresentation({
  // A covered workspace still owns its current visit. Visibility for receipts is checked separately.
  requests, view, look, visible: () => hostPresented && !loadingInitialSnapshot.value && look.value === "expanded"
    && view.value === "expanded" && !shifting.value && !motion.value && (!swap.value || swap.value.phase === "in"),
  selection: id => swap.value?.phase === "out" ? swap.value.incoming : motion.value?.phase === "prepare" ? motion.value.from : id,
  projection: () => projection.value, project: (pending, order, lock) => projectRows(pending, order, lock), mounted: () => mounted.value,
  reservedKeys: () => new Set([swap.value?.fromVisit, swap.value?.incomingVisit, motion.value?.fromVisit, motion.value?.incomingVisit]
    .filter((key): key is string => key !== undefined)),
  editingMember: () => pageController.editingMember(document.activeElement),
  bindVisits, terminal: id => terminals.has(id), ready: id => readyIds.has(id),
  removeEnded: id => { terminals.add(id); removeLocal(id); },
  markSeen: id => {
    if (!persistent.value) markViewed(id);
  },
  enqueue, nativeActivation, syncPreview: syncAfterActivation, foreground: () => appActive.value,
});
const projectRows = (pending: readonly PopupInboxRequest[], order: readonly string[] = groupOrder.value,
  lock: HeldPage | null = held.value) => groupPages(pending, order, lock, {
  visited: visited.value, drafts: drafts.value, secondary: secondary.value,
});
// The painted queue retains departing and submitted cards until their existing lifecycle removes them.
const projection = computed(() => projectRows(requests.value));
// Send only folded rows. A visit can hold a mixed page together while another question arrives.
const foldedRows = computed(() => Array.from(projection.value.byRowKey.values())
  .filter(row => row.memberIds.length > 1)
  .map(row => row.memberIds));
watch(foldedRows, async (rows, previous) => {
  if (JSON.stringify(rows) !== JSON.stringify(previous)) await invoke("popup_inbox_rows", { rows });
}, { flush: "post" });
const hasRemoteRequests = computed(() => requests.value.some(r => r.origin?.kind === "remote"));
const macReceivePaused = ref<Record<string, boolean>>({});
let macPeersSeq = 0;
async function refreshMacPeers() {
  if (disposed || !persistent.value || !hasRemoteRequests.value) return;
  const seq = ++macPeersSeq;
  try {
    const result = await iosOp({ op: "state" });
    if (disposed || seq !== macPeersSeq || result.kind !== "state") return;
    macReceivePaused.value = Object.fromEntries((result.state?.macPeers ?? []).map(peer => [peer.hostId, Boolean(peer.receivePaused)]));
  } catch (cause) {
    console.warn("Could not refresh inbox devices", cause);
  }
}
watch(() => persistent.value && hasRemoteRequests.value, enabled => {
  if (enabled) void refreshMacPeers();
});
const macFilter = ref<string>("all");
const macFilters = computed<MacFilterOption[]>(() => {
  if (!hasRemoteRequests.value) return [];
  const counts = new Map<string, MacFilterOption>();
  let localCount = 0;
  for (const row of projection.value.byRowKey.values()) {
    if (row.hostId) {
      const id = row.hostId;
      const cur = counts.get(id);
      if (cur) {
        cur.count++;
        if (!cur.icon && row.hostIcon) cur.icon = row.hostIcon;
      } else {
        counts.set(id, { id, label: row.hostName || id, icon: row.hostIcon, count: 1 });
      }
    } else {
      localCount++;
    }
  }
  const pills: MacFilterOption[] = [{ id: "all", label: t("popup.inbox.allMacs"), count: projection.value.byRowKey.size }];
  if (localCount > 0) pills.push({ id: "local", label: t("popup.inbox.thisMac"), count: localCount });
  for (const entry of counts.values()) pills.push(entry);
  return pills;
});
watch(macFilters, (pills) => {
  if (macFilter.value !== "all" && !pills.some(p => p.id === macFilter.value)) {
    macFilter.value = "all";
  }
});
const visibleProjects = computed(() => {
  if (macFilter.value === "all" || !hasRemoteRequests.value || view.value === "collapsed" || look.value === "collapsed") {
    return projection.value.projects;
  }
  return projection.value.projects
    .map((group) => {
      const rows = group.rows.filter((row) =>
        macFilter.value === "local" ? !row.hostId : row.hostId === macFilter.value,
      );
      if (!rows.length) return null;
      return { ...group, rows };
    })
    .filter((group): group is NonNullable<typeof group> => group !== null);
});
const pageController = useRequestPage({
  projection, active, expanded: computed(() => look.value === "expanded"),
  ready: id => readyIds.has(id),
  ended: id => terminals.has(id),
  beginSend: ids => {
    const id = active.value!;
    paging.value = { kind: "notes", id, visitKey: visitKeyOf(id)!, ids, submitted: false };
    pagingCompletion = null;
  },
  endSend: outcome => settlePaging(outcome),
  beginMixedSend,
  pending: id => !terminals.has(id) && requests.value.some(request => request.requestId === id),
  mixedSendFailed: (id, reason) => { batchErrors.set(id, t(reason === "answer" ? "popup.inbox.batchAnswerChanged" : "popup.inbox.batchMemberUnavailable")); },
});
/** The requests a list row stands for: a group's notes that have not ended (oldest first), or the request itself. */
function rowMembers(id: string) {
  return (pageController.rowFor(id)?.memberIds ?? [id]).filter(member => member === id || !terminals.has(member));
}
const mounted = computed(() => {
  const ids = new Set<string>();
  const page = pageController.page.value;
  const displayed = view.value === "expanded" ? active.value : null;
  for (const { requestId } of requests.value) {
    if (requestId === displayed || visited.value.has(requestId) || preparedIds.value.has(requestId) || page?.memberIds.includes(requestId)) {
      ids.add(requestId);
      // Even when only a hidden card is being prepared, its frame needs the row's core.
      ids.add(pageController.rowOf(requestId));
    }
  }
  return requests.value.filter(request => ids.has(request.requestId));
});
const noteVisitFinds = new Map<string, NoteVisitFind>();
const findParticipants = shallowReactive(new Map<string, FindParticipant>());
function joinNoteFind(participant: FindParticipant) {
  findParticipants.set(participant.id, participant);
  return () => { findParticipants.delete(participant.id); };
}

interface InboxVisit {
  key: string;
  representative: string;
  questionId: string | null;
  questionIsMulti: boolean;
  members: readonly PopupMemberEntry[];
}
const visits = computed<InboxVisit[]>((previous) => {
  const idsByVisit = new Map<string, Set<string>>();
  for (const { requestId } of mounted.value) {
    const key = visitKeys.value.get(requestId)!;
    const ids = idsByVisit.get(key);
    if (ids) ids.add(requestId);
    else idsByVisit.set(key, new Set([requestId]));
  }
  const priorVisits = new Map(previous?.map(visit => [visit.key, visit]));
  return Array.from(idsByVisit, ([key, ids]) => {
    const first = ids.values().next().value!;
    const row = pageController.rowFor(first);
    const entries = (row?.memberIds ?? [first]).flatMap(id => ids.has(id) && members.has(id) ? [members.get(id)!] : []);
    const prior = priorVisits.get(key);
    const logicalRepresentative = active.value !== null && ids.has(active.value) ? active.value : pageController.rowOf(first);
    // The logical representative can be published before its provider registers.
    const representative = entries.find(member => member.id === logicalRepresentative)?.id
      ?? entries.find(member => member.id === prior?.representative)?.id ?? entries[0]?.id ?? logicalRepresentative;
    const priorMembers = prior?.members;
    const questionId = row && row.noteIds.length ? row.askId : null;
    const interaction = row?.face.interaction;
    const questionIsMulti = interaction?.type === "ask" && interaction.request.questions.length > 1;
    return { key, representative, questionId, questionIsMulti,
      members: priorMembers?.length === entries.length && priorMembers.every((member, index) => member === entries[index]) ? priorMembers : entries };
  });
});
function bindVisits(keys: ReadonlyMap<string, string>, requests: readonly PopupInboxRequest[]) {
  const noteKeys = new Set<string>();
  for (const request of requests) {
    if (usesVisitFind(request)) noteKeys.add(keys.get(request.requestId)!);
  }
  const liveKeys = new Set(keys.values());
  for (const key of remembered.keys()) if (!liveKeys.has(key)) remembered.delete(key);
  for (const [key, intent] of previewIntents) {
    if (intent.ownerId === null) {
      if (!liveKeys.has(key)) previewIntents.delete(key);
      continue;
    }
    const ownerKey = keys.get(intent.ownerId)!;
    if (ownerKey === key) continue;
    previewIntents.delete(key);
    if (previewOwnerOf(ownerKey) === null) previewIntents.set(ownerKey, intent);
    else releasePreview(intent.ownerId);
  }
  for (const key of noteKeys) {
    if (noteVisitFinds.has(key)) continue;
    const participants = computed(() => {
      const visit = visits.value.find(visit => visit.key === key);
      const ordered: FindParticipant[] = [];
      if (visit) {
        // The visit lists its members in the same order as the rendered cards.
        for (const { id } of visit.members) {
          const participant = findParticipants.get(id);
          if (participant && readyIds.has(id)) ordered.push(participant);
        }
      }
      return ordered;
    });
    const shown = computed(() => view.value === "expanded" && active.value !== null && visitKeys.value.get(active.value) === key);
    noteVisitFinds.set(key, createNoteVisitFind(participants, shown));
  }
  // Two already-mounted notes can merge without remounting their cores.
  for (const { requestId } of requests) {
    const member = scopes.get(requestId)?.noteFind;
    if (member) member.session.value = noteVisitFinds.get(keys.get(requestId)!)!.session;
  }
  for (const [key, visitFind] of noteVisitFinds) {
    if (noteKeys.has(key)) continue;
    visitFind.dispose();
    noteVisitFinds.delete(key);
  }
}
function usesVisitFind(request: PopupInboxRequest) {
  const kind = inboxKind(request);
  return kind === "note" || (kind === "ask" && projection.value.byMember.get(request.requestId)!.sessionKey !== null);
}
watch([mounted, projection], () => reconcilePresentation({ kind: "registry" }), { immediate: true });
const ordinaryBlocked = computed(() => !!settingsTarget.value || !!modal.value || reloading.value || (cancelBusy.value && pageCancel.value?.phase !== "executing")
  || advancing.value || shifting.value || (!!swap.value && swap.value.phase !== "in"));
const blocked = computed(() => ordinaryBlocked.value || pageCancelCovered.value);
const cancelTargets = computed(() => {
  const current = pageCancel.value;
  if (!current) return [];
  if (current.phase === "partial") return current.plan.targets.filter(({ id }) => current.failures.has(id));
  return current.plan.targets.filter(({ id }) => requests.value.some(request => request.requestId === id));
});
const cancelLosses = computed(() => totalDiscard(cancelTargets.value.map(target => target.summary)));
const lossCategories = computed(() => discardCategories.filter(category => cancelLosses.value[category] > 0));
const cancelNoteCount = computed(() => cancelTargets.value.filter(target => target.acknowledgement).length);
// Whether any request is still waiting (a Note is one like any other, C48); when none is, the expanded window is a "peek" (C27).
const hasPrimary = computed(() => requests.value.some(r => !secondary.value.has(r.requestId)));
const compact = computed(() => persistent.value ? compactList(projection.value.projects, droppableRows.value) : null);
const workspaceExpanded = computed(() => mainOpen.value && !minimized.value);
const workspaceFront = computed(() => workspaceExpanded.value && appActive.value);
const filterDots = computed(() => {
  const ids = new Set<string>();
  if (persistent.value && macFilter.value !== "all") {
    for (const group of projection.value.projects) {
      const host = group.hostId ?? "local";
      if (host !== macFilter.value && group.rows.some(r => r.unread)) ids.add(host);
    }
  }
  return ids;
});
const listUnread = computed(() => visibleProjects.value.some(group => group.rows.some(r => r.unread)) || filterDots.value.size > 0);
const previewOnly = computed(() => persistent.value && !!allocation.value?.previewWidth && allocation.value.mainWidth <= 1);
let updatingList: Promise<unknown> = Promise.resolve();
function updateCompact(arrival: string | null = null, delivery?: Delivery, reopenInPlace = false) {
  const list = compact.value;
  if (!list) return;
  updatingList = updatingList.catch(() => {}).then(() => {
    if (disposed || !persistent.value) return;
    return workspace({
      kind: "update", list, arrival, delivery, expanded: workspaceExpanded.value, animate: !reducedMotion(),
      ...(reopenInPlace ? { reopenInPlace: true } : {}),
    });
  });
  return updatingList;
}

function markViewed(id: string) {
  if (visited.value.has(id)) return;
  visited.value.add(id);
  if (requests.value.find(r => r.requestId === id)?.origin?.kind === "remote") void popupRemoteSeen(id).catch(() => {});
}
function readCurrentPage() {
  if (!persistent.value || !workspaceFront.value || !active.value || drawer.value || previewOnly.value
    || loadingInitialSnapshot.value || blocked.value || !readyIds.has(active.value)) return;
  for (const member of rowMembers(active.value)) {
    if (readyIds.has(member)) markViewed(member);
  }
}
watchEffect(() => { if (persistent.value) readCurrentPage(); }, { flush: "post" });

function setWorkspace(enabled: boolean) {
  clearListEmptyPhase();
  clearArrivingFromEmpty();
  persistent.value = enabled;
  if (!enabled) settingsTarget.value = null;
  pin.value = enabled ? false : null;
  sidebar.value = enabled && localStorage.getItem("askhuman.inbox.sidebar") !== "hidden";
  mainOpen.value = false;
  tucked.value = false;
  drawer.value = false;
  sidebarWidth.value = 0;
  allocation.value = null;
  lastLayoutRequest = null;
}
function toggleSidebar() {
  if (drawer.value) { drawer.value = false; return; }
  if (!renderedSidebar.value && sidebar.value) { drawer.value = true; return; }
  void enqueue(async () => {
    sidebar.value = !sidebar.value;
    localStorage.setItem("askhuman.inbox.sidebar", sidebar.value ? "shown" : "hidden");
    await geometry();
    if (sidebar.value && !renderedSidebar.value) drawer.value = true;
  });
}
function markWorkspaceOpen() {
  mainOpen.value = true;
  minimized.value = false;
  tucked.value = false;
}
async function revealWorkspace() {
  miniPeek = null;
  if (!allocation.value) await geometry();
  await workspace({ kind: "reveal" });
  markWorkspaceOpen();
  await nextTick();
  if (settingsTarget.value) return;
  if (pageCancel.value) focusCancelDialog();
  else if (modal.value) continueButton.value?.focus();
  else if (active.value && !document.activeElement?.closest("[data-inbox-request]")) restoreFocus(active.value);
  readCurrentPage();
}
function beginSettings(address: string) {
  if (!settingsTarget.value) {
    rememberFocus();
    drawer.value = false;
    drop.reset();
    pageController.stopSpeech();
  }
  if (!settingsTarget.value || address) settingsTarget.value = { address };
}
async function showSettings(address: string) {
  if (!persistent.value || reloading.value) return;
  beginSettings(address);
  await nextTick();
  if (active.value) await syncPresentedPreview(active.value);
  await revealWorkspace();
}
async function leaveSettings(view = false, restart = false) {
  if (!settingsTarget.value) return true;
  if (!await settings.value?.prepareClose()) return false;
  const target = view ? newInSettings.value[0]?.requestId : undefined;
  settingsTarget.value = null;
  settingsArrivals.value.clear();
  if (hasRemoteRequests.value) void refreshMacPeers();
  await workspace({ kind: "settingsClosed" });
  await nextTick();
  if (persistent.value) {
    if (target) await openWorkspaceTarget(target);
    else {
      if (active.value) await syncPresentedPreview(active.value);
      if (pageCancel.value) focusCancelDialog();
      else if (modal.value) continueButton.value?.focus();
      else if (active.value) restoreFocus(active.value);
    }
  }
  if (restart) await requestHostReload();
  return true;
}
async function closeWorkspace() {
  rememberFocus();
  pageController.stopSpeech();
  miniPeek = null;
  const hasPending = requests.value.some(r => !terminals.has(r.requestId));
  tucked.value = hasPending;
  await updateCompact();
  await workspace({ kind: "close" });
  mainOpen.value = false;
  drawer.value = false;
}
async function openAgentFromPopover(hostId: string, sessionId: string) {
  drawer.value = false;
  await nextTick();
  return openConsoleTarget(hostId, sessionId);
}
async function openAgentsWindowNeutral() {
  drawer.value = false;
  await nextTick();
  return openConsoleTarget();
}
async function openNewTaskFromPopover() {
  drawer.value = false;
  await nextTick();
  return openNewTask();
}
async function openWorkspaceTool(tool: "agents" | "todos" | "history" | "settings") {
  const id = active.value;
  const ctx = id ? members.get(id)?.contexts.ctx : null;
  drawer.value = false;
  await nextTick();
  if (tool === "settings") return openSettings();
  if (tool === "agents") {
    if (ctx?.agentConsoleAvailable.value) return ctx.openAgentConsoleWindow();
    return openConsoleTarget();
  }
  // History and Todos open as they were left. The buttons in the heading of the page are what open them on its session
  // or project (a list row's menu does too).
  if (tool === "history") return openHistoryAsLeft();
  return openTodosAsLeft();
}
async function onDeviceAction(action: DeviceAction, hostId: string, label: string) {
  if (action === "agents" || action === "settings") {
    drawer.value = false;
    await nextTick();
    if (action === "agents") return openConsoleTarget(hostId);
    return openSettings(hostId === "local" ? "remote/ios#channel-ios" : "remote/ios#ios-macs");
  }
  const paused = action === "pause";
  macPeersSeq += 1;
  try {
    await iosOp({ op: "macSetReceivePaused", hostId, paused });
    macPeersSeq += 1;
    if (disposed) return;
    macReceivePaused.value = { ...macReceivePaused.value, [hostId]: paused };
    say(t(paused ? "popup.workspace.devicePaused" : "popup.workspace.deviceResumed", { name: label }));
  } catch (cause) {
    if (disposed) return;
    console.warn("Could not update inbox device", cause);
    say(t("popup.workspace.deviceActionFailed"), "warn");
    void refreshMacPeers();
  }
}
// What the page says when one of those tools fails; the others open a window, which says for itself that it did not open.
const ROW_TOOL_FAILURE: Partial<Record<SessionTool, string>> = {
  terminal: "sourceInfo.terminalFailed", folder: "popup.sessionTools.folderFailed", copyId: "popup.sessionTools.copyFailed",
};
async function openAgentRowTool(tool: SessionTool, record: AgentRecord) {
  const sessionId = record.sessionId.trim();
  const cwd = record.cwd?.trim();
  if (tool !== "copyId") {
    drawer.value = false;
    await nextTick();
  }
  try {
    if (tool === "console") await openConsoleTarget(record.hostId ?? "local", sessionId);
    else if (tool === "history") await openHistorySession(record.kind, sessionId);
    else if (tool === "copyId") {
      const ok = await copyToClipboard(sessionId);
      say(t(ok ? "popup.sessionTools.copied" : "popup.sessionTools.copyFailed"), ok ? "info" : "warn");
    } else if (cwd && !isOtherMac(record.hostId)) {
      if (tool === "todos") await openTodos(cwd);
      else if (tool === "folder") await openPath(cwd);
      else await openTerminalPath(cwd);
    }
  } catch (cause) {
    console.warn("agent session tool failed", tool, cause);
    const failure = ROW_TOOL_FAILURE[tool];
    if (failure) say(t(failure), "warn");
  }
}
// The general actions of a list row's right-click menu (docs/specs/persistent-popup-inbox.md). Each one is addressed by the
// request the row shows, so the row need not be the open one; the menu offers only what that request can do (sessionTools.ts).
async function openRowTool(tool: SessionTool, id: string) {
  const row = pageController.rowFor(id);
  if (!row) return;
  const { face, faceId } = row;
  if (tool !== "copyId") drawer.value = false;
  try {
    if (tool === "console") await (row.hostId ? openConsoleTarget(row.hostId, face.agentSessionId) : openAgentConsole(faceId));
    else if (tool === "history") await openHistory(faceId);
    else if (tool === "todos") await openTodos(face.project);
    else if (tool === "folder") await openPath(face.project, faceId);
    else if (tool === "terminal") await popupOpenTerminal(faceId, "project");
    else {
      await navigator.clipboard.writeText(face.agentSessionId?.trim() ?? "");
      say(t("popup.sessionTools.copied"));
    }
  } catch (cause) {
    console.warn("session tool failed", tool, cause);
    const failure = ROW_TOOL_FAILURE[tool];
    if (failure) say(t(failure), "warn");
  }
}
function openFromList(id: string) {
  if (!requests.value.some(r => r.requestId === id && !terminals.has(id))) return;
  drawer.value = false;
  choose(id);
}

const snapshot = computed(() => requests.value.filter(r => modal.value?.ids.includes(r.requestId)));
const newAfterModal = computed(() => requests.value.filter(r => !modal.value?.ids.includes(r.requestId)).length);
// "Current" is what the window shows: a group's page is all of its notes.
const currentSnapshot = computed(() => {
  const current = modal.value?.current;
  const page = current ? pageController.rowFor(current)?.memberIds ?? [current] : [];
  return snapshot.value.filter(r => page.includes(r.requestId));
});
function later(fn: () => void, ms: number) {
  const timer = setTimeout(() => { timers.delete(timer); if (!disposed) fn(); }, ms);
  timers.add(timer);
  return timer;
}
const listEmptyPhase = ref<ListEmptyPhase | null>(null);
const arrivingGroup = ref<string | null>(null);
let listEmptyTimer: ReturnType<typeof setTimeout> | undefined;
let arrivingTimer: ReturnType<typeof setTimeout> | undefined;

function clearListEmptyPhase() {
  if (listEmptyTimer !== undefined) {
    clearTimeout(listEmptyTimer);
    timers.delete(listEmptyTimer);
    listEmptyTimer = undefined;
  }
  listEmptyPhase.value = null;
}
function setListEmptyPhase(phase: ListEmptyPhase, ms: number) {
  clearListEmptyPhase();
  listEmptyPhase.value = phase;
  listEmptyTimer = later(clearListEmptyPhase, ms);
}
function clearArrivingFromEmpty() {
  if (arrivingTimer !== undefined) {
    clearTimeout(arrivingTimer);
    timers.delete(arrivingTimer);
    arrivingTimer = undefined;
  }
  arrivingGroup.value = null;
}
function startArrivingFromEmpty(group: string) {
  clearArrivingFromEmpty();
  arrivingGroup.value = group;
  arrivingTimer = later(clearArrivingFromEmpty, listEmptyTransition.arrive);
}
watch([renderedSidebar, drawer], ([rendered, open]) => {
  if (!rendered && !open) {
    clearListEmptyPhase();
    clearArrivingFromEmpty();
  }
});
function unreadArrival(id: string) {
  return (!visited.value.has(id) || shownArrivals.has(id)) && !terminals.has(id) && requests.value.some(request => request.requestId === id);
}
function cancelArrival(id: string) {
  pendingArrivals.delete(id); arriving.value.delete(id); flashed.value.delete(id); shownArrivals.delete(id);
  arrivalNotice.value?.cancel(id);
}
function arrivalSettled(id: string, reason: ArrivalEnd) {
  pendingArrivals.delete(id); arriving.value.delete(id);
  const due = unreadArrival(id);
  shownArrivals.delete(id);
  if (reason !== "landed" || !due) return;
  flashed.value.add(id);
  later(() => flashed.value.delete(id), arrivalTiming.land);
}
// A note that joins a group arrives at the group's row.
function arrivalRow(id: string) {
  return root.value?.querySelector<HTMLElement>(`[data-inbox-row="${CSS.escape(pageController.rowOf(id))}"]`);
}
// Rows under the heading or tools are inside the scroller but outside the visible list.
function navigationViewport(nav: HTMLElement) {
  const { left, top, right, bottom } = nav.getBoundingClientRect();
  const style = getComputedStyle(nav);
  return { left, top: top + (parseFloat(style.scrollPaddingTop) || 0), right, bottom: bottom - (parseFloat(style.scrollPaddingBottom) || 0) };
}
function rowCenter(id: string) {
  const row = arrivalRow(id);
  const scroller = row?.closest<HTMLElement>(".inbox-navigation");
  const nav = scroller && navigationViewport(scroller);
  const dot = (row?.querySelector(".inbox-avatar") ?? row?.querySelector(".inbox-dot"))?.getBoundingClientRect();
  if (!row || !nav || !dot?.width) return null;
  const x = dot.left + dot.width / 2, y = dot.top + dot.height / 2;
  if (x - 5 < nav.left || x + 5 > nav.right || y - 5 < nav.top || y + 5 > nav.bottom) return null;
  return { x, y, row, nav };
}
function revealArrivalRow(id: string) {
  const row = arrivalRow(id), nav = row?.closest<HTMLElement>(".inbox-navigation");
  if (!row || !nav) return;
  const r = row.getBoundingClientRect(), n = navigationViewport(nav);
  // Change only the navigation scroll offset; scrollIntoView can move the answer.
  if (r.top < n.top) nav.scrollTop += r.top - n.top;
  else if (r.bottom > n.bottom) nav.scrollTop += r.bottom - n.bottom;
}
function workspaceLanding(id: string) {
  const settings = document.querySelector(".inbox-settings .settings-arrivals button");
  const row = !settingsTarget.value && !settings && (renderedSidebar.value || drawer.value) && rowCenter(id);
  if (row) return row;
  const entry = settings ?? root.value?.querySelector(".workspace-counts, .workspace-toggle")
    ?? root.value?.querySelector(`[data-inbox-request="${CSS.escape(active.value ?? "")}"] .workspace-back`);
  const box = entry?.getBoundingClientRect();
  if (box?.width) return { x: box.left + box.width / 2, y: box.top + box.height / 2 };
}
async function aimWorkspace(ids: string[]) {
  // The transparent window animates even when the inbox WebView is covered.
  if (!persistent.value || !workspaceExpanded.value) return;
  const live = ids.filter(id => !terminals.has(id) && requests.value.some(r => r.requestId === id));
  for (const id of live) {
    if (!arriving.value.has(id)) revealArrivalRow(id);
    arriving.value.add(id);
    shownArrivals.add(id);
  }
  const left = inboxVisibleLeft(allocation.value);
  const preview = root.value?.querySelector(".attachment-preview.drawer:not(.drawer-card-leave-active)")?.getBoundingClientRect();
  const targets = live.flatMap(id => {
    const target = workspaceLanding(id);
    if (!target) { cancelArrival(id); return []; }
    // The native window excludes the offscreen WebView canvas reserve.
    const point = { id, x: target.x - left, y: target.y };
    if ("row" in target) {
      const box = target.row.getBoundingClientRect();
      const top = Math.max(box.top, target.nav.top);
      const height = Math.min(box.bottom, target.nav.bottom) - top;
      const right = preview?.width ? Math.min(box.right, preview.left) : box.right;
      const width = right - box.left;
      if (width >= 20 && height >= 20) {
        // Keep the avatar in place when the top of a scrolled row is clipped.
        const clipTop = top - box.top;
        return [{ ...point, row: { x: box.left - left, y: top, width, height }, ...(clipTop && { clipTop }) }];
      }
    }
    return [point];
  });
  if (targets.length) await workspace({ kind: "fly", targets });
}
function retargetWorkspace() {
  if (persistent.value && arriving.value.size) void aimWorkspace([...arriving.value]);
}
watch([allocation, drawer, macFilter, settingsTarget], retargetWorkspace, { flush: "post" });
function measureArrival(id: string): ArrivalGeometry | null {
  if (!unreadArrival(id) || !root.value) return null;
  const center = rowCenter(id);
  if (!center) return null;
  const { x, y } = center;
  const sidebarBounds = root.value.querySelector(".inbox-sidebar")?.getBoundingClientRect();
  const main = view.value === "collapsed" ? sidebarBounds
    : root.value.querySelector<HTMLElement>(`[data-inbox-request="${CSS.escape(active.value ?? "")}"] .popup-main`)?.getBoundingClientRect();
  if (!main?.width || !sidebarBounds) return null;
  const bounds = root.value.getBoundingClientRect();
  return {
    origin: { x: (sidebarBounds.left + main.right) / 2 - bounds.left, y: (main.top + main.bottom) / 2 - bounds.top - 10 },
    target: { x: x - bounds.left, y: y - bounds.top },
  };
}
function flushArrivals() {
  if (!hostPresented || document.hidden || advancing.value || !arrivalNotice.value) return;
  for (const id of [...pendingArrivals]) {
    pendingArrivals.delete(id);
    if (!unreadArrival(id)) { cancelArrival(id); continue; }
    revealArrivalRow(id);
    const req = requests.value.find(r => r.requestId === id);
    void arrivalNotice.value.play(id, resolveAgentBadgeId(req?.agentKind));
  }
}
watch(advancing, () => { void nextTick(flushArrivals); });
function enqueue(fn: () => Promise<unknown>) {
  tail = tail.then(async () => {
    try {
      if (!disposed) await fn();
    } finally {
      // An activation may finish without a layout or an explicit preview sync.
      nativePaused = false;
    }
  }).catch(e => {
    if (disposed) return;
    // Superseded or expired geometry is an internal coordination result. Native
    // diagnostics retain its cause; it does not tell the user what action to take.
    if (String(e) === "preview geometry changed") return;
    error.value = String(e);
  });
  return tail;
}
function rememberFocus() {
  if (!active.value) return;
  const element = document.activeElement;
  if (!(element instanceof HTMLElement) || !element.closest(`[data-inbox-request="${CSS.escape(active.value)}"]`)) return;
  const editor = element instanceof HTMLTextAreaElement || element instanceof HTMLInputElement ? element : null;
  remembered.set(presentedVisit()!, { element, start: editor?.selectionStart ?? undefined, end: editor?.selectionEnd ?? undefined,
    direction: editor?.selectionDirection ?? undefined });
}
function settleReady(id: string) { readyWaiters.get(id)?.forEach(resolve => resolve()); readyWaiters.delete(id); }
async function prepareRequest(id: string, timer: ReturnType<typeof transitionClock>) {
  if (terminals.has(id) || timer.cancelled) return;
  preparedIds.value.add(id);
  await nextTick();
  if (readyIds.has(id) || failedIds.has(id) || terminals.has(id) || timer.cancelled) return;
  await new Promise<void>(resolve => {
    const finish = () => { off(); readyWaiters.get(id)?.delete(finish); resolve(); };
    const off = timer.onCancel(finish);
    const waiters = readyWaiters.get(id) ?? new Set<() => void>();
    waiters.add(finish); readyWaiters.set(id, waiters);
  });
}
function restoreFocus(id: string) {
  if (settingsTarget.value) return;
  const saved = remembered.get(visitKeyOf(id)!);
  if (saved?.element.isConnected && saved.element.closest(`[data-inbox-request="${CSS.escape(id)}"]`)) {
    pageController.focusBack(saved.element);
    if (saved.element instanceof HTMLTextAreaElement || saved.element instanceof HTMLInputElement) {
      if (saved.start !== undefined) saved.element.setSelectionRange(saved.start, saved.end ?? saved.start, saved.direction);
    }
  } else {
    // On a group page the field that takes the focus is the open card's, whichever note that is.
    const page = pageController.page.value;
    focusRestorers.get(page?.representativeId === id && page.askId === null ? pageController.openId.value ?? id : id)?.();
  }
}
// Files dragged over the window (docs/specs/popup-inbox-collapse.md C28–C32): one window-level controller routes them to any
// request. Each request's core lends it a receiver, and shows what the pointer would drop onto in the request.
const receivers = new Map<string, DropReceiver>();
/** A window change the drag controller started after its drag had left the window (the button is still down). */
let carrying = false;
// The requests the drag can drop onto: not one it cannot put files in, and not the one an attachment is being dragged out of (R17).
// (Typed outright: the controller below reads this set, and this reads the controller.)
const droppable = computed<Set<string>>(() => new Set(requests.value
  .filter(r => acceptsFiles(r) && !terminals.has(r.requestId) && r.requestId !== drop.source.value)
  .map(r => r.requestId)));
const droppableRows = computed<ReadonlySet<string>>(() => new Set(projection.value.projects.flatMap(project => project.rows
  .filter(row => droppable.value.has(pageController.dropMember(row.representativeId)))
  .map(row => row.representativeId))));
/** The request one of whose own attachments is being dragged out of the window, if any. */
function draggingOutOf(): string | null {
  for (const [id, receiver] of receivers) if (receiver.draggingOut()) return id;
  return null;
}
// Every drag of the window leaves a line in the diagnostic log, and a drop that adds nothing says why (dropFeedback.ts).
const dragLog = createDragLog(entry => { void popupDropLog(entry); }, () => ({ view: view.value, requestId: active.value }));
const dropWords = (): DropWords => ({ t, mac: isMac, paste: primaryShortcutLabel("v") });
function shortTitle(request: PopupInboxRequest) {
  const full = inboxTitle(request) || t("popup.inbox.untitled");
  return full.length > 28 ? `${full.slice(0, 28)}…` : full;
}
/** The controller's word on a drag: its start and end go to the log; a drop turned away also goes to the user. */
function reportDrop(report: DropReport) {
  if (report.kind === "seen") {
    dragLog.seen(report.from, report.paths, { ...(report.ignored ? { outcome: report.ignored } : {}), ...(report.own ? { own: true } : {}) });
    return;
  }
  if (report.kind === "leave") { dragLog.left(); springBackMini(); return; }
  dragLog.end();
  if (report.reason !== "own_drag_out" && report.reason !== "no_target") {
    const request = requests.value.find(r => r.requestId === report.id);
    const told = describeIgnored(report.reason, dropWords(), request ? shortTitle(request) : undefined);
    say(told.text, told.level);
  }
  dragLog.send({ action: "drop", paths: report.paths, outcome: report.reason, target: report.target, requestId: report.id, ...(report.own ? { own: true } : {}) });
}
const drop = useInboxDrop({
  root: () => root.value, layout: () => allocation.value, view: () => view.value, active: () => active.value,
  blocked: () => blocked.value, fallback: () => model.defaultOpenTarget(collapseState()),
  noteCardAt: pageController.noteCardAt,
  destination: hit => {
    if (hit.kind === "card") return { id: hit.id, question: hit.question };
    const id = pageController.dropMember(hit.id);
    // A receiver that has never been mounted starts at its first question.
    return { id, question: receivers.get(id)?.currentQuestion() ?? 0 };
  },
  accepts: id => !terminals.has(id) && droppable.value.has(id),
  draggingOut: draggingOutOf,
  receiver: id => receivers.get(id),
  open: id => enqueue(() => openForDrag(id)),
  deliver: deliverDrop, report: reportDrop,
  // The drag has left the window but still holds the button: the shrink must not wait for it to come up.
  springBack: () => { void enqueue(async () => { carrying = true; try { await peekShrink(); } finally { carrying = false; } }); },
  fail: e => { error.value = String(e); dragLog.send({ action: "error" }); },
});
watch(compact, list => { if (list && !loadingInitialSnapshot.value) void updateCompact(); }, { flush: "post" });
const visitKeyOf = (id: string | null) => id === null ? undefined : visitKeys.value.get(id);
const previewOwnerOf = (key: string | undefined) => key === undefined ? null : previewIntents.get(key)?.ownerId ?? null;
const presentedVisit = () => visitKeyOf(active.value);
const presentedPreviewOwner = () => view.value === "expanded" ? previewOwnerOf(presentedVisit()) : null;

function releasePreview(id: string) {
  members.get(id)?.contexts.ctx.stopPreview(true);
}

function beginSwitchPreviewHold(fromVisit: string | undefined, targetId: string) {
  if (!persistent.value) return { switched: false, held: null as string | null };
  const targetVisit = visitKeyOf(targetId);
  const switched = targetVisit !== fromVisit;
  // Hold the incoming visit's preview across layout preparation unless the window already holds
  // an outside side-by-side split (which the switch keeps). Otherwise an overlay from the previous
  // visit could mount on the incoming visit before native declines to restore it (D150).
  const current = allocation.value;
  const alreadyBeside = !!current && current.previewWidth > 0 && !current.overlay && !previewOnly.value;
  const held = switched && targetVisit !== undefined && previewOwnerOf(targetVisit) !== null && !alreadyBeside
    ? targetVisit : null;
  if (held !== null) holdSwitchPreview.value = held;
  return { switched, held };
}

function clearSwitchPreviewHold(held: string | null) {
  if (held !== null && holdSwitchPreview.value === held) holdSwitchPreview.value = null;
}

function nativeSyncTarget(representative: string) {
  return previewOwnerOf(visitKeyOf(representative)) ?? representative;
}

function incomingPreviewTarget() {
  const answer = motion.value;
  const pageSwap = swap.value;
  const incoming = answer?.incoming && (answer.phase === "prepare" || answer.phase === "in")
    ? answer.incoming
    : pageSwap && pageSwap.phase !== "out" ? pageSwap.incoming : null;
  if (incoming === null || visitKeyOf(incoming) !== presentedVisit()) return null;
  return nativeSyncTarget(incoming);
}

let nativeSurfaceId: string | null = null;
let nativePending: Promise<void> | undefined;
const dispatchNativePreview: NativePreviewDispatch = (requestId, prepare) => {
  const mayShow = !nativePaused;
  const send = async () => {
    const update = prepare();
    if (!update) return;
    if (update.index === null) {
      if (nativeSurfaceId !== requestId) return;
    } else {
      const presented = presentedPreviewOwner();
      if (!mayShow || nativePaused || disposed || presented === null || underlyingPopupOwnerId(requestId) !== presented) return;
    }
    nativeSurfaceId = update.index === null ? null : requestId;
    await invoke("popup_preview_native", { ...update });
  };
  // The host's native version slot changes owners. An old hide must settle before the
  // new owner's show, and callbacks from a retired surface must never touch that slot.
  const operation = nativePending ? nativePending.then(send) : send();
  const settled = operation.catch(() => {}).finally(() => {
    if (nativePending === settled) nativePending = undefined;
  });
  nativePending = settled;
  return operation;
};

function nativeActivation(send: () => Promise<void>) {
  if (!isMac) return send();
  nativePaused = true;
  const activate = () => {
    const activation = send();
    // Activation itself hides the host surface before changing the active request.
    void activation.then(() => { nativeSurfaceId = null; }, () => {});
    return activation;
  };
  return nativePending ? nativePending.then(activate) : activate();
}

function syncPresentedPreview(representative: string) {
  nativePaused = true;
  const sync = () => {
    nativePaused = false;
    if (disposed || active.value !== representative) return;
    return nativePreviewSync.get(nativeSyncTarget(representative))?.();
  };
  return nativePending ? nativePending.then(sync) : sync();
}

// A representative change can invalidate either its arrival layout or a later reconciliation.
let layoutInvalidated = false;
async function syncAfterActivation(id: string) {
  if (layoutInvalidated) await geometry();
  else await syncPresentedPreview(id);
}

let pendingPreviewResize: (() => boolean) | undefined;
let ignoredPreviewResizeRevision = -1;

async function requestPreview(id: string, open: boolean, extent?: number, finished = true) {
  const key = visitKeyOf(id);
  if (key === undefined) throw "preview geometry changed";
  const previous = previewOwnerOf(key);
  const resize = extent !== undefined;
  let intent = previewIntents.get(key);
  if (resize && previous !== id) {
    // A single-card delegate can request its split directly.
    if (previous !== null || rowMembers(id).length !== 1 || presentedVisit() !== key) throw "preview geometry changed";
  } else if (!open && previous !== id) throw "preview geometry changed";
  if (!resize || previous === null) {
    intent = { ownerId: open ? id : null };
    previewIntents.set(key, intent);
    if (open && previous !== null && previous !== id) releasePreview(previous);
  }
  const stillCurrent = () => visitKeyOf(id) === key && presentedVisit() === key && view.value === "expanded"
    && !terminals.has(id) && previewIntents.get(key) === intent;
  // Keep the current surface and native frame until the panel and its CSS are ready.
  // Loading outside the layout queue also lets a close or another visit proceed immediately.
  if (open && !resize && !attachmentPanelReady()) {
    try {
      await preloadAttachmentPanel();
    } catch (error) {
      if (previewIntents.get(key) !== intent) throw "preview geometry changed";
      previewIntents.delete(key);
      releasePreview(id);
      throw error;
    }
  }
  let result: InboxLayout | undefined;
  await enqueue(async () => {
    if (!stillCurrent()) return;
    if (extent === undefined) {
      result = await geometry();
    } else {
      pendingPreviewResize = stillCurrent;
      try {
        const resized = await invoke<InboxLayout>("popup_inbox_resize_preview", { requestId: id, mainExtent: extent, finished });
        if (!stillCurrent()) ignoredPreviewResizeRevision = resized.revision;
        else if (!allocation.value || resized.revision >= allocation.value.revision) allocation.value = result = resized;
      } finally { pendingPreviewResize = undefined; }
    }
  });
  if (!result || !stillCurrent()) throw "preview geometry changed";
  return previewLayoutOf(result);
}

function scopeFor(id: string): PopupScope {
  let scope = scopes.get(id);
  if (!scope) {
    const request = requests.value.find(request => request.requestId === id)!;
    const kind = inboxKind(request);
    const visitFind = usesVisitFind(request)
      ? noteVisitFinds.get(visitKeys.value.get(id)!) : undefined;
    scope = markRaw<PopupScope>({ layout: allocation, requestId: id,
      remote: computed(() => request.origin?.kind === "remote"),
      blocked: computed(() => {
        const origin = requests.value.find(r => r.requestId === id)?.origin;
        return (persistent.value && !mainOpen.value) || ordinaryBlocked.value || (origin?.kind === "remote" && origin.bodyState !== "ready");
      }), pin,
      // Every card of an open group page is live, not only the one that stands for the page.
      active: computed(() => view.value === "expanded" && (active.value === id || (visitKeyOf(id) !== undefined && visitKeyOf(id) === presentedVisit()))),
      windowInput: computed(() => active.value === id && (pageController.page.value?.askId !== id || readyIds.has(id))),
      group: pageController.linkFor(id),
      groupKind: kind === "note" || kind === "ask" ? kind : undefined,
      batchError: computed(() => batchErrors.get(id)),
      mixedPageSending: computed(() => paging.value?.kind === "mixed" && paging.value.visitKey === visitKeyOf(id)),
      clearBatchError: () => { batchErrors.delete(id); },
      pageCancelCovered,
      pageCancelError: computed(() => pageCancel.value?.phase === "partial" ? pageCancel.value.failures.get(id) : undefined),
      canCancelPage: () => !!pageController.cancellationMembers(id),
      cancelPage: () => requestPageCancel(id),
      noteFind: visitFind && {
        session: shallowRef(visitFind.session), join: joinNoteFind,
        previewOwned: computed(() => previewOwnerOf(visitKeyOf(id)) === id),
      },
      dropReceiver: receiver => { if (receiver) receivers.set(id, receiver); else receivers.delete(id); },
      // The sidebar lights its own rows. Card and background hits light different surfaces.
      dropAim: computed<DropAim | null>(() => {
        const aim = drop.aim.value;
        return aim && aim.destination.id === id && aim.hit.kind !== "row"
          ? { question: aim.destination.question, card: aim.hit.kind === "card" } : null;
      }),
      completion: computed(() => motion.value?.from === id ? motion.value.completion : null),
      nativePreviewBlocked: computed(() => {
        // An incoming surface can bypass the transition, but it would cover a close dialog or mini list.
        if (settingsTarget.value || drawer.value || modal.value || cancelBusy.value || view.value === "collapsed") return true;
        const incoming = incomingPreviewTarget();
        return incoming === null ? blocked.value : incoming !== id && (blocked.value || previewWanted());
      }),
      dispatchNativePreview,
      mayCancelPreviewRead: () => {
        const owner = presentedPreviewOwner();
        return owner === null || owner === id;
      },
      // A group's notes are set aside together, so the page's footer reads the row.
      secondary: computed(() => pageController.rowFor(id)?.allLater ?? secondary.value.has(id)),
      markLater: persistent.value ? undefined : () => markLater(id),
      unmarkLater: persistent.value ? undefined : () => unmarkLater(id),
      shrinkWindow,
      restoreFocus: restore => { if (restore) focusRestorers.set(id, restore); else focusRestorers.delete(id); },
      draftReader: reader => { if (reader) draftReaders.set(id, reader); else draftReaders.delete(id); },
      reloadReader: reader => { if (reader) reloadReaders.set(id, reader); else reloadReaders.delete(id); },
      reloaded: reloadedFromHandoff,
      updateNoteReplyMode: mode => {
        const interaction = requests.value.find(r => r.requestId === id)?.interaction;
        if (interaction?.type === "ask") interaction.request.replyMode = mode;
      },
      failed: () => { failedIds.add(id); settleReady(id); },
      sending: () => {
        // The sending scope prepares the following raw request, including one on the same page.
        const next = nextInboxRequest(ordered.value, id, terminals);
        if (next) for (const member of rowMembers(next)) preparedIds.value.add(member);
      },
      ready: () => {
        readyIds.add(id); settleReady(id);
        reconcilePresentation({ kind: "ready", id });
      },
      close: closeInbox,
      preview: (open, extent, finished) => requestPreview(id, open, extent, finished),
      draft: (_: string, hasDraft: boolean) => { if (hasDraft) drafts.value.add(id); else drafts.value.delete(id); },
      nativePreviewSync: sync => { if (sync) nativePreviewSync.set(id, sync); else nativePreviewSync.delete(id); },
    });
    scopes.set(id, scope);
  }
  return scope;
}
function previewWanted() {
  return previewOwnerOf(presentedVisit()) !== null && attachmentPanelReady();
}
// What a layout transaction changes about the window form: the small window's size, how the change is animated, and
// what to do the moment native starts it (the page's cross-fade starts with the window, not ahead of it).
interface Form {
  collapsed?: { width: number; height: number };
  animation?: FormAnimation;
  started?: () => void;
  avoidInWindowPreview?: boolean;
}
let lastLayoutRequest: { sidebar: boolean; preview: boolean; collapsed: boolean } | null = null;
async function pinCurrentCanvas(current: InboxLayout): Promise<InboxLayout | null> {
  if (!current.canvas || frozenCanvas.value) return null;
  // Pin the currently used widths before native expands the offscreen viewport. The
  // main canvas origin remains identical in both layouts, including the handoff frame.
  const main = root.value?.querySelector<HTMLElement>(`[data-inbox-request="${CSS.escape(active.value ?? "")}"] .popup-main`);
  const body = root.value?.querySelector<HTMLElement>(".inbox-body");
  allocation.value = { ...current,
    ...usedWidths(current, { body: body?.getBoundingClientRect().width, main: main?.getBoundingClientRect().width }),
    canvas: { ...current.canvas, frozen: true } };
  await nextTick();
  // Force the pin to be applied before the native command changes WebKit's viewport.
  body?.getBoundingClientRect();
  return current;
}
async function geometry(arrival = false, form: Form = {}) {
  let prepared: InboxLayout | undefined;
  let pinnedFrom: InboxLayout | null = null;
  try {
    const claim = claimReadyRepresentative();
    if (claim) await claim;
    const representative = active.value;
    const visit = presentedVisit();
    const wantsPreview = previewWanted();
    const initialOwner = previewOwnerOf(visit);
    const avoidInWindow = persistent.value && !!form.avoidInWindowPreview && wantsPreview;
    const wantSidebar = sidebar.value || view.value === "collapsed";
    const wantCollapsed = view.value === "collapsed";
    const current = allocation.value;
    const canTryReuse = Boolean(
      current?.canvas &&
      !frozenCanvas.value &&
      !layoutInvalidated &&
      !wantCollapsed &&
      !form.collapsed &&
      !form.animation &&
      (!avoidInWindow || (current.previewWidth > 0 && !current.overlay)) &&
      lastLayoutRequest &&
      lastLayoutRequest.sidebar === wantSidebar &&
      lastLayoutRequest.preview === wantsPreview &&
      !lastLayoutRequest.collapsed,
    );
    const layoutArgs = {
      // The small window is always a list column, even for a single request that has no Sidebar when expanded.
      sidebar: wantSidebar, sidebarWidth: null, preview: wantsPreview, mainExtent: null,
      // The page states the window form every time; native treats a missing size as the expanded window.
      ...(wantCollapsed ? { collapsed: form.collapsed ?? { width: mini.value.width, height: mini.value.height } } : {}),
      // Native holds a window change back while the primary button is down (an edge drag in progress). Files dragged over the
      // window hold it on purpose, so a change they set off must not wait for the button to come up.
      ...(drop.dragging.value || carrying ? { dragging: true } : {}),
      ...(avoidInWindow ? { avoidInWindowPreview: true } : {}),
    };
    if (!canTryReuse && current) pinnedFrom = await pinCurrentCanvas(current);
    prepared = await invoke<InboxLayout>("popup_inbox_layout", canTryReuse ? { ...layoutArgs, reuseOnly: true } : layoutArgs);
    if (prepared.needsPin) {
      // Native found a live frame/screen difference and installed no pending transaction; pin before retrying.
      prepared = undefined;
      const latest = allocation.value ?? current;
      if (latest) pinnedFrom = await pinCurrentCanvas(latest);
      prepared = await invoke<InboxLayout>("popup_inbox_layout", layoutArgs);
    }
    let expectedWants = wantsPreview;
    if (avoidInWindow && prepared.previewWidth <= 0
      && representative === active.value && visit === presentedVisit() && previewOwnerOf(visit) === initialOwner) {
      // Native declined to restore an in-window preview during this message switch: close the
      // remembered preview state while keeping cached content and reading positions (D150).
      if (visit !== undefined) previewIntents.delete(visit);
      if (initialOwner !== null) releasePreview(initialOwner);
      expectedWants = false;
    }
    if (visit !== undefined && holdSwitchPreview.value === visit) holdSwitchPreview.value = null;
    allocation.value = prepared;
    sidebarWidth.value = prepared.sidebarWidth;
    await nextTick();
    // Native PDF/Quick Look shares the fixed canvas and is placed before the window reveals it.
    const owner = previewOwnerOf(presentedVisit());
    if (representative) await syncPresentedPreview(representative);
    if (disposed) throw new Error("popup inbox disposed during layout preparation");
    if (representative !== active.value || visit !== presentedVisit()
      || expectedWants !== previewWanted() || owner !== previewOwnerOf(visit)) {
      throw "preview geometry changed";
    }
    form.started?.();
    await invoke("popup_inbox_commit", { revision: prepared.revision, ...(form.animation ? { animation: form.animation } : {}) });
    for (const { show, strong } of deferredArrivals.values()) {
      if (strong && !terminals.has(show.requestId)) arrival = true;
    }
    const finished = await invoke<InboxLayout | undefined>("popup_inbox_finish", { revision: prepared.revision, arrival });
    if (finished) allocation.value = finished;
    lastLayoutRequest = { sidebar: wantSidebar, preview: expectedWants, collapsed: wantCollapsed };
    layoutInvalidated = false;
  } catch (e) {
    if (String(e) === "preview geometry changed") layoutInvalidated = true;
    if (prepared) {
      await invoke("popup_inbox_finish", { revision: prepared.revision, arrival: false }).catch(() => {});
    } else if (pinnedFrom && allocation.value?.revision === pinnedFrom.revision && allocation.value.canvas?.frozen) {
      allocation.value = pinnedFrom;
    }
    throw e;
  }
  if (deferredArrivals.size) {
    const deferred = [...deferredArrivals.values()].map(item => item.show);
    deferredArrivals.clear();
    await reportArrivals(deferred);
  }
  return prepared;
}
// The page's requests as the pure model sees them. Requests whose end is already known (queued behind the current
// work) are left out, except the one a decision is about (`keep`) or one that is about to be added (`without`).
// The model visits projected rows, each placed at its oldest member, set aside when every member is and unread while any is.
function collapseState(options: { keep?: string } = {}): InboxState {
  const live = requests.value.filter(r => !terminals.has(r.requestId) || r.requestId === options.keep);
  const projected = projectRows(live);
  const remembered = lastBrowsed.value;
  return {
    requests: model.collapseRequests(live, projected),
    groupOrder: groupOrder.value, active: active.value, view: view.value,
    lastBrowsed: remembered === null ? null : projected.byMember.get(remembered)?.representativeId ?? null,
  };
}
const reducedMotion = () => window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
// The painted side of a window form change: the cross-fade runs for as long as the window animates.
function change(kind: FormChange, to: View, collapsed?: { width: number; height: number }): Form {
  const animation = formAnimation(kind, reducedMotion());
  return { collapsed, animation, started: () => { motionMs.value = animation?.durationMs ?? 0; look.value = to; } };
}
// The small window's size: the list's width, and the height measured from the list in its small layout.
function smallWindow() {
  const height = root.value && measureMini(root.value);
  if (!height) throw new Error("The small window cannot be measured");
  return { width: listWidth.value, ...height };
}
// Native refuses to shrink a maximized or full-screen window; the request stays marked and the window stays open.
const shrinkRefused = (e: unknown) => String(e).includes("cannot shrink");
// Go to (or stay in) the small window form; `resting` is the request it remembers as its own.
async function shrink(resting: string | null, instant = false) {
  // A close confirmation is on screen, so the user is here: the small window has no room for it.
  if (modal.value) return;
  const from = view.value;
  rememberFocus();
  if (resting !== null) reconcilePresentation({ kind: "rest", id: resting });
  // Cancel flights that were measured in the previous layout.
  for (const id of [...pendingArrivals, ...arriving.value]) cancelArrival(id);
  view.value = "collapsed"; shifting.value = true;
  try {
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    // A single request has no Sidebar column yet: lay its list out hidden, at the width it will have, to measure it.
    if (!renderedSidebar.value) loneList.value = allocation.value?.sidebarPreferred ?? 240;
    await nextTick();
    const size = smallWindow();
    settled.value = false;
    mini.value = size;
    const form: Form = instant
      ? { collapsed: { width: size.width, height: size.height }, started: () => { motionMs.value = 0; look.value = "collapsed"; } }
      : change(from === "expanded" ? "collapse" : "resize", "collapsed", { width: size.width, height: size.height });
    await geometry(false, form);
    settled.value = true;
    reconcilePresentation({ kind: "collapsed" });
  } catch (e) {
    view.value = from; look.value = from; settled.value = from === "collapsed";
    if (!shrinkRefused(e)) throw e;
  } finally { shifting.value = false; loneList.value = 0; motionMs.value = 0; }
}
// The heading's icons: the small window opens (what the user was last on), a peek goes back to the small window.
function expandFromList() {
  if (blocked.value) return;
  void enqueue(async () => {
    const target = model.defaultOpenTarget(collapseState());
    if (target) await select(target, true);
  });
}
// A peek (expanded, nothing left to answer) goes back to the small window; a request that is still waiting keeps the
// window open, and marks and drafts are untouched.
async function peekShrink() {
  if (pageCancelCovered.value) return;
  const outcome = model.collapseWindow(collapseState());
  if (outcome.effect === "collapse") await shrink(outcome.state.active);
}
function shrinkWindow() {
  if (blocked.value) return;
  void enqueue(peekShrink);
}
// C23: the user left AskHuman while the window is a peek: it shrinks back. Checked inside the queue, so a window change
// in flight finishes first and the user having come back meanwhile cancels it. Files being dragged over the window are
// the user working with it, wherever the focus is (spec §2.5): the drag itself shrinks the window back if it gives up.
function collapseOnLeave() {
  void enqueue(async () => {
    if (appActive.value || drop.dragging.value) return;
    await peekShrink();
  });
}
// Focus can hop between two windows of the process in a blink; only leaving for longer than this counts as leaving.
const LEAVE_GRACE_MS = 200;
let leaving: ReturnType<typeof setTimeout> | null = null;
function appActivity(inForeground: boolean) {
  const returned = !appActive.value && inForeground;
  appActive.value = inForeground;
  if (leaving) { clearTimeout(leaving); timers.delete(leaving); leaving = null; }
  if (inForeground) {
    if (persistent.value && !miniPeek) {
      if (mainOpen.value && !minimized.value) void workspace({ kind: "foreground" });
      else if (returned && !loadingInitialSnapshot.value) focusInbox("");
    }
    void enqueue(() => reconcilePresentation({ kind: "foreground", returned }) ?? Promise.resolve());
    return;
  }
  if (persistent.value) return;
  const timer = leaving = setTimeout(() => {
    timers.delete(timer); leaving = null;
    if (!disposed) collapseOnLeave();
  }, LEAVE_GRACE_MS);
  timers.add(timer);
}
// The footer / Sidebar "answer later" actions (C10, C11, C24). Marking only changes a display mark: nothing is
// answered or cancelled, and a mark never survives the round.
function markLater(id: string) { if (!blocked.value) void enqueue(() => applyMark(id, true)); }
function unmarkLater(id: string) { if (!blocked.value) void enqueue(() => applyMark(id, false)); }
async function applyMark(requested: string, mark: boolean) {
  // Set aside and bring back just the members of this row.
  const id = pageController.rowOf(requested);
  const request = requests.value.find(r => r.requestId === id);
  if (!request || terminals.has(id)) return;
  const state = collapseState();
  const outcome = mark ? model.markSecondary(state, id) : model.unmark(state, id);
  for (const member of rowMembers(id)) if (mark) secondary.value.add(member); else secondary.value.delete(member);
  const target = outcome.state.active;
  if (outcome.effect === "collapse" || outcome.effect === "mini-resize") await shrink(target);
  // Jumping to the next request after putting one away swaps the body like a click on its row does (C17).
  else if ((outcome.effect === "switch" || outcome.effect === "expand") && target) await select(target, false, false, true);
}
// C17: the body being left fades out before the next request takes its place. Nothing to wait for with reduced motion,
// without a body on screen, or while a body that is itself still fading in is replaced. "fade" means the incoming
// body fades in; "ended" means the request ended during the wait, so the body that was fading out stays.
async function leaveBody(id: string): Promise<"none" | "fade" | "ended"> {
  const from = active.value;
  if (!from || from === id || reducedMotion() || view.value !== "expanded" || motion.value) return "none";
  if (!requests.value.some(r => r.requestId === from) || terminals.has(from)) return "none";
  if (swap.value?.phase === "in") return "fade";
  const timer = transitionClock(); clock = timer;
  swap.value = { fromVisit: visitKeyOf(from)!, incoming: id, incomingVisit: visitKeyOf(id), phase: "out" };
  // Mount the next body while the current one fades out.
  preparedIds.value.add(id);
  try {
    await nextTick();
    // The animation starts from a laid-out frame.
    root.value?.querySelector<HTMLElement>(`[data-inbox-request="${CSS.escape(from)}"] .content`)?.getBoundingClientRect();
    if (!await timer.wait(answerTransition.exit)) { swap.value = null; return "none"; }
  } finally { timer.cancel(); if (clock === timer) clock = null; }
  if (terminals.has(id) || !requests.value.some(r => r.requestId === id)) { swap.value = null; return "ended"; }
  return "fade";
}
// The incoming body fades in once the window has its final geometry; the swap ends with the fade.
function swapIn() {
  const current = swap.value;
  if (!current) return;
  current.phase = "in";
  later(() => { if (swap.value === current) swap.value = null; }, answerTransition.enter);
}
// A group page shows all of its cards at once, so its notes are mounted and ready before the page is shown: no card
// appears after the page does. A core that cannot report must not hold the queue, hence the deadline.
const PAGE_READY_MS = 3000;
/** Mount a row's requests hidden and wait until each can be shown: the request itself, or all notes of a group. */
function prepareRow(id: string, timer: ReturnType<typeof transitionClock>) {
  const members = rowMembers(id);
  return members.length === 1 ? prepareRequest(id, timer) : Promise.all(members.map(member => prepareRequest(member, timer))).then(() => {});
}
function pageDeadline() {
  const timer = transitionClock();
  void timer.wait(PAGE_READY_MS).then(waited => { if (waited) timer.cancel(); });
  return timer;
}
async function awaitPage(id: string, shared?: ReturnType<typeof transitionClock>) {
  const timer = shared ?? pageDeadline();
  try { await prepareRow(id, timer); } finally { if (!shared) timer.cancel(); }
}
async function selectInitial(requested: string, explicit: boolean, arrival: boolean, deferShow: boolean) {
  let timer: ReturnType<typeof transitionClock> | undefined;
  try {
    // Terminal facts arrive immediately, but their queue work cannot run until this batch finishes.
    // Prefer another member of the same page, sharing the original deadline across successors.
    while (requests.value.length && !disposed) {
      const members = pageController.rowFor(requested)!.memberIds;
      if (members.length > 1) await awaitPage(requested, timer ??= pageDeadline());
      if (disposed) return;
      for (const { requestId } of requests.value) if (terminals.has(requestId)) removeLocal(requestId);
      if (!requests.value.length) break;
      if (!terminals.has(requested) && await activateInitial(requested)) {
        if (disposed) return;
        await presentPage(requested, { explicit, arrival, deferShow });
        return;
      }
      if (!requests.value.length) break;
      if (terminals.has(requested)) {
        requested = members.find(id => !terminals.has(id)) ?? requests.value[0].requestId;
        explicit = false;
      }
    }
    if (!disposed) await finishRound();
  } finally { timer?.cancel(); }
}
async function select(requested: string, explicit = false, arrival = false, animate = false) {
  const id = pageController.rowOf(requested);
  if (!requests.value.some(r => r.requestId === id)) return;
  rememberFocus();
  // R6/C9: opening a request from the small window expands it; the request keeps its mark.
  const expanding = view.value === "collapsed" && model.browse(collapseState(), id).effect === "expand";
  // Prepare a strong arrival hidden, sharing one deadline with the rest of its row.
  if ((expanding && arrival) || rowMembers(id).length > 1) {
    await awaitPage(id);
    if (disposed || terminals.has(requested) || terminals.has(id) || !requests.value.some(r => r.requestId === id)) return;
    // The deadline releases the queue. Keep the mini list usable until the arrival can actually be shown.
    if (expanding && arrival && (!readyIds.has(requested) || !readyIds.has(id))) return;
  }
  if (await reconcilePresentation({ kind: "activate", id, requested }) === supersededActivation) return;
  await presentPage(requested, { explicit, arrival, animate, expanding });
}
async function presentPage(requested: string, { explicit, arrival, animate, expanding, deferShow }: {
  explicit: boolean; arrival: boolean; animate?: boolean; expanding?: boolean; deferShow?: boolean;
}) {
  let id = pageController.rowOf(requested);
  const left = animate && !expanding ? await leaveBody(id) : "none";
  if (left === "ended") {
    if (active.value) await syncPresentedPreview(active.value);
    return;
  }
  const swapping = left === "fade";
  const fromVisit = presentedVisit();
  reconcilePresentation({ kind: "browsed", id, requested });
  id = active.value!;
  const { switched, held } = beginSwitchPreviewHold(fromVisit, id);
  if (swapping) swap.value = { fromVisit: fromVisit!, incoming: id, incomingVisit: visitKeyOf(id), phase: "prepare" };
  // Opening the page shows every note on it: all of them count as seen.
  for (const member of rowMembers(id)) {
    if (!persistent.value) visited.value.add(member);
    cancelArrival(member);
  }
  // The list the small window shows, in case the expansion has to be undone.
  const list = sidebarWidth.value;
  if (expanding) {
    view.value = "expanded"; shifting.value = true; settled.value = false;
    // A single request has no Sidebar column once expanded: its list stays, fading out, until the window has grown.
    if (!sidebar.value) loneList.value = list;
  }
  try {
    await nextTick();
    // Wait for any pending locale chunk triggered by activation before releasing the visual expand transition.
    const localeWait = pendingLocalePromise();
    if (localeWait) {
      await localeWait;
      await nextTick();
    }
    const form: Form = expanding ? change("expand", "expanded") : {};
    if (switched) form.avoidInWindowPreview = true;
    await geometry(arrival, form);
  } catch (e) {
    if (expanding) { view.value = "collapsed"; look.value = "collapsed"; settled.value = true; sidebarWidth.value = list; }
    throw e;
  } finally {
    clearSwitchPreviewHold(held);
    if (expanding) { shifting.value = false; loneList.value = 0; motionMs.value = 0; }
    if (swapping) swapIn();
  }
  // The body is inert while the window changes form; focus can only return once Vue has lifted that.
  if (expanding) await nextTick();
  if (!deferShow && readyIds.has(id)) await reconcilePresentation({ kind: "showReady", id });
  restoreFocus(id);
  if (explicit && !persistent.value) await getCurrentWindow().setFocus();
  if (!modal.value) error.value = "";
}
function choose(id: string) {
  if (blocked.value) return;
  void enqueue(() => select(id, false, false, true));
}
// A drag rested on a row (C31): the small window opens onto its request, an open window switches its body, like a click
// (the mark stays, and no focus is taken: the user is still carrying files). Runs in the queue.
async function openForDrag(id: string) {
  if (terminals.has(id) || !requests.value.some(r => r.requestId === id) || blocked.value) return;
  await select(id, false, false, true);
}
// Keep the compact drop target under the pointer while exposing the destination's other cards.
let miniPeek: { previous: string | null; minimized: boolean; hidden: boolean } | null = null;
async function peekFromMini(row: string) {
  if (blocked.value || !droppableRows.value.has(row) || !uncoverWorkspaceTarget(row)) return;
  miniPeek ??= { previous: active.value, minimized: minimized.value, hidden: !mainOpen.value };
  carrying = true;
  try {
    await select(row);
    await workspace({ kind: "peek" });
  } finally { carrying = false; }
}
function springBackMini() {
  const peek = miniPeek;
  if (!peek) return;
  later(() => {
    if (drop.dragging.value || peek !== miniPeek) return;
    void enqueue(async () => {
      if (peek !== miniPeek || drop.dragging.value) return;
      miniPeek = null;
      if (peek.hidden || peek.minimized) await workspace({ kind: "endPeek", minimized: peek.minimized });
      if (peek.previous && peek.previous !== active.value) await select(peek.previous);
    });
  }, DRAG.springBackMs);
}
// A request that has never been opened has no core yet: mount it hidden and wait until it can take files.
async function receiverFor(id: string): Promise<DropReceiver | undefined> {
  if (!readyIds.has(id) || !receivers.has(id)) {
    const timer = transitionClock();
    void timer.wait(DRAG.mountMs).then(waited => { if (waited) timer.cancel(); });
    try { await prepareRequest(id, timer); } finally { timer.cancel(); }
  }
  return readyIds.has(id) ? receivers.get(id) : undefined;
}
function say(message: string, level: "info" | "warn" = "info") {
  notice.value = message;
  noticeLevel.value = level;
  later(() => { if (notice.value === message) notice.value = ""; }, NOTICE_MS[level]);
}
// A drop (C32, S18) goes to the resolved member and question; then the receiving page is shown and the window focused,
// so that leaving AskHuman afterwards shrinks a peek (C23).
// Whatever comes of the files is told to the user and logged (§6.9), including when nothing could be attached.
async function deliverDrop({ id, question }: DropDestination, paths: string[], landed: DropLogTarget, own: boolean) {
  dragLog.end();
  miniPeek = null;
  const log = (fields: Omit<DropLogEntry, "action">) => dragLog.send({ ...fields, action: "drop", paths, target: landed, requestId: id, ...(own ? { own } : {}) });
  const request = requests.value.find(r => r.requestId === id);
  if (!request || terminals.has(id)) { log({ outcome: "request_gone" }); return; }
  const title = shortTitle(request);
  const receiver = await receiverFor(id);
  if (!receiver) {
    const gone = terminals.has(id);
    if (!gone) error.value = t("popup.inbox.dropFailed", { title });
    log({ outcome: gone ? "request_gone" : "no_receiver" });
    return;
  }
  const result = await receiver.acceptDrop(paths, question);
  log(resultLog(result));
  if (terminals.has(id)) return;
  const several = request.interaction.type === "ask" && request.interaction.request.questions.length > 1;
  const told = describeResult(result, dropWords(), { title, question: several ? question : null, announce: addedCount(result) > 0 });
  if (told) say(told.text, told.level);
  await enqueue(() => revealDropped(id));
}
async function revealDropped(id: string) {
  if (terminals.has(id) || !requests.value.some(r => r.requestId === id) || blocked.value) return;
  if (persistent.value) {
    await openWorkspaceTarget(id);
    return;
  }
  // Already open: nothing to switch to, only the focus to take.
  if (view.value === "expanded" && visitKeyOf(id) === presentedVisit()) await getCurrentWindow().setFocus();
  else await select(id, true, false, true);
}
function toggleReviewSidebar() {
  void enqueue(async () => { sidebar.value = !sidebar.value; await geometry(); });
}
function quietNote(show: PopupInboxRequest) {
  return show.interaction.type === "ask" && show.interaction.request.async === true && !show.interaction.request.noteAlert;
}
function liveDelivery(show: PopupInboxRequest) {
  return show.origin?.kind !== "remote" || !show.origin.fromSnapshot;
}
async function applyDeferredPin() {
  await getCurrentWindow().setAlwaysOnTop(true);
  pin.value = true;
}
function withSessionTitle(show: PopupInboxRequest) {
  const pendingBody = pendingBodyStates.get(show.requestId);
  if (pendingBody) {
    pendingBodyStates.delete(show.requestId);
    if (pendingBody.show && pendingBody.status === "ready") show = pendingBody.show;
    else if (show.origin?.kind === "remote") show = { ...show, origin: { ...show.origin, bodyState: pendingBody.status } };
  }
  return { ...show, agentSessionTitle: sessionTitles.get(show.requestId) ?? show.agentSessionTitle };
}
function insertInitial(pending: readonly PopupInboxRequest[]) {
  if (!persistent.value) {
    deferredPin = pinPreference && quietNote(pending[0]);
    pin.value = deferredPin ? false : pinPreference;
    sidebar.value = pending.length > 1;
  }
  groupOrder.value = [...new Set([...groupOrder.value, ...pending.map(show => show.project)])];
  requests.value = pending.map(withSessionTitle);
}
function append(show: PopupInboxRequest) {
  if (!requests.value.length) return insertInitial([show]);
  reconcilePresentation({ kind: "beforeAdd", show });
  if (!groupOrder.value.includes(show.project)) groupOrder.value.push(show.project);
  requests.value.push(withSessionTitle(show));
  if (!persistent.value) sidebar.value = true;
}
function canRaise() {
  return raiseOnAsk.value && !workspaceFront.value && !blocked.value && !miniPeek && !drop.dragging.value;
}
async function notifyWorkspace(show: PopupInboxRequest) {
  const id = show.requestId;
  if (settingsTarget.value) settingsArrivals.value.add(id);
  // A mixed session's representative may be a question even when this delivery is a note.
  const quiet = quietNote(show);
  if (!quiet && canRaise() && uncoverWorkspaceTarget(id)) {
    if (active.value !== pageController.rowOf(id)) await select(id);
    if (terminals.has(id)) return;
    if (canRaise()) {
      await updateCompact(id, "raise");
      markWorkspaceOpen();
      return;
    }
  }
  if (!mainOpen.value && !minimized.value && !tucked.value) {
    if (!allocation.value) await geometry();
    if (disposed || terminals.has(id)) return;
    await updateCompact(id, quiet ? "quiet" : "normal", true);
    if (!disposed && !terminals.has(id)) markWorkspaceOpen();
    return;
  }
  await updateCompact(id, quiet ? "quiet" : "normal");
}

async function reportArrivals(shows: readonly PopupInboxRequest[]) {
  await Promise.all(shows.map(show => {
    const id = show.requestId;
    if (terminals.has(id)) return;
    // Keep an unfinished page mounted across workspace selection changes.
    const preparing = members.has(id) && !readyIds.has(id);
    if (preparing) preparedIds.value.add(id);
    return reportListed(show, preparing);
  }));
  if (persistent.value) return;
  for (const { requestId } of shows) if (arriving.value.has(requestId)) pendingArrivals.add(requestId);
  flushArrivals();
}

function interruptArrivals(shows: readonly PopupInboxRequest[], strong: boolean, error: unknown): never {
  for (const show of shows) {
    if (String(error) === "preview geometry changed" && !terminals.has(show.requestId)) {
      deferredArrivals.set(show.requestId, { show, strong: strong && !quietNote(show) && liveDelivery(show) });
    } else cancelArrival(show.requestId);
  }
  throw error;
}

async function add(show: PopupInboxRequest, arrival = true) {
  if (terminals.has(show.requestId)) return;
  arrival &&= liveDelivery(show);
  const previousRow = active.value === null ? undefined : pageController.rowFor(active.value);
  const existing = requests.value.findIndex(r => r.requestId === show.requestId);
  const early = earlyArrivals.delete(show.requestId);
  const fresh = existing < 0 || early;
  const leavingEmpty = fresh && existing < 0 && persistent.value && !loadingInitialSnapshot.value
    && requests.value.length === 0 && arrival && workspaceExpanded.value && !reducedMotion();
  if (existing >= 0) {
    const prev = requests.value[existing];
    const staleRemote = prev.origin?.kind === "remote" && show.origin?.kind === "remote"
      && (prev.origin.bodyState === "ready" ? show.origin.bodyState !== "ready"
        : prev.origin.bodyState !== "loading" && show.origin.bodyState === "loading");
    if (early || staleRemote) {
      // Early arrivals were already appended; preserve newer body-state or title updates that landed while queued.
      const title = sessionTitles.get(show.requestId) ?? prev.agentSessionTitle ?? show.agentSessionTitle;
      if (title && title !== prev.agentSessionTitle) requests.value[existing] = { ...prev, agentSessionTitle: title };
      show = requests.value[existing];
    } else {
      if (prev.origin?.kind === "remote" && prev.origin.bodyState !== "ready"
          && show.origin?.kind === "remote" && show.origin.bodyState === "ready") {
        scopes.delete(show.requestId);
      }
      const updated = withSessionTitle(show);
      requests.value[existing] = { ...updated, agentSessionTitle: updated.agentSessionTitle ?? prev.agentSessionTitle };
      show = requests.value[existing];
    }
  } else {
    append(show);
    show = requests.value.find(r => r.requestId === show.requestId) ?? show;
  }
  if (leavingEmpty && (renderedSidebar.value || drawer.value)) {
    setListEmptyPhase("out", listEmptyTransition.exit);
    startArrivingFromEmpty(show.project);
  } else if (fresh && existing < 0 && listEmptyPhase.value === "in") {
    clearListEmptyPhase();
  }
  const declaration = reconcilePresentation({ kind: "add", id: show.requestId, previousRow, fresh });
  if (declaration && await declaration === supersededActivation) return;
  if (!fresh) return;
  const strong = arrival && !quietNote(show);
  if (!persistent.value && strong && deferredPin) await applyDeferredPin();
  const first = active.value === null;
  // C4: the small window opens onto a live newcomer (a primary request); wake snapshots stay collapsed.
  const shouldOpen = strong && view.value === "collapsed";
  try {
    if (first || shouldOpen) await select(show.requestId, false, strong);
    if (disposed || terminals.has(show.requestId)) return;
    const opened = shouldOpen && view.value === "expanded";
    if (persistent.value && arrival) await notifyWorkspace(show);
    // C4: with the window opened onto the newcomer there is no unread row to point at; the bubble lands on the open one.
    if (opened) reconcilePresentation({ kind: "arrivalShown", id: show.requestId, mark: () => shownArrivals.add(show.requestId) });
    if (arrival && !persistent.value && unreadArrival(show.requestId)) arriving.value.add(show.requestId);
    await nextTick();
    if (!first && !opened) {
      if (arrival && view.value === "collapsed") mini.value = smallWindow();
      await geometry(strong);
      await nextTick();
    }
    await reportArrivals([show]);
  } catch (e) { interruptArrivals([show], strong, e); }
}
function removeLocal(id: string) {
  deferredArrivals.delete(id);
  cancelArrival(id);
  sessionTitles.delete(id);
  pendingBodyStates.delete(id);
  const key = visitKeys.value.get(id);
  if (key !== undefined && previewOwnerOf(key) === id) previewIntents.delete(key);
  requests.value = requests.value.filter(r => r.requestId !== id);
  visited.value.delete(id); drafts.value.delete(id); flashed.value.delete(id);
  secondary.value.delete(id);
  reconcilePresentation({ kind: "removed", id });
  readyIds.delete(id); scopes.delete(id); pageController.forget(id); receivers.delete(id); nativePreviewSync.delete(id);
  failedIds.delete(id); preparedIds.value.delete(id); focusRestorers.delete(id); draftReaders.delete(id); reloadReaders.delete(id); earlyArrivals.delete(id); silentTerminals.delete(id); settleReady(id);
}

async function removeAndReconcile(ids: readonly string[]) {
  const previousRow = active.value === null ? undefined : pageController.rowFor(active.value);
  ids.forEach(removeLocal);
  const declaration = reconcilePresentation({ kind: "factsChanged", previousRow });
  if (!declaration || await declaration === supersededActivation) return;
  // Declaring new page members hides the native surface. Restore the retained preview after the frame patches.
  await nextTick();
  await syncPresentedPreview(active.value!);
}
// The caller went away (the host closed this request with `keepDraft`): read what the form holds now, while it still
// exists, and hand it to the host to keep. The form goes on closing at once; keeping is the host's, and nothing it
// does or fails to do reaches the user. A form that is not mounted, or holds nothing, answers null so the host does not wait.
function keepDraftOf(id: string) {
  let draft: DraftSave | null = null;
  try { draft = draftReaders.get(id)?.() ?? null; } catch { draft = null; }
  void popupInboxDraft(id, draft).catch(() => {});
}
function hostReloadFailed(message: string | null) {
  reloading.value = false;
  reloadBusy.value = false;
  if (persistent.value) reloadFailure.value = message ?? "";
  else if (message) error.value = message;
}
async function requestHostReload() {
  if (reloadBusy.value || reloading.value) return;
  reloadBusy.value = true;
  reloadFailure.value = null;
  error.value = "";
  try {
    await popupInboxReload();
  } catch (e) {
    hostReloadFailed(String(e));
  }
}
async function handleHostReload(handoffId: string) {
  if (reloading.value) return;
  if (settingsTarget.value && !await leaveSettings()) {
    await popupInboxReloadCommit(handoffId, null);
    return;
  }
  reloading.value = true;
  reloadFailure.value = null;
  reloadBusy.value = true;
  notice.value = "";
  error.value = "";
  const asks: ReloadSnapshotInput["asks"] = {};
  const confirms: ReloadSnapshotInput["confirms"] = {};
  for (const [id, reader] of reloadReaders) {
    if (terminals.has(id)) continue;
    try {
      const card = reader();
      if (!card) continue;
      if (card.kind === "ask") asks[id] = card.state;
      else confirms[id] = card.state;
    } catch {
      // Skip a broken reader instead of aborting the other cards' drafts.
    }
  }
  const owner = presentedPreviewOwner();
  const ctx = owner ? members.get(owner)?.contexts.ctx : undefined;
  const index = ctx?.previewIndex.value;
  const snapshot: ReloadSnapshotInput = {
    asks,
    confirms,
    view: {
      activeRequestId: active.value,
      lastBrowsed: lastBrowsed.value,
      visited: [...visited.value],
      secondary: [...secondary.value],
      view: view.value,
      macFilter: macFilter.value,
      groupOrder: [...groupOrder.value],
      ...(persistent.value && { workspace: {
        open: mainOpen.value, minimized: minimized.value,
        preview: owner && ctx && index != null && index >= 0 && !ctx.isLinkedPreview.value
          ? { requestId: owner, index, question: ctx.isReplyPreview.value ? ctx.replyPreviewQuestion.value : null }
          : undefined,
      } }),
    },
  };
  try {
    await popupInboxReloadCommit(handoffId, snapshot);
  } catch (e) {
    hostReloadFailed(String(e));
  }
}
async function finishRound() {
  tucked.value = false;
  clearArrivingFromEmpty();
  if (listEmptyPhase.value === "out") clearListEmptyPhase();
  miniPeek = null;
  layoutInvalidated = false;
  pendingArrivals.clear(); shownArrivals.clear(); arriving.value.clear(); arrivalNotice.value?.clear(); hostPresented = false;
  reconcilePresentation({ kind: "idle" });
  if (!persistent.value) { sidebar.value = false; sidebarWidth.value = 0; }
  groupOrder.value = [];
  drawer.value = false;
  reloadFailure.value = null; showReloaded.value = false;
  // hostOutdated is a process-lifetime fact; persistent workspace rounds keep this process alive.
  recovered.value = false; modeSwitchDismissed.value = false; reloading.value = false; reloadBusy.value = false; reloadedFromHandoff.value = false; modal.value = null; error.value = ""; notice.value = ""; endedHint.value = null;
  pin.value = persistent.value ? false : null;
  // R9: the next round starts expanded and unmarked; native resets the window position (C30).
  secondary.value.clear(); silentTerminals.clear(); view.value = "expanded"; look.value = "expanded"; shifting.value = false;
  settled.value = false; loneList.value = 0; motionMs.value = 0; swap.value = null;
  // A drag that was over the window when the round ended does not carry into the next one.
  drop.reset();
  if (persistent.value && mainOpen.value) await geometry();
  await popupInboxIdle();
}
async function advance(preferred: string | null) {
  reconcilePresentation({ kind: "advance" });
  const candidates = [preferred, ...ordered.value.map(r => r.requestId)].filter((id): id is string => !!id);
  for (const id of new Set(candidates)) {
    if (!requests.value.some(r => r.requestId === id)) continue;
    try { await select(id); if (!modal.value) error.value = ""; return; }
    catch (e) {
      if (!String(e).includes("no longer pending")) throw e;
      // A batched cancellation or remote answer may finish the chosen successor before its
      // terminal event reaches this queue. Skip it using the backend's authoritative result.
      terminals.add(id); removeLocal(id);
    }
  }
  if (!requests.value.length) await finishRound();
}
async function shrinkAfterCompletion(resting: string | null) {
  const previous = active.value;
  await shrink(resting);
  if (view.value === "expanded" && resting !== previous) await advance(resting);
}
// The request the user was on ended elsewhere and `id` took its place: a light chip over the lower edge of its title bar says
// so, with where it ended when that is known, and leaves by itself like any notice.
function tellEnded(id: string, source: string) {
  const bar = root.value?.querySelector<HTMLElement>(`[data-inbox-request="${CSS.escape(id)}"] .navbar`)?.getBoundingClientRect();
  const frame = root.value?.getBoundingClientRect();
  const placed = bar && frame && bar.width > 0 ? { left: bar.left - frame.left + bar.width / 2, top: bar.bottom - frame.top } : null;
  const serial = ++hintSerial;
  endedHint.value = { serial, id, source, placed };
  later(() => { if (endedHint.value?.serial === serial) endedHint.value = null; }, NOTICE_MS.info);
}
// `ended` is set when the request left because it ended elsewhere (nothing was sent from here, `completion` is null): the
// user is taken on at once, without the answer's animation, and the card that takes over tells what happened.
async function completed(id: string, completion: CompletionFeedback | null, ended?: { source: string },
  order?: Pick<PageRow, "sortSequence" | "sortId">) {
  // A page that has been answered leaves with all of its notes at once; a request that is in no group leaves alone.
  const leaving = (pageController.rowFor(id)?.memberIds ?? [id]).filter(member => member === id || terminals.has(member));
  const removeAnswered = () => leaving.forEach(removeLocal);
  // The answer's own transition takes over from a body swap that is still fading in.
  swap.value = null;
  const timer = transitionClock(); clock = timer;
  // A request that ended elsewhere never animates its leaving (spec §18): the hand-over is as instant as reduced motion makes
  // it, and the ended body stays on screen, inert, only until the next one can be answered.
  const reduced = !completion || (window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false);
  const row = root.value?.querySelector<HTMLElement>(`[data-inbox-row="${CSS.escape(id)}"]`);
  const group = row?.closest<HTMLElement>(".inbox-group");
  const from = requests.value.find(r => r.requestId === id)!;
  motion.value = { from: id, fromVisit: visitKeyOf(id)!, completion, phase: "waiting", incoming: null, incomingVisit: undefined, reduced,
    rowHeight: row?.getBoundingClientRect().height ?? 0, group: from.project,
    groupHeight: group?.getBoundingClientRect().height ?? 0 };
  advancing.value = true;
  // R4/C22: the next primary request; with only secondary ones left, the user who just answered is taken to the next of them.
  const nextOutcome = () => {
    // The answered request was the open one in an expanded window, even after the body has moved on to a successor.
    return model.finish({ ...batchCollapseState(id, order), active: id, view: "expanded" }, id, { engaged: true });
  };
  const candidate = () => {
    const outcome = nextOutcome();
    return outcome.effect === "switch" || outcome.effect === "expand" ? outcome.state.active : null;
  };
  async function finishWithoutSuccessor() {
    const outcome = nextOutcome();
    removeAnswered();
    if (!requests.value.length) await finishRound();
    else if (outcome.effect === "collapse") await shrinkAfterCompletion(outcome.state.active);
  }
  const first = candidate();
  const preparation = first ? prepareRow(first, timer) : Promise.resolve();
  try {
    await preparation;
    if (disposed) return;
    // Readiness is the only gate; there is no success message or deliberate pause.
    let next = candidate();
    const animateEmpty = persistent.value && workspaceExpanded.value && !reduced;
    if (!next && !animateEmpty) { await finishWithoutSuccessor(); return; }
    if (next) await prepareRow(next, timer);
    if (disposed) return;
    clearListEmptyPhase();
    clearArrivingFromEmpty();
    motion.value!.phase = reduced ? "prepare" : "out";
    await nextTick();
    root.value?.querySelector<HTMLElement>(`[data-inbox-request="${CSS.escape(id)}"] .content`)?.getBoundingClientRect();
    const collapse = reduced ? Promise.resolve(true) : timer.wait(answerTransition.queue);
    if (!reduced && !await timer.wait(answerTransition.exit)) return;
    while (!disposed && !timer.cancelled) {
      next = candidate();
      if (!next) break;
      await prepareRow(next, timer);
      if (disposed || timer.cancelled) return;
      if (terminals.has(next)) { removeLocal(next); continue; }
      let activation;
      try { activation = await reconcilePresentation({ kind: "activate", id: next }); }
      catch (e) {
        if (!String(e).includes("no longer pending")) throw e;
        terminals.add(next); removeLocal(next); continue;
      }
      if (terminals.has(next)) { removeLocal(next); continue; }
      if (activation === supersededActivation) continue;
      const fromVisit = motion.value!.fromVisit;
      motion.value!.incoming = next; motion.value!.incomingVisit = visitKeyOf(next); motion.value!.phase = "prepare";
      reconcilePresentation({ kind: "browsed", id: next }); view.value = "expanded";
      const { switched, held } = beginSwitchPreviewHold(fromVisit, active.value!);
      try {
        await nextTick();
        await geometry(false, switched ? { avoidInWindowPreview: true } : {});
      } finally {
        clearSwitchPreviewHold(held);
      }
      if (disposed) return;
      if (terminals.has(next)) { removeLocal(next); continue; }
      // Visibility, unread state and native preview ownership change together.
      motion.value!.phase = "in";
      if (!persistent.value) for (const member of rowMembers(next)) if (readyIds.has(member)) visited.value.add(member);
      await nextTick();
      if (ended && !terminals.has(next)) tellEnded(next, ended.source);
      root.value?.querySelector<HTMLElement>(`[data-inbox-request="${CSS.escape(next)}"] .content`)?.getBoundingClientRect();
      if (readyIds.has(next)) await reconcilePresentation({ kind: "showReady", id: next });
      if (!reduced && !await timer.wait(answerTransition.enter)) return;
      if (!terminals.has(next)) break;
      removeLocal(next);
    }
    if (!next && animateEmpty && !disposed && !timer.cancelled) {
      // Keep the leaving row mounted for its full collapse, just as when switching to another answer.
      motion.value!.incoming = null;
      motion.value!.phase = "in";
      if (renderedSidebar.value || drawer.value) setListEmptyPhase("in", listEmptyTransition.enter);
    }
    await collapse;
    if (disposed) return;
    if (next) removeAnswered();
    else await finishWithoutSuccessor();
  } catch (e) {
    // A committed answer cannot be reopened even if preparing its successor fails.
    const preferred = candidate();
    removeAnswered();
    if (active.value === id) reconcilePresentation({ kind: "advance" });
    if (!disposed && (!active.value || terminals.has(active.value))) await advance(preferred);
    throw e;
  } finally {
    timer.cancel(); if (clock === timer) clock = null;
    motion.value = null; advancing.value = false;
    if (!disposed && active.value && !terminals.has(active.value)) {
      await nextTick(); restoreFocus(active.value);
    }
  }
}
// A note of the group page that is open ends: handled elsewhere, taken as received on its own, or taken back by the Agent.
// Its card leaves (docs/specs/agent-note-groups.md H14). The next oldest note represents the same visit.
// Notes that already ended leave with it so the visit never rests on a request that is gone.
// Returns false when this is not a note leaving an open page that stays (the last note of a page leaves like any request).
async function leavePage(id: string, winner: string, facts?: ReadonlyMap<string, BatchTerminal>): Promise<boolean> {
  const page = pageController.page.value;
  if (!page?.memberIds.includes(id) || paging.value?.ids.includes(id)) return false;
  const held = (member: string) => paging.value?.ids.includes(member) === true;
  const staying = page.memberIds.filter(member => !terminals.has(member) || held(member));
  if (!staying.length) return false;
  const gone = page.memberIds.filter(member => terminals.has(member) && !held(member) && (!facts || facts.has(member)));
  const winnerOf = (member: string) => facts ? facts.get(member)!.winner : winner;
  const told = gone.find(member => drafts.value.has(member) && winnerOf(member) !== "popup");
  const reanchor = gone.includes(active.value ?? "");
  // The window holds the panel column while a card of the page wants it, and the card that had it may be among the gone.
  const heldPanel = previewWanted();
  gone.forEach(removeLocal);
  const departure = { previousRow: page, staying, reanchor };
  reconcilePresentation({ kind: "leave", ...departure });
  if (modal.value && !snapshot.value.length) modal.value = null;
  await nextTick();
  if (told && active.value) tellEnded(active.value, winnerOf(told));
  const declaration = reconcilePresentation({ kind: "claimLeave", ...departure });
  try { if (declaration && await declaration === supersededActivation) return true; }
  catch (e) { if (!String(e).includes("no longer pending")) throw e; }
  // A panel that stays follows the page's new oldest note (its layout is the window's); with none left to hold it, the
  // column goes back. A page whose panel was not touched leaves the window as it is.
  if (previewWanted() ? reanchor : heldPanel) await geometry();
  else if (declaration && active.value) await syncPresentedPreview(active.value);
  return true;
}
// The page's notes are being sent: a card whose note has gone stays until the rest have, then the page leaves as one.
function beginMixedSend({ askId: id, noteIds }: MixedSendPlan) {
  const { sortSequence, sortId } = pageController.rowFor(id)!;
  const ids = [...noteIds, id];
  for (const member of ids) batchErrors.delete(member);
  paging.value = { kind: "mixed", id, visitKey: visitKeyOf(id)!, ids, submitted: false,
    order: { sortSequence, sortId }, facts: new Map() };
}

function batchCollapseState(id: string, order?: Pick<PageRow, "sortSequence" | "sortId">) {
  const state = collapseState({ keep: id });
  if (order) state.requests = state.requests.map(row => row.requestId === id ? { ...row, ...order } : row);
  return state;
}

function batchVisible(batch: Pick<BatchOrigin, "visitKey">) {
  return view.value === "expanded" && presentedVisit() === batch.visitKey;
}
function retainsBatchFrame(key: string) {
  return paging.value !== null && paging.value.kind !== "notes" && paging.value.visitKey === key;
}

async function finishMixedPage(batch: Exclude<Paging, { kind: "notes" }>) {
  const ids = batch.ids.filter(id => batch.facts.has(id) && requests.value.some(request => request.requestId === id));
  if (!ids.length) return;
  const current = active.value;
  if (batchVisible(batch) && current !== null) {
    const row = pageController.rowFor(current)!;
    const inRow = ids.filter(id => row.memberIds.includes(id));
    const [member] = inRow;
    if (member) {
      for (const id of ids) if (!row.memberIds.includes(id)) removeLocal(id);
      if (await leavePage(member, batch.facts.get(member)!.winner, batch.facts)) return;
    }
    if (inRow.includes(current)) {
      const question = batch.facts.get(batch.id);
      const expected = batch.kind === "mixed" ? "sent" : "cancelled";
      if (batch.submitted && question?.winner === "popup" && question.completion === expected && !modal.value
        && (batch.kind !== "cancel" || batch.result.failures.size === 0)) {
        if (batch.kind === "cancel" && pageCancel.value) {
          // Lift the executing overlay before the exit transition so the leaving page animates visibly
          // and the incoming card's native preview is not blocked by cancelBusy.
          cancelBusy.value = false;
          closePageCancel(false);
        }
        await completed(batch.id, question.completion, undefined, batch.order);
        return;
      }
      const result = model.finish(batchCollapseState(current, batch.order), current,
        { engaged: (batch.kind === "cancel" && batch.facts.get(current)?.winner === "popup")
          || (batch.kind === "mixed" && question?.winner === "popup") || appActive.value || !!modal.value });
      if (batch.kind === "mixed" && question && question.winner !== "popup" && !modal.value && result.effect === "switch") {
        await completed(batch.id, null, { source: question.winner }, batch.order);
        return;
      }
      inRow.forEach(removeLocal);
      if (result.effect === "collapse") await shrinkAfterCompletion(result.state.active);
      else await advance(result.state.active);
      return;
    }
  }
  await removeAndReconcile(ids);
  if (!requests.value.length) await finishRound();
  else if (view.value === "collapsed") await shrink(active.value && !ids.includes(active.value) ? active.value : null);
}

function settlePaging(outcome: "all" | "stopped") {
  const sent = paging.value;
  if (!sent) return;
  if (outcome === "all") { sent.submitted = true; void enqueue(finishPage); return; }
  // Stopped at a note that could not go: the notes that went leave the page, that one and the ones after it stay.
  paging.value = null;
  pageController.releaseSend();
  if (sent.kind === "mixed") { void enqueue(() => finishMixedPage(sent)); return; }
  void enqueue(async () => {
    for (const id of sent.ids) if (terminals.has(id) && requests.value.some(r => r.requestId === id)) await leavePage(id, "popup");
  });
}
async function finishPage() {
  const sent = paging.value;
  if (!sent?.submitted) return;
  if (sent.kind === "cancel") { await finishCancelPage(sent); return; }
  const question = sent.kind === "mixed" ? sent.facts.get(sent.id) : undefined;
  const lostQuestion = question && (question.winner !== "popup" || question.completion !== "sent");
  if (!lostQuestion && !sent.ids.every(id => sent.kind === "mixed" ? sent.facts.has(id)
    : terminals.has(id) || !requests.value.some(r => r.requestId === id))) return;
  paging.value = null;
  pageController.releaseSend();
  if (sent.kind === "mixed") { await finishMixedPage(sent); return; }
  const completion = pagingCompletion;
  pagingCompletion = null;
  const source = pageController.rowFor(sent.id);
  if (batchVisible(sent) && source?.askId && !sent.ids.includes(source.askId)) {
    // The old representative can have ended before the question joined this painted visit.
    preparedIds.value.add(source.askId);
    await leavePage(sent.id, "popup");
  } else if (batchVisible(sent) && source) await completed(sent.id, completion);
  else for (const id of sent.ids) removeLocal(id);
  if (modal.value && !snapshot.value.length) modal.value = null;
}

function requestPageCancel(id: string) {
  if (blocked.value) return;
  const selection = pageController.cancellationMembers(id);
  if (!selection) return;
  const { row: { sortSequence, sortId }, summaries } = selection;
  const targets: PageCancelTarget[] = [...summaries].map(([member, summary]) => {
    if (member === id) return { id, summary };
    const interaction = requests.value.find(request => request.requestId === member)!.interaction as Extract<PopupInboxRequest["interaction"], { type: "ask" }>;
    return { id: member, summary, acknowledgement: noteAcknowledgement(interaction.request) };
  });
  const plan: CancelPlan = { id, visitKey: presentedVisit()!, order: { sortSequence, sortId }, targets };
  rememberFocus();
  pageController.reserveCancel();
  const losses = totalDiscard(targets.map(target => target.summary));
  if (discardCategories.some(category => losses[category] > 0)) {
    pageCancel.value = { phase: "confirming", plan };
    focusCancelDialog();
  } else executePageCancel(plan, targets);
}

function focusCancelDialog() {
  void nextTick(() => {
    const dialog = cancelDialog.value;
    if (dialog) (dialog.querySelector<HTMLElement>("button:not(:disabled)") ?? dialog).focus({ preventScroll: true });
  });
}

function closePageCancel(restore: boolean) {
  const { plan } = pageCancel.value!;
  pageCancel.value = null;
  pageController.releaseSend();
  if (restore) void nextTick(() => {
    if (active.value !== null && batchVisible(plan)) restoreFocus(active.value);
  });
}

function keepPageCancel() {
  if (pageCancel.value && pageCancel.value.phase !== "executing") closePageCancel(true);
}

function confirmPageCancel() {
  const current = pageCancel.value;
  if (current) executePageCancel(current.plan, cancelTargets.value);
}

function executePageCancel(plan: CancelPlan, targets: readonly PageCancelTarget[]) {
  let settle!: () => void;
  const settled = new Promise<void>(resolve => { settle = resolve; });
  pageCancel.value = { phase: "executing", plan, settled };
  cancelBusy.value = true;
  const batch: Extract<Paging, { kind: "cancel" }> = {
    kind: "cancel", plan, id: plan.id, visitKey: plan.visitKey, order: plan.order, ids: targets.map(({ id }) => id),
    submitted: false, facts: new Map(), result: { awaiting: [], failures: new Map() }, settle,
  };
  paging.value = batch;
  focusCancelDialog();
  void cancelMembers(targets, id => !terminals.has(id), submitPopup, cancelPopup).then(result => {
    batch.result = result;
    batch.submitted = true;
    void enqueue(finishPage);
  });
}

async function finishCancelPage(batch: Extract<Paging, { kind: "cancel" }>) {
  const { awaiting, failures } = batch.result;
  if (!awaiting.every(id => batch.facts.has(id))) return;
  paging.value = null;
  for (const id of failures.keys()) if (terminals.has(id)) failures.delete(id);
  try {
    await finishMixedPage(batch);
  } finally {
    for (const id of failures.keys()) if (terminals.has(id)) failures.delete(id);
    cancelBusy.value = false;
    if (failures.size) {
      pageCancel.value = { phase: "partial", plan: batch.plan, failures };
      focusCancelDialog();
    } else if (pageCancel.value) closePageCancel(true);
    batch.settle();
  }
}

function closeInbox() {
  if (settingsTarget.value) { void enqueue(() => leaveSettings()); return; }
  if (persistent.value) {
    void enqueue(closeWorkspace);
    return;
  }
  if (pageCancel.value && pageCancel.value.phase !== "executing") closePageCancel(false);
  openClose();
}

function uncoverWorkspaceTarget(id: string) {
  const target = requests.value.find(r => r.requestId === id);
  if (!target || terminals.has(id)) return false;
  if (macFilter.value !== "all" && macFilter.value !== originHostKey(target)) macFilter.value = "all";
  drawer.value = false;
  return true;
}
async function openWorkspaceTarget(id: string) {
  if (id) {
    if (!uncoverWorkspaceTarget(id)) return;
    if (active.value !== pageController.rowOf(id)) await select(id);
  }
  await revealWorkspace();
}
function focusInbox(id: string) {
  void enqueue(async () => {
    if (!id && !persistent.value) id = active.value ?? requests.value[0]?.requestId ?? "";
    if (!id && !persistent.value) return;
    if (id && (terminals.has(id) || !requests.value.some(r => r.requestId === id))) return;
    if (id && settingsTarget.value && !await leaveSettings()) return;
    const current = pageCancel.value;
    if (current?.phase === "executing") { void current.settled.then(() => focusInbox(id)); return; }
    if (current) {
      if (!id || visitKeyOf(id) === current.plan.visitKey) {
        if (persistent.value) await revealWorkspace();
        return;
      }
      closePageCancel(false);
    }
    if (persistent.value) {
      if (id && modal.value) modal.value = null;
      await openWorkspaceTarget(id);
    } else await select(id, true);
  });
}

async function terminal(id: string, winner: string, completion?: CompletionFeedback) {
  terminals.add(id);
  const suppressed = silentTerminals.delete(id);
  if (!requests.value.some(r => r.requestId === id)) return;
  // A note of the page that is being sent: its card stays until the whole page has gone.
  if (paging.value?.kind === "notes" && paging.value.ids.includes(id)) {
    if (completion) pagingCompletion = completion;
    await finishPage();
    return;
  }
  if (await leavePage(id, winner)) return;
  const wasActive = active.value === id;
  const feedback = suppressed ? undefined : completion;
  if (wasActive && winner === "popup" && feedback && !modal.value) {
    await completed(id, feedback); return;
  }
  // R4/R6/C22: decide with the queue as it is now. A user who is here (this window, or the app is active) is taken
  // to the next request; when nobody is looking and only secondary requests remain, the window goes small.
  const engaged = winner === "popup" || appActive.value || !!modal.value;
  const outcome = model.finish(collapseState({ keep: id }), id, { engaged });
  // D13: the open request ended elsewhere and there is a next one to go to. Nothing is held back for a notice: the ended
  // body stays up, inert, only until the next is ready, and then the next one says what happened. With no next one the
  // window closes below, at once and silently.
  if (wasActive && winner !== "popup" && !modal.value && view.value === "expanded" && !shifting.value && outcome.effect === "switch") {
    await completed(id, null, { source: winner }); return;
  }
  await removeAndReconcile([id]);
  if (modal.value && !snapshot.value.length) modal.value = null;
  if (!requests.value.length) await finishRound();
  else if (!modal.value && outcome.effect === "collapse") await shrinkAfterCompletion(outcome.state.active);
  else if (!modal.value && outcome.effect === "mini-resize") await shrink(outcome.state.active);
  else if (wasActive || !requests.value.some(r => r.requestId === active.value)) await advance(outcome.state.active);
}
function panePhase(key: string) {
  if (swap.value) {
    const { fromVisit, incomingVisit, incoming, phase } = swap.value;
    return phase === "out" ? (key === fromVisit ? "out" : undefined) : key === (incomingVisit ?? visitKeyOf(incoming)) ? phase : undefined;
  }
  if (!motion.value) return undefined;
  if (key !== motion.value.fromVisit && motion.value.phase === "prepare") return "prepare";
  if (motion.value.reduced) return undefined;
  if (motion.value.incomingVisit === key) return motion.value.phase;
  if (motion.value.fromVisit === key && motion.value.phase !== "waiting") return "out";
  return undefined;
}
const enteringEmpty = computed(() => persistent.value && motion.value?.phase === "in" && !motion.value.incoming);
const loadingInitialSnapshot = ref(true);
function answerShown(visit: InboxVisit) {
  return view.value === "expanded" && presentedVisit() === visit.key && !terminals.has(visit.representative)
    && !loadingInitialSnapshot.value && !shifting.value && !panePhase(visit.key) && motion.value?.phase !== "prepare";
}
// The project group that folds away with the request that just ended (its last one), if any.
const collapsingGroup = computed<string | null>(() => {
  const path = motion.value?.group;
  if (!path || motion.value!.reduced || motion.value!.phase === "waiting") return null;
  return requests.value.some(r => r.project === path && !terminals.has(r.requestId)) ? null : path;
});
function consequences(items: PopupInboxRequest[]) {
  const parts = (["ask", "permission", "stop", "note"] as const).map(kind => {
    const n = items.filter(r => inboxKind(r) === kind).length;
    return n ? t(`popup.inbox.consequence.${kind}`, { n }, n) : "";
  }).filter(Boolean);
  const n = items.filter(r => drafts.value.has(r.requestId)).length;
  if (n) parts.push(t("popup.inbox.draftsLost", { n }, n));
  return parts.join(t("popup.inbox.separator"));
}
function openClose() {
  if (!requests.value.length || modal.value || cancelBusy.value || advancing.value) return;
  if (requests.value.every(r => inboxKind(r) === "note" && !drafts.value.has(r.requestId))) {
    dismissSnapshot([...requests.value]);
    return;
  }
  // The confirmation has no room in the small window: expand onto the request it would open first (spec §2.3).
  if (view.value === "collapsed") {
    void enqueue(async () => {
      const target = model.defaultOpenTarget(collapseState());
      if (target) await select(target, true);
      showCloseDialog();
    });
    return;
  }
  showCloseDialog();
}
function showCloseDialog() {
  if (!requests.value.length || modal.value || advancing.value) return;
  rememberFocus();
  modal.value = { ids: requests.value.map(r => r.requestId), current: active.value };
  error.value = "";
  void nextTick(() => continueButton.value?.focus());
}
function continueAnswering() {
  if (cancelBusy.value) return;
  modal.value = null; error.value = "";
  void nextTick(() => {
    if (active.value !== null) restoreFocus(active.value);
  });
}
function cancelSnapshot(all: boolean) {
  if (!modal.value) return;
  const items = all ? snapshot.value : currentSnapshot.value;
  const animateCurrent = !all || (snapshot.value.length === 1 && snapshot.value[0].requestId === active.value);
  dismissSnapshot(items, animateCurrent);
}
// "All received" on a folded row (docs/specs/agent-note-groups.md H3): each note is marked received on its own, as closing the
// window does (N5). A note that holds a reply, an annotation or a file keeps it from being one click: the content would be lost.
function acknowledgeRow(id: string) {
  const row = pageController.rowFor(id);
  if (blocked.value || !row?.canAcknowledgeAll) return;
  const members = rowMembers(row.representativeId);
  if (members.length < 2) return;
  const isActiveRow = active.value !== null && members.includes(active.value);
  dismissSnapshot(requests.value.filter(r => members.includes(r.requestId)), isActiveRow);
}
async function clearAllToEmpty(ids: ReadonlySet<string>) {
  const from = active.value!;
  swap.value = null;
  const timer = transitionClock(); clock = timer;
  clearListEmptyPhase();
  clearArrivingFromEmpty();
  advancing.value = true;
  motion.value = { from, fromVisit: visitKeyOf(from)!, completion: "cancelled", phase: "out", incoming: null,
    incomingVisit: undefined, reduced: false, rowHeight: 0, group: null, groupHeight: 0, batch: true };
  try {
    await nextTick();
    if (disposed || timer.cancelled) return;
    const collapse = timer.wait(answerTransition.queue);
    if (!await timer.wait(answerTransition.exit)) return;
    motion.value.phase = "in";
    if (renderedSidebar.value || drawer.value) setListEmptyPhase("in", listEmptyTransition.enter);
    if (!await collapse || disposed) return;
    ids.forEach(removeLocal);
    if (!requests.value.length) await finishRound();
  } finally {
    timer.cancel(); if (clock === timer) clock = null;
    motion.value = null; advancing.value = false;
  }
}
function dismissSnapshot(items: PopupInboxRequest[], animateCurrent = false) {
  if (cancelBusy.value) return;
  if (animateCurrent && active.value && items.some(item => item.requestId === active.value)) {
    const next = nextInboxRequest(ordered.value, active.value, terminals);
    if (next) for (const member of rowMembers(next)) preparedIds.value.add(member);
  }
  const dismissedIds = new Set(items.map(item => item.requestId));
  const crossHost = items.some(item => item.origin?.kind === "remote");
  const localItems = crossHost ? items.filter(item => item.origin?.kind !== "remote") : items;
  const remoteItems = crossHost ? items.filter(item => item.origin?.kind === "remote") : [];
  cancelBusy.value = true; error.value = "";
  const finishRead = async (read: string[]) => {
    const left: string[] = [];
    for (const id of read) if (!await leavePage(id, "popup")) left.push(id);
    if (left.length) {
      const current = active.value;
      const outcome = current && left.includes(current)
        ? model.finish(collapseState({ keep: current }), current, { engaged: true })
        : null;
      if (animateCurrent && current && left.includes(current) && view.value === "expanded" && !modal.value) {
        const rowSet = new Set(pageController.rowFor(current)?.memberIds ?? [current]);
        for (const id of left) if (!rowSet.has(id)) removeLocal(id);
        // Clear cancelBusy so the incoming card's native preview is not blocked during transition.
        cancelBusy.value = false;
        await completed(current, "sent");
        return true;
      }
      for (const id of left) removeLocal(id);
      if (!requests.value.length) await finishRound();
      else if (view.value === "collapsed") await shrink(outcome?.state.active ?? null);
      else if (outcome) await advance(outcome.state.active);
      return outcome !== null;
    }
    return false;
  };
  const runHost = async (
    hostItems: PopupInboxRequest[],
    read: string[],
    failures: Array<{ host: string; message: string }>,
    stopOnError: boolean,
  ) => {
    for (const item of hostItems) {
      const { requestId, interaction } = item;
      if (terminals.has(requestId) || !requests.value.some(r => r.requestId === requestId)) continue;
      const note = interaction.type === "ask" && interaction.request.async ? interaction.request : null;
      if (!note && !animateCurrent) silentTerminals.add(requestId);
      try {
        if (note) {
          await submitPopup(noteAcknowledgement(note), requestId);
          terminals.add(requestId);
          read.push(requestId);
        } else await cancelPopup(requestId);
      } catch (e) {
        silentTerminals.delete(requestId);
        const host = item.origin?.kind === "remote" ? (item.origin.hostName || item.origin.hostId) : t("popup.inbox.thisMac");
        failures.push({ host, message: String(e) });
        if (!note && stopOnError) break;
      }
    }
  };
  void enqueue(async () => {
    let activeRead = false;
    const localFailures: Array<{ host: string; message: string }> = [];
    try {
      const read: string[] = [];
      await runHost(localItems, read, localFailures, !crossHost);
      const bulkEmpty = persistent.value && workspaceExpanded.value && !reducedMotion() && !crossHost
        && !localFailures.length && !animateCurrent && active.value !== null && items.length > 0
        && requests.value.every(r => dismissedIds.has(r.requestId));
      if (bulkEmpty) {
        modal.value = null;
        cancelBusy.value = false;
        dismissedIds.forEach(id => terminals.add(id));
        await clearAllToEmpty(dismissedIds);
        return;
      }
      if (!localFailures.length) modal.value = null;
      activeRead = await finishRead(read);
      if (localFailures.length) {
        error.value = !crossHost && localFailures.length === 1
          ? localFailures[0].message
          : t("popup.inbox.cancelPartialHost", { details: localFailures.map(f => `${f.host}: ${f.message}`).join("; ") });
      }
    } finally {
      cancelBusy.value = false;
      if (activeRead && !modal.value && active.value && view.value === "expanded") {
        await nextTick();
        restoreFocus(active.value);
      }
    }
  });
  // Dispatch remote host cancellations outside the shared UI queue so a slow or offline Mac
  // never blocks local completion updates or newly arrived requests.
  if (remoteItems.length) {
    const byHost = new Map<string, PopupInboxRequest[]>();
    for (const item of remoteItems) {
      const key = originHostKey(item);
      const list = byHost.get(key);
      if (list) list.push(item);
      else byHost.set(key, [item]);
    }
    const remoteRead: string[] = [];
    const remoteFailures: Array<{ host: string; message: string }> = [];
    void Promise.all([...byHost.values()].map(list => runHost(list, remoteRead, remoteFailures, false))).then(() => {
      if (disposed) return;
      if (remoteRead.length) void enqueue(() => finishRead(remoteRead));
      if (remoteFailures.length) {
        const details = remoteFailures.map(f => `${f.host}: ${f.message}`).join("; ");
        error.value = t("popup.inbox.cancelPartialHost", { details });
      }
    });
  }
}
function keydown(event: KeyboardEvent) {
  if (event.key === "Escape" && inboxSidebar.value?.agentPopoverOpen) return;
  if (settingsTarget.value) {
    if (!event.isComposing && primaryModifierPressed(event) && event.key.toLowerCase() === "w") {
      event.preventDefault();
      event.stopImmediatePropagation();
      closeInbox();
    }
    return;
  }
  if (persistent.value && !event.isComposing && !event.defaultPrevented) {
    if (event.key === "Escape" && drawer.value && !document.querySelector(".inbox-row-menu")) {
      event.preventDefault(); drawer.value = false; return;
    }
    if ((!active.value || drawer.value) && primaryModifierPressed(event) && event.key.toLowerCase() === "w") {
      event.preventDefault(); closeInbox(); return;
    }
  }
  if (pageCancel.value) {
    const close = primaryModifierPressed(event) && event.key.toLowerCase() === "w";
    if (close) { event.preventDefault(); closeInbox(); return; }
    if (event.key === "Escape") { event.preventDefault(); keepPageCancel(); return; }
    if (event.key === "Tab") {
      event.preventDefault();
      const buttons = [...cancelDialog.value!.querySelectorAll<HTMLButtonElement>("button:not(:disabled)")];
      if (buttons.length) {
        const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
        buttons[(index + (event.shiftKey ? -1 : 1) + buttons.length) % buttons.length].focus();
      }
    } else if (event.key === "Enter" && (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey)) event.preventDefault();
    return;
  }
  if (event.isComposing) return;
  if (view.value === "collapsed" && primaryModifierPressed(event) && event.key.toLowerCase() === "w") {
    event.preventDefault();
    if (!blocked.value) openClose();
    return;
  }
  if (!modal.value) return;
  if (event.key === "Escape") { event.preventDefault(); continueAnswering(); }
  if (event.key === "Tab") {
    const buttons = [...(root.value?.querySelectorAll<HTMLButtonElement>(".inbox-close-dialog button:not(:disabled)") ?? [])];
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
    event.preventDefault(); buttons[(index + (event.shiftKey ? -1 : 1) + buttons.length) % buttons.length]?.focus();
  }
}
const titleDrag = workspaceTitleDrag(() => void getCurrentWindow().startDragging());

function beginResize(event: PointerEvent) {
  if (event.button !== 0 || blocked.value) return;
  event.preventDefault();
  const divider = event.currentTarget as HTMLElement;
  const start = event.clientX, initial = sidebarWidth.value;
  divider.setPointerCapture(event.pointerId);
  divider.classList.add("resizing");
  let width = initial, frame = 0;
  let pending = false, ending = false, stopped = false, lastApplied = initial, finishSent = false;
  const apply = () => {
    frame = 0;
    if (pending || stopped || disposed) return;
    pending = true;
    void enqueue(async () => {
      const requested = width, finished = ending;
      try {
        const result = await invoke<InboxLayout>("popup_inbox_resize_sidebar", { width: requested, finished });
        allocation.value = result;
        sidebarWidth.value = result.sidebarWidth;
        lastApplied = requested; finishSent = finished;
      } catch (e) { stopped = true; throw e; }
    }).finally(() => {
      pending = false;
      if (!disposed && !stopped && !finishSent && (ending || width !== lastApplied) && !frame) frame = requestAnimationFrame(apply);
    });
  };
  const move = (e: PointerEvent) => { width = Math.max(180, initial + e.clientX - start); if (!frame) frame = requestAnimationFrame(apply); };
  const end = () => {
    divider.classList.remove("resizing");
    ending = true;
    cancelAnimationFrame(frame);
    frame = 0;
    apply();
    divider.removeEventListener("pointermove", move);
    divider.removeEventListener("lostpointercapture", end);
  };
  divider.addEventListener("pointermove", move); divider.addEventListener("lostpointercapture", end);
}
onMounted(async () => {
  window.addEventListener("keydown", keydown, true);
  document.addEventListener("visibilitychange", flushArrivals);
  // A popup can be shown without activating the app, so the starting state is asked of native; an event that arrives
  // before the answer is newer than it.
  let activityHeard = false;
  let newTaskSupportedUpdated = false;
  // Register all inbox Tauri event listeners concurrently before fetching the initial snapshot.
  const registered = await Promise.all([
    listen<{ inboxRaiseOnAsk?: boolean; inboxSystemNotifications?: boolean; alwaysOnTop?: boolean; newTaskSupported?: boolean }>("settings-updated", ({ payload }) => {
      if (payload.alwaysOnTop !== undefined && payload.alwaysOnTop !== pinPreference) {
        pinPreference = payload.alwaysOnTop;
        deferredPin = false;
        if (!persistent.value) pin.value = pinPreference;
      }
      if (payload.inboxRaiseOnAsk !== undefined) raiseOnAsk.value = payload.inboxRaiseOnAsk;
      if (payload.inboxSystemNotifications !== undefined) systemNotifications.value = payload.inboxSystemNotifications;
      if (payload.newTaskSupported !== undefined) {
        newTaskSupportedUpdated = true;
        newTaskSupported.value = payload.newTaskSupported;
      }
    }),
    listen<string[]>("popup-flight-targets", ({ payload }) => { void enqueue(() => aimWorkspace(payload)); }),
    listen<[string, boolean]>("popup-flight-settled", ({ payload: [id, landed] }) => {
      arrivalSettled(id, landed ? "landed" : "cancelled");
    }),
    listen("popup-inbox-presented", () => { hostPresented = true; void nextTick(flushArrivals); }),
    listen<{ requestId: string; title: string }>("popup-session-title", event => {
      const { requestId, title } = event.payload;
      if (terminals.has(requestId) || !title.trim()) return;
      // Keep enrichment that arrives while init or another request's layout is still pending.
      sessionTitles.set(requestId, title);
      const request = requests.value.find(request => request.requestId === requestId);
      if (request) request.agentSessionTitle = title;
    }),
    listen<{ requestId: string; status: string; show?: PopupInboxRequest | null }>("popup-body-state", event => {
      const { requestId, status, show } = event.payload;
      if (terminals.has(requestId)) return;
      const index = requests.value.findIndex(r => r.requestId === requestId);
      if (index < 0) {
        pendingBodyStates.set(requestId, { status, show });
        return;
      }
      pendingBodyStates.delete(requestId);
      if (show && status === "ready") {
        if (requests.value[index].origin?.kind === "remote" && requests.value[index].origin.bodyState !== "ready") {
          scopes.delete(requestId);
        }
        requests.value[index] = {
          ...show,
          agentSessionTitle: sessionTitles.get(requestId) ?? show.agentSessionTitle ?? requests.value[index].agentSessionTitle,
        };
      } else if (requests.value[index].origin?.kind === "remote") {
        requests.value[index] = {
          ...requests.value[index],
          origin: { ...requests.value[index].origin, bodyState: status },
        };
      }
    }),
    listen<PopupInboxRequest>("popup-inbox-show", event => {
      const show = event.payload;
      if (motion.value && !enteringEmpty.value && !motion.value.batch && !terminals.has(show.requestId) && !requests.value.some(r => r.requestId === show.requestId)) {
        append(show); earlyArrivals.add(show.requestId);
        if (!persistent.value) arriving.value.add(show.requestId);
      }
      void enqueue(() => add(show));
    }),
    listen<{ requestId: string; winner: string; thisDesktopWon?: boolean; completion?: CompletionFeedback; keepDraft?: boolean }>("popup-inbox-terminal", event => {
      const { requestId, completion, keepDraft, thisDesktopWon } = event.payload;
      const winner = thisDesktopWon === undefined ? event.payload.winner
        : thisDesktopWon ? "popup" : event.payload.winner === "popup" ? "remote" : event.payload.winner;
      // Before anything may drop the event: the host holds on until it is answered, even if only with nothing.
      if (keepDraft) keepDraftOf(requestId);
      const batch = paging.value && paging.value.kind !== "notes" && paging.value.ids.includes(requestId) ? paging.value : null;
      if (batch && !batch.facts.has(requestId)) {
        batch.facts.set(requestId, { winner, completion });
        pageController.stopSpeech(requestId);
        void enqueue(finishPage);
      }
      if (terminals.has(requestId)) return;
      terminals.add(requestId); pendingBodyStates.delete(requestId); settleReady(requestId); cancelArrival(requestId);
      if (motion.value?.incoming === requestId) {
        motion.value.incoming = null; motion.value.incomingVisit = undefined; motion.value.phase = "prepare";
      }
      if (!batch) {
        const cancel = pageCancel.value;
        const kept = cancel?.phase === "confirming" && cancel.plan.id === requestId;
        if (kept) closePageCancel(false);
        const failedCancel = cancel?.phase === "partial" && cancel.failures.delete(requestId);
        if (failedCancel) {
          if (cancel.failures.size) pageCancel.value = { ...cancel };
          else closePageCancel(false);
        }
        if (kept) void enqueue(async () => {
          await terminal(requestId, winner, completion);
          if (active.value !== null && batchVisible(cancel.plan)) restoreFocus(active.value);
        });
        else void enqueue(() => terminal(requestId, winner, failedCancel ? undefined : completion));
      }
    }),
    listen<boolean>("popup-app-active", event => { activityHeard = true; appActivity(!!event.payload); }),
    listen<boolean>("popup-inbox-minimized", event => {
      minimized.value = event.payload;
      if (persistent.value && workspaceExpanded.value && !miniPeek) void workspace({ kind: "foreground" });
    }),
    listen("popup-inbox-raised", markWorkspaceOpen),
    listen("popup-inbox-close", closeInbox),
    listen<string>("popup-inbox-settings", ({ payload }) => {
      if (loadingInitialSnapshot.value) beginSettings(payload);
      else void enqueue(() => showSettings(payload));
    }),
    listen<boolean>("popup-inbox-mode", event => { setWorkspace(event.payload); }),
    listen<boolean>("popup-inbox-preferred-mode", event => {
      const next = !!event.payload;
      preferredPersistent.value = next;
      if (next !== persistent.value) modeSwitchDismissed.value = false;
    }),
    listen<string>("popup-mini-hover", ({ payload }) => {
      if (!persistent.value) return;
      if (!payload) { springBackMini(); return; }
      void enqueue(() => peekFromMini(payload));
    }),
    listen<{ id: string; paths: string[] }>("popup-mini-drop", event => {
      if (!persistent.value || blocked.value) return;
      const { id: row, paths } = event.payload;
      const id = pageController.dropMember(row);
      if (terminals.has(id) || !requests.value.some(r => r.requestId === id)) return;
      const from = draggingOutOf();
      const reason = from === id ? "own_drag_out" : !paths.length ? "no_paths" : !droppable.value.has(id) ? "not_accepting" : null;
      if (reason) {
        reportDrop({ kind: "turned_away", reason, paths, id, target: "row", own: !!from });
        if (from !== id) focusInbox(id);
        return;
      }
      // Delivery enqueues its own reveal after the receiver finishes reading.
      void deliverDrop({ id, question: receivers.get(id)?.currentQuestion() ?? 0 }, paths, "row", !!from)
        .catch(e => { error.value = String(e); });
    }),
    listen<string>("popup-inbox-focus", event => focusInbox(event.payload)),
    listen<InboxLayout>("popup-inbox-layout", ({ payload }) => {
      if (payload.revision <= ignoredPreviewResizeRevision || (allocation.value && payload.revision < allocation.value.revision)
        || (pendingPreviewResize && !pendingPreviewResize())) return;
      allocation.value = payload;
      sidebarWidth.value = payload.sidebarWidth;
    }),
    listen("popup-displays-changed", () => {
      if (persistent.value && mainOpen.value) void enqueue(() => geometry());
    }),
    listen("popup-inbox-reconcile", () => { void enqueue(() => geometry()); }),
    // The window's own drag-drop events (C28): one listener routes a drag to any request, instead of each request's core.
    getCurrentWebview().onDragDropEvent(event => { void drop.onEvent(event.payload); }),
    listen<boolean>("popup-connection", event => { updating.value = event.payload; }),
    listen<boolean>("popup-host-outdated", event => {
      hostOutdated.value = !!event.payload;
      if (event.payload) outdatedDismissed.value = false;
    }),
    listen<{ handoffId: string }>("popup-host-reload", event => {
      if (event.payload?.handoffId) void handleHostReload(event.payload.handoffId);
    }),
    listen<string | null>("popup-host-reload-aborted", event => {
      if (persistent.value) hostReloadFailed(event.payload);
      else {
        reloading.value = false;
        reloadBusy.value = false;
        if (event.payload) say(event.payload, "warn");
      }
    }),
  ]);
  if (disposed) {
    registered.forEach(off => off());
    return;
  }
  listeners.push(...registered);
  void invoke<boolean>("popup_app_active")
    .then(active => { if (!activityHeard && typeof active === "boolean") appActive.value = active; })
    .catch(() => {});
  const snapshot = await popupInboxInit();
  raiseOnAsk.value = snapshot.raiseOnAsk ?? false;
  systemNotifications.value = snapshot.systemNotifications ?? false;
  if (!newTaskSupportedUpdated) newTaskSupported.value = snapshot.newTaskSupported ?? false;
  pinPreference = snapshot.pinPreference ?? false;
  preferredPersistent.value = snapshot.preferredPersistent ?? !!snapshot.persistent;
  if (snapshot.persistent) {
    setWorkspace(true);
    if (!settingsTarget.value && snapshot.settingsTab != null) beginSettings(snapshot.settingsTab);
    const crossModeReload = !!snapshot.reloaded && !snapshot.reloadView?.workspace && snapshot.requests.length > 0;
    mainOpen.value = snapshot.focusedRequestId != null || !!snapshot.restoreFocus || !!snapshot.reloadView?.workspace?.open || crossModeReload;
  }
  updating.value = snapshot.updating ?? false;
  hostOutdated.value = snapshot.outdated ?? false;
  reloadedFromHandoff.value = snapshot.reloaded ?? false;
  hostPresented ||= snapshot.presented ?? false;
  recovered.value = snapshot.recovered;
  await enqueue(async () => {
    // A fresh cold host may receive a burst before its WebView subscribes. Restored
    // or already-presented snapshots keep their unread state without replaying it.
    const initialArrival = !snapshot.recovered && !snapshot.reloaded && !hostPresented;
    const fresh = initialArrival ? snapshot.requests.filter(r =>
      !terminals.has(r.requestId) && liveDelivery(r) && !requests.value.some(old => old.requestId === r.requestId)) : [];
    const liveIds = new Set(snapshot.requests.map(r => r.requestId));
    const rv = snapshot.reloadView;
    if (rv) {
      if (rv.groupOrder?.length) groupOrder.value = [...rv.groupOrder];
      visited.value = new Set((rv.visited ?? []).filter(id => liveIds.has(id)));
      secondary.value = new Set((rv.secondary ?? []).filter(id => liveIds.has(id)));
      if (rv.macFilter) macFilter.value = rv.macFilter;
    }
    const explicitFocus = Boolean(snapshot.focusedRequestId);
    const restoreCollapsed = !persistent.value && rv?.view === "collapsed" && snapshot.requests.length > 0;
    const preferredFocus = snapshot.focusedRequestId
      ?? (rv?.activeRequestId && liveIds.has(rv.activeRequestId) ? rv.activeRequestId : null)
      ?? (rv?.lastBrowsed && liveIds.has(rv.lastBrowsed) ? rv.lastBrowsed : null);
    const reveal = () => settingsTarget.value || snapshot.focusedRequestId != null || snapshot.restoreFocus
      || (persistent.value && !!snapshot.reloaded && !rv?.workspace && snapshot.requests.length > 0);
    const newestAsk = persistent.value && !reveal() && !rv?.workspace && canRaise()
      ? fresh.filter(r => !quietNote(r)).sort(compareInboxRequests).pop() : undefined;
    // Install the whole list before selecting, so the first commit already has the final sidebar and preview.
    const opening = reconcilePresentation({ kind: "snapshot", requests: snapshot.requests, focused: preferredFocus ?? newestAsk?.requestId,
      insert: insertInitial,
      open: async (pending, id, hasQuestionAndNotes) => {
        const arrivals = persistent.value || hasQuestionAndNotes ? [] : fresh;
        const strong = arrivals.some(r => !quietNote(r));
        if (deferredPin && strong) await applyDeferredPin();
        else if (deferredPin && hasQuestionAndNotes) pin.value = true;
        for (const request of arrivals) arriving.value.add(request.requestId);
        try {
          // Selection cancels the flights of the opened row's members.
          await selectInitial(id, explicitFocus && id === preferredFocus, strong, restoreCollapsed);
          if (disposed || active.value === null) return;
          if (restoreCollapsed && view.value === "expanded") {
            await shrink(active.value, true);
            if (active.value && readyIds.has(active.value)) {
              await reconcilePresentation({ kind: "showReady", id: active.value });
            }
          }
          await reportArrivals(pending);
        } catch (e) { interruptArrivals(pending, strong, e); }
      },
    });
    try {
      if (opening) await opening;
      else for (const request of snapshot.requests) await add(request, initialArrival && !persistent.value);
    } finally {
      loadingInitialSnapshot.value = false;
    }
    if (!opening && preferredFocus) {
      await reconcilePresentation({ kind: "snapshotFocus", id: preferredFocus, open: id => select(id, explicitFocus) });
    }
    if (persistent.value) {
      secondary.value.clear();
      if (reveal()) {
        await updateCompact();
        await revealWorkspace();
      } else if (rv?.workspace) {
        minimized.value = rv.workspace.minimized;
        tucked.value = !rv.workspace.open && !rv.workspace.minimized && snapshot.requests.length > 0;
        await updateCompact();
        await workspace({ kind: "resume", open: rv.workspace.open, minimized: minimized.value, mini: !!rv.workspace.mini });
      } else if (fresh.length) {
        if (newestAsk) {
          await notifyWorkspace(newestAsk);
          for (const r of fresh) {
            if (r !== newestAsk) await updateCompact(r.requestId, quietNote(r) ? "quiet" : "normal");
          }
        } else {
          for (const r of fresh) await notifyWorkspace(r);
        }
      } else if (snapshot.requests.length) void updateCompact();
      const preview = rv?.workspace?.preview;
      if (active.value && preview && rowMembers(active.value).includes(preview.requestId)) {
        await awaitPage(active.value);
        const ctx = members.get(preview.requestId)?.contexts.ctx;
        if (preview.question == null) ctx?.openAttachment(preview.index);
        else ctx?.openReplyImage(preview.question, preview.index);
      }
    }
    if (!persistent.value && rv?.view === "collapsed" && requests.value.length > 0 && view.value === "expanded") {
      await shrink(active.value, true);
    }
    if (snapshot.reloaded && requests.value.length > 0) {
      if (persistent.value) {
        showReloaded.value = true;
        later(() => { showReloaded.value = false; }, NOTICE_MS.info);
      } else say(t("popup.inbox.reloaded"), "info");
    }
  });
});
onBeforeUnmount(() => {
  disposed = true; drop.dispose(); window.removeEventListener("keydown", keydown, true);
  for (const visitFind of noteVisitFinds.values()) visitFind.dispose();
  document.removeEventListener("visibilitychange", flushArrivals);
  pendingArrivals.clear(); arrivalNotice.value?.clear();
  clock?.cancel(); readyWaiters.forEach(waiters => waiters.forEach(resolve => resolve())); readyWaiters.clear();
  listeners.forEach(off => off()); timers.forEach(clearTimeout);
});
</script>

<template>
  <div ref="root" class="inbox-root" :inert="!!settingsTarget" :class="{ 'inbox-workspace': persistent, 'with-drawer': drawer, 'preview-only': previewOnly, 'workspace-signal': listUnread && !renderedSidebar, 'inbox-expanded': renderedSidebar, 'inbox-native': nativeCanvas, 'inbox-frozen': frozenCanvas }" :style="rootStyle" :data-completion-phase="motion?.phase"
    :data-view="look" :data-primary="hasPrimary ? 'yes' : 'no'" :data-sidebar="sidebar ? 'on' : 'off'" :data-settled="settled ? 'yes' : 'no'" :data-lights="nativeCanvas ? 'hide' : 'keep'" :data-shifting="shifting ? 'yes' : 'no'"
    :data-motion-paused="persistent && !workspaceExpanded ? '' : undefined"
    :data-dragging="drop.dragging.value ? 'yes' : 'no'"
    @scroll.capture="($event.target as Element).classList.contains('inbox-navigation') && retargetWorkspace()"
    @pointerdown="persistent && titleDrag($event)">
    <button v-if="drawer" class="workspace-scrim" type="button" :aria-label="t('popup.workspace.toggle')" @click="drawer = false"></button>
    <InboxSidebar v-if="renderedSidebar || drawer" ref="inboxSidebar"
      :agent-hosts="agentStatus.hosts.value" @agent-row-tool="openAgentRowTool"
      :agent-status="persistent ? agentStatus.summary.value : null" :agent-now-ms="agentStatus.nowMs.value" :agent-anchors="agentStatus.anchors.value" :new-task-supported="newTaskSupported"
      @agent-popover-toggle="agentStatus.setClockRunning" @open-agent="openAgentFromPopover" @open-agents-window="openAgentsWindowNeutral" @open-new-task="openNewTaskFromPopover"
      :persistent="persistent" :filter-dots="filterDots" @tool="openWorkspaceTool" :projects="visibleProjects" :selected-id="look === 'collapsed' ? null : selectedId" :arriving="arriving" :flashed="flashed" :blocked="blocked" :motion="motion" :collapsing-group="collapsingGroup"
      :list-empty-phase="listEmptyPhase" :arriving-group="arrivingGroup"
      :droppable="droppableRows" :drop-target="drop.aim.value?.hit.kind === 'row' ? drop.aim.value.hit.id : null" :dwell="drop.dwell.value"
      :mac-filters="macFilters" :mac-filter="macFilter" :mac-receive-paused="macReceivePaused"
      @device-menu-open="$event !== 'local' && refreshMacPeers()" @device-action="onDeviceAction"
      @toggle="toggleSidebar" @cancel-all="drawer = false; showCloseDialog()" @close-workspace="closeInbox" @choose="openFromList" @remember="rememberFocus" @mark="markLater" @unmark="unmarkLater" @acknowledge="acknowledgeRow" @row-tool="openRowTool" @expand="expandFromList" @shrink="shrinkWindow" @filter-mac="macFilter = $event">
      <PopupHostNotice v-if="dockedNotice" workspace :kind="dockedNotice" :busy="reloadBusy" :detail="reloadFailure" @reload="requestHostReload" @dismiss="dismissHostNotice" />
    </InboxSidebar>
    <div v-if="renderedSidebar" class="inbox-divider" role="separator" aria-orientation="vertical" :aria-label="t('popup.inbox.resize')" @pointerdown="beginResize"></div>
    <!-- Setup registers each member in this flush, before its popup_init can resolve. -->
    <PopupMember v-for="request in mounted" :key="request.origin?.kind === 'remote' ? request.requestId + '/' + request.origin.bodyState : request.requestId" :scope="scopeFor(request.requestId)" :register="registerMember" />
    <main class="inbox-body" :data-motion-paused="look === 'collapsed' ? '' : undefined"
      :data-tauri-drag-region="persistent ? '' : undefined" :inert="drawer || blocked || view === 'collapsed'" :data-host-notice="hostNotice ?? undefined">
      <button v-if="persistent && !renderedSidebar && !previewOnly" class="workspace-toggle" :class="{ unread: listUnread, 'update-ready': !!briefKind }"
        :title="briefTitle"
        :aria-label="t('popup.workspace.toggle')" @click="toggleSidebar">
        <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="3"/><path d="M10 4v16"/></svg><span>{{ enteringEmpty ? 0 : projection.byRowKey.size }}</span>
      </button>
      <Transition name="host-notice" :css="!persistent">
        <PopupHostNotice v-if="bodyNotice" :workspace="persistent" :kind="bodyNotice" :busy="reloadBusy" :detail="reloadFailure" @reload="requestHostReload" @dismiss="dismissHostNotice" />
      </Transition>
      <div v-if="persistent && (!requests.length || enteringEmpty)" class="workspace-empty" :data-answer-phase="enteringEmpty ? 'in' : undefined" data-tauri-drag-region="deep">
        <svg viewBox="0 0 48 48" aria-hidden="true"><circle cx="24" cy="24" r="20"/><path d="m15 24 6 6 12-13"/></svg>
        <h2>{{ t(updating ? "popup.workspace.offline" : "popup.workspace.empty") }}</h2>
        <InboxNotificationHint v-if="isMac && systemNotifications && !updating && !requests.length && !loadingInitialSnapshot && mainOpen"
          :active="workspaceFront && !blocked" />
        <p v-else-if="!updating">{{ t("popup.workspace.detail") }}</p>
      </div>
      <button v-if="layoutReview" class="inbox-layout-review" @click="toggleReviewSidebar">{{ renderedSidebar ? '隐藏 Sidebar' : '显示 Sidebar' }} · 几何测试</button>
      <div v-for="visit in visits" v-show="(visit.key === presentedVisit() && (!terminals.has(visit.representative) || motion?.fromVisit === visit.key || retainsBatchFrame(visit.key))) || (motion?.phase === 'prepare' && visit.key === motion.fromVisit)" :key="visit.key" class="inbox-request" :class="{ 'inbox-preparing': motion?.incomingVisit === visit.key && motion.phase === 'prepare' }" :data-answer-phase="panePhase(visit.key)" :data-inbox-request="visit.representative" :inert="visit.key !== presentedVisit()">
        <PopupRegions v-if="visit.members.length" :members="visit.members" :representative-id="visit.representative" :question-id="visit.questionId" :question-is-multi="visit.questionIsMulti" :answer-shown="answerShown(visit)" :preview-owner-id="previewOwnerOf(visit.key)" :hold-preview="holdSwitchPreview === visit.key" :visit-find="noteVisitFinds.get(visit.key)" />
      </div>
    </main>
    <!-- While the page is disabled (a reload, a dialog, the window changing form) the body and the list are inert, and the drag regions
         inside them with them. This strip is outside both, so the window can still be moved by its title strip (macOS only; CSS). -->
    <div v-if="blocked" class="inbox-drag-shield" data-tauri-drag-region aria-hidden="true"></div>
    <!-- The small window's accent frame; it fades in once the window has gathered. -->
    <div class="mini-ring" aria-hidden="true"></div>
    <InboxArrivalNotice v-if="!persistent" ref="arrivalNotice" :measure="measureArrival" @settled="arrivalSettled" />
    <div v-if="notice" class="inbox-notice" :data-level="noticeLevel" :role="noticeLevel === 'warn' ? 'alert' : 'status'">{{ notice }}</div>
    <!-- The request the user was on ended elsewhere (spec D13): the card that took its place says so, then the chip leaves. -->
    <Transition name="inbox-hint">
      <div v-if="endedHint && endedHint.id === active && look === 'expanded'" class="inbox-hint" role="status"
        :style="endedHint.placed ? { left: `${endedHint.placed.left}px`, top: `${endedHint.placed.top}px` } : undefined">
        <svg class="inbox-hint-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <circle cx="12" cy="12" r="9" />
          <path d="M12 11v5" />
          <path d="M12 8h.01" />
        </svg>
        <span class="inbox-hint-text">{{ t("popup.inbox.ended") }}</span>
        <template v-if="endedHint.source">
          <span class="inbox-hint-dot" aria-hidden="true">·</span>
          <span class="inbox-hint-source">{{ endedHint.source }}</span>
        </template>
      </div>
    </Transition>
    <div v-if="pageCancel" class="inbox-close-backdrop page-cancel-backdrop" @click.self="keepPageCancel">
      <section ref="cancelDialog" class="confirm-box page-cancel-dialog" role="dialog" aria-modal="true"
        aria-labelledby="page-cancel-title" :aria-busy="pageCancel.phase === 'executing'" tabindex="-1">
        <p id="page-cancel-title" class="confirm-title">
          {{ t(pageCancel.phase === 'executing' ? 'popup.pageCancel.working' : pageCancel.phase === 'partial' ? 'popup.pageCancel.failureTitle' : 'popup.pageCancel.title') }}
        </p>
        <template v-if="pageCancel.phase === 'partial'">
          <p class="confirm-desc page-cancel-failed" role="status">{{ t('popup.pageCancel.failed', { n: cancelTargets.length }, cancelTargets.length) }}</p>
          <ul class="page-cancel-failures">
            <li v-for="target in cancelTargets" :key="target.id" :data-cancel-failure="target.id">
              <p class="page-cancel-failure-label">
                {{ target.acknowledgement
                  ? t('popup.pageCancel.noteLabel', { title: shortTitle(requests.find(request => request.requestId === target.id)!) })
                  : t('popup.question.single') }}
              </p>
              <p class="page-cancel-failure-reason">
                {{ t(target.acknowledgement ? 'popup.pageCancel.noteError' : 'popup.pageCancel.askError', { message: pageCancel.failures.get(target.id) }) }}
              </p>
            </li>
          </ul>
        </template>
        <template v-else-if="pageCancel.phase === 'confirming'">
          <p v-if="cancelNoteCount" class="page-cancel-consequence">{{ t('popup.inbox.consequence.note', { n: cancelNoteCount }, cancelNoteCount) }}</p>
          <p class="page-cancel-consequence">{{ t('popup.inbox.consequence.ask', { n: 1 }, 1) }}</p>
        </template>
        <div v-if="pageCancel.phase !== 'executing' && lossCategories.length" class="page-cancel-losses">
          <p>{{ t('popup.pageCancel.losses') }}</p>
          <ul>
            <li v-for="category in lossCategories" :key="category" :data-discard="category">{{ t(`popup.pageCancel.${category}`, { n: cancelLosses[category] }, cancelLosses[category]) }}</li>
          </ul>
        </div>
        <div v-if="pageCancel.phase !== 'executing'" class="confirm-actions">
          <button class="btn page-cancel-keep" type="button" @click="keepPageCancel">{{ t('popup.pageCancel.keep') }}</button>
          <button class="btn btn-danger page-cancel-apply" type="button" @click="confirmPageCancel">
            {{ t(pageCancel.phase === 'partial' ? 'popup.pageCancel.retry' : 'popup.pageCancel.confirm') }}
          </button>
        </div>
      </section>
    </div>
    <div v-if="modal" class="inbox-close-backdrop" @click.self="continueAnswering">
      <section class="inbox-close-dialog" role="dialog" aria-modal="true" aria-labelledby="inbox-close-title">
        <h2 id="inbox-close-title">{{ t('popup.inbox.closeTitle') }}</h2>
        <p>{{ consequences(snapshot) }}</p>
        <p v-if="newAfterModal" class="inbox-close-new">{{ t('popup.inbox.newExcluded', { n: newAfterModal }, newAfterModal) }}</p>
        <p v-if="error" class="status-error" role="alert">{{ error }}</p>
        <button ref="continueButton" class="inbox-continue" :disabled="cancelBusy" @click="continueAnswering">{{ t('popup.inbox.continue') }}</button>
        <button v-if="snapshot.length > 1" :disabled="cancelBusy || !currentSnapshot.length" @click="cancelSnapshot(false)">{{ t('popup.inbox.cancelCurrent') }}<small>{{ consequences(currentSnapshot) }}</small></button>
        <button class="inbox-cancel" :disabled="cancelBusy || !snapshot.length" @click="cancelSnapshot(true)">{{ t(snapshot.length > 1 ? 'popup.inbox.cancelAll' : 'popup.inbox.cancelOne') }}</button>
      </section>
    </div>
    <p v-else-if="error" class="inbox-error" role="alert">{{ error }}</p>
    <Teleport to="body">
      <InboxSettings v-if="settingsTarget" ref="settings" :target="settingsTarget" :arrivals="newInSettings.length"
        :style="nativeCanvas ? rootStyle : undefined" @close="closeInbox"
        @view="enqueue(() => leaveSettings(true))" @restart="enqueue(() => leaveSettings(false, true))" />
    </Teleport>
  </div>
</template>

<style>
.inbox-layout-review { position: absolute; z-index: 90; top: 4px; left: 190px; padding: 4px 12px; border: 1px solid #8884; border-radius: 6px; background: var(--surface-overlay); color: var(--text-primary); font-size: 11px; cursor: pointer; }
/* Both layouts keep the same main origin. Only the transition pins the body's extent. */
.inbox-root.inbox-native { display: block; }
/* The Sidebar column sits at the window's left edge (`--inbox-visible-left`), which is also where a single request's list is. */
.inbox-native .inbox-sidebar { position: absolute; left: var(--inbox-visible-left); top: 0; bottom: 0; width: var(--inbox-sidebar); }
.inbox-native .inbox-divider { position: absolute; left: calc(var(--inbox-canvas-left) - 6px); top: 0; bottom: 0; width: 6px; }
.inbox-native .inbox-body { position: absolute; left: var(--inbox-canvas-left); top: 0; bottom: 0; right: 0; width: auto; }
.inbox-native.inbox-frozen .inbox-body { right: auto; width: var(--inbox-body-width); }
.inbox-native .inbox-close-backdrop { left: var(--inbox-visible-left); width: var(--inbox-visible-width); right: auto; }
.inbox-native .inbox-notice, .inbox-native .inbox-error { left: calc(var(--inbox-canvas-left) + var(--inbox-main) / 2); }
.inbox-root {
  --ms: 0ms; --inbox-ease: cubic-bezier(.2, 0, 0, 1); --inbox-ease-in: cubic-bezier(.4, 0, 1, 1); --inbox-ease-out: cubic-bezier(0, 0, .2, 1);
  --inbox-lift: 16px; --inbox-win-radius: 16px;
  position: relative; width: 100vw; height: 100vh; display: grid; grid-template-columns: minmax(0, 1fr); overflow: hidden; color: var(--text-primary);
}
/* Measuring the small layout must neither animate nor paint anything. */
.inbox-root[data-still], .inbox-root[data-still] *, .inbox-root[data-still] *::before, .inbox-root[data-still] *::after { transition: none !important; animation: none !important; }
/* The answer body and the list cross-fade while the window changes form. */
.inbox-body { transition: opacity calc(var(--ms) * .5) var(--inbox-ease-out) calc(var(--ms) * .4), visibility 0s linear calc(var(--ms) * .4); }
.inbox-root[data-view="collapsed"] .inbox-body { opacity: 0; visibility: hidden; pointer-events: none; transition: opacity calc(var(--ms) * .42) var(--inbox-ease-in) 0ms, visibility 0s linear calc(var(--ms) * .42); }
.inbox-root[data-shifting="yes"] :is(.inbox-body, .inbox-sidebar) { will-change: opacity; }
.inbox-root[data-shifting="yes"] .sb-lift { will-change: transform; }
.inbox-divider { transition: opacity calc(var(--ms) * .3) ease; }
.inbox-root[data-sidebar="off"] .inbox-divider, .inbox-root[data-view="collapsed"] .inbox-divider { opacity: 0; }
.mini-ring {
  position: absolute; z-index: 60; left: var(--inbox-visible-left); top: 0; width: var(--mini-w); height: var(--mini-h); border-radius: var(--inbox-win-radius);
  pointer-events: none; opacity: 0; box-shadow: inset 0 0 0 1.5px color-mix(in srgb, var(--accent) 70%, transparent);
  transition: opacity calc(var(--ms) * .25) ease 0ms;
}
.inbox-root[data-view="collapsed"] .mini-ring { opacity: 1; transition: opacity calc(var(--ms) * .4) ease calc(var(--ms) * .6); }
/* Files over the small window: the accent frame turns solid and bold, so it is clear that resting here opens the window. */
.inbox-root[data-dragging="yes"][data-view="collapsed"] .mini-ring {
  opacity: 1; box-shadow: inset 0 0 0 3px var(--accent), inset 0 0 26px color-mix(in srgb, var(--accent) 35%, transparent);
  transition-delay: 0ms;
}
.inbox-root.inbox-expanded { grid-template-columns: var(--inbox-sidebar) 6px minmax(0, 1fr); }
/* Windows and Linux have no pinned canvas to lay such a list out beside the body. A list that is not a Sidebar column (a single
   request's small window, its hidden measuring pass, and the list fading out once the window has expanded) must not take a grid
   column from the body: the body keeps the whole window it has afterwards, and the list lies at the left edge, where the small
   window's list is. Otherwise the body is squeezed for the frames before the window changes form, and again until the list goes. */
.inbox-root:not(.inbox-native)[data-sidebar="off"] { grid-template-columns: minmax(0, 1fr); }
.inbox-root:not(.inbox-native)[data-sidebar="off"] .inbox-sidebar { position: absolute; left: 0; top: 0; bottom: 0; width: var(--inbox-sidebar); }
.inbox-root:not(.inbox-native)[data-sidebar="off"] .inbox-divider { display: none; }
/* Only the answer body moves; native preview, navbar and footer retain their positions. */
.inbox-request[data-answer-phase="out"] .content, .inbox-request[data-answer-phase="out"] .composer-dock { animation: inbox-answer-out 126ms cubic-bezier(.4, 0, 1, 1) both; }
.inbox-request[data-answer-phase="prepare"] .content, .inbox-request[data-answer-phase="prepare"] .composer-dock { opacity: 0; transform: translateY(14px); }
.workspace-empty[data-answer-phase="in"] ~ .inbox-request { display: none; }
.workspace-empty[data-answer-phase="in"], .inbox-request[data-answer-phase="in"] .content, .inbox-request[data-answer-phase="in"] .composer-dock { animation: inbox-answer-in 174ms cubic-bezier(0, 0, .2, 1) both; }
@keyframes inbox-answer-out { to { opacity: 0; transform: translateY(-14px); } }
@keyframes inbox-answer-in { from { opacity: 0; transform: translateY(14px); } to { opacity: 1; transform: translateY(0); } }
.inbox-divider { cursor: col-resize; background: color-mix(in srgb, currentColor 8%, transparent); touch-action: none; }
.inbox-body { min-width: 0; min-height: 0; position: relative; display: flex; flex-direction: column; }
.inbox-body[inert] { pointer-events: none; }
.inbox-request { flex: 1; min-height: 0; height: 100%; }
.inbox-request.inbox-preparing { position: absolute; inset: 0; visibility: hidden; }
.inbox-request .popup-shell, .inbox-request .popup-status { height: 100%; width: 100%; }
/* The window's own notice (PopupHostNotice) takes the Agent session title's place in the title strip while it is up. */
.inbox-body .session-strip { transition: opacity 160ms ease; }
.inbox-body[data-host-notice] .session-strip { opacity: 0; }
@media (prefers-reduced-motion: reduce) { .inbox-body .session-strip { transition: none; } }
/* The title strip's grip while the page is disabled: the body and the list are inert then, and their drag regions with them. It spans the
   window's visible width above everything, dialogs included, and only on macOS, where the strip is part of the web content; elsewhere the
   native title bar moves the window. */
.inbox-drag-shield { display: none; }
.macos .inbox-drag-shield { display: block; position: absolute; z-index: 120; top: 0; left: 0; right: 0; height: 30px; }
.macos .inbox-native .inbox-drag-shield { left: var(--inbox-visible-left); width: var(--inbox-visible-width); right: auto; }
.inbox-notice, .inbox-error { position: absolute; z-index: 110; bottom: 30px; left: 50%; transform: translateX(-50%); padding: 10px 18px; border-radius: 12px; background: var(--surface-overlay, #fff); box-shadow: 0 4px 24px #0002; font-size: 13px; }
/* A notice only informs: it must not catch clicks meant for the footer under it, nor wrap at half the window's width. */
.inbox-notice { pointer-events: none; width: max-content; max-width: min(420px, 80%); }
/* A warning says what went wrong and what to do about it: wider, and marked with the warning color. */
.inbox-notice[data-level="warn"] { max-width: min(520px, 92%); line-height: 1.5; box-shadow: 0 4px 24px #0002, inset 3px 0 0 var(--accent-orange, #ff9500); }
/* The chip over the lower edge of the title bar of the card that took an ended request's place (spec D13). It hangs from the
   bar in the band between the title row and the question's first line, takes no clicks, and moves nothing: the card under it
   is already where it stays. `left` / `top` are set from the measured title bar; the values here are the fallback when there
   is none to measure. */
.inbox-hint {
  position: absolute; z-index: 90; left: 50%; top: 56px; margin-top: -7px; transform: translateX(-50%);
  display: flex; align-items: center; gap: 7px; width: max-content; max-width: min(440px, calc(100% - 32px)); box-sizing: border-box;
  padding: 4px 12px 4px 9px; border-radius: 999px; font-size: 12px; line-height: 16px; white-space: nowrap;
  color: var(--text-primary); pointer-events: none;
  background: color-mix(in srgb, var(--accent) 8%, var(--surface-overlay, #fff));
  border: var(--hairline, 1px) solid color-mix(in srgb, var(--accent) 26%, var(--border, #0001));
  box-shadow: 0 8px 24px color-mix(in srgb, #000 14%, transparent), 0 1px 2px color-mix(in srgb, #000 10%, transparent);
}
.inbox-hint-ico { flex: none; width: 14px; height: 14px; color: var(--accent); }
.inbox-hint-text { flex: none; }
.inbox-hint-dot { flex: none; color: var(--text-tertiary); }
.inbox-hint-source { min-width: 0; overflow: hidden; text-overflow: ellipsis; color: var(--text-secondary); }
.inbox-hint-enter-active { transition: opacity 220ms var(--inbox-ease-out) 80ms, transform 260ms var(--inbox-ease) 80ms; }
.inbox-hint-leave-active { transition: opacity 200ms var(--inbox-ease-in), transform 200ms var(--inbox-ease-in); }
.inbox-hint-enter-from, .inbox-hint-leave-to { opacity: 0; transform: translate(-50%, -6px); }
@media (prefers-reduced-motion: reduce) {
  .inbox-hint-enter-active, .inbox-hint-leave-active { transition: opacity 120ms linear; }
  .inbox-hint-enter-from, .inbox-hint-leave-to { transform: translateX(-50%); }
}
.inbox-close-backdrop { position: absolute; inset: 0; z-index: 100; background: #0003; display: grid; place-items: center; }
.page-cancel-dialog { text-align: start; }
.page-cancel-dialog .confirm-actions { justify-content: flex-end; margin-top: 16px; }
.page-cancel-consequence { margin: 5px 0; color: var(--text-secondary); font-size: 12px; }
.page-cancel-failed { margin-bottom: 8px; }
.page-cancel-failures { max-height: min(180px, 25vh); overflow-y: auto; margin: 0; padding: 0; list-style: none; font-size: 12px; }
.page-cancel-failures li + li { margin-top: 8px; }
.page-cancel-failures p { margin: 0; overflow-wrap: anywhere; }
.page-cancel-failure-label { color: var(--text-primary); font-weight: 600; }
.page-cancel-failure-reason { color: color-mix(in srgb, #e04036 66%, var(--text-primary)); }
.page-cancel-losses { margin-top: 12px; font-size: 12px; color: var(--text-secondary); }
.page-cancel-losses p { margin: 0; }
.page-cancel-losses ul { margin: 4px 0 0; padding-inline-start: 20px; }
.inbox-close-dialog { background: var(--surface-overlay, #fff); border-radius: 16px; padding: 24px; width: min(390px, calc(100% - 48px)); box-shadow: 0 12px 60px #0003; color: var(--text-primary, #222); }
.inbox-close-dialog h2 { font-size: 16px; margin: 0 0 14px; }
.inbox-close-dialog button small { display: block; font-size: 11px; font-weight: 400; opacity: .7; margin-top: 4px; }
.inbox-close-dialog p { font-size: 13px; line-height: 1.6; }
.inbox-close-dialog button { display: block; width: 100%; padding: 10px; margin-top: 9px; border: 1px solid #8883; border-radius: 8px; color: inherit; background: transparent; cursor: pointer; }
.inbox-close-dialog button:disabled { opacity: .4; cursor: default; }
.inbox-close-dialog .inbox-continue { color: white; background: #2685e8; border-color: #2685e8; }
.inbox-close-dialog .inbox-cancel { color: #d74343; }
.inbox-close-new { opacity: .6; }
.popup-submission-error { margin: 0; padding: 8px 14px; font-size: 12px; }
</style>
