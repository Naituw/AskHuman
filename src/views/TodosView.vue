<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { applyTheme, fileToDataUrl } from "../lib/theme";
import { dispatchNestedFileDrop, elementAtDropPoint, elementMatchingDropSelector } from "../lib/useFileDropZone";
import { displayProjectPath } from "../lib/projectPath";
import {
  desktopPlatform,
  primaryModifierPressed,
  primaryShortcutLabel,
} from "../lib/platform";
import { applyLanguage } from "../i18n";
import ComposerAttachments from "../components/ComposerAttachments.vue";
import TodoListRow from "./todos/TodoListRow.vue";
import TodoThreadPanel from "./todos/TodoThreadPanel.vue";
import { absoluteTimeLabel, relativeTimeLabel } from "../lib/relativeTime";
import SyncFooter from "./todos/SyncFooter.vue";
import type { AllProjectDraft } from "./todos/AllProjectComposer.vue";
import AllProjectCard from "./todos/AllProjectCard.vue";
import TodosSidebar from "./todos/TodosSidebar.vue";
import { useSyncStatus } from "./todos/useSyncStatus";
import type { SyncAction } from "./todos/syncState";
import {
  type AllGroup,
  type AllModel,
  ALL_KEY,
  ALL_ROW_LIMIT,
  abbreviateHome,
  baseName,
  buildAllModel,
  buildSidebarModel,
  isCloudKey,
  limitRows,
} from "./todos/todoProjects";
import { IMAGE_FILE_EXT, useLocalImageUrls } from "../lib/localImageUrls";
import {
  clipboardImageFiles,
  nextTodoSelection,
} from "./todos/todoInteraction";
import {
  openNewTask,
  openPath,
  openSettings,
  todoSyncHistoryCount,
  todoSyncProjectDetails,
  todoSyncProjects,
  todoSyncRemoveProject,
  todoSyncResume,
  todosAdd,
  todosAllPending,
  todosClear,
  todosComplete,
  todosHistory,
  todosHistoryClear,
  todosInit,
  todosList,
  todosProjects,
  todosProjectsEnriched,
  todosReleaseClaim,
  todosRemove,
  todosReorder,
  todosRestore,
  todosSetReminderOnly,
  todosAttachPastedImages,
  todosUpdate,
  todosUpdateAttachments,
} from "../lib/ipc";
import { enable as perfEnable, mark as perfMark } from "../lib/perf";
import type {
  PopupSubmitKey,
  ThemeMode,
  ImageAttachment,
  TodoClaim,
  TodoDoneEntry,
  TodoEntry,
  TodoGroup,
  TodoProjectInfo,
  TodoSyncProject,
  TodoSyncProjectDetails,
} from "../lib/types";

const { t, locale } = useI18n();

const { status: syncStatus, line: syncLine, start: startSyncStatus, refresh: refreshSyncStatus } =
  useSyncStatus();

/** What the sidebar's sync line offers: set it up in Settings, or retry right here. */
async function onSyncAction(action: SyncAction): Promise<void> {
  if (action === "resume") {
    try {
      await todoSyncResume();
    } catch (err) {
      console.warn("todo sync resume failed", err);
    }
    await refreshSyncStatus();
    return;
  }
  // enable / repair / view: the sub-page under Settings → General has the whole story.
  void openSettings("general/todo-sync").catch(() => {});
}

/** Same setting as the popup submit shortcut (`settings.popupBehavior.submitKey`). */
const popupSubmitKey = ref<PopupSubmitKey>("cmdEnter");
const submitWithBareEnter = computed(() => popupSubmitKey.value === "enter");
/** Badge on the Add button — matches the platform's popup submit shortcut. */
const submitKeyLabel = computed(() =>
  submitWithBareEnter.value ? "↵" : primaryShortcutLabel("enter")
);

function applyPopupSubmitKey(value: unknown): void {
  if (value === "enter" || value === "cmdEnter") {
    popupSubmitKey.value = value;
  }
}

// Show the create-task entry when the platform has a supported terminal.
const newTaskSupported = ref(false);

async function createTaskFrom(e: TodoEntry): Promise<void> {
  if (!selected.value) return;
  try {
    await openNewTask(selected.value, e.id);
  } catch (err) {
    console.warn("open new task failed", err);
  }
}

const projects = shallowRef<TodoProjectInfo[]>([]);
const selected = ref<string>("");
const entries = shallowRef<TodoEntry[]>([]);
const selectedTodoId = ref<string | null>(null);


// ===== Sidebar + "All todos" (spec todo-sync §9) =====
/** The user's home directory, to show project paths as `~/...`. */
const home = ref("");
/** The "All todos" aggregate is showing instead of one project (`selected` keeps the last project). */
const showAll = ref(false);
const allGroups = shallowRef<TodoGroup[]>([]);
/** Collapsible "projects without todos" section in All todos: expanded by default so every project can add inline. */
const allEmptyOpen = ref(true);
const allDrafts = new Map<string, AllProjectDraft>();
/** Briefly highlights a todo newly added inside All todos. */
const justAdded = shallowRef<{ projectKey: string; todoId: string } | null>(null);
let justAddedTimer: number | undefined;
type AllCardInstance = InstanceType<typeof AllProjectCard>;
const activeCardRefs = new Map<string, AllCardInstance>();
const emptyCardRefs = new Map<string, AllCardInstance>();
function setAllCardRef(bucket: "active" | "empty", key: string, el: unknown): void {
  const map = bucket === "active" ? activeCardRefs : emptyCardRefs;
  if (el && typeof (el as AllCardInstance).focusComposer === "function") {
    map.set(key, el as AllCardInstance);
  } else {
    map.delete(key);
  }
}
function allCardRef(key: string): AllCardInstance | undefined {
  return activeCardRefs.get(key) ?? emptyCardRefs.get(key);
}
// The view outlives a card moving between the empty and active sections during submission.
async function submitAllDraft(projectKey: string): Promise<void> {
  const draft = allDrafts.get(projectKey);
  if (!draft || draft.adding || draft.attachmentBusy || !draft.text.trim()) return;
  const revision = draft.revision;
  const unchanged = () => allDrafts.get(projectKey) === draft && draft.revision === revision;
  let todoId: string;
  draft.adding = true;
  try {
    const created = await todosAdd(
      projectKey, draft.text.trim(), [...draft.files], draft.pastedImages.map(item => item.image)
    );
    todoId = created.id;
  } catch (err) {
    if (unchanged()) draft.error = String(err);
    return;
  } finally {
    draft.adding = false;
  }
  if (disposed) return;
  const submitted = unchanged();
  if (submitted) {
    draft.text = "";
    draft.files = [];
    draft.pastedImages = [];
    draft.error = "";
  }
  justAdded.value = { projectKey, todoId };
  if (justAddedTimer !== undefined) window.clearTimeout(justAddedTimer);
  justAddedTimer = window.setTimeout(() => {
    justAdded.value = null;
    justAddedTimer = undefined;
  }, 1800);
  await reloadAll();
  await nextTick();
  if (submitted && allDrafts.get(projectKey) === draft && draft.focused) {
    await allCardRef(projectKey)?.focusComposer();
  }
}
/** How many rows of the aggregate are rendered; "show more" raises it. */
const allRowLimit = ref(ALL_ROW_LIMIT);
const sidebarQuery = ref("");
/** Narrow windows hide the sidebar in a drawer. */
const drawerOpen = ref(false);
const projectMenuOpen = ref(false);
/** Outline of a cloud and of a laptop, 16×16 (the same drawings the sidebar uses). */
const CLOUD_PATH =
  "M4.6 12.4h6.3a2.7 2.7 0 0 0 .5-5.35A3.7 3.7 0 0 0 4.3 6.2 3.1 3.1 0 0 0 4.6 12.4z";
const LAPTOP_PATH = "M3.4 4.2h9.2v6.1H3.4zM1.8 12.2h12.4";
const sidebarRef = ref<InstanceType<typeof TodosSidebar> | null>(null);

// ===== iCloud mode (spec todo-sync §9): the synced projects merge directories of one repository =====
/** `todo_sync_projects`; empty while sync is off, which keeps the local mode's sidebar and lists. */
const syncProjects = shallowRef<TodoSyncProject[]>([]);
/** The "projects without todos" section is unfolded (it starts folded). */
const emptyOpen = ref(false);
/** Where the selected project's todos came from; arrives after the list, never blocks it. */
const details = shallowRef<TodoSyncProjectDetails | null>(null);

const syncByKey = computed(() => {
  const map = new Map<string, TodoSyncProject>();
  for (const project of syncProjects.value) {
    for (const key of project.keys) map.set(key, project);
    if (project.cloudKey) map.set(project.cloudKey, project);
  }
  return map;
});
/** The synced project of the selected directory, if it is one. */
const selectedSync = computed(() => syncByKey.value.get(selected.value) ?? null);
/** The selected project has no directory on this Mac: only its iCloud copy exists here. */
const selectedCloudOnly = computed(() => isCloudKey(selected.value));

const selectedProject = computed(() => projects.value.find(p => p.key === selected.value));
// Keep an unlisted preselection navigable without inventing a history count for it.
const sidebarProjects = computed(() => {
  if (showAll.value || !selected.value || selectedProject.value || !loaded.value) return projects.value;
  return [...projects.value, {
    key: selected.value,
    name: baseName(selected.value),
    count: entries.value.length,
    history: historyEntries.value?.length,
    section: "recent",
  }];
});
const sidebarModel = computed(() =>
  buildSidebarModel(sidebarProjects.value, sidebarQuery.value, home.value, {
    sync: syncProjects.value,
    emptyOpen: emptyOpen.value,
  })
);
const sidebarSelectedKey = computed(() =>
  showAll.value ? ALL_KEY : (sidebarModel.value.rowKeyOf.get(selected.value) ?? selected.value)
);
const selectedLabel = computed(
  () =>
    sidebarModel.value.labelOf.get(selected.value) ?? {
      name: baseName(selected.value),
      hint: "",
      path: abbreviateHome(selected.value, home.value),
    }
);
// IPC sends fresh JSON objects even when nothing changed. Keep both unchanged items and
// unchanged arrays stable, including when only the order of projects has changed.
function reconcile<T extends { key: string } | { id: string }>(
  previous: T[],
  next: T[],
  equal = (a: T, b: T) => JSON.stringify(a) === JSON.stringify(b)
): T[] {
  if (!previous.length) return next.length ? next : previous;
  const key = (item: T) => "key" in item ? item.key : item.id;
  const byKey = new Map(previous.map(item => [key(item), item]));
  const items = next.map(item => {
    const old = byKey.get(key(item));
    return old && equal(old, item) ? old : item;
  });
  return items.length === previous.length && items.every((item, i) => item === previous[i])
    ? previous : items;
}

function sameCard(a: AllGroup, b: AllGroup): boolean {
  return a.name === b.name && a.path === b.path && a.hint === b.hint && a.scope === b.scope &&
    a.count === b.count && (a.entries === b.entries ||
      (a.entries.length === b.entries.length && a.entries.every((entry, i) => entry === b.entries[i])));
}

const allModel = computed<AllModel>((previous) => {
  const next = buildAllModel(allGroups.value, projects.value, home.value, syncProjects.value);
  if (previous) next.emptyGroups = reconcile(previous.emptyGroups, next.emptyGroups, sameCard);
  return next;
});
const allView = computed<ReturnType<typeof limitRows>>((previous) => {
  const next = limitRows(allModel.value.groups, allRowLimit.value);
  if (previous) next.groups = reconcile(previous.groups, next.groups, sameCard);
  return next;
});

const loaded = ref(false);
const loadError = ref("");
const newText = ref("");
const newFiles = ref<string[]>([]);
interface PastedImageDraft {
  key: string;
  image: ImageAttachment;
}
const newPastedImages = ref<PastedImageDraft[]>([]);
const newImagePreviews = useLocalImageUrls(
  computed(() => newFiles.value.filter(path => IMAGE_FILE_EXT.test(path))),
  { owner: selected, thumbnail: true },
);
const newFileThumbs = newImagePreviews.urls;
const newAttachmentBusy = ref(false);
let pastedImageDraftSequence = 0;
interface NewComposerImage {
  key: string;
  data: string;
  filename: string;
  source: "file" | "pasted";
  sourceKey: string;
  lazy?: boolean;
}
const newComposerImages = computed<NewComposerImage[]>(() => [
  ...newFiles.value.flatMap((path) => {
    const data = newFileThumbs.value[path];
    return data
      ? [
          {
            key: `file:${path}`,
            lazy: true,
            data,
            filename: draftName(path),
            source: "file" as const,
            sourceKey: path,
          },
        ]
      : [];
  }),
  ...newPastedImages.value.map((draft) => ({
    key: draft.key,
    data: draft.image.data,
    filename: draft.image.filename ?? t("todosWin.attachment"),
    source: "pasted" as const,
    sourceKey: draft.key,
  })),
]);
const newComposerFiles = computed(() =>
  newFiles.value
    .filter((path) => !newFileThumbs.value[path])
    .map((path) => ({ key: path, path, name: draftName(path) }))
);
const attachmentError = ref("");
const operationError = ref("");
// 清空确认改为模态 alert（第 18 轮定案：危险操作需要光标移动后再确认，且提示无法恢复）；
// 'todos'＝清空待办队列，'history'＝清空执行历史。
const confirmKind = ref<"todos" | "history" | "removeProject" | null>(null);
/** With iCloud sync on: finished todos of this project in the cloud, quoted by the clear-history
 * confirmation (clearing is global, spec todo-sync T16). `null` = not synced, the local count is it. */
const cloudHistoryCount = ref<number | null>(null);
// 防连点重复新增（Enter 连击）。
const adding = ref(false);
const addInputRef = ref<HTMLTextAreaElement | null>(null);

// Multi-line add box: ~2.5 lines default, grow to ~6 lines, then scroll inside.
const ADD_INPUT_MIN_PX = 56;
const ADD_INPUT_MAX_PX = 132;

// 带预选项目打开（托盘 agent「添加待办」/ AgentsView 入口）＝为该项目记想法而来 →
// 自动聚焦新增输入框（footer 在数据加载后才渲染，故 nextTick）。
async function focusAddInput(): Promise<void> {
  await nextTick();
  addInputRef.value?.focus();
  syncAddInputHeight();
}

function syncTextareaHeight(
  el: HTMLTextAreaElement | null | undefined,
  minPx: number,
  maxPx: number
): void {
  if (!el) return;
  // height:auto + overflow:hidden so scrollHeight is the full content height
  // (min-height / fixed height would clamp the measurement).
  el.style.height = "auto";
  el.style.overflow = "hidden";
  const content = el.scrollHeight;
  el.style.overflow = "auto";
  el.style.height = `${Math.min(maxPx, Math.max(minPx, content))}px`;
}

function syncAddInputHeight(): void {
  syncTextareaHeight(addInputRef.value, ADD_INPUT_MIN_PX, ADD_INPUT_MAX_PX);
}

function agentLabel(kind?: string | null): string {
  if (!kind) return "";
  const key = `agents.kind.${kind}`;
  const label = t(key);
  return label === key ? kind : label;
}

// ===== Claims and reminders (spec todo-collaboration D3, D18) =====
/** Advance relative times and expire claims even when the project hasn't changed. */
const nowMs = ref(Date.now());
let nowTimer: number | undefined;

/** The claim on a row while its lease has not run out. */
function liveClaim(e: TodoEntry): TodoClaim | null {
  const claim = e.claim;
  return claim && claim.leaseUntilMs > nowMs.value ? claim : null;
}

function claimAgent(claim: TodoClaim): string {
  return agentLabel(claim.agentKind) || claim.agentKind;
}

/** The person lets go of an Agent's claim: the todo goes back to the queue. */
async function releaseClaim(e: TodoEntry): Promise<void> {
  if (!selected.value) return;
  try {
    await todosReleaseClaim(selected.value, e.id);
  } catch (err) {
    console.warn("todo release failed", err);
  }
  await reloadAll();
}

/** Turns "reminder only" on or off: no Agent claims or completes a todo that has it on. */
async function toggleReminderOnly(e: TodoEntry): Promise<void> {
  if (!selected.value) return;
  try {
    await todosSetReminderOnly(selected.value, e.id, !e.reminderOnly);
  } catch (err) {
    console.warn("todo reminder switch failed", err);
  }
  await reloadAll();
}

// ===== Threads (spec todo-collaboration D4-D7): the panel on the right shows one todo's thread =====
/** The todo whose thread the panel shows. */
const threadTodoId = ref<string | null>(null);
/** Characters one note, question or answer holds; the backend's number arrives with `todosInit`. */
const threadTextMax = ref(4000);
const threadEntry = computed(
  () => entries.value.find((entry) => entry.id === threadTodoId.value) ?? null
);
/** "In progress · Cursor" for the panel's header while an Agent holds the todo. */
const threadClaimLabel = computed(() => {
  const entry = threadEntry.value;
  const claim = entry ? liveClaim(entry) : null;
  return claim ? t("popup.todos.claimedBy", { agent: claimAgent(claim) }) : null;
});
/** Todos of this project with a question that waits for the person, in list order. */
const waitingEntries = computed(() => entries.value.filter((entry) => entry.waiting));

function openThread(id: string): void {
  threadTodoId.value = id;
  selectedTodoId.value = id;
}

function toggleThread(id: string): void {
  if (threadTodoId.value === id) closeThread();
  else openThread(id);
}

function closeThread(): void {
  threadTodoId.value = null;
}

/** The header's "waiting" button: open the next todo that waits for an answer, wrapping around. */
function openNextWaiting(): void {
  const waiting = waitingEntries.value;
  if (!waiting.length) return;
  const at = waiting.findIndex((entry) => entry.id === threadTodoId.value);
  const next = waiting[(at + 1) % waiting.length];
  openThread(next.id);
  void nextTick(() => focusTodoRow(next.id));
}

/** After opening on a project: show the preselected todo's thread while it is still open, else focus the add box. */
function focusPreselection(todo?: string | null): void {
  if (todo && entries.value.some(entry => entry.id === todo)) {
    openThread(todo);
    selectTodo(todo, true);
  } else {
    void focusAddInput();
  }
}

function applyProjects(list: TodoProjectInfo[]): void {
  projects.value = reconcile(projects.value, list);
}

// Each selection owns its requests, including a return to the same key via another view.
let viewGeneration = 0;
function captureView(): () => boolean {
  const generation = viewGeneration;
  const key = selected.value;
  const all = showAll.value;
  return () => generation === viewGeneration && selected.value === key && showAll.value === all;
}

let syncGeneration = 0;
async function readSyncProjects() {
  const generation = ++syncGeneration;
  try {
    const sync = await todoSyncProjects();
    return { generation, sync };
  } catch (err) {
    console.warn("todo sync projects failed", err);
  }
}

function applySyncProjects(result: Awaited<ReturnType<typeof readSyncProjects>>): void {
  if (
    result && result.generation === syncGeneration &&
    JSON.stringify(result.sync) !== JSON.stringify(syncProjects.value)
  ) {
    syncProjects.value = result.sync;
  }
}

// Compare the local snapshot separately. Replacing the enriched list on every file event
// would briefly remove live-only projects (including their draft composers).
let localSignature: string | undefined;
let localKeys = new Set<string>();
const enrichment = ref<"needed" | "loading" | "ready" | "failed">("needed");
let enrichmentGeneration = 0;
async function enrichProjectsInBackground(): Promise<void> {
  const generation = ++enrichmentGeneration;
  enrichment.value = "loading";
  try {
    const list = await todosProjectsEnriched();
    if (generation !== enrichmentGeneration) return;
    perfMark("todos.fe.enriched");
    applyProjects(list);
    enrichment.value = "ready";
  } catch (err) {
    if (generation === enrichmentGeneration) enrichment.value = "failed";
    console.warn("todos projects enrich failed", err);
  }
}

// A selected project that sits in the folded "without todos" section must stay visible: unfold the
// section once when the selection lands there (folding it again afterwards is the user's call).
const selectedInEmptySection = computed(() => {
  if (showAll.value) return false;
  const section = sidebarModel.value.sections.find((s) => s.id === "empty");
  return !!section && section.keys.includes(sidebarSelectedKey.value);
});
watch(
  selectedInEmptySection,
  (inside) => {
    if (inside) emptyOpen.value = true;
  },
  { immediate: true }
);

// A completed pull can bring a Mac or a repository without touching todos.json.
watch(
  () => syncStatus.value?.lastPullOkMs ?? 0,
  () => {
    if (syncStatus.value?.enabled || syncProjects.value.length) void readSyncProjects().then(applySyncProjects);
  }
);

// ----- what iCloud mode adds to the rows (all of it optional, all of it arrives late) -----
/** Name of the Mac a todo was created on, `null` for todos created here. */
function createdOn(id: string): string | null {
  const name = details.value?.createdOn[id];
  if (name === undefined) return null;
  return name || t("todosWin.otherMac");
}

/** Where a finished todo was finished: "this Mac" or the other Mac's name. */
function doneOn(id: string): string | null {
  const origin = details.value?.doneOn[id];
  if (!origin) return null;
  return origin.thisMac ? t("todosWin.thisMac") : origin.device || t("todosWin.otherMac");
}

/** "2 attachments · on MacBook Pro": the cloud knows files this Mac does not have. */
function attachmentHint(e: TodoEntry): string | null {
  const hint = details.value?.attachments[e.id];
  if (!hint || (e.attachments?.length ?? 0) > 0) return null;
  return t(
    "todosWin.attachmentsElsewhere",
    { n: hint.count, device: hint.device || t("todosWin.otherMac") },
    hint.count
  );
}

/** Hover lists of the header tags: this Mac's directories, and the Macs with last-sync times. */
const dirsTitle = computed(() =>
  (selectedSync.value?.keys ?? []).map((key) => abbreviateHome(key, home.value)).join("\n")
);
const macsTitle = computed(() =>
  (selectedSync.value?.macs ?? [])
    .map((mac) => {
      const name = (mac.name || t("todosWin.otherMac")) + (mac.thisMac ? ` · ${t("todosWin.thisMac")}` : "");
      return mac.lastSyncMs ? `${name} · ${relativeTime(mac.lastSyncMs)}` : name;
    })
    .join("\n")
);

/** Origins of the selected project's todos; keeps the previous answer until the new one arrives. */
async function reloadDetails(generation: number): Promise<void> {
  const key = selected.value;
  if (!key || !syncByKey.value.has(key)) {
    details.value = null;
    return;
  }
  try {
    const next = await todoSyncProjectDetails(key);
    if (generation !== listGeneration || selected.value !== key) return;
    if (JSON.stringify(next) !== JSON.stringify(details.value)) details.value = next;
  } catch (err) {
    console.warn("todo sync details failed", err);
  }
}

// A refresh can supersede the original selection read. Resolve the target on the
// first accepted list for this visit, regardless of which request delivered it.
interface OpenTarget {
  id: string;
  discussion: boolean;
}
let openTarget: OpenTarget | undefined;
let listGeneration = 0;
async function reloadEntries(): Promise<void> {
  const generation = ++listGeneration;
  const key = selected.value;
  const [next, finished] = await Promise.all([
    todosList(key),
    histOpen.value ? todosHistory(key) : null,
  ]);
  if (generation !== listGeneration || selected.value !== key || showAll.value) return;
  const previous = entries.value;
  // A restore or completion moves a row between these lists. Publish both together.
  entries.value = reconcile(previous, next);
  if (finished) {
    commitHistory(key, finished);
  } else if (historyEntries.value?.length && next.length) {
    // History may have reopened during a pending-only read. Keep unrelated rows visible.
    const pendingIds = new Set(next.map(entry => entry.id));
    const remaining = historyEntries.value.filter(entry => !pendingIds.has(entry.id));
    if (remaining.length !== historyEntries.value.length) historyEntries.value = remaining;
  }
  loaded.value = true;
  const target = openTarget;
  openTarget = undefined;
  if (target && entries.value.some(entry => entry.id === target.id)) {
    if (target.discussion) openThread(target.id);
    selectTodo(target.id, true);
  }
  void reloadDetails(generation);
  if (entries.value === previous) return;
  if (
    selectedTodoId.value &&
    !entries.value.some((entry) => entry.id === selectedTodoId.value)
  ) {
    selectedTodoId.value = null;
  }
  if (
    threadTodoId.value &&
    !entries.value.some((entry) => entry.id === threadTodoId.value)
  ) {
    threadTodoId.value = null;
  }
  const pendingAttachmentRemoval = confirmAttachmentRemoval.value;
  if (
    pendingAttachmentRemoval &&
    !entries.value.some(
      (entry) =>
        entry.id === pendingAttachmentRemoval.todoId &&
        (entry.attachments ?? []).some(
          (attachment) => attachment.id === pendingAttachmentRemoval.attachmentId
        )
    )
  ) {
    confirmAttachmentRemoval.value = null;
  }
  if (editingId.value && !entries.value.some((entry) => entry.id === editingId.value)) {
    cancelEdit();
  }
  // Drop optimistic complete state for ids that no longer exist in the queue.
  for (const id of [...pendingCompleteTimers.keys()]) {
    if (!entries.value.some((e) => e.id === id)) {
      clearPendingComplete(id);
    }
  }
}

async function reloadAllGroups(): Promise<void> {
  const generation = ++listGeneration;
  const key = selected.value;
  const next = await todosAllPending();
  if (generation !== listGeneration || selected.value !== key || !showAll.value) return;
  commitAllGroups(next);
}

function commitAllGroups(next: TodoGroup[]): void {
  const previous = allGroups.value;
  allGroups.value = reconcile(previous, next);
  loaded.value = true;
  if (!pendingCompleteTimers.size || previous === allGroups.value) return;
  const live = new Set(allGroups.value.flatMap((group) => group.entries.map((e) => e.id)));
  for (const id of pendingCompleteTimers.keys()) {
    if (!live.has(id)) clearPendingComplete(id);
  }
}

const refreshInFlight = shallowRef<Promise<void> | null>(null);
let pendingRefresh = false;
let refreshGeneration = 0;

function reloadAll(): Promise<void> {
  invalidateHistory();
  ++listGeneration;
  ++refreshGeneration;
  if (refreshInFlight.value) {
    pendingRefresh = true;
    return refreshInFlight.value;
  }
  refreshInFlight.value = drainRefreshes();
  return refreshInFlight.value;
}

async function drainRefreshes(): Promise<void> {
  const current = captureView();
  do {
    pendingRefresh = false;
    const generation = refreshGeneration;
    try {
      // Publish sidebar counts and aggregate rows together, keeping the previous snapshot meanwhile.
      const [list, sync, groups] = await Promise.all([
        todosProjects(), readSyncProjects(), showAll.value ? todosAllPending() : null,
      ]);
      if (!current()) return;
      if (generation !== refreshGeneration) continue;
      applySyncProjects(sync);
      const signature = JSON.stringify(list);
      if (signature !== localSignature) {
        const keys = new Set(list.map(project => project.key));
        const liveOnly = projects.value.filter(p => !localKeys.has(p.key) && !keys.has(p.key));
        applyProjects(list.concat(liveOnly));
        localKeys = keys;
        localSignature = signature;
        enrichment.value = "needed";
        ++enrichmentGeneration;
      }
      // The event has no revision. Equal project counts can still hide edits, reorders,
      // new replies or a replacement in history. Only read the visible lists.
      if (groups) commitAllGroups(groups);
      else await reloadEntries();
    } catch (err) {
      if (!current()) return;
      console.warn("todos reload failed", err);
      if (!loaded.value) loadError.value = t("todosWin.operationFailed", { e: String(err) });
    }
  } while (current() && pendingRefresh);
  if (!current()) return;
  refreshInFlight.value = null;
  if (enrichment.value === "needed" || enrichment.value === "failed") void enrichProjectsInBackground();
}

/** Drops everything tied to the view that is being left (dialogs, drafts of edits, optimistic completes). */
function resetViewState(): void {
  ++viewGeneration;
  ++listGeneration;
  ++historyGeneration;
  refreshInFlight.value = null;
  pendingRefresh = false;
  loaded.value = false;
  loadError.value = "";
  dragIndex.value = null;
  entries.value = [];
  historyEntries.value = null;
  historyLoading.value = false;
  historyError.value = "";
  confirmKind.value = null;
  confirmDeleteId.value = null;
  operationError.value = "";
  selectedTodoId.value = null;
  threadTodoId.value = null;
  confirmAttachmentRemoval.value = null;
  projectMenuOpen.value = false;
  cancelEdit();
  histOpen.value = false;
  details.value = null;
  clearAllPendingComplete();
}

/** Sidebar selection: a project key or ALL_KEY. A new view never waits on the old one's IPC. */
async function selectKey(key: string, refreshProjects = false, target?: OpenTarget): Promise<void> {
  drawerOpen.value = false;
  if (!refreshProjects && !loadError.value && key === (showAll.value ? ALL_KEY : selected.value)) return;
  const refresh = refreshProjects || !!refreshInFlight.value;
  resetViewState();
  openTarget = target;
  showAll.value = key === ALL_KEY;
  if (showAll.value) allRowLimit.value = ALL_ROW_LIMIT;
  else selected.value = key;

  const current = captureView();
  try {
    if (refresh) await reloadAll();
    else if (showAll.value) await reloadAllGroups();
    else await reloadEntries();
  } catch (err) {
    if (current()) loadError.value = t("todosWin.operationFailed", { e: String(err) });
  }
}

/** "Open project" in the aggregate: switch to the project, optionally with one todo selected. */
function openProject(key: string, todoId?: string, discussion = false): void {
  void selectKey(key, false, todoId ? { id: todoId, discussion } : undefined);
}

function openThreadIn(key: string, id: string): void {
  openProject(key, id, true);
}

/** A synced project's directory on this Mac: the selected one, or the first if it has none. */
const selectedDirectory = computed(() =>
  selectedCloudOnly.value ? "" : selected.value
);

async function copyProjectPath(): Promise<void> {
  projectMenuOpen.value = false;
  try {
    await navigator.clipboard.writeText(displayProjectPath(selectedDirectory.value));
  } catch (err) {
    console.warn("copy project path failed", err);
  }
}

async function copyRepoAddress(): Promise<void> {
  projectMenuOpen.value = false;
  const identity = selectedSync.value?.identity;
  if (!identity) return;
  try {
    await navigator.clipboard.writeText(identity);
  } catch (err) {
    console.warn("copy repository address failed", err);
  }
}

async function revealProject(): Promise<void> {
  projectMenuOpen.value = false;
  if (!selectedDirectory.value) return;
  try {
    await openPath(selectedDirectory.value);
  } catch (err) {
    console.warn("reveal project failed", err);
  }
}

async function addEntry(): Promise<void> {
  const text = newText.value.trim();
  if (!text || !selected.value || adding.value || newAttachmentBusy.value) return;
  adding.value = true;
  try {
    await todosAdd(
      selected.value,
      text,
      newFiles.value,
      newPastedImages.value.map((draft) => draft.image)
    );
    newText.value = "";
    newFiles.value = [];
    newPastedImages.value = [];
    attachmentError.value = "";
    await nextTick();
    syncAddInputHeight();
    await reloadAll();
  } catch (err) {
    console.warn("todo add failed", err);
    attachmentError.value = String(err);
  } finally {
    adding.value = false;
  }
}

function onNewKeydown(e: KeyboardEvent): void {
  // Align with popup submit: cmdEnter (default) = ⌘/Ctrl+Enter; enter = bare Enter.
  // Non-submit Enter (or mod+Enter in enter mode) inserts a newline in the textarea.
  // isComposing / keyCode 229：IME 组词中的 Enter 不当提交。
  if (e.key !== "Enter") return;
  if (e.isComposing || (e as KeyboardEvent & { keyCode?: number }).keyCode === 229) {
    return;
  }
  const mod = primaryModifierPressed(e);
  const anyMod = e.metaKey || e.ctrlKey || e.shiftKey || e.altKey;
  const isPrimarySendMod = mod && !e.shiftKey && !e.altKey;
  const shouldSubmit = submitWithBareEnter.value ? !anyMod : isPrimarySendMod;
  if (!shouldSubmit) return;
  e.preventDefault();
  void addEntry();
}

function onNewInput(): void {
  syncAddInputHeight();
}

// ===== 行内编辑：复制旁「编辑」进入；变成「保存 / 取消」；提交键保存、Esc 取消 =====
const editingId = ref<string | null>(null);
const editText = ref("");
const editExpectedText = ref("");
const editExpectedAttachmentIds = ref<string[]>([]);
const editSaving = ref(false);
/** Function ref — plain `ref` inside `v-for` becomes an array in Vue 3. */
const editInputRef = ref<HTMLTextAreaElement | null>(null);

function setEditInputRef(el: unknown): void {
  editInputRef.value = el instanceof HTMLTextAreaElement ? el : null;
}

// Inline edit box: at least ~2 lines, grow with content up to ~6 lines.
const EDIT_INPUT_MIN_PX = 48;
const EDIT_INPUT_MAX_PX = 132;

async function beginEdit(e: TodoEntry): Promise<void> {
  if (isCompleting(e.id) || editSaving.value) return;
  if (editingId.value === e.id) return;
  // Switching rows: discard the previous draft (explicit Save only).
  if (editingId.value) {
    cancelEdit();
  }
  confirmDeleteId.value = null;
  selectedTodoId.value = e.id;
  editingId.value = e.id;
  editText.value = e.text;
  editExpectedText.value = e.text;
  editExpectedAttachmentIds.value = (e.attachments ?? []).map((attachment) => attachment.id);
  await nextTick();
  const el = editInputRef.value;
  if (el) {
    el.focus();
    el.setSelectionRange(el.value.length, el.value.length);
    syncEditInputHeight();
  }
}

function syncEditInputHeight(): void {
  syncTextareaHeight(editInputRef.value, EDIT_INPUT_MIN_PX, EDIT_INPUT_MAX_PX);
}

function onEditInput(text: string): void {
  editText.value = text;
  // Remeasure after the value is in the DOM.
  void nextTick(() => syncEditInputHeight());
}

function cancelEdit(): void {
  editingId.value = null;
  editText.value = "";
  editExpectedText.value = "";
  editExpectedAttachmentIds.value = [];
  attachmentError.value = "";
}

async function commitEdit(): Promise<void> {
  const id = editingId.value;
  if (!id || !selected.value || editSaving.value) return;
  const text = editText.value.trim();
  if (!text) return; // Keep editing; Save stays disabled in UI when empty.
  if (text === editExpectedText.value) {
    cancelEdit();
    return;
  }
  editSaving.value = true;
  const current = captureView();
  try {
    const stored = await todosUpdate(
      selected.value,
      id,
      editExpectedText.value,
      editExpectedAttachmentIds.value,
      text,
      editExpectedAttachmentIds.value,
      []
    );
    if (!current()) return;
    applyStoredEntry(stored);
    cancelEdit();
  } catch (err) {
    if (!current()) return;
    console.warn("todo update failed", err);
    attachmentError.value = String(err);
  } finally {
    editSaving.value = false;
  }
}

function appendNewPaths(paths: string[]): void {
  const list = newFiles.value;
  let exceeded = false;
  for (const path of paths) {
    if (list.includes(path)) continue;
    if (list.length + newPastedImages.value.length >= 20) {
      exceeded = true;
      continue;
    }
    list.push(path);
  }
  attachmentError.value = exceeded ? t("todosWin.attachmentLimit", { n: 20 }) : "";
}

function removeNewFile(path: string): void {
  const index = newFiles.value.indexOf(path);
  if (index >= 0) newFiles.value.splice(index, 1);
}

function removeNewComposerImage(index: number): void {
  const item = newComposerImages.value[index];
  if (!item) return;
  if (item.source === "file") {
    removeNewFile(item.sourceKey);
    return;
  }
  const draftIndex = newPastedImages.value.findIndex(
    (draft) => draft.key === item.sourceKey
  );
  if (draftIndex >= 0) newPastedImages.value.splice(draftIndex, 1);
}

function onNewComposerImageError(index: number, event: Event): void {
  const item = newComposerImages.value[index];
  if (item?.source === "file") newImagePreviews.fail(item.sourceKey, event);
}

function removeNewComposerFile(index: number): void {
  const item = newComposerFiles.value[index];
  if (item) removeNewFile(item.path);
}

async function chooseNewFiles(): Promise<void> {
  try {
    const result = await openDialog({ multiple: true, directory: false });
    const paths = Array.isArray(result) ? result : result ? [result] : [];
    appendNewPaths(paths);
  } catch (err) {
    attachmentError.value = String(err);
  }
}

const attachmentBusyIds = ref<Set<string>>(new Set());
const attachmentRowErrors = ref<Record<string, string>>({});

function isAttachmentBusy(id: string): boolean {
  return attachmentBusyIds.value.has(id);
}

function setAttachmentBusy(id: string, busy: boolean): void {
  const next = new Set(attachmentBusyIds.value);
  if (busy) next.add(id);
  else next.delete(id);
  attachmentBusyIds.value = next;
}

function applyStoredEntry(stored: TodoEntry): void {
  ++listGeneration;
  historyCache.delete(selected.value);
  entries.value = entries.value.map(entry => entry.id === stored.id ? stored : entry);
  // Inline edits only touch pending data. An interrupted refresh still owns a full read.
  if (refreshInFlight.value) pendingRefresh = true;
  if (editingId.value === stored.id) {
    editExpectedAttachmentIds.value = (stored.attachments ?? []).map(
      (attachment) => attachment.id
    );
  }
}

async function updateTodoAttachments(
  entry: TodoEntry,
  addPaths: string[],
  removeAttachmentIds: string[] = []
): Promise<void> {
  if (!selected.value || isCompleting(entry.id) || isAttachmentBusy(entry.id)) return;
  const knownPaths = new Set(
    (entry.attachments ?? []).flatMap((attachment) => [attachment.path, attachment.sourcePath])
  );
  const uniquePaths = [...new Set(addPaths)].filter((path) => !knownPaths.has(path));
  const remainingCount = (entry.attachments?.length ?? 0) - removeAttachmentIds.length;
  if (remainingCount + uniquePaths.length > 20) {
    attachmentRowErrors.value = {
      ...attachmentRowErrors.value,
      [entry.id]: t("todosWin.attachmentLimit", { n: 20 }),
    };
    return;
  }
  if (!uniquePaths.length && !removeAttachmentIds.length) return;
  setAttachmentBusy(entry.id, true);
  const current = captureView();
  try {
    const stored = await todosUpdateAttachments(
      selected.value,
      entry.id,
      uniquePaths,
      removeAttachmentIds
    );
    if (!current()) return;
    applyStoredEntry(stored);
    const nextErrors = { ...attachmentRowErrors.value };
    delete nextErrors[entry.id];
    attachmentRowErrors.value = nextErrors;
  } catch (err) {
    console.warn("todo attachment update failed", err);
    attachmentRowErrors.value = {
      ...attachmentRowErrors.value,
      [entry.id]: t("todosWin.operationFailed", { e: String(err) }),
    };
  } finally {
    setAttachmentBusy(entry.id, false);
  }
}

async function chooseTodoFiles(entry: TodoEntry): Promise<void> {
  selectedTodoId.value = entry.id;
  const current = captureView();
  try {
    const result = await openDialog({ multiple: true, directory: false });
    const paths = Array.isArray(result) ? result : result ? [result] : [];
    if (current()) await updateTodoAttachments(entry, paths);
  } catch (err) {
    attachmentRowErrors.value = {
      ...attachmentRowErrors.value,
      [entry.id]: t("todosWin.operationFailed", { e: String(err) }),
    };
  }
}

const confirmAttachmentRemoval = ref<{
  todoId: string;
  attachmentId: string;
} | null>(null);

function confirmedAttachmentId(todoId: string): string | null {
  return confirmAttachmentRemoval.value?.todoId === todoId
    ? confirmAttachmentRemoval.value.attachmentId
    : null;
}

function removeTodoAttachment(entry: TodoEntry, attachmentId: string): void {
  const pending = confirmAttachmentRemoval.value;
  if (pending?.todoId !== entry.id || pending.attachmentId !== attachmentId) {
    confirmAttachmentRemoval.value = { todoId: entry.id, attachmentId };
    return;
  }
  confirmAttachmentRemoval.value = null;
  void updateTodoAttachments(entry, [], [attachmentId]);
}

function focusTodoRow(id: string): void {
  const index = entries.value.findIndex((entry) => entry.id === id);
  if (index < 0) return;
  const row = document.querySelectorAll<HTMLElement>(".td-list > .td-row")[index];
  row?.focus({ preventScroll: true });
  row?.scrollIntoView({ block: "nearest" });
}

function selectTodo(id: string, focus = false): void {
  selectedTodoId.value = id;
  if (focus) void nextTick(() => focusTodoRow(id));
}

function onTodoNavigation(event: KeyboardEvent): void {
  if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
  if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
  const target = event.target;
  if (
    target instanceof HTMLElement &&
    target.closest(
      "textarea, input, select, [contenteditable='true'], .todo-attachments-list, .td-sidebar"
    )
  ) {
    return;
  }
  if (!entries.value.length) return;
  event.preventDefault();
  const id = nextTodoSelection(
    entries.value.map((entry) => entry.id),
    selectedTodoId.value,
    event.key === "ArrowDown" ? 1 : -1
  );
  if (!id) return;
  selectedTodoId.value = id;
  void nextTick(() => focusTodoRow(id));
}

/** ⌘/Ctrl+F jumps to the project search; Esc closes the drawer or the project menu. */
function onWindowKeydown(event: KeyboardEvent): void {
  if (
    primaryModifierPressed(event) &&
    !event.shiftKey &&
    !event.altKey &&
    event.key.toLowerCase() === "f"
  ) {
    event.preventDefault();
    drawerOpen.value = true;
    void nextTick(() => sidebarRef.value?.focusSearch());
    return;
  }
  if (event.key === "Escape") {
    if (projectMenuOpen.value) {
      projectMenuOpen.value = false;
    } else if (drawerOpen.value) {
      drawerOpen.value = false;
    }
  }
}

async function onTodoPaste(event: ClipboardEvent): Promise<void> {
  const files = clipboardImageFiles(event.clipboardData?.items);
  if (!files.length) return;
  // The thread panel and per-project All-todos composers handle their own paste events.
  if (event.target instanceof Element && event.target.closest(".td-detail, .td-all-composer")) return;
  if (event.target === addInputRef.value) {
    event.preventDefault();
    if (adding.value || newAttachmentBusy.value) return;
    if (newFiles.value.length + newPastedImages.value.length + files.length > 20) {
      attachmentError.value = t("todosWin.attachmentLimit", { n: 20 });
      return;
    }
    if (files.some((file) => file.size > 10 * 1024 * 1024)) {
      attachmentError.value = t("todosWin.pastedImageTooLarge");
      return;
    }
    newAttachmentBusy.value = true;
    try {
      const images = await imageAttachmentsFromFiles(files);
      newPastedImages.value.push(
        ...images.map((image) => ({
          key: `pasted-${++pastedImageDraftSequence}`,
          image,
        }))
      );
      attachmentError.value = "";
    } catch (err) {
      attachmentError.value = t("todosWin.operationFailed", { e: String(err) });
    } finally {
      newAttachmentBusy.value = false;
    }
    return;
  }
  const id = selectedTodoId.value;
  if (!id || !selected.value || isAttachmentBusy(id)) return;
  const entry = entries.value.find((item) => item.id === id);
  if (!entry) return;
  event.preventDefault();
  if ((entry.attachments?.length ?? 0) + files.length > 20) {
    attachmentRowErrors.value = {
      ...attachmentRowErrors.value,
      [entry.id]: t("todosWin.attachmentLimit", { n: 20 }),
    };
    return;
  }
  if (files.some((file) => file.size > 10 * 1024 * 1024)) {
    attachmentRowErrors.value = {
      ...attachmentRowErrors.value,
      [entry.id]: t("todosWin.pastedImageTooLarge"),
    };
    return;
  }
  setAttachmentBusy(entry.id, true);
  const current = captureView();
  try {
    const images = await imageAttachmentsFromFiles(files);
    if (!current()) return;
    const stored = await todosAttachPastedImages(selected.value, entry.id, images);
    if (!current()) return;
    applyStoredEntry(stored);
    const nextErrors = { ...attachmentRowErrors.value };
    delete nextErrors[entry.id];
    attachmentRowErrors.value = nextErrors;
  } catch (err) {
    console.warn("todo clipboard image failed", err);
    attachmentRowErrors.value = {
      ...attachmentRowErrors.value,
      [entry.id]: t("todosWin.operationFailed", { e: String(err) }),
    };
  } finally {
    setAttachmentBusy(entry.id, false);
  }
}

async function imageAttachmentsFromFiles(files: File[]): Promise<ImageAttachment[]> {
  const pastedAt = Date.now();
  return Promise.all(
    files.map(async (file, index) => ({
      data: await fileToDataUrl(file),
      mediaType: file.type || "image/png",
      filename: file.name || `pasted-image-${pastedAt}-${index + 1}.png`,
    }))
  );
}

function draftName(path: string): string {
  return path.replace(/\\/g, "/").split("/").pop() || path;
}

function onEditKeydown(e: KeyboardEvent): void {
  if (e.key === "Escape") {
    e.preventDefault();
    cancelEdit();
    return;
  }
  // Same submit shortcut as add / popup.
  if (e.key !== "Enter") return;
  if (e.isComposing || (e as KeyboardEvent & { keyCode?: number }).keyCode === 229) {
    return;
  }
  const mod = primaryModifierPressed(e);
  const anyMod = e.metaKey || e.ctrlKey || e.shiftKey || e.altKey;
  const isPrimarySendMod = mod && !e.shiftKey && !e.altKey;
  const shouldSubmit = submitWithBareEnter.value ? !anyMod : isPrimarySendMod;
  if (!shouldSubmit) return;
  e.preventDefault();
  void commitEdit();
}

// 删除二次确认（第 13 轮定案，防误删）：首次点 ✕ 该行按钮变「确认删除」文字，再点才删；
// 点其它行的 ✕ 把确认焦点挪过去，点删除按钮之外的任意区域取消确认态（删除按钮 @click.stop，
// 其余点击冒泡到根容器复位），切项目/删除后复位。
const confirmDeleteId = ref<string | null>(null);

function onRootClick(): void {
  confirmDeleteId.value = null;
  confirmAttachmentRemoval.value = null;
  projectMenuOpen.value = false;
}

async function removeEntry(id: string): Promise<void> {
  if (!selected.value) return;
  if (confirmDeleteId.value !== id) {
    confirmDeleteId.value = id;
    return;
  }
  confirmDeleteId.value = null;
  if (confirmAttachmentRemoval.value?.todoId === id) {
    confirmAttachmentRemoval.value = null;
  }
  clearPendingComplete(id);
  try {
    await todosRemove(selected.value, id);
    operationError.value = "";
  } catch (err) {
    console.warn("todo remove failed", err);
    operationError.value = t("todosWin.operationFailed", { e: String(err) });
  }
  await reloadAll();
}

/** With sync on, the cloud's side of a clearing is part of the question it asks. */
async function loadCloudHistoryCount(): Promise<void> {
  cloudHistoryCount.value = null;
  if (syncStatus.value?.enabled && selected.value) {
    const current = captureView();
    try {
      const count = await todoSyncHistoryCount(selected.value);
      if (current()) cloudHistoryCount.value = count;
    } catch {
      /* fall back to the local wording */
    }
  }
}

/** Clearing asks first. */
async function askClear(kind: "todos" | "history"): Promise<void> {
  const current = captureView();
  await loadCloudHistoryCount();
  if (current()) confirmKind.value = kind;
}

/** "Remove from iCloud": the whole project goes, everywhere, so the question carries both counts. */
const canRemoveProject = computed(() =>
  loaded.value && !refreshInFlight.value && !historyLoading.value && !!selectedSync.value
);

async function askRemoveProject(): Promise<void> {
  if (!canRemoveProject.value) return;
  projectMenuOpen.value = false;
  const current = captureView();
  await loadCloudHistoryCount();
  if (current() && canRemoveProject.value) confirmKind.value = "removeProject";
}

async function doConfirmedClear(): Promise<void> {
  const kind = confirmKind.value;
  if (!selected.value || !kind || (kind === "removeProject" && !canRemoveProject.value)) return;
  const current = captureView();
  if (kind !== "history") clearAllPendingComplete();
  try {
    if (kind === "todos") {
      await todosClear(selected.value);
    } else if (kind === "history") {
      await todosHistoryClear(selected.value);
    } else {
      await todoSyncRemoveProject(selected.value);
      if (!current()) return;
      selected.value = "";
      await selectKey(ALL_KEY, true);
      return;
    }
    operationError.value = "";
    confirmKind.value = null;
  } catch (err) {
    console.warn("todo clear failed", err);
    operationError.value = t("todosWin.operationFailed", { e: String(err) });
  }
  await reloadAll();
}

// ===== 勾选完成：乐观 UI + 1s 可撤回，超时 take 进 history =====
const COMPLETE_DELAY_MS = 1000;
/** id → timer handle for optimistic complete. */
const pendingCompleteTimers = new Map<string, number>();
/** id → project key for completes started in the "All todos" view (absent = the selected project). */
const pendingCompleteProject = new Map<string, string>();
/** Reactive set of ids currently in the completing (checked / strikethrough) state. */
const completingIds = ref<Set<string>>(new Set());

function isCompleting(id: string): boolean {
  return completingIds.value.has(id);
}

function clearPendingComplete(id: string): void {
  pendingCompleteProject.delete(id);
  const timer = pendingCompleteTimers.get(id);
  if (timer !== undefined) {
    window.clearTimeout(timer);
    pendingCompleteTimers.delete(id);
  }
  if (completingIds.value.has(id)) {
    const next = new Set(completingIds.value);
    next.delete(id);
    completingIds.value = next;
  }
}

function clearAllPendingComplete(): void {
  for (const timer of pendingCompleteTimers.values()) {
    window.clearTimeout(timer);
  }
  pendingCompleteTimers.clear();
  pendingCompleteProject.clear();
  completingIds.value = new Set();
}

function onPendingCheck(id: string, project: string = selected.value): void {
  if (!project) return;
  if (isCompleting(id)) {
    // Uncheck within the grace window → cancel.
    clearPendingComplete(id);
    return;
  }
  const next = new Set(completingIds.value);
  next.add(id);
  completingIds.value = next;
  pendingCompleteProject.set(id, project);
  const timer = window.setTimeout(() => {
    pendingCompleteTimers.delete(id);
    void commitComplete(id);
  }, COMPLETE_DELAY_MS);
  pendingCompleteTimers.set(id, timer);
}

async function commitComplete(id: string): Promise<void> {
  const project = pendingCompleteProject.get(id) ?? selected.value;
  pendingCompleteProject.delete(id);
  if (!project) {
    clearPendingComplete(id);
    return;
  }
  try {
    await todosComplete(project, id);
  } catch (err) {
    console.warn("todo complete failed", err);
    clearPendingComplete(id);
  }
  await reloadAll();
  clearPendingComplete(id);
}

// ===== 时间：相对显示 + 自定义即时绝对时间 tooltip =====
function absoluteTime(ms: number): string {
  return absoluteTimeLabel(ms);
}

function relativeTime(ms: number): string {
  return relativeTimeLabel(ms, t, locale.value, nowMs.value);
}

// ===== 执行历史（执行出队 + GUI 勾选完成；可一键恢复回队列末尾）=====
const histOpen = ref(false);
const historyEntries = shallowRef<TodoDoneEntry[] | null>(null);
const historyCache = new Map<string, TodoDoneEntry[]>();
const historyCount = computed(() => historyEntries.value?.length ?? selectedProject.value?.history);
const showHistory = computed(() =>
  !!historyCount.value || (loaded.value && (historyCount.value === undefined || entries.value.length > 0))
);
const historyLoading = ref(false);
const historyError = ref("");
let historyGeneration = 0;

function invalidateHistory(): void {
  ++historyGeneration;
  historyCache.clear();
  historyLoading.value = false;
  // Keep the rendered rows until a fresh response replaces them.
  if (!histOpen.value) historyEntries.value = null;
}

function commitHistory(key: string, list: TodoDoneEntry[]): void {
  historyError.value = "";
  historyEntries.value = reconcile(historyEntries.value ?? [], list);
  historyCache.set(key, historyEntries.value);
  if (selectedProject.value && selectedProject.value.history !== list.length) {
    projects.value = projects.value.map(p => p.key === key ? { ...p, history: list.length } : p);
  }
}

async function reloadHistory(): Promise<void> {
  // An expanded refresh owns both lists, including a collapse and re-open mid-read.
  const current = captureView();
  if (refreshInFlight.value) {
    await refreshInFlight.value;
    if (!current()) return;
  }
  const key = selected.value;
  if (!histOpen.value || showAll.value || historyLoading.value) return;
  const cached = historyCache.get(key);
  if (cached) {
    historyEntries.value = cached;
    return;
  }
  const generation = ++historyGeneration;
  historyLoading.value = true;
  historyError.value = "";
  try {
    const list = await todosHistory(key);
    if (generation !== historyGeneration || selected.value !== key || showAll.value) return;
    commitHistory(key, list);
  } catch (err) {
    if (generation === historyGeneration) historyError.value = t("todosWin.operationFailed", { e: String(err) });
  } finally {
    if (generation === historyGeneration) historyLoading.value = false;
  }
}

function toggleHistory(): void {
  histOpen.value = !histOpen.value;
  if (histOpen.value) void reloadHistory();
}

async function restoreEntry(id: string): Promise<void> {
  if (!selected.value) return;
  try {
    await todosRestore(selected.value, id);
  } catch (err) {
    console.warn("todo restore failed", err);
  }
  await reloadAll();
}

/** id of the row whose copy button just succeeded (brief visual feedback). */
const copiedId = ref<string | null>(null);
let copiedTimer: number | undefined;

async function copyTodoText(id: string, text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
    copiedId.value = id;
    if (copiedTimer !== undefined) window.clearTimeout(copiedTimer);
    copiedTimer = window.setTimeout(() => {
      if (copiedId.value === id) copiedId.value = null;
      copiedTimer = undefined;
    }, 1200);
  } catch (err) {
    console.warn("todo copy failed", err);
  }
}

// ===== Pointer 排序（不使用 HTML5 DnD，避免与 Tauri 原生文件拖入互斥）=====
// 手柄按下后经过其它行时本地 splice 实时预览；松手一次性持久化。
const dragIndex = ref<number | null>(null);
// Serialize reorder IPC calls per project so rapid consecutive drags persist in exact UI order.
const reorderChains = new Map<string, Promise<void>>();

function onSortPointerDown(i: number, event: PointerEvent): void {
  if (event.button !== 0) return;
  event.preventDefault();
  dragIndex.value = i;
  confirmDeleteId.value = null;
}

function onSortPointerEnter(i: number): void {
  const from = dragIndex.value;
  if (from === null || from === i) return;
  const reordered = entries.value.slice();
  const [moved] = reordered.splice(from, 1);
  reordered.splice(i, 0, moved);
  entries.value = reordered;
  dragIndex.value = i;
}

async function onSortPointerEnd(): Promise<void> {
  if (dragIndex.value === null) return;
  dragIndex.value = null;
  const project = selected.value;
  if (!project) return;
  const orderedIds = entries.value.map((e) => e.id);
  const previous = reorderChains.get(project) ?? Promise.resolve();
  const next = previous
    .catch(() => {})
    .then(async () => {
      try {
        await todosReorder(project, orderedIds);
        historyCache.delete(project);
      } catch (err) {
        console.warn("todo reorder failed", err);
        await reloadAll();
      }
    });
  reorderChains.set(project, next);
  await next;
  if (reorderChains.get(project) === next) {
    reorderChains.delete(project);
  }
}

let disposed = false;
const unlisteners: UnlistenFn[] = [];

async function registerListener(register: () => Promise<UnlistenFn>): Promise<void> {
  try {
    const stop = await register();
    if (disposed) stop();
    else unlisteners.push(stop);
  } catch (err) {
    console.warn("todos listener registration failed", err);
  }
}

// An empty local project list is provisional until live projects have been merged.
const snapshotReady = computed(() => loaded.value && (
  !showAll.value || projects.value.length > 0 || allGroups.value.length > 0 ||
  enrichment.value === "ready" || enrichment.value === "failed"
));

let dataMarked = false;
const stopFirstPaint = watch(snapshotReady, (ready, _, onCleanup) => {
  if (!ready) return;
  if (!dataMarked) {
    perfMark("todos.fe.dataReady");
    dataMarked = true;
  }
  // The post-render watcher sees the accepted DOM. Cancel if another selection replaces it.
  let frame = requestAnimationFrame(() => {
    frame = requestAnimationFrame(() => {
      perfMark("todos.fe.firstPaint");
      startSyncStatus();
      stopFirstPaint();
    });
  });
  onCleanup(() => cancelAnimationFrame(frame));
}, { flush: "post" });

const fileDropTarget = ref<string | null>(null);
const todoPreviewContext = ref<{
  todoId: string;
  attachmentIds: string[];
} | null>(null);
const todoPreviewSelection = ref<{
  todoId: string;
  attachmentId: string;
} | null>(null);

function startTodoPreview(todoId: string, attachmentIds: string[]): void {
  todoPreviewContext.value = { todoId, attachmentIds };
  todoPreviewSelection.value = null;
}

function previewSelectedAttachmentId(todoId: string): string | null {
  return todoPreviewSelection.value?.todoId === todoId
    ? todoPreviewSelection.value.attachmentId
    : null;
}

function fileDropTargetAt(x: number, y: number): string | null {
  return (
    elementAtDropPoint(x, y)
      ?.closest<HTMLElement>("[data-todo-file-drop]")
      ?.dataset.todoFileDrop ?? null
  );
}

onMounted(async () => {
  window.addEventListener("pointerup", onSortPointerEnd);
  window.addEventListener("pointercancel", onSortPointerEnd);
  window.addEventListener("blur", onSortPointerEnd);
  window.addEventListener("keydown", onTodoNavigation);
  window.addEventListener("keydown", onWindowKeydown);
  window.addEventListener("paste", onTodoPaste);
  document.addEventListener("mouseleave", onSortPointerEnd);
  nowTimer = window.setInterval(() => {
    nowMs.value = Date.now();
  }, 30_000);
  try {
    const init = await todosInit();
    // Perf harness only: report the buffered `fe.bootstrap` / `fe.mounted` marks and the ones below.
    if (init.perf) perfEnable();
    perfMark("todos.fe.init");
    applyTheme(init.theme);
    applyLanguage(init.lang);
    applyPopupSubmitKey(init.popupSubmitKey);
    newTaskSupported.value = init.newTaskSupported === true;
    home.value = init.home ?? "";
    threadTextMax.value = init.threadTextMax ?? threadTextMax.value;
  } catch {
    /* 读取失败：保持兜底外观 */
  }
  if (disposed) return;
  const params = new URLSearchParams(window.location.search);
  const preselect = params.get("project");
  if (preselect) {
    selected.value = preselect;
    showAll.value = false;
  } else {
    // Neutral fresh open always starts on the "All todos" overview.
    showAll.value = true;
  }
  // Subscribe before reading the first snapshot, without serializing independent registrations.
  await Promise.all([
    () => listen<{
      theme?: ThemeMode;
      language?: string;
      popupSubmitKey?: PopupSubmitKey;
    }>("settings-updated", (e) => {
      if (typeof e.payload.theme === "string") applyTheme(e.payload.theme);
      if (typeof e.payload.language === "string") applyLanguage(e.payload.language);
      applyPopupSubmitKey(e.payload.popupSubmitKey);
    }),
    () => listen("todos-updated", () => {
      void reloadAll();
    }),
    () => listen<string | { project: string; todo: string }>(
      "todos-goto-project",
      async ({ payload }) => {
        const { project, todo } = typeof payload === "string" ? { project: payload } : payload;
        if (!project) return;
        const loading = selectKey(project, true);
        const current = captureView();
        await loading;
        if (current() && loaded.value) focusPreselection(todo);
      },
    ),
    () => listen<number>("preview-index", (event) => {
      const context = todoPreviewContext.value;
      if (!context) return;
      const attachmentId = context.attachmentIds[event.payload];
      if (!attachmentId) return;
      todoPreviewSelection.value = { todoId: context.todoId, attachmentId };
    }),
    () => listen("preview-closed", () => {
      todoPreviewContext.value = null;
      todoPreviewSelection.value = null;
    }),
    () => {
      let threadOver: Element | null = null;
      const setThreadOver = (next: Element | null) => {
        if (threadOver === next) return;
        if (threadOver) dispatchNestedFileDrop(threadOver, { type: "leave" });
        threadOver = next;
        if (threadOver) dispatchNestedFileDrop(threadOver, { type: "over" });
      };
      return getCurrentWebview().onDragDropEvent((event) => {
        if (event.payload.type === "leave") {
          setThreadOver(null);
          fileDropTarget.value = null;
          return;
        }
        const pos = event.payload.position;
        const threadTarget = elementMatchingDropSelector(pos.x, pos.y, "[data-todo-thread-drop]");
        if (threadTarget) {
          fileDropTarget.value = null;
          if (event.payload.type === "enter" || event.payload.type === "over") {
            setThreadOver(threadTarget);
            return;
          }
          setThreadOver(null);
          dispatchNestedFileDrop(threadTarget, { type: "drop", paths: event.payload.paths });
          return;
        }
        setThreadOver(null);
        const targetAtPoint = fileDropTargetAt(pos.x, pos.y);
        if (event.payload.type === "enter" || event.payload.type === "over") {
          fileDropTarget.value = targetAtPoint;
          return;
        }
        const target = fileDropTarget.value ?? targetAtPoint;
        fileDropTarget.value = null;
        if (target === "new") {
          appendNewPaths(event.payload.paths);
          return;
        }
        if (target?.startsWith("all-new:")) {
          const key = target.slice("all-new:".length);
          allCardRef(key)?.appendPaths(event.payload.paths);
          return;
        }
        const entry = entries.value.find((item) => item.id === target);
        if (entry) {
          void updateTodoAttachments(entry, event.payload.paths);
        }
      });
    },
  ].map(registerListener));
  if (disposed) return;
  const initialView = captureView();
  await reloadAll();
  if (preselect && initialView() && loaded.value) focusPreselection(params.get("todo"));
});

onBeforeUnmount(() => {
  if (copiedTimer !== undefined) window.clearTimeout(copiedTimer);
  if (justAddedTimer !== undefined) window.clearTimeout(justAddedTimer);
  if (nowTimer !== undefined) window.clearInterval(nowTimer);
  clearAllPendingComplete();
  window.removeEventListener("pointerup", onSortPointerEnd);
  window.removeEventListener("pointercancel", onSortPointerEnd);
  window.removeEventListener("blur", onSortPointerEnd);
  window.removeEventListener("keydown", onTodoNavigation);
  window.removeEventListener("keydown", onWindowKeydown);
  window.removeEventListener("paste", onTodoPaste);
  document.removeEventListener("mouseleave", onSortPointerEnd);
  disposed = true;
  ++enrichmentGeneration;
  ++viewGeneration;
  ++listGeneration;
  ++historyGeneration;
  for (const stop of unlisteners) stop();
});
</script>

<template>
  <div class="todos-win" :class="{ 'drawer-open': drawerOpen }" @click="onRootClick">
    <TodosSidebar
      ref="sidebarRef"
      class="td-side"
      :model="sidebarModel"
      :selected-key="sidebarSelectedKey"
      v-model:query="sidebarQuery"
      @select="selectKey"
      @toggle-empty="emptyOpen = !emptyOpen"
    >
      <template v-if="syncLine" #footer>
        <SyncFooter :line="syncLine" @action="onSyncAction" />
      </template>
    </TodosSidebar>
    <div v-if="drawerOpen" class="td-scrim" aria-hidden="true" @click.stop="drawerOpen = false" />

    <section class="td-pane">
    <header class="td-header" data-tauri-drag-region>
      <button
        type="button"
        class="td-icon-btn td-side-toggle"
        :title="drawerOpen ? t('todosWin.hideSidebar') : t('todosWin.showSidebar')"
        :aria-label="drawerOpen ? t('todosWin.hideSidebar') : t('todosWin.showSidebar')"
        :aria-expanded="drawerOpen"
        @click.stop="drawerOpen = !drawerOpen"
      >
        <svg viewBox="0 0 16 16" aria-hidden="true">
          <rect x="2" y="3" width="12" height="10" rx="2" fill="none" stroke="currentColor" stroke-width="1.3" />
          <path d="M6 3v10" fill="none" stroke="currentColor" stroke-width="1.3" />
        </svg>
      </button>
      <div class="td-heading" data-tauri-drag-region>
        <template v-if="showAll">
          <h1 class="td-project" data-tauri-drag-region>{{ t("todosWin.allTodos") }}</h1>
          <p v-if="snapshotReady" class="td-path" data-tauri-drag-region>
            {{
              allModel.localOnlyCount
                ? t("todosWin.allSummaryLocalOnly", {
                    projects: allModel.projectCount,
                    items: allModel.total,
                    n: allModel.localOnlyCount,
                  })
                : t("todosWin.allSummary", {
                    projects: allModel.projectCount,
                    items: allModel.total,
                  })
            }}
          </p>
        </template>
        <template v-else-if="selected">
          <h1 class="td-project" data-tauri-drag-region>
            {{ selectedLabel.name }}<span v-if="selectedLabel.hint" class="td-hint"> · {{ selectedLabel.hint }}</span>
          </h1>
          <div class="td-path-row" data-tauri-drag-region>
            <p
              class="td-path"
              data-tauri-drag-region
              :title="selectedSync ? selectedSync.identity : displayProjectPath(selected)"
            >
              {{ selectedSync ? selectedSync.identity : selectedLabel.path }}
            </p>
            <template v-if="selectedSync">
              <span v-if="selectedCloudOnly" class="td-tag td-tag-cloud">
                <svg viewBox="0 0 16 16" aria-hidden="true"><path :d="CLOUD_PATH" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" stroke-dasharray="2 1.6" /></svg>
                {{ t("todosWin.cloudOnlyTag") }}
              </span>
              <span v-else-if="selectedSync.keys.length" class="td-tag" :title="dirsTitle">
                <svg viewBox="0 0 16 16" aria-hidden="true"><path :d="LAPTOP_PATH" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" /></svg>
                {{ t("todosWin.dirsTag", { n: selectedSync.keys.length }, selectedSync.keys.length) }}
              </span>
              <span v-if="selectedSync.macs.length" class="td-tag td-tag-sync" :title="macsTitle">
                <svg viewBox="0 0 16 16" aria-hidden="true"><path :d="CLOUD_PATH" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" /></svg>
                {{ t("todosWin.macsTag", { n: selectedSync.macs.length }, selectedSync.macs.length) }}
              </span>
            </template>
          </div>
        </template>
        <h1 v-else class="td-project" data-tauri-drag-region>{{ t("todosWin.title") }}</h1>
      </div>
      <button
        v-if="!showAll && waitingEntries.length"
        type="button"
        class="td-waiting-jump"
        :title="t('todosWin.thread.jumpTitle')"
        @click.stop="openNextWaiting"
      >
        {{ t("todosWin.thread.waitingCount", { n: waitingEntries.length }, waitingEntries.length) }}
      </button>
      <div v-if="!showAll && selected" class="td-menu-wrap">
        <button
          type="button"
          class="td-icon-btn"
          :title="t('todosWin.projectActions')"
          :aria-label="t('todosWin.projectActions')"
          aria-haspopup="menu"
          :aria-expanded="projectMenuOpen"
          @click.stop="projectMenuOpen = !projectMenuOpen"
        >
          <svg viewBox="0 0 16 16" aria-hidden="true">
            <circle cx="3.5" cy="8" r="1.2" fill="currentColor" />
            <circle cx="8" cy="8" r="1.2" fill="currentColor" />
            <circle cx="12.5" cy="8" r="1.2" fill="currentColor" />
          </svg>
        </button>
        <div v-if="projectMenuOpen" class="td-menu" role="menu" @click.stop>
          <button
            v-if="selectedSync"
            type="button"
            class="td-menu-item"
            role="menuitem"
            @click="copyRepoAddress"
          >
            {{ t("todosWin.menu.copyRepo") }}
          </button>
          <button
            v-if="!selectedCloudOnly"
            type="button"
            class="td-menu-item"
            role="menuitem"
            @click="copyProjectPath"
          >
            {{ t("todosWin.menu.copyPath") }}
          </button>
          <button
            type="button"
            class="td-menu-item"
            role="menuitem"
            :disabled="selectedCloudOnly"
            @click="revealProject"
          >
            {{ t(`todosWin.menu.reveal.${desktopPlatform}`)
            }}<template v-if="selectedCloudOnly">{{ t("todosWin.menu.noLocalRepo") }}</template>
          </button>
          <template v-if="selectedSync">
            <div class="td-menu-sep" role="separator" />
            <button
              type="button"
              class="td-menu-item td-menu-danger"
              role="menuitem"
              :disabled="!canRemoveProject"
              @click="askRemoveProject"
            >
              {{ t("todosWin.menu.removeFromCloud") }}
            </button>
          </template>
        </div>
      </div>
    </header>

    <div class="td-body">
      <p v-if="!loaded && loadError" class="td-attachment-error" role="alert">{{ loadError }}</p>
      <div v-else-if="!snapshotReady && (showAll || !projects.length)" class="td-loading" role="status">
        <span class="spinner" :aria-label="t('common.loading')" />
      </div>

      <div v-else-if="showAll && !projects.length && !allGroups.length" class="empty">
        <p class="empty-title">{{ t("todosWin.noProjects") }}</p>
        <p class="empty-hint">{{ t("todosWin.noProjectsHint") }}</p>
      </div>

      <template v-else-if="showAll">
        <div v-if="!allModel.total && !allModel.emptyGroups.length" class="empty">
          <p class="empty-title">{{ t("todosWin.allEmpty") }}</p>
          <p class="empty-hint">{{ t("todosWin.emptyHint") }}</p>
        </div>
        <div v-else class="td-all">
          <div v-if="!allModel.total" class="empty compact td-all-empty-banner">
            <p class="empty-title">{{ t("todosWin.allEmpty") }}</p>
            <p class="empty-hint">{{ t("todosWin.emptyHint") }}</p>
          </div>
          <AllProjectCard
            v-for="g in allView.groups"
            :key="g.key"
            :ref="(el) => setAllCardRef('active', g.key, el)"
            :group="g"
            :submit-with-bare-enter="submitWithBareEnter"
            :submit-key-label="submitKeyLabel"
            :is-completing="isCompleting"
            :live-claim="liveClaim"
            :relative-time="relativeTime"
            :file-drop-active="fileDropTarget === `all-new:${g.key}`"
            :drafts="allDrafts"
            :just-added-id="justAdded?.projectKey === g.key ? justAdded.todoId : null"
            @open-project="openProject"
            @complete-check="onPendingCheck"
            @open-thread="openThreadIn"
            @submit="submitAllDraft"
          />
          <button
            v-if="allView.hidden"
            type="button"
            class="td-all-more"
            @click.stop="allRowLimit += ALL_ROW_LIMIT"
          >
            {{ t("todosWin.showMore", { n: allView.hidden }) }}
          </button>
          <template v-if="allModel.emptyGroups.length">
            <div v-if="allModel.total" class="td-all-empty-sec">
              <button
                type="button"
                class="td-all-empty-toggle"
                :aria-expanded="allEmptyOpen"
                @click.stop="allEmptyOpen = !allEmptyOpen"
              >
                <span class="td-all-empty-caret" :class="{ open: allEmptyOpen }" aria-hidden="true">▸</span>
                <span>{{ t("todosWin.sectionEmpty", { n: allModel.emptyGroups.length }) }}</span>
              </button>
              <div v-if="allEmptyOpen" class="td-all-empty-list">
                <AllProjectCard
                  v-for="g in allModel.emptyGroups"
                  :key="g.key"
                  :ref="(el) => setAllCardRef('empty', g.key, el)"
                  :group="g"
                  :submit-with-bare-enter="submitWithBareEnter"
                  :submit-key-label="submitKeyLabel"
                  :is-completing="isCompleting"
                  :live-claim="liveClaim"
                  :relative-time="relativeTime"
                  :file-drop-active="fileDropTarget === `all-new:${g.key}`"
                  :drafts="allDrafts"
                  :just-added-id="justAdded?.projectKey === g.key ? justAdded.todoId : null"
                  @open-project="openProject"
                  @complete-check="onPendingCheck"
                  @open-thread="openThreadIn"
                  @submit="submitAllDraft"
                />
              </div>
            </div>
            <template v-else>
              <AllProjectCard
                v-for="g in allModel.emptyGroups"
                :key="g.key"
                :ref="(el) => setAllCardRef('empty', g.key, el)"
                :group="g"
                :submit-with-bare-enter="submitWithBareEnter"
                :submit-key-label="submitKeyLabel"
                :is-completing="isCompleting"
                :live-claim="liveClaim"
                :relative-time="relativeTime"
                :file-drop-active="fileDropTarget === `all-new:${g.key}`"
                :drafts="allDrafts"
                :just-added-id="justAdded?.projectKey === g.key ? justAdded.todoId : null"
                @open-project="openProject"
                @complete-check="onPendingCheck"
                @open-thread="openThreadIn"
                @submit="submitAllDraft"
              />
            </template>
          </template>
        </div>
      </template>

      <template v-else>
      <p v-if="selectedCloudOnly" class="td-note" role="note">
        <svg viewBox="0 0 16 16" aria-hidden="true">
          <circle cx="8" cy="8" r="6.2" fill="none" stroke="currentColor" stroke-width="1.3" />
          <path d="M8 7.2v3.6M8 5.1v.1" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" />
        </svg>
        <span>{{ t("todosWin.cloudOnlyNote", { name: selectedLabel.name }) }}</span>
      </p>
      <div v-if="!loaded" class="td-loading" :class="{ compact: showHistory }" role="status">
        <span class="spinner" :aria-label="t('common.loading')" />
      </div>
      <div v-else-if="!entries.length" class="empty" :class="{ compact: showHistory }">
        <p class="empty-title">{{ t("todosWin.empty") }}</p>
        <p class="empty-hint">{{ t("todosWin.emptyHint") }}</p>
      </div>

      <ul v-else class="td-list">
        <TodoListRow
          v-for="(e, i) in entries"
          :key="e.id"
          :entry="e"
          :relative-time="relativeTime"
          :project="selected"
          :index="i"
          :sortable="entries.length > 1"
          :dragging="dragIndex === i"
          :completing="isCompleting(e.id)"
          :selected="selectedTodoId === e.id"
          :drop-target="fileDropTarget === e.id"
          :attachment-busy="isAttachmentBusy(e.id)"
          :attachment-error="attachmentRowErrors[e.id]"
          :confirm-remove-id="confirmedAttachmentId(e.id)"
          :preview-selected-id="previewSelectedAttachmentId(e.id)"
          :attachment-hint="attachmentHint(e)"
          :confirm-delete="confirmDeleteId === e.id"
          :edit-text="editingId === e.id ? editText : undefined"
          :edit-saving="editingId === e.id && editSaving"
          :set-edit-input-ref="setEditInputRef"
          :claim="liveClaim(e)"
          :origin="createdOn(e.id)"
          :copied="copiedId === e.id"
          :thread-open="threadTodoId === e.id"
          :can-create-task="newTaskSupported && !selectedCloudOnly"
          :agent-label="agentLabel"
          @select="selectTodo"
          @sort-start="onSortPointerDown"
          @sort-enter="onSortPointerEnter"
          @check="onPendingCheck"
          @remove="removeEntry"
          @copy="copyTodoText"
          @edit="beginEdit"
          @update:edit-text="onEditInput"
          @edit-keydown="onEditKeydown"
          @save="commitEdit"
          @cancel="cancelEdit"
          @attach="chooseTodoFiles"
          @remove-attachment="removeTodoAttachment"
          @cancel-remove="confirmAttachmentRemoval = null"
          @preview="startTodoPreview"
          @release="releaseClaim"
          @toggle-reminder="toggleReminderOnly"
          @open-thread="openThread"
          @toggle-thread="toggleThread"
          @create-task="createTaskFrom"
        />
      </ul>

      <!-- 清空（第 18 轮定案：列表区末尾、历史区上方，紧邻其作用对象、远离新增行；
           点击弹模态确认，需要移动光标二次确认）。 -->
      <div v-if="entries.length" class="td-clear-row">
        <button type="button" class="td-clear" @click="askClear('todos')">
          {{ t("todosWin.clear") }}
        </button>
      </div>

      <!-- 执行历史折叠区：执行出队 + GUI 勾选完成；可一键恢复回队列末尾。 -->
      <section v-if="showHistory" class="td-hist">
        <div class="td-hist-head">
          <button type="button" class="td-hist-toggle" :aria-expanded="histOpen" @click="toggleHistory">
            <span class="td-hist-caret" :class="{ open: histOpen }">▸</span>
            <span>{{ t("todosWin.historyTitle") }}</span>
            <span v-if="historyCount || (histOpen && historyEntries)" class="td-hist-count">
              {{ historyCount }}
            </span>
          </button>
          <div class="td-hist-side">
            <span v-if="selectedSync" class="td-hist-shared">
              <svg viewBox="0 0 16 16" aria-hidden="true"><path :d="CLOUD_PATH" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" /></svg>
              {{ t("todosWin.historyShared") }}
            </span>
            <button
              v-if="histOpen && historyCount"
              type="button"
              class="td-clear"
              @click="askClear('history')"
            >
              {{ t("todosWin.clearHist") }}
            </button>
          </div>
        </div>
        <p v-if="histOpen && historyError" class="td-attachment-error" role="alert">{{ historyError }}</p>
        <ul v-if="histOpen" class="td-list td-hist-list">
          <li v-if="!historyEntries && !historyError" class="td-hist-loading" role="status">
            <span class="spinner" /> {{ t("common.loading") }}
          </li>
          <TodoListRow
            v-for="h in historyEntries"
            v-memo="[h, selected, copiedId === h.id, previewSelectedAttachmentId(h.id), doneOn(h.id)]"
            :key="h.id"
            :entry="h"
            :relative-time="relativeTime"
            :project="selected"
            :preview-selected-id="previewSelectedAttachmentId(h.id)"
            :origin="doneOn(h.id)"
            :copied="copiedId === h.id"
            :agent-label="agentLabel"
            @restore="restoreEntry"
            @copy="copyTodoText"
            @preview="startTodoPreview"
          />
        </ul>
      </section>
      </template>
    </div>

    <footer
      v-if="selected && !showAll && (projects.length || loaded)"
      class="td-footer"
      @pointerdown="selectedTodoId = null"
    >
      <div
        class="td-add"
        :class="{ 'file-drop-target': fileDropTarget === 'new' }"
        data-todo-file-drop="new"
      >
        <textarea
          ref="addInputRef"
          v-model="newText"
          class="td-input"
          rows="2"
          :placeholder="t('todosWin.addPlaceholder')"
          @focus="selectedTodoId = null"
          @keydown="onNewKeydown"
          @input="onNewInput"
        />
        <div
          v-if="newComposerImages.length || newComposerFiles.length"
          class="td-composer-attachments"
        >
          <ComposerAttachments
            :images="newComposerImages"
            :files="newComposerFiles"
            @remove-image="removeNewComposerImage"
            @remove-file="removeNewComposerFile"
            @image-error="onNewComposerImageError"
          />
        </div>
        <p v-if="attachmentError" class="td-attachment-error">{{ attachmentError }}</p>
        <p v-if="operationError" class="td-attachment-error" role="alert">
          {{ operationError }}
        </p>
        <div class="td-add-actions">
          <button
            type="button"
            class="td-btn td-attach-picker"
            :title="t('todosWin.addAttachment')"
            @click="chooseNewFiles"
          >
            <svg
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="1.7"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <path d="M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48" />
            </svg>
            <span>{{ t("todosWin.attachment") }}</span>
          </button>
          <button
            type="button"
            class="td-btn td-btn-add"
            :disabled="!newText.trim() || adding || newAttachmentBusy"
            @click="addEntry"
          >
            {{ t("todosWin.add") }}
            <kbd class="sc">{{ submitKeyLabel }}</kbd>
          </button>
        </div>
        <div
          v-if="fileDropTarget === 'new'"
          class="td-add-drop-overlay"
          aria-hidden="true"
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor">
            <path d="M12 16V5M8 9l4-4 4 4" />
            <path d="M5 14v4a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-4" />
          </svg>
          <span>{{ t("todosWin.dropOnNew") }}</span>
        </div>
      </div>
    </footer>
    </section>

    <TodoThreadPanel
      v-if="threadEntry && !showAll"
      :key="`${selected}/${threadEntry.id}`"
      :project="selected"
      :entry="threadEntry"
      :text-max="threadTextMax"
      :submit-with-bare-enter="submitWithBareEnter"
      :submit-key-label="submitKeyLabel"
      :claim-label="threadClaimLabel"
      :agent-label="agentLabel"
      :relative-time="relativeTime"
      :absolute-time="absoluteTime"
      @close="closeThread"
      @changed="reloadAll"
    />

    <!-- 清空确认（模态 alert）：清空不可恢复，强制光标移动后再确认。 -->
    <div
      v-if="confirmKind"
      class="td-overlay"
      @click.self="confirmKind = null; operationError = ''"
    >
      <div class="td-dialog" role="alertdialog">
        <h3>
          {{
            confirmKind === "removeProject"
              ? t("todosWin.removeProjectTitle", { name: selectedLabel.name })
              : confirmKind === "todos"
                ? t("todosWin.clearTitle")
                : t("todosWin.clearHistTitle")
          }}
        </h3>
        <p>
          {{
            confirmKind === "removeProject"
              ? t("todosWin.removeProjectDesc", {
                  todos: entries.length,
                  history: cloudHistoryCount ?? historyCount,
                })
              : confirmKind === "todos"
                ? t("todosWin.clearDesc", { n: entries.length })
                : cloudHistoryCount !== null
                  ? t("todosWin.clearHistDescCloud", { n: cloudHistoryCount })
                  : t("todosWin.clearHistDesc", { n: historyCount })
          }}
        </p>
        <p v-if="confirmKind === 'todos' && cloudHistoryCount !== null">
          {{ t("todosWin.clearDescSynced") }}
        </p>
        <p v-if="operationError" class="td-attachment-error" role="alert">
          {{ operationError }}
        </p>
        <div class="td-dialog-actions">
          <button
            type="button"
            class="td-btn"
            @click="confirmKind = null; operationError = ''"
          >
            {{ t("todosWin.confirmCancel") }}
          </button>
          <button type="button" class="td-btn td-btn-danger" :disabled="confirmKind === 'removeProject' && !canRemoveProject" @click="doConfirmedClear">
            {{ confirmKind === "removeProject" ? t("todosWin.removeProjectOk") : t("todosWin.clearOk") }}
          </button>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.todos-win {
  position: relative;
  display: flex;
  flex-direction: row;
  height: 100%;
  color: var(--text-primary);
}
.td-pane {
  flex: 1 1 auto;
  min-width: 0;
  display: flex;
  flex-direction: column;
}
.td-header {
  flex: 0 0 auto;
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 12px 16px 10px;
  border-bottom: var(--hairline) solid var(--border);
}
.macos .td-header {
  padding-top: 30px;
}
.td-heading {
  flex: 1 1 auto;
  min-width: 0;
}
.td-project {
  margin: 0;
  font-size: 19px;
  font-weight: 700;
  line-height: 1.25;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.td-hint {
  font-weight: 500;
  color: var(--text-tertiary);
}
.td-path {
  margin: 2px 0 0;
  font-family: var(--font-mono);
  font-size: 11.5px;
  color: var(--text-secondary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
/* Repository address and the tags after it; the tags never shrink, the address gives way. */
.td-path-row {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-top: 2px;
  min-width: 0;
}
.td-path-row .td-path {
  margin: 0;
  min-width: 0;
  flex: 0 1 auto;
}
.td-tag {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 1px 7px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--text-primary) 8%, transparent);
  color: var(--text-secondary);
  font-size: 11px;
  line-height: 1.5;
  white-space: nowrap;
}
.td-tag svg {
  width: 11px;
  height: 11px;
}
.td-tag-sync {
  background: color-mix(in srgb, var(--accent) 14%, transparent);
  color: var(--accent);
}
.td-tag-cloud {
  background: color-mix(in srgb, #d98a1a 16%, transparent);
  color: #b36b00;
}
.td-icon-btn {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 26px;
  height: 26px;
  padding: 0;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
}
.td-icon-btn:hover {
  background: color-mix(in srgb, var(--text-primary) 8%, transparent);
  color: var(--text-primary);
}
.td-icon-btn:focus-visible {
  outline: none;
  box-shadow: var(--focus-ring);
}
.td-icon-btn svg {
  width: 16px;
  height: 16px;
}
.td-menu-wrap {
  position: relative;
  flex: 0 0 auto;
}
.td-menu {
  position: absolute;
  top: calc(100% + 4px);
  right: 0;
  z-index: 20;
  min-width: 168px;
  width: max-content;
  max-width: 320px;
  padding: 4px;
  border: var(--hairline) solid var(--border);
  border-radius: 8px;
  background: var(--surface-overlay, var(--bg));
  box-shadow: 0 6px 22px rgba(0, 0, 0, 0.18);
}
.td-menu-item {
  display: block;
  width: 100%;
  padding: 6px 10px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-primary);
  font: inherit;
  font-size: 12.5px;
  text-align: left;
  cursor: pointer;
}
.td-menu-item:hover,
.td-menu-item:focus-visible {
  outline: none;
  background: color-mix(in srgb, var(--accent) 14%, transparent);
}
.td-menu-item:disabled {
  color: var(--text-tertiary);
  cursor: default;
  background: transparent;
}
.td-menu-sep {
  height: var(--hairline);
  margin: 4px 6px;
  background: var(--border);
}
.td-menu-danger {
  color: var(--danger, #d92d20);
}
/* Cloud-only projects: say once why there is no folder. */
.td-note {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  margin: 2px 0 10px;
  padding: 8px 10px;
  border-radius: 8px;
  background: color-mix(in srgb, var(--accent) 10%, transparent);
  color: var(--text-secondary);
  font-size: 12px;
  line-height: 1.45;
}
.td-note svg {
  flex: 0 0 auto;
  width: 14px;
  height: 14px;
  margin-top: 1px;
  color: var(--accent);
}
/* Sidebar drawer for narrow windows (spec todo-sync §9.2): same component, overlay presentation. */
.td-side-toggle {
  display: none;
}
.td-scrim {
  display: none;
}
@media (max-width: 639px) {
  .td-side-toggle {
    display: inline-flex;
  }
  .todos-win .td-side {
    position: absolute;
    top: 0;
    bottom: 0;
    left: 0;
    z-index: 30;
    background: var(--surface-overlay, var(--bg));
    transform: translateX(-100%);
    transition: transform 0.16s ease;
  }
  .todos-win.drawer-open .td-side {
    transform: translateX(0);
    box-shadow: 8px 0 24px rgba(0, 0, 0, 0.2);
  }
  .td-scrim {
    display: block;
    position: absolute;
    inset: 0;
    z-index: 25;
    background: rgba(0, 0, 0, 0.18);
  }
}
.td-body {
  flex: 1 1 auto;
  min-height: 0;
  overflow-y: auto;
  padding: 12px 14px;
}
.td-loading,
.empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 6px;
  height: 100%;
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
  max-width: 320px;
}
.spinner {
  width: 20px;
  height: 20px;
  border-radius: 50%;
  border: 2px solid color-mix(in srgb, var(--text-primary) 18%, transparent);
  border-top-color: var(--text-secondary);
  animation: td-spin 0.7s linear infinite;
}
@keyframes td-spin {
  to {
    transform: rotate(360deg);
  }
}
.td-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
/* The header's "N waiting for you": jumps to the next such todo. */
.td-waiting-jump {
  appearance: none;
  flex: 0 0 auto;
  height: 22px;
  padding: 0 9px;
  border: none;
  border-radius: 11px;
  background: #0a84ff;
  color: #fff;
  font-size: 11.5px;
  font-weight: 600;
  white-space: nowrap;
  cursor: pointer;
}
.td-waiting-jump:hover,
.td-waiting-jump:focus-visible {
  background: #0071e3;
}
.td-footer {
  flex: 0 0 auto;
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px 14px 12px;
  border-top: var(--hairline) solid var(--border);
}
.td-add {
  position: relative;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.td-input {
  display: block;
  width: 100%;
  min-width: 0;
  /* Height from JS (min/max); avoid CSS min-height clamping scrollHeight. */
  max-height: 132px;
  height: 56px;
  resize: none;
  overflow-y: auto;
  border: var(--hairline) solid var(--control-border);
  border-radius: 7px;
  background: var(--control-bg);
  color: var(--text-primary);
  font: inherit;
  font-size: 12px;
  line-height: 1.45;
  padding: 7px 9px;
  box-shadow: var(--clickable-shadow);
  box-sizing: border-box;
}
.td-input:focus,
.td-input:focus-visible {
  outline: none;
  box-shadow: var(--focus-ring), var(--clickable-shadow);
}
/* B1: actions under the full-width textarea, right-aligned. */
.td-add-actions {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
}
.td-btn {
  appearance: none;
  flex: 0 0 auto;
  border: var(--hairline) solid var(--control-border);
  background: var(--control-bg);
  color: var(--text-primary);
  font-size: 12px;
  font-weight: 600;
  padding: 5px 12px;
  border-radius: 7px;
  cursor: pointer;
  box-shadow: var(--clickable-shadow);
}
.td-btn:hover:not(:disabled) {
  background: var(--control-hover-bg);
}
.td-btn:disabled {
  opacity: 0.45;
  cursor: default;
}
.td-btn-add {
  border-color: transparent;
  background: #0a84ff;
  color: #fff;
}
.td-btn-add:hover:not(:disabled) {
  background: #0071e3;
}
/* Shortcut badge on Add — same style idea as popup footer `.btn .sc`. */
.td-btn .sc {
  margin-left: 6px;
  font-size: 11px;
  line-height: 1;
  opacity: 0.85;
  font-family: inherit;
  border: none;
  background: transparent;
  padding: 0;
  color: inherit;
}
.td-btn-danger {
  border-color: transparent;
  background: #ff453a;
  color: #fff;
}
.td-btn-danger:hover {
  background: #e0352b;
}
.td-clear-row {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
  margin-top: 6px;
}
.td-clear {
  appearance: none;
  border: none;
  background: transparent;
  color: var(--text-secondary);
  font-size: 11px;
  font-weight: 600;
  padding: 2px 6px;
  border-radius: 5px;
  cursor: pointer;
}
.td-clear:hover {
  background: color-mix(in srgb, #ff453a 12%, transparent);
  color: #ff453a;
}
/* 空态与历史并存时不再全高居中。 */
.td-loading.compact,
.empty.compact {
  height: auto;
  padding: 28px 0 20px;
}
/* ===== 执行历史折叠区 ===== */
/* "All todos" aggregate: project cards with integrated inline add composer. */
.td-all {
  display: flex;
  flex-direction: column;
  gap: 14px;
}
.td-all-empty-banner {
  padding: 14px 0 6px;
}
.td-all-empty-sec {
  margin-top: 2px;
  padding-top: 10px;
  border-top: var(--hairline) solid var(--border);
}
.td-all-empty-toggle {
  appearance: none;
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 3px 6px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-secondary);
  font: inherit;
  font-size: 12px;
  font-weight: 600;
  cursor: pointer;
}
.td-all-empty-toggle:hover {
  background: color-mix(in srgb, var(--text-primary) 6%, transparent);
  color: var(--text-primary);
}
.td-all-empty-caret {
  display: inline-block;
  font-size: 10px;
  transition: transform 0.14s ease;
}
.td-all-empty-caret.open {
  transform: rotate(90deg);
}
.td-all-empty-list {
  margin-top: 10px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.td-all-more {
  align-self: center;
  padding: 6px 12px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--accent);
  font: inherit;
  font-size: 12px;
  cursor: pointer;
}
.td-all-more:hover {
  background: color-mix(in srgb, var(--accent) 12%, transparent);
}
.td-hist {
  margin-top: 14px;
}
.td-hist-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.td-hist-side {
  display: inline-flex;
  align-items: center;
  gap: 10px;
}
.td-hist-shared {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  color: var(--text-tertiary);
  font-size: 11px;
}
.td-hist-shared svg {
  width: 11px;
  height: 11px;
}
.td-hist-toggle {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  border: none;
  background: transparent;
  padding: 2px 4px;
  color: var(--text-secondary);
  font-size: 12px;
  font-weight: 600;
  cursor: pointer;
  border-radius: 5px;
}
.td-hist-toggle:hover {
  color: var(--text-primary);
}
.td-hist-caret {
  display: inline-block;
  font-size: 10px;
  transition: transform 0.15s ease;
}
.td-hist-caret.open {
  transform: rotate(90deg);
}
.td-hist-count {
  padding: 0 6px;
  border-radius: 8px;
  background: color-mix(in srgb, var(--text-primary) 10%, transparent);
  font-size: 11px;
  font-weight: 600;
}
.td-hist-loading {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 10px 12px;
  color: var(--text-secondary);
  font-size: 12px;
}
.td-hist-loading .spinner {
  width: 14px;
  height: 14px;
}
.td-hist-list {
  margin-top: 8px;
}
.td-body :deep(.td-file-drop-overlay),
.td-add-drop-overlay {
  position: absolute;
  inset: 2px;
  z-index: 12;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 7px;
  border: 1.5px dashed color-mix(in srgb, #0a84ff 78%, transparent);
  border-radius: 8px;
  background: color-mix(in srgb, var(--bg-elevated) 80%, #0a84ff 20%);
  color: #0a84ff;
  font-size: 12px;
  font-weight: 600;
  letter-spacing: 0.01em;
  pointer-events: none;
  box-shadow: 0 5px 18px color-mix(in srgb, #0a84ff 15%, transparent);
}
.td-body :deep(.td-file-drop-overlay svg),
.td-add-drop-overlay svg {
  width: 18px;
  height: 18px;
  stroke-width: 1.6;
  stroke-linecap: round;
  stroke-linejoin: round;
}
.td-add-drop-overlay {
  inset: -4px;
  border-radius: 9px;
  background: color-mix(in srgb, var(--control-bg) 84%, #0a84ff 16%);
}
.td-composer-attachments {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 6px;
  margin: 0;
  padding: 0 2px;
}
.td-composer-attachments :deep(.reply-files) {
  margin-top: 0;
}
.td-attachment-error {
  margin: 0;
  color: #ff453a;
  font-size: 11px;
}
.td-attach-picker {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  margin-right: auto;
}
.td-attach-picker svg {
  width: 14px;
  height: 14px;
}
/* ===== 清空确认模态（与历史窗口 .overlay/.dialog 同构） ===== */
.td-overlay {
  position: fixed;
  inset: 0;
  z-index: 50;
  display: flex;
  align-items: center;
  justify-content: center;
  background: rgba(0, 0, 0, 0.32);
}
.td-dialog {
  width: 300px;
  padding: 20px;
  border-radius: var(--radius, 12px);
  background: var(--surface-overlay);
  border: var(--hairline) solid var(--border);
  box-shadow: 0 12px 40px rgba(0, 0, 0, 0.3);
}
.td-dialog h3 {
  margin: 0 0 8px;
  font-size: 14px;
}
.td-dialog p {
  margin: 0 0 18px;
  font-size: 12px;
  color: var(--text-secondary);
}
.td-dialog-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
</style>
