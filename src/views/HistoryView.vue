<script setup lang="ts">
import { computed, defineAsyncComponent, onBeforeUnmount, onMounted, ref, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { applyTheme } from "../lib/theme";
import { applyLanguage } from "../i18n";
import {
  clearAllHistory,
  deleteHistoryEntries,
  historyEntry,
  historyList,
  historySearch,
  historyInit,
  openConsoleTarget,
  openPath,
  openTerminalPath,
  openTodos,
  searchSessionTitles,
} from "../lib/ipc";
import type {
  AgentKind,
  HistoryEntry,
  HistoryEntryResponse,
  HistoryListEntry,
  HistoryOpenRequest,
  HistorySessionGroup,
  ProjectInfo,
  SessionTitlePeriod,
  SessionTitleSearchHit,
  ThemeMode,
} from "../lib/types";
import {
  ALL_HISTORY_PROJECTS,
  ALL_HISTORY_SESSIONS,
  agentKindOf,
  historyPartitionOf,
  historySessionToken,
  indexHistorySessions,
  matchesHistorySession,
  reconcileHistoryEntries,
  sameHistoryValue,
  shortSessionId,
} from "../lib/history";
import HistoryDetail from "../components/HistoryDetail.vue";
import SessionMarkEditor from "../components/SessionMarkEditor.vue";
import SessionMarkMenuItems from "../components/SessionMarkMenuItems.vue";
import { copyToClipboard } from "../lib/clipboard";
import { useSessionMarks } from "../lib/useSessionMarks";
import BrandBadge from "./setup/BrandBadge.vue";
import { hasAgentBadge, resolveAgentBadgeId } from "./setup/brandBadges";
import FindBar from "./popup/FindBar.vue";
import InboxRowMenu from "./popup/InboxRowMenu.vue";
import SessionToolMenuItems from "./popup/SessionToolMenuItems.vue";
import { historySessionTools, type SessionTool } from "./popup/sessionTools";
import { provideAttachmentPanel } from "./popup/attachmentPanelContext";
import { frozenMainStyle, PREVIEW_DIVIDER_WIDTH, usePreviewDivider } from "./popup/usePreviewDivider";
import { LIST_COLLAPSE_BELOW, provideHistoryPreview, useHistoryPreview } from "./history/useHistoryPreview";
import HistoryListRow from "./history/HistoryListRow.vue";
import { buildHistoryRows, dateFormatter, fileName, highlightPattern, highlightText, indexLabels, relativeTime } from "./history/historyRows";
import { useHistoryTitles } from "./history/useHistoryTitles";
import { useHistoryVirtualList } from "./history/useHistoryVirtualList";
import AttachmentChips from "./history/AttachmentChips.vue";
import AttachmentFilter from "./history/AttachmentFilter.vue";
import PeriodChip from "./history/PeriodChip.vue";
import { useAttachmentFilter } from "./history/useAttachmentFilter";
import { createScopeIntent } from "./history/scopeMenuIntent";
import {
  indexTitles,
  searchHistory,
  inPeriod,
  otherPeriodsHints,
  sessionRowsOf,
} from "./history/titleMatch";
import { formatStamp, formerTitlesOf, periodAt, sameTitle } from "../lib/titleHistory";
// The panel and its divider are styled by the popup stylesheet (the same panel as in the popup).
import "./popup/popup.css";

const { t, locale } = useI18n();
const loadPanel = () => import("./popup/AttachmentPreviewPanel.vue");
const AttachmentPreviewPanel = defineAsyncComponent(loadPanel);

// The marks of sessions (docs/specs/session-marks.md): a chip on the avatar of each request, its label after the title. A
// request another Mac received shows the mark that Mac last sent for its session.
const { markOf } = useSessionMarks();
const ALL = ALL_HISTORY_PROJECTS;

const currentProject = ref("");
const currentProjectName = ref("");
const projects = shallowRef<ProjectInfo[]>([]);
const selected = ref<string>(ALL);
const selectedSession = ref(ALL_HISTORY_SESSIONS);
const entries = shallowRef<HistoryListEntry[]>([]);
const revision = ref<string | null>(null);
const activeDetail = shallowRef<HistoryEntry | null>(null);
const activeId = ref<string | null>(null);
const loading = ref(true);
const query = ref("");
const sessions = computed(() => indexHistorySessions(entries.value));
const { sessionTitles, titleTimelines, refreshTitles } = useHistoryTitles(sessions);
// Sessions whose titles match the search, whether or not any request of theirs does.
const titleHits = shallowRef<SessionTitleSearchHit[]>([]);
const titleSearchPending = ref(false);
let titleSearchSeq = 0;
let titleSearchTimer: ReturnType<typeof setTimeout> | undefined;
// The stretch of a session's time a title was in force, when the window was opened onto one title's requests.
const period = ref<null | { token: string; fromMs: number; toMs: number | null }>(null);
const confirmKind = ref<null | "scope" | "all">(null);
const pendingDeleteIds = shallowRef<string[]>([]);
const pendingDeleteContext = ref<null | {
  project: string;
  session: string;
  keywords: string;
  /** The attachment conditions in words; empty when none are active. */
  attachments: string;
}>(null);
const deleteBusy = ref(false);
const deleteError = ref("");
const deleteNotice = ref("");
const menuOpen = ref(false);
const scopeMenuOpen = ref(false);
const scopeMenuProject = ref(ALL);
// The session column's element: where the pointer is heading while it crosses project rows.
const scopeSessionPane = ref<HTMLElement | null>(null);
const scopeBtn = ref<HTMLButtonElement | null>(null);
// True while a project switch is deferred because the pointer is on its way to the session column.
const scopeMenuGuarding = ref(false);
const pendingDeleteScopeKind = ref<null | "search" | "session" | "project">(null);
let queuedOpenRequest: HistoryOpenRequest | null = null;
let noticeTimer: ReturnType<typeof setTimeout> | null = null;

function wordsOf(text: string) {
  return text.trim().toLowerCase().split(/\s+/).filter(Boolean);
}

const keywords = computed(() => wordsOf(query.value));
const searchWords = computed(() => keywords.value.join(" "));
const emptySearch = { words: [] as string[], bodyHits: new Map<string, Set<HistoryListEntry>>() };
const settledSearch = shallowRef(emptySearch);
const bodySearchPending = computed(() => searchWords.value !== settledSearch.value.words.join(" "));
let bodySearchSeq = 0;

// Indices belong to just one snapshot. Keep exact entry references so duplicate IDs never merge hits.
function settleBodySearch(words: string[], hitsByWord: number[][]) {
  bodySearchSeq++;
  const snapshot = entries.value;
  settledSearch.value = words.length ? {
    words,
    bodyHits: new Map(words.map((word, i) => [word, new Set(hitsByWord[i].map(index => snapshot[index]))])),
  } : emptySearch;
}

watch(searchWords, async text => {
  if (!text) return settleBodySearch([], []);
  const seq = ++bodySearchSeq;
  const rev = revision.value;
  if (rev === null || !bodySearchPending.value) return;
  const words = keywords.value;
  const result = await historySearch(rev, words);
  if (disposed || seq !== bodySearchSeq || rev !== revision.value) return;
  if (result.stale || result.revision !== rev) return reloadStale(result.revision);
  settleBodySearch(words, result.hitsByWord);
}, { flush: "sync" });

function agentLabel(kind: string): string {
  if (!kind) return "";
  const label = t(`agents.kind.${kind}`);
  return label === `agents.kind.${kind}` ? kind : label;
}

function projectName(path: string): string {
  if (!path) return t("history.unknownProject");
  return projects.value.find((project) => project.key === path)?.name || fileName(path);
}

function channelName(id: string): string {
  const key = `history.channel.${id}`;
  const name = t(key);
  return name === key ? t("history.channel.unknown") : name;
}

const projectEntries = computed(() => sessions.value.entriesFor(selected.value));
const sessionGroups = computed(() => sessions.value.groupsFor(selected.value));

interface Opt {
  token: string;
  label: string;
  compactLabel: string;
  title?: string;
}

const projectOptions = computed<Opt[]>(() => {
  const opts: Opt[] = [
    {
      token: ALL,
      label: t("history.allProjects"),
      compactLabel: t("history.allProjects"),
    },
  ];
  let hasCurrent = false;
  for (const project of projects.value) {
    if (project.key === currentProject.value) hasCurrent = true;
    const name = project.key ? project.name : t("history.unknownProject");
    opts.push({
      token: project.key,
      label: `${name} (${project.count})`,
      compactLabel: name,
      title: project.key,
    });
  }
  if (!hasCurrent && currentProject.value) {
    opts.push({
      token: currentProject.value,
      label: `${currentProjectName.value || projectName(currentProject.value)} (0)`,
      compactLabel: currentProjectName.value || projectName(currentProject.value),
      title: currentProject.value,
    });
  }
  return opts;
});

/** ` · N former names` for a session that has had other titles, else nothing. */
function formerNamesNote(token: string): string {
  const former = formerTitlesOf(titleTimelines.value[token]).length;
  return former ? ` · ${t("history.titleHistory.formerCount", { n: former }, former)}` : "";
}

function sessionOption(group: HistorySessionGroup): Opt {
  const count = group.count;
  const ref = group.ref;
  if (ref.type === "agent") {
    const title = sessionTitles.value[group.token];
    const id = shortSessionId(ref.sessionId);
    const compactLabel = title
      ? t("history.sessionAgentTitleCompact", {
          agent: agentLabel(ref.agentKind),
          title,
          id,
        })
      : t("history.sessionAgentCompact", { agent: agentLabel(ref.agentKind), id });
    return {
      token: group.token,
      label: title
        ? t("history.sessionAgentTitle", {
            agent: agentLabel(ref.agentKind),
            title,
            id,
            count,
          })
        : t("history.sessionAgent", { agent: agentLabel(ref.agentKind), id, count }),
      compactLabel,
      title: `${agentLabel(ref.agentKind)} · ${title ? `${title} · ` : ""}${ref.sessionId}${formerNamesNote(group.token)}`,
    };
  }
  if (ref.type === "mcp") {
    return {
      token: group.token,
      label: t("history.sessionMcp", { id: shortSessionId(ref.instanceId), count }),
      compactLabel: t("history.sessionMcpCompact", {
        id: shortSessionId(ref.instanceId),
      }),
      title: `${t("history.sessionMcpFull")} · ${ref.instanceId} · ${ref.project}`,
    };
  }
  return {
    token: group.token,
    label: t("history.sessionUnbound", { count }),
    compactLabel: t("history.sessionUnboundCompact"),
  };
}

const scopeMenuSessionGroups = computed(() => sessions.value.groupsFor(scopeMenuProject.value));
const scopeMenuSessionOptions = computed<Opt[]>(() => [
  {
    token: ALL_HISTORY_SESSIONS,
    label: t("history.allSessions"),
    compactLabel: t("history.allSessions"),
  },
  ...scopeMenuSessionGroups.value.map(sessionOption),
]);
const scopeMenuSpecificSessionOptions = computed(() =>
  scopeMenuSessionOptions.value.slice(1)
);
const scopeMenuAllSessionsLabel = computed(() =>
  scopeMenuProject.value === ALL
    ? t("history.allProjectsAllSessions")
    : t("history.thisProjectAllSessions")
);
// Names the project the session column belongs to; clicking a session commits this project.
const scopeMenuProjectOption = computed(() =>
  projectOptions.value.find((option) => option.token === scopeMenuProject.value)
);

const selectedProjectOption = computed(
  () =>
    projectOptions.value.find((option) => option.token === selected.value) ??
    projectOptions.value[0]
);
const selectedSessionOption = computed(() => {
  const group = sessionGroups.value.find(group => group.token === selectedSession.value);
  return group ? sessionOption(group) : { compactLabel: t("history.allSessions"), title: "" };
});
const scopeButtonLabel = computed(
  () => `${selectedProjectOption.value.compactLabel} · ${selectedSessionOption.value.compactLabel}`
);
const scopeButtonTooltip = computed(() =>
  [
    selectedProjectOption.value.title || selectedProjectOption.value.compactLabel,
    selectedSessionOption.value.title || selectedSessionOption.value.compactLabel,
  ].join(" · ")
);
// Anything narrower than "all projects · all sessions"; only then is there a scope to clear.
const scopeNarrowed = computed(
  () => selected.value !== ALL || selectedSession.value !== ALL_HISTORY_SESSIONS
);

// The period only means something inside the session it was made for.
const activePeriod = computed(() =>
  period.value && period.value.token === selectedSession.value ? period.value : null
);

const sessionEntries = computed(() => {
  const token = selectedSession.value;
  const inSession = token === ALL_HISTORY_SESSIONS ? projectEntries.value :
    projectEntries.value.filter(entry => matchesHistorySession(entry, token));
  const stretch = activePeriod.value;
  return stretch
    ? inSession.filter((entry) => inPeriod(entry, stretch.fromMs, stretch.toMs))
    : inSession;
});

// Project → session → period → keywords. The attachment conditions narrow this further and are a separate step so that
// changing a suffix never re-runs the (comparatively expensive) keyword matching.
const formatter = computed(() => dateFormatter(locale.value));
const rows = computed<ReturnType<typeof buildHistoryRows>>(previous => buildHistoryRows(entries.value, previous));
const attachmentIndex = computed(() => new Map(Array.from(rows.value, ([id, row]) => [id, row.facts])));
const pattern = computed(() => highlightPattern(settledSearch.value.words));
const labels = computed(() => indexLabels(rows.value, t));
const titles = computed(() => indexTitles(entries.value, sessionTitles.value, titleTimelines.value));
const search = computed(() => {
  const { words, bodyHits } = settledSearch.value;
  return words.length
    ? searchHistory(sessionEntries.value, words, rows.value, labels.value, titles.value, bodyHits)
    : { entries: sessionEntries.value, aliases: new Map<string, string>() };
});
const searchedEntries = computed(() => search.value.entries);
const aliasHits = computed(() => search.value.aliases);

const attach = useAttachmentFilter({ index: attachmentIndex, searched: searchedEntries });
const {
  filter: attachFilter,
  open: attachOpen,
  active: attachActive,
  filtered: filteredEntries,
  facet: attachFacet,
  chips: attachChips,
} = attach;

// An attachment condition or a period makes the list a search result: cleanup must only touch what is visible.
const isSearching = computed(
  () => keywords.value.length > 0 || attachActive.value || activePeriod.value !== null
);

// Sessions with more requests than the results show, because those fell under other titles.
const otherPeriods = computed(() =>
  otherPeriodsHints({
    results: filteredEntries.value,
    scope: sessionEntries.value,
    aliasHits: aliasHits.value,
    timelines: titleTimelines.value,
    resolved: sessionTitles.value,
  })
);
// Sessions that had a matching title but show no request of their own, listed under the results.
const includeSessions = computed(() =>
  keywords.value.length > 0 && selectedSession.value === ALL_HISTORY_SESSIONS && !attachActive.value
);
const awaitingTitles = computed(() => includeSessions.value && titleSearchPending.value);
const searchPending = computed(() => bodySearchPending.value || awaitingTitles.value);
const sessionRows = computed(() =>
  includeSessions.value
    ? sessionRowsOf({
        hits: titleHits.value,
        results: filteredEntries.value,
        localCounts: sessions.value.localCounts,
        project: selected.value,
        allProjects: ALL,
      })
    : []
);
const cleanupScopeKind = computed<"search" | "session" | "project" | "all">(
  () => {
    if (isSearching.value) return "search";
    if (selectedSession.value !== ALL_HISTORY_SESSIONS) return "session";
    if (selected.value !== ALL) return "project";
    return "all";
  }
);
const cleanupScopeEntries = computed(() =>
  isSearching.value ? filteredEntries.value : sessionEntries.value
);
const showScopeCleanup = computed(() => cleanupScopeKind.value !== "all");
const scopeCleanupLabel = computed(() => {
  const n = cleanupScopeEntries.value.length;
  switch (cleanupScopeKind.value) {
    case "search":
      return t("history.deleteSearchResults", { n });
    case "session":
      return t("history.clearSelectedSession", { n });
    case "project":
      return t("history.clearSelectedProject", { n });
    case "all":
      return t("history.clearAllCount", { n });
  }
});
const scopeConfirmTitle = computed(() => {
  switch (pendingDeleteScopeKind.value) {
    case "search":
      return t("history.confirmDeleteSearchTitle");
    case "session":
      return t("history.confirmClearSelectedSessionTitle");
    case "project":
      return t("history.confirmClearSelectedProjectTitle");
    default:
      return "";
  }
});
const scopeConfirmDesc = computed(() => {
  const n = pendingDeleteIds.value.length;
  switch (pendingDeleteScopeKind.value) {
    case "search":
      return t("history.confirmDeleteSearchDesc", { n });
    case "session":
      return t("history.confirmClearSelectedSessionDesc", { n });
    case "project":
      return t("history.confirmClearSelectedProjectDesc", { n });
    default:
      return "";
  }
});

const { list, positions, range, visible, vMeasure, onScroll, scrollToIndex } = useHistoryVirtualList(filteredEntries, entries);
const activeIndex = computed(() => activeId.value === null ? undefined : positions.value.get(activeId.value));
const activeSessionTitle = computed(() => {
  const entry = activeDetail.value;
  return entry ? sessionTitles.value[historyPartitionOf(entry).token] ?? "" : "";
});

function selectEntry(id: string) {
  activeId.value = id;
  list.value?.focus({ preventScroll: true });
}

function navigateList(event: KeyboardEvent) {
  if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey || confirmKind.value) return;
  const last = filteredEntries.value.length - 1;
  if (last < 0) return;
  const current = activeIndex.value ?? 0;
  let index: number;
  switch (event.key) {
    case "ArrowUp": index = Math.max(0, current - 1); break;
    case "ArrowDown": index = Math.min(last, current + 1); break;
    case "Home": index = 0; break;
    case "End": index = last; break;
    default: return;
  }
  event.preventDefault();
  activeId.value = filteredEntries.value[index].id;
  scrollToIndex(index);
}

// —— 附件预览：与弹窗同一块面板；窗口向右展开，放不下时回落为窗口内分栏（spec §10）——
// 预览跟随当前条目：换条目 / 条目被删时先收起，新条目从关闭开始。
const detailRef = ref<HTMLElement | null>(null);
// Vue assigns this ref only to the resolved, mounted panel. Closing or changing owners
// while the chunk loads cancels the mount, so an old import cannot reveal a split.
const panelRef = shallowRef<InstanceType<typeof AttachmentPreviewPanel> | null>(null);
const panelReady = computed(() => panelRef.value !== null);
const preview = provideHistoryPreview(
  useHistoryPreview({ entry: activeDetail, blocked: computed(() => confirmKind.value !== null), contentRef: detailRef, panelReady })
);
provideAttachmentPanel(preview.panel);
// ⌘F searches the record, or the attachment on show, whichever the reader last worked in.
const recordFind = preview.find;
const { previewLayout, previewOpen, previewTransition, resizePreview } = preview.attach;
watch(previewOpen, open => {
  if (open) void loadPanel();
});
const { beginDivider } = usePreviewDivider({
  mainWidth: () => previewLayout.value.mainWidth,
  resize: resizePreview,
});
const mountPanel = computed(() => previewOpen.value && previewLayout.value.side !== "closed");
const panelShown = computed(() => mountPanel.value && panelReady.value);
// Native resize owns the main frame, including while the panel loads or has already unmounted.
const splitLayout = computed(() => {
  const transition = previewTransition.value;
  if (transition && transition.side !== "closed") return transition;
  return previewLayout.value.side === "closed" ? null : previewLayout.value;
});
// With the panel inside the window the main region may be too narrow for list + detail: the list steps aside.
const listCollapsed = computed(() => !!splitLayout.value && splitLayout.value.mainWidth < LIST_COLLAPSE_BELOW);
const shellStyle = computed(() => {
  const layout = splitLayout.value;
  return {
    gridTemplateColumns: layout
      ? `${layout.mainWidth}px ${PREVIEW_DIVIDER_WIDTH}px minmax(0, 1fr)`
      : "minmax(0, 1fr)",
    gridTemplateRows: "minmax(0, 1fr)",
    gridTemplateAreas: layout ? "'main divider preview'" : "'main'",
    "--history-main-width": layout ? `${layout.mainWidth}px` : "100vw",
  };
});
const mainStyle = computed(() => frozenMainStyle(previewTransition.value));

function rowTitleOf(entry: HistoryListEntry): string {
  const row = rows.value.get(entry.id)!;
  return aliasHits.value.get(entry.id) ?? (row.recorded || sessionTitles.value[row.token] || "");
}

const visibleRows = computed(() => visible.value.map(entry => {
  const row = rows.value.get(entry.id)!;
  const mobileLabel = entry.channel === "ios"
    ? (entry.deviceName?.trim() || (entry.platform === "android" ? "Android" : entry.platform === "ios" ? "iOS" : channelName(entry.channel)))
    : channelName(entry.channel);
  return {
    row,
    agent: agentLabel(row.kind),
    mark: markOf(row.kind, entry.agentSessionId, entry.remote?.hostId),
    badge: entry.remote ? t(`history.remote.outcome.${entry.remote.outcome}`) : mobileLabel,
    title: rowTitleOf(entry),
    alias: aliasHits.value.has(entry.id),
  };
}));

/** The stretch a title was in force: when it began and when the next replaced it. */
function titleStretchText(period: SessionTitlePeriod): string {
  const to = period.toMs === null ? t("history.titleHistory.now") : formatStamp(period.toMs);
  return `${formatStamp(period.fromMs)} – ${to}`;
}

/** The latest stretch of a session found by its titles whose title matched. */
function matchedPeriodOf(hit: SessionTitleSearchHit): SessionTitlePeriod {
  return hit.matches[hit.matches.length - 1];
}

/** Whether the title that matched is one the session no longer has. */
function isFormerMatch(hit: SessionTitleSearchHit): boolean {
  return !!hit.currentTitle && !sameTitle(hit.currentTitle, matchedPeriodOf(hit).title);
}

/** Under a session found by its titles alone: where it ran, and what it is called now when that is another name. */
function sessionRowNote(hit: SessionTitleSearchHit): string {
  const parts: string[] = [];
  if (hit.project) parts.push(projectName(hit.project));
  if (isFormerMatch(hit)) parts.push(t("history.titleHistory.sessionNow", { title: hit.currentTitle }));
  return parts.join(" · ");
}

function sessionRowTooltip(hit: SessionTitleSearchHit): string {
  return [
    `${agentLabel(hit.agentKind)} · ${hit.sessionId}`,
    ...hit.matches.map((period) => `${period.title} (${titleStretchText(period)})`),
  ].join("\n");
}

watch(filteredEntries, (list) => {
  if (activeIndex.value === undefined) activeId.value = list[0]?.id ?? null;
});

// Release the old preview owner synchronously. Batch the fetch with any selection change caused by a new list.
watch(activeId, () => { activeDetail.value = null; }, { flush: "sync" });

let detailSeq = 0;
const detailRequests = new Map<string, Promise<HistoryEntryResponse>>();
watch(() => [activeId.value, revision.value] as const, async ([id, rev]) => {
  const seq = ++detailSeq;
  if (id === null || rev === null || activeIndex.value === undefined) return;
  const key = JSON.stringify([rev, id]);
  let request = detailRequests.get(key);
  if (!request) {
    request = historyEntry(rev, id).finally(() => detailRequests.delete(key));
    detailRequests.set(key, request);
  }
  const result = await request;
  if (disposed || seq !== detailSeq || rev !== revision.value || id !== activeId.value) return;
  if (result.stale || result.revision !== rev) return reloadStale(result.revision);
  if (!sameHistoryValue(activeDetail.value, result.entry)) activeDetail.value = result.entry;
  if (!result.entry) reloadStale();
});

watch([query, selected, selectedSession, period, attachFilter], () => scrollToIndex(0));

watch(sessionGroups, (groups) => {
  if (
    selectedSession.value !== ALL_HISTORY_SESSIONS &&
    !groups.some((group) => group.token === selectedSession.value)
  ) {
    selectedSession.value = ALL_HISTORY_SESSIONS;
  }
});

watch(projectOptions, (options) => {
  if (!options.some((option) => option.token === selected.value)) {
    selected.value = ALL;
    selectedSession.value = ALL_HISTORY_SESSIONS;
  }
});

/** The sessions that ever had a title containing every word searched for. */
async function searchTitleHistory() {
  clearTimeout(titleSearchTimer);
  const seq = ++titleSearchSeq;
  const words = keywords.value;
  try {
    const hits = await searchSessionTitles(words.join(" "));
    if (seq === titleSearchSeq) titleHits.value = hits;
  } catch {
    if (seq === titleSearchSeq) titleHits.value = [];
  } finally {
    if (seq === titleSearchSeq) titleSearchPending.value = false;
  }
}

// Typing is not worth a search for every letter.
watch(
  searchWords,
  (words) => {
    clearTimeout(titleSearchTimer);
    titleSearchSeq++;
    titleSearchPending.value = !!words;
    if (!words) {
      titleHits.value = [];
      return;
    }
    titleSearchTimer = setTimeout(() => void searchTitleHistory(), 150);
  },
  { flush: "sync" }
);

/** Show every request of one session, whatever title it had: the way out of a search that found only part of it. */
function viewWholeSession(token: string) {
  query.value = "";
  selectScope(selected.value, token);
}

// The condition tag of the stretch the window was opened onto: when it began and ended, and the title it was under.
const periodChip = computed(() => {
  const stretch = activePeriod.value;
  if (!stretch) return null;
  const from = formatStamp(stretch.fromMs);
  const to = stretch.toMs === null ? t("history.titleHistory.now") : formatStamp(stretch.toMs);
  return {
    label: t("history.titleHistory.period", { from, to }),
    title: periodAt(titleTimelines.value[stretch.token], stretch.fromMs)?.title ?? "",
  };
});

let loadSeq = 0;
let opening = false;
let reloadAfterOpen = false;
let initializing = true;
let reloading = false;
let staleRevision: string | null = null;
let observedRevision: string | null = null;

function reloadStale(observed?: string) {
  // A list already in flight may predate the newer revision a search or detail read just observed.
  if (reloading) {
    staleRevision = revision.value;
    if (observed && observed !== revision.value) observedRevision = observed;
  } else {
    void reload();
  }
}

const timeRevision = ref(0);
// An edit followed by Clear still overrides a pending channel's default search.
let queryRevision = 0;
watch(query, () => { queryRevision++; }, { flush: "sync" });

async function reload(request?: HistoryOpenRequest, initial = false) {
  if (!request && opening) {
    reloadAfterOpen = true;
    return;
  }
  const seq = ++loadSeq;
  // On first open the reader may already have typed during historyInit.
  const queryAtOpen = initial ? 0 : queryRevision;
  const filterAtOpen = attachFilter.value;
  function snapshotQuery() {
    if (!request || queryRevision !== queryAtOpen) return query.value;
    const target = request.keep ? null : request.target;
    return target?.type === "channel" ? channelName(target.channel) : "";
  }
  opening = !!request;
  reloading = true;
  try {
    // A file change during an open can be the arrival of the very session being requested.
    // Keep the request and publish only the snapshot taken after the last queued change.
    snapshot: while (true) {
      reloadAfterOpen = false;
      staleRevision = null;
      observedRevision = null;
      let words = wordsOf(snapshotQuery());
      const next = await historyList(words);
      if (seq !== loadSeq) return;
      if (reloadAfterOpen) continue;

      // An edit can also arrive during the search itself. Never publish indices from another revision.
      let hits = next.hitsByWord;
      let latest = wordsOf(snapshotQuery());
      while (words.join(" ") !== latest.join(" ")) {
        words = latest;
        if (!words.length) {
          hits = [];
          break;
        }
        const result = await historySearch(next.revision, words);
        if (seq !== loadSeq) return;
        if (reloadAfterOpen || result.stale || result.revision !== next.revision) continue snapshot;
        hits = result.hitsByWord;
        latest = wordsOf(snapshotQuery());
      }
      if (
        next.revision === staleRevision ||
        (observedRevision !== null && next.revision !== observedRevision)
      ) continue;
      projects.value = next.projects;
      entries.value = reconcileHistoryEntries(entries.value, next.entries);
      settleBodySearch(words, hits);
      revision.value = next.revision;
      timeRevision.value++;
      if (request) {
        if (!initial && attachFilter.value === filterAtOpen) attach.reset();
        query.value = snapshotQuery();
        applyOpenRequest(request);
      }
      break;
    }
    void refreshTitles("entries");
    if (!request && keywords.value.length) void searchTitleHistory();
  } finally {
    if (seq === loadSeq) {
      opening = false;
      reloading = false;
      loading.value = false;
    }
  }
}

// Hovering a project row shows its sessions, but the path from that row to a session crosses other
// project rows. The guard keeps the shown project while the pointer is heading for the session column.
const scopeIntent = createScopeIntent({
  target: () => scopeSessionPane.value?.getBoundingClientRect() ?? null,
  active: () => scopeMenuProject.value,
  activate: (token) => {
    scopeMenuProject.value = token;
  },
  onGuardChange: (guarding) => {
    scopeMenuGuarding.value = guarding;
  },
});

function onScopeProjectPointer(token: string, event: PointerEvent) {
  scopeIntent.pointer(token, {
    x: event.clientX,
    y: event.clientY,
    pointerType: event.pointerType,
  });
}

// Opening or closing the menu starts from a clean slate: no deferred switch, no departure point.
watch(scopeMenuOpen, () => scopeIntent.settle());

function toggleScopeMenu() {
  menuOpen.value = false;
  scopeMenuProject.value = selected.value;
  scopeMenuOpen.value = !scopeMenuOpen.value;
  if (scopeMenuOpen.value) {
    void refreshTitles("focus");
  }
}

function selectScope(projectToken: string, sessionToken: string) {
  period.value = null;
  selected.value = projectToken;
  selectedSession.value = sessionToken;
  scopeMenuOpen.value = false;
  activeId.value = filteredEntries.value[0]?.id ?? null;
  scrollToIndex(0);
}

// One step back to everything. The window opens on the asking session, but what is wanted is often an earlier answer
// from another one. Keywords and attachment conditions have clear controls of their own and stay.
function clearScope(event: MouseEvent) {
  const hadFocus = event.currentTarget === document.activeElement;
  selectScope(ALL, ALL_HISTORY_SESSIONS);
  // The button that was just used is gone: focus moves to the scope control instead of falling to the page.
  if (hadFocus) scopeBtn.value?.focus();
}

function toggleCleanupMenu() {
  scopeMenuOpen.value = false;
  menuOpen.value = !menuOpen.value;
}

function applyOpenRequest(request: HistoryOpenRequest) {
  if (request.project != null) {
    currentProject.value = request.project;
    currentProjectName.value = projectName(request.project);
  }
  selected.value = request.keep || request.all ? ALL : currentProject.value;
  selectedSession.value = ALL_HISTORY_SESSIONS;
  period.value = null;
  const target = request.keep ? null : request.target;
  if (target?.type === "channel") {
    selected.value = ALL;
  } else if (target) {
    const token = historySessionToken(target);
    if (sessions.value.groupsFor(ALL).some(group => group.token === token)) {
      selected.value = ALL;
      selectedSession.value = token;
      if (target.type === "agent" && typeof target.fromMs === "number") {
        period.value = { token, fromMs: target.fromMs, toMs: target.toMs ?? null };
      }
    }
  }
  activeId.value = filteredEntries.value[0]?.id ?? null;
  scrollToIndex(0);
}

async function handleOpenRequest(request: HistoryOpenRequest, initial = false) {
  menuOpen.value = false;
  scopeMenuOpen.value = false;
  if (initializing || deleteBusy.value) {
    queuedOpenRequest = request;
    return;
  }
  closeConfirm();
  await reload(request, initial);
}

function askClear(kind: "scope" | "all") {
  menuOpen.value = false;
  scopeMenuOpen.value = false;
  deleteError.value = "";
  if (kind === "scope") {
    if (bodySearchPending.value) return;
    pendingDeleteIds.value = cleanupScopeEntries.value.map((entry) => entry.id);
    if (!pendingDeleteIds.value.length) return;
    const scopeKind = cleanupScopeKind.value;
    if (scopeKind === "all") {
      pendingDeleteIds.value = [];
      return;
    }
    pendingDeleteScopeKind.value = scopeKind;
    pendingDeleteContext.value = {
      project: selectedProjectOption.value.compactLabel,
      session: selectedSessionOption.value.compactLabel,
      keywords: query.value.trim() || t("history.noKeywords"),
      attachments: attach.summary.value,
    };
  } else {
    pendingDeleteIds.value = [];
    pendingDeleteContext.value = null;
    pendingDeleteScopeKind.value = null;
  }
  confirmKind.value = kind;
}

function closeConfirm() {
  if (deleteBusy.value) return;
  confirmKind.value = null;
  pendingDeleteIds.value = [];
  pendingDeleteContext.value = null;
  pendingDeleteScopeKind.value = null;
  deleteError.value = "";
}

function showNotice(text: string) {
  deleteNotice.value = text;
  if (noticeTimer) clearTimeout(noticeTimer);
  noticeTimer = setTimeout(() => (deleteNotice.value = ""), 2500);
}

function showDeleteNotice(count: number) {
  showNotice(t("history.deletedCount", { n: count }));
}

function onDetailSessionIdCopied(ok: boolean) {
  showNotice(t(ok ? "popup.sessionTools.copied" : "popup.sessionTools.copyFailed"));
}

// Right-click menu on history request rows and title-search session rows (aligned with D128).
interface HistoryRowMenuTarget {
  x: number;
  y: number;
  sessionId: string;
  agentKind: string;
  project: string;
  hostId?: string;
  hostName?: string;
  title: string;
  filterToken: string | null;
}
const rowMenu = ref<HistoryRowMenuTarget | null>(null);
const editingMark = ref<{
  agentKind: AgentKind;
  sessionId: string;
  hostId?: string;
  hostName?: string;
  title: string;
  x: number;
  y: number;
} | null>(null);

const rowMenuTools = computed<SessionTool[]>(() => {
  const m = rowMenu.value;
  if (!m) return [];
  return historySessionTools({
    sessionId: m.sessionId,
    project: m.project,
    isRemote: !!m.hostId,
  });
});

const rowMenuMarkTarget = computed(() => {
  const m = rowMenu.value;
  if (!m || !m.sessionId || !hasAgentBadge(m.agentKind)) return null;
  return {
    agentKind: m.agentKind as AgentKind,
    sessionId: m.sessionId,
    ...(m.hostId ? { hostId: m.hostId, hostName: m.hostName } : {}),
    title: m.title,
  };
});

function openEntryMenu(event: MouseEvent, e: HistoryListEntry) {
  event.preventDefault();
  const partition = historyPartitionOf(e);
  const token = partition.ref.type === "unbound" ? null : partition.token;
  const canFilter =
    !!token &&
    (selectedSession.value !== token || query.value.trim() !== "" || !!period.value);
  rowMenu.value = {
    x: event.clientX,
    y: event.clientY,
    sessionId: e.agentSessionId?.trim() ?? "",
    agentKind: agentKindOf(e),
    project: e.project?.trim() ?? "",
    ...(e.remote?.hostId ? { hostId: e.remote.hostId, hostName: e.remote.hostName } : {}),
    title: rowTitleOf(e),
    filterToken: canFilter ? token : null,
  };
}

function openSessionRowMenu(
  event: MouseEvent,
  row: { token: string; hit: SessionTitleSearchHit; requests: number },
) {
  event.preventDefault();
  const canFilter =
    row.requests > 0 &&
    (selectedSession.value !== row.token || query.value.trim() !== "" || !!period.value);
  rowMenu.value = {
    x: event.clientX,
    y: event.clientY,
    sessionId: row.hit.sessionId.trim(),
    agentKind: row.hit.agentKind,
    project: row.hit.project?.trim() ?? "",
    title: row.hit.currentTitle,
    filterToken: canFilter ? row.token : null,
  };
}

function chooseRowFilterSession() {
  const token = rowMenu.value?.filterToken;
  rowMenu.value = null;
  if (token) viewWholeSession(token);
}

function editRowMark() {
  const target = rowMenuMarkTarget.value;
  const m = rowMenu.value;
  rowMenu.value = null;
  if (target && m) editingMark.value = { ...target, x: m.x, y: m.y };
}

const HISTORY_TOOL_FAILURE: Partial<Record<SessionTool, string>> = {
  folder: "popup.sessionTools.folderFailed",
  terminal: "sourceInfo.terminalFailed",
  copyId: "popup.sessionTools.copyFailed",
};

async function chooseRowTool(tool: SessionTool) {
  const m = rowMenu.value;
  rowMenu.value = null;
  if (!m) return;
  try {
    if (tool === "console") {
      if (!m.sessionId) return;
      await openConsoleTarget(m.hostId ?? null, m.sessionId);
    } else if (tool === "todos") {
      if (m.hostId || !m.project) return;
      await openTodos(m.project);
    } else if (tool === "folder") {
      if (m.hostId || !m.project) return;
      await openPath(m.project);
    } else if (tool === "terminal") {
      if (m.hostId || !m.project) return;
      await openTerminalPath(m.project);
    } else if (tool === "copyId") {
      if (!m.sessionId) return;
      const ok = await copyToClipboard(m.sessionId);
      showNotice(t(ok ? "popup.sessionTools.copied" : "popup.sessionTools.copyFailed"));
    }
  } catch (err) {
    console.warn("history session tool failed", tool, err);
    const failure = HISTORY_TOOL_FAILURE[tool];
    if (failure) showNotice(t(failure));
  }
}

function onWindowPointerDown(event: PointerEvent) {
  const target = event.target;
  if (
    menuOpen.value &&
    (!(target instanceof Element) || !target.closest(".clear-wrap"))
  ) {
    menuOpen.value = false;
  }
  if (
    scopeMenuOpen.value &&
    (!(target instanceof Element) || !target.closest(".scope-wrap"))
  ) {
    scopeMenuOpen.value = false;
  }
}

function onWindowBlur() {
  menuOpen.value = false;
  scopeMenuOpen.value = false;
}

function onWindowFocus() {
  void refreshTitles("focus");
  if (keywords.value.length) void searchTitleHistory();
}

async function doClear() {
  const kind = confirmKind.value;
  if (!kind || deleteBusy.value) return;
  const ids = [...pendingDeleteIds.value];
  deleteBusy.value = true;
  deleteError.value = "";
  try {
    const count =
      kind === "all" ? await clearAllHistory() : await deleteHistoryEntries(ids);
    confirmKind.value = null;
    pendingDeleteIds.value = [];
    pendingDeleteContext.value = null;
    pendingDeleteScopeKind.value = null;
    showDeleteNotice(count);
    await reload();
  } catch (error) {
    deleteError.value = t("history.deleteFailed", { error: String(error) });
  } finally {
    deleteBusy.value = false;
    const queued = queuedOpenRequest;
    queuedOpenRequest = null;
    if (queued) await handleOpenRequest(queued);
  }
}

const subscriptions: UnlistenFn[] = [];
let disposed = false;

onMounted(async () => {
  window.addEventListener("pointerdown", onWindowPointerDown);
  window.addEventListener("blur", onWindowBlur);
  window.addEventListener("focus", onWindowFocus);
  let themeChanged = false;
  let languageChanged = false;
  // Subscribe before taking the snapshot. An open event received during init supersedes the URL.
  const listeners = [
    listen("history-updated", () => {
      if (!initializing) void reload();
    }),
    listen("history-titles-updated", () => {
      void refreshTitles("change");
      if (keywords.value.length) void searchTitleHistory();
    }),
    listen<HistoryOpenRequest>("history-open-target", event => void handleOpenRequest(event.payload)),
    listen<{ theme?: ThemeMode; language?: string }>("settings-updated", ({ payload }) => {
      if (typeof payload.theme === "string") {
        themeChanged = true;
        applyTheme(payload.theme);
      }
      if (typeof payload.language === "string") {
        languageChanged = true;
        applyLanguage(payload.language);
      }
    }),
  ];
  const [init] = await Promise.all([historyInit(), ...listeners.map(async subscription => {
    const off = await subscription;
    if (disposed) off();
    else subscriptions.push(off);
  })]);
  if (disposed) return;
  if (!themeChanged) applyTheme(init.theme);
  if (!languageChanged) applyLanguage(init.lang);
  const params = new URLSearchParams(window.location.search);
  const urlProject = params.get("project");
  currentProject.value = urlProject ?? init.project;
  currentProjectName.value = params.get("projectName") ?? (urlProject === null ? init.projectName : "");
  let target: HistoryOpenRequest["target"] = null;
  const encodedTarget = params.get("historyTarget");
  if (encodedTarget) {
    try {
      target = JSON.parse(encodedTarget) as HistoryOpenRequest["target"];
    } catch {
      target = null;
    }
  }
  initializing = false;
  const queued = queuedOpenRequest;
  queuedOpenRequest = null;
  await handleOpenRequest(queued ?? {
    all: params.get("all") === "1",
    target,
    keep: params.get("historyKeep") === "1",
  }, true);
});

onBeforeUnmount(() => {
  window.removeEventListener("pointerdown", onWindowPointerDown);
  window.removeEventListener("blur", onWindowBlur);
  window.removeEventListener("focus", onWindowFocus);
  scopeIntent.dispose();
  clearTimeout(titleSearchTimer);
  disposed = true;
  loadSeq++;
  for (const off of subscriptions) off();
  if (noticeTimer) clearTimeout(noticeTimer);
});
</script>

<template>
  <div
    class="history-shell"
    :style="shellStyle"
    @pointerdown.capture="recordFind.noteFindInteraction"
    @wheel.capture.passive="recordFind.noteFindInteraction"
    @keydown.capture="recordFind.noteFindInteraction"
    @focusin.capture="recordFind.noteFindInteraction"
  >
    <div class="history" :class="{ 'list-collapsed': listCollapsed }" :style="mainStyle">
      <header class="hist-header" data-tauri-drag-region>
        <span class="hist-title" data-tauri-drag-region>{{ t("history.title") }}</span>
        <div class="hist-tools">
          <span v-if="deleteNotice" class="hist-notice" role="status">{{ deleteNotice }}</span>
          <div class="scope-wrap">
            <button
              ref="scopeBtn"
              class="scope-btn"
              :class="{
                'session-scoped': selectedSession !== ALL_HISTORY_SESSIONS,
                clearable: scopeNarrowed,
              }"
              type="button"
              :title="scopeButtonTooltip"
              :aria-label="t('history.scopeFilter')"
              :aria-expanded="scopeMenuOpen"
              aria-haspopup="menu"
              @click="toggleScopeMenu"
            >
              <svg class="scope-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 5h18M6 12h12M10 19h4" /></svg>
              <span class="scope-btn-label">{{ scopeButtonLabel }}</span>
              <svg class="scope-chevron" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6" /></svg>
            </button>
            <!-- A button of its own (a button cannot sit inside a button), drawn over the right end of the scope button. -->
            <button
              v-if="scopeNarrowed"
              type="button"
              class="scope-clear"
              :title="t('history.scopeClear')"
              :aria-label="t('history.scopeClear')"
              @click="clearScope"
            >
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M18 6 6 18M6 6l12 12" /></svg>
            </button>
            <div
              v-if="scopeMenuOpen"
              class="scope-menu"
              :class="{ guarding: scopeMenuGuarding }"
              role="menu"
              @pointerleave="scopeIntent.settle()"
            >
              <div class="scope-project-menu" :aria-label="t('history.projectFilter')">
                <button
                  v-for="o in projectOptions"
                  :key="o.token"
                  type="button"
                  role="menuitem"
                  :class="{
                    active: scopeMenuProject === o.token,
                    selected: selected === o.token,
                  }"
                  :title="o.title"
                  @pointerenter="onScopeProjectPointer(o.token, $event)"
                  @pointermove="onScopeProjectPointer(o.token, $event)"
                  @pointerleave="scopeIntent.leave(o.token)"
                  @focus="scopeIntent.choose(o.token)"
                  @click="scopeIntent.choose(o.token)"
                >
                  <span class="scope-project-label">{{ o.label }}</span>
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m9 18 6-6-6-6" /></svg>
                </button>
              </div>
              <div
                ref="scopeSessionPane"
                class="scope-session-menu"
                :aria-label="t('history.sessionFilter')"
                @pointerenter="scopeIntent.settle()"
              >
                <div
                  class="scope-session-title"
                  aria-hidden="true"
                  :title="scopeMenuProjectOption?.title"
                >
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 20h16a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13c0 1.1.9 2 2 2Z" /></svg>
                  <span class="scope-session-title-text">{{ scopeMenuProjectOption?.compactLabel }}</span>
                </div>
                <button
                  type="button"
                  role="menuitemradio"
                  :aria-checked="
                    selected === scopeMenuProject &&
                    selectedSession === ALL_HISTORY_SESSIONS
                  "
                  :class="{
                    selected:
                      selected === scopeMenuProject &&
                      selectedSession === ALL_HISTORY_SESSIONS,
                  }"
                  @click="selectScope(scopeMenuProject, ALL_HISTORY_SESSIONS)"
                >
                  <span class="scope-check">✓</span>
                  <span>{{ scopeMenuAllSessionsLabel }}</span>
                </button>
                <div
                  v-if="scopeMenuSpecificSessionOptions.length"
                  class="scope-divider"
                  role="separator"
                ></div>
                <button
                  v-for="o in scopeMenuSpecificSessionOptions"
                  :key="o.token"
                  type="button"
                  role="menuitemradio"
                  :aria-checked="
                    selected === scopeMenuProject && selectedSession === o.token
                  "
                  :class="{
                    selected:
                      selected === scopeMenuProject && selectedSession === o.token,
                  }"
                  :title="o.title"
                  @click="selectScope(scopeMenuProject, o.token)"
                >
                  <span class="scope-check">✓</span>
                  <span class="scope-session-label">{{ o.label }}</span>
                </button>
              </div>
            </div>
          </div>
          <div class="clear-wrap">
            <button class="clear-btn" type="button" @click="toggleCleanupMenu">
              {{ t("history.cleanup") }}
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6" /></svg>
            </button>
            <div v-if="menuOpen" class="clear-menu">
              <button
                v-if="showScopeCleanup"
                type="button"
                :disabled="bodySearchPending || cleanupScopeEntries.length === 0"
                @click="askClear('scope')"
              >
                {{ scopeCleanupLabel }}
              </button>
              <button type="button" @click="askClear('all')">
                {{ t("history.clearAllCount", { n: entries.length }) }}
              </button>
            </div>
          </div>
        </div>
      </header>

      <div class="hist-searchbar">
        <div class="hist-search">
          <div class="search-field">
            <svg class="search-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7" /><path d="m21 21-4.3-4.3" /></svg>
            <input
              v-model="query"
              type="search"
              class="search-input"
              :placeholder="t('history.searchPlaceholder')"
            />
            <button
              v-if="query"
              type="button"
              class="search-clear"
              :title="t('history.searchClear')"
              @click="query = ''"
            >
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M18 6 6 18M6 6l12 12" /></svg>
            </button>
          </div>
          <AttachmentFilter
            v-model="attachFilter"
            v-model:open="attachOpen"
            :facet="attachFacet"
            :match-count="filteredEntries.length"
            :chip-count="attachChips.length"
          />
        </div>
        <PeriodChip
          v-if="periodChip"
          :label="periodChip.label"
          :title="periodChip.title"
          @remove="period = null"
        />
        <AttachmentChips
          v-if="attachChips.length"
          :items="attachChips"
          @remove="attach.removeChip"
          @clear="attach.clear"
        />
      </div>

      <div class="hist-body">
        <!-- Left list -->
        <div v-if="loading" class="history-loading" role="status" aria-busy="true">
          {{ t("common.loading") }}
        </div>
        <ul
          v-else-if="filteredEntries.length || sessionRows.length"
          ref="list"
          class="entry-list"
          :aria-busy="searchPending || undefined"
          tabindex="0"
          :aria-label="t('history.title')"
          @scroll.passive="onScroll"
          @keydown.self="navigateList"
        >
          <li aria-hidden="true" :style="{ height: range.before + 'px' }"></li>
          <li
            v-for="(item, index) in visibleRows"
            :key="item.row.entry.id"
            v-measure="item.row.entry.id"
            :aria-posinset="range.start + index + 1"
            :aria-setsize="filteredEntries.length"
          >
            <HistoryListRow
              :row="item.row"
              :agent="item.agent"
              :mark="item.mark"
              :badge="item.badge"
              :title="item.title"
              :alias="item.alias"
              :pattern="pattern"
              :formatter="formatter"
              :time-revision="timeRevision"
              :active="activeId === item.row.entry.id"
              @select="selectEntry"
              @menu="openEntryMenu"
            />
          </li>
          <li aria-hidden="true" :style="{ height: range.after + 'px' }"></li>
          <!-- A session that also sent requests under other titles than the one the search found. -->
          <li
            v-for="hint in otherPeriods"
            :key="`more:${hint.token}`"
            class="entry-note"
            data-testid="history-other-periods"
          >
            <span class="entry-note-text">{{
              t("history.titleHistory.otherPeriods", { n: hint.count, title: hint.currentTitle }, hint.count)
            }}</span>
            <button type="button" class="entry-note-action" @click="viewWholeSession(hint.token)">
              {{ t("history.titleHistory.viewSession") }}
            </button>
          </li>
          <!-- Sessions that had a matching title but have no request of their own among the results. -->
          <li
            v-for="row in sessionRows"
            :key="`session:${row.token}`"
            class="entry session-row"
            data-testid="history-session-row"
            @contextmenu="openSessionRowMenu($event, row)"
          >
            <BrandBadge
              :id="resolveAgentBadgeId(row.hit.agentKind)"
              size="list"
              class="entry-brand"
              :title="agentLabel(row.hit.agentKind)"
              :mark="markOf(row.hit.agentKind, row.hit.sessionId)"
            />
            <div class="entry-body">
              <div class="entry-top">
                <span class="badge session-badge">{{ t("history.titleHistory.session") }}</span>
                <span class="entry-time">{{ relativeTime(row.hit.lastActiveMs, formatter, t) }}</span>
              </div>
              <div class="entry-summary">
                <span
                  v-if="isFormerMatch(row.hit)"
                  class="alias-badge"
                  :title="t('history.titleHistory.aliasHint')"
                >{{ t("history.titleHistory.alias") }}</span>
                <span v-html="highlightText(matchedPeriodOf(row.hit).title, pattern)"></span>
              </div>
              <div class="session-range">{{ titleStretchText(matchedPeriodOf(row.hit)) }}</div>
              <div
                v-if="sessionRowNote(row.hit)"
                class="entry-workspace session-sub"
                :title="sessionRowTooltip(row.hit)"
              >
                <span class="ws-title">{{ sessionRowNote(row.hit) }}</span>
              </div>
              <button
                v-if="row.requests"
                type="button"
                class="entry-note-action session-open"
                @click="viewWholeSession(row.token)"
              >
                {{ t("history.titleHistory.viewRequests", { n: row.requests }, row.requests) }}
              </button>
              <span v-else class="session-none">{{ t("history.titleHistory.noRequests") }}</span>
            </div>
          </li>
        </ul>
        <div
          v-else-if="isSearching || selectedSession !== ALL_HISTORY_SESSIONS"
          :class="searchPending ? 'history-loading' : 'empty'"
        >
          <span v-if="searchPending" role="status" aria-busy="true">{{ t("common.loading") }}</span>
          <p v-else class="empty-title">{{ t("history.searchEmpty") }}</p>
          <p v-show="!searchPending" class="empty-hint">
            {{ attachActive ? t("history.searchEmptyHintAttach") : t("history.searchEmptyHint") }}
          </p>
          <button v-if="attachActive" type="button" class="empty-action" @click="attach.clear">
            {{ t("history.attach.clear") }}
          </button>
        </div>
        <div v-else class="empty">
          <p class="empty-title">{{ t("history.empty") }}</p>
          <p class="empty-hint">{{ t("history.emptyHint") }}</p>
        </div>

        <!-- Right detail: the record, under the bar that searches it -->
        <div class="detail-column">
          <div v-if="activeIndex !== undefined && recordFind.findActive.value && recordFind.findScope.value === 'question'" class="detail-find">
            <FindBar
              :find="recordFind"
              :preview-open="panelShown"
              :label="t('history.find.label')"
              :question-label="t('history.find.record')"
            />
          </div>
          <div
            ref="detailRef"
            class="detail-pane"
            data-find-region="question"
            @markdown-content-updated="recordFind.refreshFind"
            @find-frame-key="preview.onFindFrameKey"
          >
            <HistoryDetail
              v-if="activeDetail"
              :key="activeDetail.id"
              :entry="activeDetail"
              :session-title="activeSessionTitle"
              @session-id-copied="onDetailSessionIdCopied"
            />
            <div v-else-if="activeId !== null" class="select-hint" role="status" aria-busy="true">
              {{ t("common.loading") }}
            </div>
            <div v-else-if="!loading" class="select-hint">{{ t("history.selectHint") }}</div>
          </div>
        </div>
      </div>

      <!-- Destructive confirmation -->
      <div v-if="confirmKind" class="overlay" @click.self="closeConfirm">
        <div class="dialog">
          <h3>
            {{
              confirmKind === "all"
                ? t("history.confirmClearAllTitle")
                : scopeConfirmTitle
            }}
          </h3>
          <p>
            {{
              confirmKind === "all"
                ? t("history.confirmClearAllDesc")
                : scopeConfirmDesc
            }}
          </p>
          <dl
            v-if="confirmKind === 'scope' && pendingDeleteContext"
            class="delete-context"
          >
            <div>
              <dt>{{ t("history.deleteScopeProject") }}</dt>
              <dd>{{ pendingDeleteContext.project }}</dd>
            </div>
            <div>
              <dt>{{ t("history.deleteScopeSession") }}</dt>
              <dd>{{ pendingDeleteContext.session }}</dd>
            </div>
            <div>
              <dt>{{ t("history.deleteScopeKeywords") }}</dt>
              <dd>{{ pendingDeleteContext.keywords }}</dd>
            </div>
            <div v-if="pendingDeleteContext.attachments">
              <dt>{{ t("history.deleteScopeAttachments") }}</dt>
              <dd>{{ pendingDeleteContext.attachments }}</dd>
            </div>
          </dl>
          <p v-if="deleteError" class="dialog-error" role="alert">{{ deleteError }}</p>
          <div class="dialog-actions">
            <button
              class="btn-ghost"
              type="button"
              :disabled="deleteBusy"
              @click="closeConfirm"
            >
              {{ t("history.confirmCancel") }}
            </button>
            <button
              class="btn-danger"
              type="button"
              :disabled="deleteBusy"
              @click="doClear"
            >
              {{
                deleteBusy
                  ? t("history.deleting")
                  : confirmKind === "all"
                    ? t("history.confirmOk")
                    : pendingDeleteScopeKind === "search"
                      ? t("history.deleteOk")
                      : t("history.confirmOk")
              }}
            </button>
          </div>
        </div>
      </div>
    </div>
    <div
      v-if="panelShown"
      class="attachment-preview-divider horizontal"
      role="separator"
      tabindex="0"
      :aria-label="t('popup.preview.resize')"
      aria-orientation="vertical"
      @pointerdown.prevent="beginDivider"
      @keydown.left.prevent="resizePreview(previewLayout.mainWidth - 20)"
      @keydown.right.prevent="resizePreview(previewLayout.mainWidth + 20)"
    />
    <AttachmentPreviewPanel v-if="mountPanel" ref="panelRef" :find="recordFind" />
    <InboxRowMenu v-if="rowMenu" :x="rowMenu.x" :y="rowMenu.y" :row-actions="false" @close="rowMenu = null">
      <button
        v-if="rowMenu.filterToken"
        class="irm-item"
        type="button"
        role="menuitem"
        data-history-tool="filterSession"
        @click="chooseRowFilterSession"
      >
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3 5h18l-7 8v5l-4 2v-7L3 5Z" /></svg>
        {{ t("history.titleHistory.viewSession") }}
      </button>
      <SessionToolMenuItems v-if="rowMenuTools.length" :tools="rowMenuTools" @choose="chooseRowTool" />
      <div
        v-if="(rowMenu.filterToken || rowMenuTools.length) && rowMenuMarkTarget"
        class="irm-separator"
        role="separator"
      />
      <SessionMarkMenuItems
        v-if="rowMenuMarkTarget"
        :agent-kind="rowMenuMarkTarget.agentKind"
        :session-id="rowMenuMarkTarget.sessionId"
        :host-id="rowMenuMarkTarget.hostId"
        @edit="editRowMark"
        @done="rowMenu = null"
      />
      <button
        v-else-if="!rowMenu.filterToken && !rowMenuTools.length"
        class="irm-item"
        type="button"
        role="menuitem"
        disabled
        data-testid="mark-unavailable"
      >
        {{ t("sessionMarks.menu.unavailable") }}
      </button>
    </InboxRowMenu>
    <SessionMarkEditor v-if="editingMark" v-bind="editingMark" @close="editingMark = null" />
  </div>
</template>

<style scoped>
/* The preview panel and its divider are grid siblings of the main region, as in the popup. */
.history-shell {
  position: relative;
  display: grid;
  height: 100%;
  overflow: hidden;
}
.history {
  grid-area: main;
  display: flex;
  flex-direction: column;
  height: 100%;
  min-width: 0;
  min-height: 0;
  color: var(--text-primary);
}
/* With the panel inside the window there is no room for list + detail: the detail keeps the width. */
.history.list-collapsed .entry-list,
.history.list-collapsed .empty {
  display: none;
}
/* Header */
.hist-header {
  position: relative;
  flex: 0 0 auto;
  display: flex;
  align-items: center;
  gap: var(--space-3);
  padding: 10px 14px;
  border-bottom: var(--hairline) solid var(--border);
}
.macos .hist-header {
  padding-top: 30px;
}
.hist-title {
  font-size: 14px;
  font-weight: 600;
  flex: 1 1 auto;
  min-width: 64px;
}
.hist-tools {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.hist-notice {
  position: absolute;
  z-index: 20;
  right: 14px;
  top: calc(100% + 6px);
  padding: 6px 9px;
  border: var(--hairline) solid var(--border);
  border-radius: var(--radius-sm, 8px);
  background: var(--surface-overlay);
  color: var(--text-primary);
  font-size: 12px;
  white-space: nowrap;
  box-shadow: 0 8px 24px rgba(0, 0, 0, 0.16);
}
.scope-wrap {
  position: relative;
  min-width: 0;
}
.scope-btn {
  display: flex;
  align-items: center;
  gap: 6px;
  width: clamp(240px, calc(var(--history-main-width, 100vw) * 0.4), 420px);
  height: 30px;
  padding: 0 8px;
  border: var(--hairline) solid var(--border);
  border-radius: var(--radius-sm, 8px);
  background: var(--control-bg);
  color: var(--text-primary);
  font-size: 12px;
  cursor: pointer;
  box-shadow: var(--clickable-shadow);
}
.scope-btn.session-scoped {
  border-color: color-mix(in srgb, var(--accent) 66%, var(--border));
  background: color-mix(in srgb, var(--accent) 13%, var(--control-bg));
  font-weight: 600;
}
.scope-icon,
.scope-chevron {
  flex: 0 0 auto;
  width: 13px;
  height: 13px;
}
.scope-icon {
  color: var(--text-secondary);
}
.scope-chevron {
  margin-left: auto;
}
.scope-btn-label {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
/* The clear button is drawn over the right end of the scope button, just left of the chevron: the label stops short of it. */
.scope-btn.clearable .scope-btn-label {
  margin-right: 22px;
}
.scope-clear {
  position: absolute;
  top: 50%;
  /* The scope button's right padding, the chevron and the gap between them. */
  right: 27px;
  display: grid;
  place-items: center;
  width: 18px;
  height: 18px;
  margin-top: -9px;
  padding: 0;
  border: none;
  border-radius: 50%;
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
}
.scope-clear:hover {
  background: color-mix(in srgb, var(--text-primary) 14%, transparent);
  color: var(--text-primary);
}
.scope-clear:focus-visible {
  outline: none;
  box-shadow: var(--focus-ring);
}
.scope-clear svg {
  width: 10px;
  height: 10px;
}
.scope-menu {
  position: absolute;
  z-index: 30;
  top: calc(100% + 4px);
  right: 0;
  display: grid;
  grid-template-columns: minmax(170px, 0.8fr) minmax(260px, 1.35fr);
  /* A row clamped to the menu height (instead of one sized to its content) lets each column scroll
     under max-height rather than being cut off by it. */
  grid-template-rows: minmax(0, 1fr);
  width: min(560px, calc(var(--history-main-width, 100vw) - 28px));
  max-height: min(420px, calc(100vh - 100px));
  overflow: hidden;
  border: var(--hairline) solid var(--border);
  border-radius: var(--radius-sm, 8px);
  background: var(--surface-overlay);
  box-shadow: 0 10px 30px rgba(0, 0, 0, 0.2);
}
.scope-project-menu,
.scope-session-menu {
  min-width: 0;
  overflow-y: auto;
  padding: 4px;
}
.scope-project-menu {
  border-right: var(--hairline) solid var(--border);
  background: color-mix(in srgb, var(--text-primary) 3%, var(--surface-overlay));
}
/* The sticky project title sits flush with the top edge of the session column. */
.scope-session-menu {
  padding-top: 0;
}
.scope-project-menu button,
.scope-session-menu button {
  display: flex;
  align-items: center;
  width: 100%;
  min-height: 32px;
  padding: 6px 8px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-primary);
  font-size: 12px;
  text-align: left;
  cursor: pointer;
}
.scope-project-menu button.active,
.scope-project-menu button:hover,
.scope-session-menu button:hover {
  background: color-mix(in srgb, var(--text-primary) 8%, transparent);
}
/* While a switch is deferred (the pointer is heading for the session column), only the project
   whose sessions are shown stays highlighted; rows the pointer merely crosses must not look chosen. */
.scope-menu.guarding .scope-project-menu button:hover:not(.active) {
  background: transparent;
}
.scope-project-menu button.selected {
  font-weight: 600;
}
.scope-project-menu button svg {
  flex: 0 0 auto;
  width: 13px;
  height: 13px;
  margin-left: auto;
  color: var(--text-secondary);
}
.scope-project-label,
.scope-session-label {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.scope-session-menu button.selected {
  background: color-mix(in srgb, var(--accent) 15%, transparent);
  font-weight: 600;
}
.scope-check {
  flex: 0 0 15px;
  width: 15px;
  visibility: hidden;
}
.scope-session-menu button.selected .scope-check {
  visibility: visible;
}
.scope-divider {
  height: var(--hairline);
  margin: 4px 6px;
  background: var(--border);
}
/* Names the project this session list belongs to; it stays in view while the sessions scroll. */
.scope-session-title {
  position: sticky;
  top: 0;
  z-index: 1;
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  padding: 8px 8px 4px;
  background: var(--surface-overlay);
  color: var(--text-secondary);
  font-size: 11px;
  font-weight: 600;
}
.scope-session-title svg {
  flex: 0 0 auto;
  width: 12px;
  height: 12px;
}
.scope-session-title-text {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.clear-wrap {
  position: relative;
}
.clear-btn {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  height: 30px;
  padding: 0 10px;
  border: var(--hairline) solid var(--border);
  border-radius: var(--radius-sm, 8px);
  background: var(--control-bg);
  color: var(--text-primary);
  font-size: 12px;
  cursor: pointer;
  box-shadow: var(--clickable-shadow);
}
.clear-btn svg {
  width: 13px;
  height: 13px;
}
.clear-menu {
  position: absolute;
  right: 0;
  top: calc(100% + 4px);
  z-index: 10;
  min-width: min(300px, calc(var(--history-main-width, 100vw) - 28px));
  display: flex;
  flex-direction: column;
  padding: 4px;
  border: var(--hairline) solid var(--border);
  border-radius: var(--radius-sm, 8px);
  background: var(--surface-overlay);
  box-shadow: 0 8px 24px rgba(0, 0, 0, 0.18);
}
.clear-menu button {
  text-align: left;
  padding: 8px 10px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-primary);
  font-size: 13px;
  cursor: pointer;
}
.clear-menu button:hover:not(:disabled) {
  background: color-mix(in srgb, var(--text-primary) 8%, transparent);
}
.clear-menu button:disabled {
  opacity: 0.4;
  cursor: default;
}
/* Search bar: the field and the attachment filter button, then the active attachment conditions as tags. */
.hist-searchbar {
  flex: 0 0 auto;
  border-bottom: var(--hairline) solid var(--border);
}
.hist-search {
  display: flex;
  align-items: center;
  padding: 8px 14px;
}
.search-field {
  position: relative;
  flex: 1 1 auto;
  min-width: 0;
  display: flex;
  align-items: center;
}
.search-icon {
  position: absolute;
  left: 10px;
  width: 14px;
  height: 14px;
  color: var(--text-secondary);
  pointer-events: none;
}
.search-input {
  flex: 1 1 auto;
  min-width: 0;
  height: 30px;
  padding: 0 30px 0 32px;
  border: var(--hairline) solid var(--control-border);
  border-radius: var(--radius-sm, 8px);
  background: var(--control-bg);
  color: var(--text-primary);
  font-size: 13px;
  outline: none;
  box-shadow: var(--clickable-shadow);
}
.search-input:focus,
.search-input:focus-visible {
  box-shadow: var(--focus-ring), var(--clickable-shadow);
}
.search-input::-webkit-search-cancel-button {
  -webkit-appearance: none;
  appearance: none;
}
.search-clear {
  position: absolute;
  right: 6px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 20px;
  height: 20px;
  padding: 0;
  border: none;
  border-radius: 50%;
  background: color-mix(in srgb, var(--text-primary) 12%, transparent);
  color: var(--text-secondary);
  cursor: pointer;
}
.search-clear:hover {
  background: color-mix(in srgb, var(--text-primary) 20%, transparent);
}
.search-clear svg {
  width: 12px;
  height: 12px;
}
/* Body split */
.hist-body {
  flex: 1 1 auto;
  display: flex;
  min-height: 0;
}
.history-loading {
  display: grid;
  place-items: center;
  width: 100%;
  font-size: 13px;
  color: var(--text-secondary);
}
.entry-list {
  flex: 0 0 264px;
  margin: 0;
  padding: 0 6px;
  overflow-anchor: none;
  list-style: none;
  overflow-y: auto;
  border-right: var(--hairline) solid var(--border);
}
.entry-list :deep(.entry) {
  display: flex;
  align-items: flex-start;
  gap: 9px;
  padding: 9px 10px;
  border-radius: var(--radius-sm, 8px);
  cursor: pointer;
}
.entry-list :deep(.entry-brand) {
  margin-top: 1px;
}
.entry-list :deep(.entry-body) {
  flex: 1 1 auto;
  min-width: 0;
}
.entry-list :deep(.entry) {
  --cutout: var(--bg, #f5f5f5);
}
.entry-list :deep(.entry:hover) {
  background: color-mix(in srgb, var(--text-primary) 6%, transparent);
  --cutout: color-mix(in srgb, var(--text-primary) 6%, var(--bg, #f5f5f5));
}
.entry-list :deep(.entry.active) {
  background: color-mix(in srgb, var(--accent) 14%, transparent);
  --cutout: color-mix(in srgb, var(--accent) 14%, var(--bg, #f5f5f5));
}
.entry-list :deep(.entry-workspace .mark-pill) {
  --pill-h: 15px;
  --pill-fs: 10px;
}
.entry-list :deep(.entry-top) {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 4px;
}
.entry-list :deep(.entry-top:has(> .note-badge[data-away-report])) { flex-wrap: wrap; }
/* The ending badge and the Mac that asked are long together; let the row wrap before a label breaks. */
.entry-list :deep(.entry-top:has(> .host-badge)) { flex-wrap: wrap; row-gap: 4px; }
.entry-list :deep(.badge) {
  display: inline-flex;
  align-items: center;
  flex: none;
  white-space: nowrap;
  padding: 1px 7px;
  border-radius: 999px;
  font-size: 10px;
  font-weight: 600;
  background: color-mix(in srgb, var(--accent) 16%, transparent);
  color: var(--accent);
}
.entry-list :deep(.badge.cancel) {
  background: color-mix(in srgb, #ff453a 16%, transparent);
  color: #ff453a;
}
.entry-list :deep(.badge.elsewhere) {
  background: color-mix(in srgb, var(--text-primary) 9%, transparent);
  color: var(--text-secondary);
}
/* The Mac that asked a request this Mac only received. */
.entry-list :deep(.host-badge) {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
  max-width: 112px;
  padding: 1px 7px;
  border-radius: 999px;
  font-size: 10px;
  font-weight: 600;
  white-space: nowrap;
  background: color-mix(in srgb, var(--text-primary) 9%, transparent);
  color: var(--text-secondary);
}
.entry-list :deep(.host-badge svg) {
  flex: 0 0 auto;
  width: 11px;
  height: 11px;
}
.entry-list :deep(.host-badge .host-name) {
  overflow: hidden;
  text-overflow: ellipsis;
}
.entry-list :deep(.agent-badge) {
  display: inline-flex;
  align-items: center;
  padding: 1px 7px;
  border-radius: 999px;
  font-size: 10px;
  font-weight: 600;
  max-width: 96px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  background: color-mix(in srgb, var(--text-primary) 9%, transparent);
  color: var(--text-secondary);
}
/* A note the Agent did not wait on (docs/specs/agent-notes.md N3), in the teal of its card. */
.entry-list :deep(.note-badge) {
  display: inline-flex;
  align-items: center;
  padding: 1px 7px;
  border-radius: 999px;
  font-size: 10px;
  font-weight: 600;
  white-space: nowrap;
  background: color-mix(in srgb, var(--note) 16%, transparent);
  color: var(--note-ink);
}
.entry-list :deep(.note-badge[data-away-report]) { gap: 4px; }
.entry-list :deep(.note-badge svg) { width: 11px; height: 11px; }
/* An abandoned ask that kept what the user had typed (docs/specs/popup-draft-on-cancel.md D8); dimmer once a new
   question has taken it. */
.entry-list :deep(.draft-badge) {
  display: inline-flex;
  align-items: center;
  padding: 1px 7px;
  border-radius: 999px;
  font-size: 10px;
  font-weight: 600;
  white-space: nowrap;
  background: color-mix(in srgb, var(--accent) 16%, transparent);
  color: var(--accent);
}
.entry-list :deep(.draft-badge.loaded) {
  background: color-mix(in srgb, var(--text-primary) 9%, transparent);
  color: var(--text-secondary);
}
.entry-list :deep(.entry-time) {
  margin-left: auto;
  flex: 0 0 auto;
  font-size: 11px;
  color: var(--text-secondary);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
/* Paperclip + attachment count, right before the time (the time keeps the right edge). */
.entry-list :deep(.entry-attach) {
  margin-left: auto;
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  gap: 2px;
  font-size: 11px;
  color: var(--text-secondary);
  font-variant-numeric: tabular-nums;
}
.entry-list :deep(.entry-attach svg) {
  width: 11px;
  height: 11px;
}
.entry-list :deep(.entry-attach + .entry-time) {
  margin-left: 0;
}
.entry-list :deep(.entry-workspace) {
  display: flex;
  align-items: center;
  gap: 4px;
  margin-top: 3px;
  font-size: 11px;
  color: var(--text-secondary);
  min-width: 0;
}
.entry-list :deep(.entry-workspace svg) {
  flex: 0 0 auto;
  width: 11px;
  height: 11px;
}
.entry-list :deep(.entry-workspace .ws-name) {
  flex: 0 1 auto;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.entry-list :deep(.entry-workspace .ws-name.with-title) {
  flex: 0 0 auto;
  max-width: 46%;
}
.entry-list :deep(.entry-workspace .ws-sep) {
  flex: 0 0 auto;
  opacity: 0.65;
}
.entry-list :deep(.entry-workspace .ws-title) {
  flex: 1 1 auto;
  min-width: 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.entry-list :deep(.entry-workspace mark) {
  padding: 0 1px;
  border-radius: 3px;
  background: color-mix(in srgb, var(--accent) 32%, transparent);
  color: inherit;
}
.entry-list :deep(.entry-summary) {
  font-size: 13px;
  color: var(--text-primary);
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}
.entry-list :deep(.entry-summary mark) {
  padding: 0 1px;
  border-radius: 3px;
  background: color-mix(in srgb, var(--accent) 32%, transparent);
  color: inherit;
}
/* The mark of a request found by a title its session has since lost. */
.entry-list :deep(.alias-badge) {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  padding: 1px 7px;
  border-radius: 999px;
  font-size: 10px;
  font-weight: 600;
  white-space: nowrap;
  background: color-mix(in srgb, var(--accent) 16%, transparent);
  color: var(--accent);
}
.entry-list :deep(.entry-summary .alias-badge) {
  margin-right: 6px;
  vertical-align: 1px;
}
/* The rest of a session the search only partly found, and the sessions found by their titles alone. */
.entry-note {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 2px;
  margin: 2px 4px 4px;
  padding: 8px 10px;
  border-radius: var(--radius-sm, 8px);
  background: color-mix(in srgb, var(--text-primary) 4%, transparent);
  color: var(--text-secondary);
  font-size: 11px;
  line-height: 1.45;
}
.entry-note-action {
  padding: 0;
  border: none;
  background: none;
  color: var(--accent);
  font: inherit;
  font-weight: 600;
  cursor: pointer;
}
.entry-note-action:hover {
  text-decoration: underline;
}
.entry-note-action:focus-visible {
  outline: none;
  border-radius: 4px;
  box-shadow: var(--focus-ring);
}
.entry-list .session-row {
  cursor: default;
}
.entry-list .session-row:hover {
  background: none;
}
.badge.session-badge {
  background: color-mix(in srgb, var(--text-primary) 9%, transparent);
  color: var(--text-secondary);
}
.session-range {
  margin-top: 2px;
  font-size: 11px;
  color: var(--text-secondary);
  font-variant-numeric: tabular-nums;
}
.session-open {
  display: block;
  margin-top: 4px;
  font-size: 11px;
}
.session-none {
  display: block;
  margin-top: 4px;
  font-size: 11px;
  color: var(--text-secondary);
  opacity: 0.8;
}
/* Empty list */
.empty {
  flex: 0 0 264px;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 6px;
  padding: 24px;
  border-right: var(--hairline) solid var(--border);
  text-align: center;
}
.empty-title {
  font-size: 14px;
  font-weight: 600;
  margin: 0;
}
.empty-hint {
  font-size: 12px;
  color: var(--text-secondary);
  margin: 0;
}
.empty-action {
  height: 28px;
  margin-top: 8px;
  padding: 0 12px;
  border: var(--hairline) solid var(--control-border);
  border-radius: var(--radius-sm, 8px);
  background: var(--control-bg);
  color: var(--text-primary);
  font-size: 12px;
  cursor: pointer;
  box-shadow: var(--clickable-shadow);
}
.empty-action:hover {
  background: var(--control-hover-bg, var(--control-bg));
}
.empty-action:focus-visible {
  outline: none;
  box-shadow: var(--focus-ring), var(--clickable-shadow);
}
/* Detail column: the find bar over the pane that scrolls the record. */
.detail-column {
  flex: 1 1 auto;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
/* The bar narrows itself by its own width (a container query); nothing else lives inside this box. */
.detail-find {
  flex: 0 0 auto;
  container-type: inline-size;
}
.detail-pane {
  flex: 1 1 0;
  min-height: 0;
  overflow-y: auto;
}
.select-hint {
  display: flex;
  align-items: center;
  justify-content: center;
  height: 100%;
  color: var(--text-secondary);
  font-size: 13px;
}
/* Confirm dialog */
.overlay {
  position: fixed;
  inset: 0;
  z-index: 50;
  display: flex;
  align-items: center;
  justify-content: center;
  background: rgba(0, 0, 0, 0.32);
}
.dialog {
  width: 360px;
  padding: 20px;
  border-radius: var(--radius, 12px);
  border: var(--hairline) solid var(--border);
  background: var(--surface-overlay);
  box-shadow: 0 12px 40px rgba(0, 0, 0, 0.3);
}
.dialog h3 {
  margin: 0 0 8px;
  font-size: 15px;
}
.dialog p {
  margin: 0 0 18px;
  font-size: 13px;
  color: var(--text-secondary);
}
.delete-context {
  display: grid;
  gap: 6px;
  margin: -6px 0 18px;
  padding: 9px 10px;
  border-radius: var(--radius-sm, 8px);
  background: color-mix(in srgb, var(--text-primary) 6%, transparent);
  font-size: 11px;
}
.delete-context div {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  gap: 8px;
}
.delete-context dt {
  color: var(--text-secondary);
}
.delete-context dd {
  min-width: 0;
  margin: 0;
  overflow: hidden;
  text-align: right;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.dialog .dialog-error {
  margin-top: -8px;
  color: #ff453a;
  word-break: break-word;
}
.dialog-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
.btn-ghost,
.btn-danger {
  height: 32px;
  padding: 0 16px;
  border-radius: var(--radius-sm, 8px);
  font-size: 13px;
  cursor: pointer;
}
.btn-ghost {
  border: var(--hairline) solid var(--border);
  background: transparent;
  color: var(--text-primary);
}
.btn-danger {
  border: none;
  background: #ff453a;
  color: #fff;
}
.btn-ghost:disabled,
.btn-danger:disabled {
  cursor: default;
  opacity: 0.55;
}
</style>
