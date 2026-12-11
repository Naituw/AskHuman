<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { applyTheme } from "../lib/theme";
import { applyLanguage } from "../i18n";
import {
  clearAllHistory,
  deleteHistoryEntries,
  getHistory,
  getHistoryProjects,
  historyInit,
  resolveHistorySessionTitles,
} from "../lib/ipc";
import type {
  HistoryAnswer,
  HistoryEntry,
  HistoryOpenRequest,
  HistorySessionGroup,
  HistorySessionRef,
  ProjectInfo,
  ThemeMode,
} from "../lib/types";
import {
  ALL_HISTORY_SESSIONS,
  agentKindOf,
  draftOf,
  groupHistorySessions,
  historySessionOf,
  historySessionToken,
  matchesHistorySession,
  remoteOf,
  replyIsElsewhere,
  shortSessionId,
  workspaceNameOf,
} from "../lib/history";
import HistoryDetail from "../components/HistoryDetail.vue";
import BrandBadge from "./setup/BrandBadge.vue";
import { hasAgentBadge, resolveAgentBadgeId } from "./setup/brandBadges";
import AttachmentPreviewPanel from "./popup/AttachmentPreviewPanel.vue";
import FindBar from "./popup/FindBar.vue";
import { provideAttachmentPanel } from "./popup/attachmentPanelContext";
import { frozenMainStyle, PREVIEW_DIVIDER_WIDTH, usePreviewDivider } from "./popup/usePreviewDivider";
import { LIST_COLLAPSE_BELOW, provideHistoryPreview, useHistoryPreview } from "./history/useHistoryPreview";
import AttachmentChips from "./history/AttachmentChips.vue";
import AttachmentFilter from "./history/AttachmentFilter.vue";
import { useAttachmentFilter } from "./history/useAttachmentFilter";
import { createScopeIntent } from "./history/scopeMenuIntent";
import { attachmentCountOf } from "../lib/historyAttachments";
import { previewLine } from "../lib/previewLine";
// The panel and its divider are styled by the popup stylesheet (the same panel as in the popup).
import "./popup/popup.css";

const { t, locale } = useI18n();
const ALL = "__all__";

const currentProject = ref("");
const currentProjectName = ref("");
const projects = ref<ProjectInfo[]>([]);
const selected = ref<string>(ALL);
const selectedSession = ref(ALL_HISTORY_SESSIONS);
const entries = ref<HistoryEntry[]>([]);
const activeId = ref<string | null>(null);
const loading = ref(false);
const query = ref("");
const sessionTitles = ref<Record<string, string>>({});
let sessionTitleLoadSeq = 0;
let lastForcedTitleRefreshAt = 0;
const FOCUS_TITLE_REFRESH_MIN_INTERVAL_MS = 2_000;

const confirmKind = ref<null | "scope" | "all">(null);
const pendingDeleteIds = ref<string[]>([]);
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

const keywords = computed(() =>
  query.value.trim().toLowerCase().split(/\s+/).filter(Boolean)
);

function agentLabel(kind: string): string {
  if (!kind) return "";
  const label = t(`agents.kind.${kind}`);
  return label === `agents.kind.${kind}` ? kind : label;
}

function agentLabelOf(e: HistoryEntry): string {
  return agentLabel(agentKindOf(e));
}

function fileName(path: string): string {
  return path.split(/[\\/]/).pop() || path;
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

function haystackOf(e: HistoryEntry): string {
  const parts: string[] = [];
  if (e.message.text) parts.push(e.message.text);
  for (const f of e.message.files) parts.push(f.name);
  for (const q of e.questions) if (q.message) parts.push(q.message);
  const takeAnswer = (a: HistoryAnswer) => {
    for (const s of a.selectedOptions) parts.push(s);
    if (a.userInput) parts.push(a.userInput);
    for (const img of a.images) parts.push(fileName(img));
    for (const f of a.files) parts.push(fileName(f));
  };
  for (const a of e.answers) takeAnswer(a);
  // A note is found by its own word, and by what the user wrote back to it.
  if (e.async) {
    parts.push(t("history.note"));
    if (e.awayReport) parts.push(t("popup.note.awayCardTag"));
    const reply = e.noteReply;
    if (reply) {
      parts.push(t(`history.noteRoute.${reply.delivery}`));
      if (reply.text) parts.push(reply.text);
      for (const f of reply.attachments) parts.push(f.name);
      for (const note of reply.annotations) parts.push(note.note);
    }
  }
  // What was typed in an abandoned ask is found by its words too: with no new question to take it, this is how it
  // comes back (docs/specs/popup-draft-on-cancel.md D8). The word "draft" lists the entries that kept one.
  const draft = draftOf(e);
  if (draft) {
    parts.push(t("history.draft"));
    for (const a of draft.answers) takeAnswer(a);
    for (const note of draft.annotations ?? []) parts.push(note.note);
  }
  if (e.project) parts.push(e.project, workspaceNameOf(e));
  const kind = agentKindOf(e);
  if (kind) parts.push(kind, agentLabel(kind));
  const session = historySessionOf(e);
  const token = historySessionToken(session);
  if (session.type === "agent") parts.push(session.sessionId, session.agentKind);
  if (session.type === "mcp") parts.push(session.instanceId, session.project, "mcp");
  const recordedTitle = e.sessionTitle?.trim();
  if (recordedTitle) parts.push(recordedTitle);
  if (sessionTitles.value[token]) parts.push(sessionTitles.value[token]);
  if (e.source) parts.push(e.source);
  parts.push(e.channel, channelName(e.channel));
  // A request another Mac asked is found by that Mac's name, by how it ended and by who answered it.
  const remote = remoteOf(e);
  if (remote) {
    parts.push(remote.hostName, t(`history.remote.outcome.${remote.outcome}`));
    if (remote.by) parts.push(remote.by);
  }
  return parts.join("\n").toLowerCase();
}

/** What the first badge of a row says: the channel that answered, or, for a request another Mac asked, how it ended. */
function badgeTextOf(e: HistoryEntry): string {
  const remote = remoteOf(e);
  return remote ? t(`history.remote.outcome.${remote.outcome}`) : channelName(e.channel);
}

/** The colour of that badge: a reply from elsewhere is neither one of this Mac's nor a cancellation. */
function badgeToneOf(e: HistoryEntry): string {
  return replyIsElsewhere(e) ? "elsewhere" : e.action;
}

const projectEntries = computed(() =>
  selected.value === ALL
    ? entries.value
    : entries.value.filter((entry) => entry.project === selected.value)
);
const sessionGroups = computed(() => groupHistorySessions(projectEntries.value));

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
      title: `${agentLabel(ref.agentKind)} · ${title ? `${title} · ` : ""}${ref.sessionId}`,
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

const sessionOptions = computed<Opt[]>(() => [
  {
    token: ALL_HISTORY_SESSIONS,
    label: t("history.allSessions"),
    compactLabel: t("history.allSessions"),
  },
  ...sessionGroups.value.map(sessionOption),
]);

function entriesForProject(projectToken: string): HistoryEntry[] {
  return projectToken === ALL
    ? entries.value
    : entries.value.filter((entry) => entry.project === projectToken);
}

const scopeMenuSessionGroups = computed(() =>
  groupHistorySessions(entriesForProject(scopeMenuProject.value))
);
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
const selectedSessionOption = computed(
  () =>
    sessionOptions.value.find((option) => option.token === selectedSession.value) ??
    sessionOptions.value[0]
);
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

const sessionEntries = computed(() =>
  projectEntries.value.filter((entry) =>
    matchesHistorySession(entry, selectedSession.value)
  )
);

// Project → session → keywords. The attachment conditions narrow this further and are a separate step so that
// changing a suffix never re-runs the (comparatively expensive) keyword matching.
const searchedEntries = computed(() => {
  const kws = keywords.value;
  if (!kws.length) return sessionEntries.value;
  return sessionEntries.value.filter((entry) => {
    const haystack = haystackOf(entry);
    return kws.every((keyword) => haystack.includes(keyword));
  });
});

const attach = useAttachmentFilter({ entries, searched: searchedEntries });
const {
  filter: attachFilter,
  open: attachOpen,
  active: attachActive,
  filtered: filteredEntries,
  facet: attachFacet,
  chips: attachChips,
} = attach;

// An attachment condition makes the list a search result: cleanup must only touch what is visible.
const isSearching = computed(() => keywords.value.length > 0 || attachActive.value);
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

const activeEntry = computed(
  () => filteredEntries.value.find((entry) => entry.id === activeId.value) ?? null
);
const activeSessionTitle = computed(() => {
  const entry = activeEntry.value;
  if (!entry) return "";
  return sessionTitles.value[historySessionToken(historySessionOf(entry))] ?? "";
});

// —— 附件预览：与弹窗同一块面板；窗口向右展开，放不下时回落为窗口内分栏（spec §10）——
// 预览跟随当前条目：换条目 / 条目被删时先收起，新条目从关闭开始。
const detailRef = ref<HTMLElement | null>(null);
const preview = provideHistoryPreview(
  useHistoryPreview({ entry: activeEntry, blocked: computed(() => confirmKind.value !== null), contentRef: detailRef })
);
provideAttachmentPanel(preview.panel);
// ⌘F searches the record, or the attachment on show, whichever the reader last worked in.
const recordFind = preview.find;
const { previewLayout, previewOpen, previewTransition, resizePreview } = preview.attach;
const { beginDivider } = usePreviewDivider({
  mainWidth: () => previewLayout.value.mainWidth,
  resize: resizePreview,
});
const panelShown = computed(() => previewLayout.value.side !== "closed");
// While the window is resized for the panel the main region keeps the width it had.
const mainWidthNow = computed(() => {
  const transition = previewTransition.value;
  return transition && transition.side !== "closed" ? transition.mainWidth : previewLayout.value.mainWidth;
});
// With the panel inside the window the main region may be too narrow for list + detail: the list steps aside.
const listCollapsed = computed(() => panelShown.value && mainWidthNow.value < LIST_COLLAPSE_BELOW);
const shellStyle = computed(() => ({
  gridTemplateColumns: panelShown.value
    ? `${previewLayout.value.mainWidth}px ${PREVIEW_DIVIDER_WIDTH}px minmax(0, 1fr)`
    : "minmax(0, 1fr)",
  gridTemplateRows: "minmax(0, 1fr)",
  gridTemplateAreas: panelShown.value ? "'main divider preview'" : "'main'",
  // The scope button and menu size themselves from the main region, not from the window.
  "--history-main-width": panelShown.value ? `${mainWidthNow.value}px` : "100vw",
}));
const mainStyle = computed(() => frozenMainStyle(previewTransition.value));

function escapeHtml(value: string): string {
  return value.replace(
    /[&<>"]/g,
    (char) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[char]!
  );
}

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function highlightText(value: string): string {
  const escaped = escapeHtml(value);
  const kws = keywords.value;
  if (!kws.length) return escaped;
  const pattern = kws
    .map((keyword) => escapeRegExp(escapeHtml(keyword)))
    .sort((a, b) => b.length - a.length)
    .join("|");
  try {
    return escaped.replace(new RegExp(`(${pattern})`, "gi"), "<mark>$1</mark>");
  } catch {
    return escaped;
  }
}

function entrySessionTitleOf(e: HistoryEntry): string {
  const recorded = e.sessionTitle?.trim() ?? "";
  if (recorded) return recorded;
  const token = historySessionToken(historySessionOf(e));
  return sessionTitles.value[token] ?? "";
}

function entryFooterTooltip(e: HistoryEntry): string {
  return [e.project, entrySessionTitleOf(e)].filter(Boolean).join(" · ");
}

function highlightedSummary(entry: HistoryEntry): string {
  return highlightText(summaryOf(entry) || t("history.noReply"));
}

function attachmentTotal(entry: HistoryEntry): number {
  return attachmentCountOf(attach.factsOf(entry), "all");
}

function attachmentBadgeTitle(entry: HistoryEntry): string {
  return attach.badgeTitle(attach.factsOf(entry));
}

/**
 * What a row says about the entry: its message flattened to one line and cut short (`lib/previewLine.ts`), else its
 * first question, else the name of the file an attachment-only note carries. It is not the first line: a report that
 * opens with a heading of two or four characters would say nothing.
 */
function summaryOf(entry: HistoryEntry): string {
  const fromMessage = previewLine(entry.message.text);
  if (fromMessage) return fromMessage;
  for (const question of entry.questions) {
    const fromQuestion = previewLine(question.message);
    if (fromQuestion) return fromQuestion;
  }
  return entry.async ? entry.message.files[0]?.name ?? "" : "";
}

function relativeTime(ms: number): string {
  const now = Date.now();
  const diff = Math.max(0, now - ms);
  const min = Math.floor(diff / 60000);
  if (min < 1) return t("history.time.justNow");
  if (min < 60) return t("history.time.minutesAgo", { n: min });
  const hr = Math.floor(min / 60);
  if (hr < 24) return t("history.time.hoursAgo", { n: hr });
  const date = new Date(ms);
  const yesterday = new Date(now - 86400000);
  if (
    date.getFullYear() === yesterday.getFullYear() &&
    date.getMonth() === yesterday.getMonth() &&
    date.getDate() === yesterday.getDate()
  ) {
    return t("history.time.yesterday");
  }
  try {
    return new Intl.DateTimeFormat(locale.value, { dateStyle: "short" }).format(date);
  } catch {
    return date.toLocaleDateString();
  }
}

watch(filteredEntries, (list) => {
  if (!list.some((entry) => entry.id === activeId.value)) {
    activeId.value = list.length ? list[0].id : null;
  }
});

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

async function refreshSessionTitles(
  list: HistoryEntry[],
  options: { force?: boolean; throttleMs?: number } = {}
) {
  const force = options.force ?? false;
  const now = Date.now();
  if (
    force &&
    options.throttleMs &&
    now - lastForcedTitleRefreshAt < options.throttleMs
  ) {
    return;
  }
  const requests = groupHistorySessions(list)
    .filter((group) => group.ref.type === "agent")
    .map((group) => {
      const ref = group.ref as Extract<HistorySessionRef, { type: "agent" }>;
      return {
        token: group.token,
        agentKind: ref.agentKind,
        sessionId: ref.sessionId,
      };
    });
  if (!requests.length) {
    if (Object.keys(sessionTitles.value).length) {
      sessionTitles.value = {};
    }
    return;
  }
  if (force) lastForcedTitleRefreshAt = now;
  const seq = ++sessionTitleLoadSeq;
  try {
    const results = await resolveHistorySessionTitles(requests, force);
    if (seq !== sessionTitleLoadSeq) return;
    const next: Record<string, string> = {};
    for (const result of results) {
      const title = result.title.trim();
      if (title) next[result.token] = title;
    }
    sessionTitles.value = next;
  } catch {
    // Titles are a best-effort enhancement; identity and filtering remain available.
  }
}

let loadSeq = 0;
let openInFlight = 0;
let reloadAfterOpen = false;
function acceptEntries(list: HistoryEntry[]) {
  entries.value = list;
  if (!list.some((entry) => entry.id === activeId.value)) {
    activeId.value = filteredEntries.value[0]?.id ?? null;
  }
  void refreshSessionTitles(list, { force: true });
}

async function reload() {
  const seq = ++loadSeq;
  loading.value = true;
  try {
    const list = await getHistory(null, true);
    if (seq !== loadSeq) return;
    acceptEntries(list);
  } finally {
    if (seq === loadSeq) loading.value = false;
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
    void refreshSessionTitles(entries.value, {
      force: true,
      throttleMs: FOCUS_TITLE_REFRESH_MIN_INTERVAL_MS,
    });
  }
}

function selectScope(projectToken: string, sessionToken: string) {
  selected.value = projectToken;
  selectedSession.value = sessionToken;
  scopeMenuOpen.value = false;
  activeId.value = filteredEntries.value[0]?.id ?? null;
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

let openSeq = 0;
async function applyOpenRequest(request: HistoryOpenRequest) {
  const seq = ++openSeq;
  openInFlight += 1;
  const requestProject = request.project ?? currentProject.value;
  if (request.project !== undefined && request.project !== null) {
    currentProject.value = request.project;
    currentProjectName.value = projectName(request.project);
  }
  selectedSession.value = ALL_HISTORY_SESSIONS;
  activeId.value = null;
  const load = ++loadSeq;
  loading.value = true;
  try {
    const allEntries = await getHistory(null, true);
    if (seq !== openSeq || load !== loadSeq) return;
    acceptEntries(allEntries);
    if (request.target?.type === "channel") {
      // "View the record" of away mode: every project, narrowed by the channel's name (the search
      // box matches both the channel id and its label).
      selected.value = ALL;
      selectedSession.value = ALL_HISTORY_SESSIONS;
      query.value = channelName(request.target.channel);
      activeId.value = filteredEntries.value[0]?.id ?? null;
      return;
    }
    if (request.target) {
      const targetToken = historySessionToken(request.target);
      if (allEntries.some((entry) => matchesHistorySession(entry, targetToken))) {
        selected.value = ALL;
        selectedSession.value = targetToken;
        activeId.value = filteredEntries.value[0]?.id ?? null;
        return;
      }
    }

    selected.value = request.all ? ALL : requestProject;
    selectedSession.value = ALL_HISTORY_SESSIONS;
    activeId.value = filteredEntries.value[0]?.id ?? null;
  } finally {
    if (seq === openSeq && load === loadSeq) loading.value = false;
    openInFlight -= 1;
    if (openInFlight === 0 && reloadAfterOpen) {
      reloadAfterOpen = false;
      void refreshAfterHistoryUpdate();
    }
  }
}

async function refreshAfterHistoryUpdate() {
  const nextProjects = await getHistoryProjects();
  if (openInFlight > 0) {
    reloadAfterOpen = true;
    return;
  }
  projects.value = nextProjects;
  await reload();
}

async function handleOpenRequest(request: HistoryOpenRequest) {
  menuOpen.value = false;
  scopeMenuOpen.value = false;
  if (deleteBusy.value) {
    queuedOpenRequest = request;
    return;
  }
  confirmKind.value = null;
  pendingDeleteIds.value = [];
  pendingDeleteContext.value = null;
  pendingDeleteScopeKind.value = null;
  deleteError.value = "";
  query.value = "";
  attach.reset();
  await applyOpenRequest(request);
}

function askClear(kind: "scope" | "all") {
  menuOpen.value = false;
  scopeMenuOpen.value = false;
  deleteError.value = "";
  if (kind === "scope") {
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

function showDeleteNotice(count: number) {
  deleteNotice.value = t("history.deletedCount", { n: count });
  if (noticeTimer) clearTimeout(noticeTimer);
  noticeTimer = setTimeout(() => (deleteNotice.value = ""), 2500);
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
  void refreshSessionTitles(entries.value, {
    force: true,
    throttleMs: FOCUS_TITLE_REFRESH_MIN_INTERVAL_MS,
  });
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
    projects.value = await getHistoryProjects();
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

let unlistenUpdated: UnlistenFn | null = null;
let unlistenTitlesUpdated: UnlistenFn | null = null;
let unlistenSettings: UnlistenFn | null = null;
let unlistenOpenTarget: UnlistenFn | null = null;

onMounted(async () => {
  window.addEventListener("pointerdown", onWindowPointerDown);
  window.addEventListener("blur", onWindowBlur);
  window.addEventListener("focus", onWindowFocus);
  const init = await historyInit();
  applyTheme(init.theme);
  applyLanguage(init.lang);
  projects.value = await getHistoryProjects();

  const params = new URLSearchParams(window.location.search);
  const urlProject = params.get("project");
  currentProject.value = urlProject ?? init.project;
  currentProjectName.value =
    params.get("projectName") ??
    (urlProject !== null ? projectName(urlProject) : init.projectName);

  unlistenUpdated = await listen("history-updated", () => {
    void refreshAfterHistoryUpdate();
  });
  unlistenTitlesUpdated = await listen("history-titles-updated", () => {
    void refreshSessionTitles(entries.value, { force: true });
  });
  unlistenOpenTarget = await listen<HistoryOpenRequest>(
    "history-open-target",
    (event) => void handleOpenRequest(event.payload)
  );
  unlistenSettings = await listen<{ theme?: ThemeMode; language?: string }>(
    "settings-updated",
    (event) => {
      if (typeof event.payload.theme === "string") applyTheme(event.payload.theme);
      if (typeof event.payload.language === "string") applyLanguage(event.payload.language);
    }
  );

  let target: HistoryOpenRequest["target"] = null;
  const encodedTarget = params.get("historyTarget");
  if (encodedTarget) {
    try {
      target = JSON.parse(encodedTarget) as HistoryOpenRequest["target"];
    } catch {
      target = null;
    }
  }
  await handleOpenRequest({
    all: params.get("all") === "1",
    project: currentProject.value,
    target,
  });
});

onBeforeUnmount(() => {
  window.removeEventListener("pointerdown", onWindowPointerDown);
  window.removeEventListener("blur", onWindowBlur);
  window.removeEventListener("focus", onWindowFocus);
  scopeIntent.dispose();
  unlistenUpdated?.();
  unlistenTitlesUpdated?.();
  unlistenSettings?.();
  unlistenOpenTarget?.();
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
                :disabled="cleanupScopeEntries.length === 0"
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
        <AttachmentChips
          v-if="attachChips.length"
          :items="attachChips"
          @remove="attach.removeChip"
          @clear="attach.clear"
        />
      </div>

      <div class="hist-body">
        <!-- Left list -->
        <ul v-if="filteredEntries.length" class="entry-list">
          <li
            v-for="e in filteredEntries"
            :key="e.id"
            class="entry"
            :class="{ active: e.id === activeId }"
            @click="activeId = e.id"
          >
            <BrandBadge
              :id="resolveAgentBadgeId(agentKindOf(e))"
              size="list"
              class="entry-brand"
              :title="agentLabelOf(e) || e.source || undefined"
            />
            <div class="entry-body">
              <div class="entry-top">
                <span class="badge" :class="badgeToneOf(e)">{{ badgeTextOf(e) }}</span>
                <span
                  v-if="e.remote"
                  class="host-badge"
                  :title="t('history.remote.fromTitle', { host: e.remote.hostName })"
                >
                  <svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="4" width="20" height="13" rx="2" /><path d="M8 21h8M12 17v4" /></svg>
                  <span class="host-name">{{ e.remote.hostName }}</span>
                </span>
                <span v-if="agentLabelOf(e) && !hasAgentBadge(agentKindOf(e))" class="agent-badge">{{ agentLabelOf(e) }}</span>
                <span v-if="e.async" class="note-badge" :data-away-report="e.awayReport || undefined">
                  <svg v-if="e.awayReport" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.7"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" /></svg>
                  {{ t(e.awayReport ? "popup.note.awayCardTag" : "history.note") }}
                </span>
                <span
                  v-if="draftOf(e)"
                  class="draft-badge"
                  :class="{ loaded: !!draftOf(e)!.claimedBy }"
                  :title="`${t('history.draftNote')} · ${draftOf(e)!.claimedBy ? t('history.draftLoaded') : t('history.draftNotLoaded')}`"
                >{{ t("history.draft") }}</span>
                <span
                  v-if="attachmentTotal(e)"
                  class="entry-attach"
                  :title="attachmentBadgeTitle(e)"
                  :aria-label="t('history.attach.badge', { n: attachmentTotal(e) })"
                >
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48" /></svg>{{ attachmentTotal(e) }}
                </span>
                <span class="entry-time">{{ relativeTime(e.timestampMs) }}</span>
              </div>
              <div class="entry-summary" v-html="highlightedSummary(e)"></div>
              <div
                v-if="workspaceNameOf(e) || entrySessionTitleOf(e)"
                class="entry-workspace"
                :title="entryFooterTooltip(e)"
              >
                <template v-if="workspaceNameOf(e)">
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 20h16a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13c0 1.1.9 2 2 2Z" /></svg>
                  <span
                    class="ws-name"
                    :class="{ 'with-title': !!entrySessionTitleOf(e) }"
                    v-html="highlightText(workspaceNameOf(e))"
                  ></span>
                </template>
                <span
                  v-if="workspaceNameOf(e) && entrySessionTitleOf(e)"
                  class="ws-sep"
                  aria-hidden="true"
                >·</span>
                <span
                  v-if="entrySessionTitleOf(e)"
                  class="ws-title"
                  v-html="highlightText(entrySessionTitleOf(e))"
                ></span>
              </div>
            </div>
          </li>
        </ul>
        <div
          v-else-if="isSearching || selectedSession !== ALL_HISTORY_SESSIONS"
          class="empty"
        >
          <p class="empty-title">{{ t("history.searchEmpty") }}</p>
          <p class="empty-hint">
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
          <div v-if="activeEntry && recordFind.findActive.value && recordFind.findScope.value === 'question'" class="detail-find">
            <FindBar
              :find="recordFind"
              :preview-open="previewOpen"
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
              v-if="activeEntry"
              :key="activeEntry.id"
              :entry="activeEntry"
              :session-title="activeSessionTitle"
            />
            <div v-else class="select-hint">{{ t("history.selectHint") }}</div>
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
    <AttachmentPreviewPanel v-if="previewOpen && panelShown" :find="recordFind" />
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
.entry-list {
  flex: 0 0 264px;
  margin: 0;
  padding: 6px;
  list-style: none;
  overflow-y: auto;
  border-right: var(--hairline) solid var(--border);
}
.entry {
  display: flex;
  align-items: flex-start;
  gap: 9px;
  padding: 9px 10px;
  border-radius: var(--radius-sm, 8px);
  cursor: pointer;
}
.entry-brand {
  margin-top: 1px;
}
.entry-body {
  flex: 1 1 auto;
  min-width: 0;
}
.entry:hover {
  background: color-mix(in srgb, var(--text-primary) 6%, transparent);
}
.entry.active {
  background: color-mix(in srgb, var(--accent) 14%, transparent);
}
.entry-top {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 4px;
}
.entry-top:has(> .note-badge[data-away-report]) { flex-wrap: wrap; }
/* The ending badge and the Mac that asked are long together; let the row wrap before a label breaks. */
.entry-top:has(> .host-badge) { flex-wrap: wrap; row-gap: 4px; }
.badge {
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
.badge.cancel {
  background: color-mix(in srgb, #ff453a 16%, transparent);
  color: #ff453a;
}
.badge.elsewhere {
  background: color-mix(in srgb, var(--text-primary) 9%, transparent);
  color: var(--text-secondary);
}
/* The Mac that asked a request this Mac only received. */
.host-badge {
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
.host-badge svg {
  flex: 0 0 auto;
  width: 11px;
  height: 11px;
}
.host-badge .host-name {
  overflow: hidden;
  text-overflow: ellipsis;
}
.agent-badge {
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
.note-badge {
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
.note-badge[data-away-report] { gap: 4px; }
.note-badge svg { width: 11px; height: 11px; }
/* An abandoned ask that kept what the user had typed (docs/specs/popup-draft-on-cancel.md D8); dimmer once a new
   question has taken it. */
.draft-badge {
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
.draft-badge.loaded {
  background: color-mix(in srgb, var(--text-primary) 9%, transparent);
  color: var(--text-secondary);
}
.entry-time {
  margin-left: auto;
  flex: 0 0 auto;
  font-size: 11px;
  color: var(--text-secondary);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
/* Paperclip + attachment count, right before the time (the time keeps the right edge). */
.entry-attach {
  margin-left: auto;
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  gap: 2px;
  font-size: 11px;
  color: var(--text-secondary);
  font-variant-numeric: tabular-nums;
}
.entry-attach svg {
  width: 11px;
  height: 11px;
}
.entry-attach + .entry-time {
  margin-left: 0;
}
.entry-workspace {
  display: flex;
  align-items: center;
  gap: 4px;
  margin-top: 3px;
  font-size: 11px;
  color: var(--text-secondary);
  min-width: 0;
}
.entry-workspace svg {
  flex: 0 0 auto;
  width: 11px;
  height: 11px;
}
.entry-workspace .ws-name {
  flex: 0 1 auto;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.entry-workspace .ws-name.with-title {
  flex: 0 0 auto;
  max-width: 46%;
}
.entry-workspace .ws-sep {
  flex: 0 0 auto;
  opacity: 0.65;
}
.entry-workspace .ws-title {
  flex: 1 1 auto;
  min-width: 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.entry-workspace :deep(mark) {
  padding: 0 1px;
  border-radius: 3px;
  background: color-mix(in srgb, var(--accent) 32%, transparent);
  color: inherit;
}
.entry-summary {
  font-size: 13px;
  color: var(--text-primary);
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}
.entry-summary :deep(mark) {
  padding: 0 1px;
  border-radius: 3px;
  background: color-mix(in srgb, var(--accent) 32%, transparent);
  color: inherit;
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
