// Inline session history for Popup windows (persistent inbox & classic standalone):
// fetches earlier completed exchanges of the current session (local HistoryEntry or remote Mac
// SessionExchange via history.session.get), manages pagination and message folding, and owns a
// shared read-only attachment preview controller that plugs cleanly into the window's right-side
// AttachmentPreviewPanel.
import { computed, ref, shallowRef, watch, type ComputedRef, type Ref } from "vue";
import { useI18n } from "vue-i18n";
import { widenLocaleToFull } from "../../i18n";
import { shownReplies } from "../../lib/history";
import { popupRemoteHistoryLink, popupSessionHistory } from "../../lib/ipc";
import { createLocalImageLoader } from "../../lib/localImageUrls";
import type {
  AttachmentAnnotationGroup,
  AttachmentAnnotationTarget,
  FileAttachment,
  HistoryEntry,
  ImageAttachment,
  InlineAssetRef,
  RemoteAttachmentRef,
  RemoteSessionExchange,
  TodoRefState,
} from "../../lib/types";
import { htmlPreviewOf, type InlineBlockPayload } from "../../lib/wideBlocks";
import type { AttachmentPanelContext } from "./attachmentPanelContext";
import type { FindScope } from "./attachmentFind";
import { POPUP_LAYOUT_EVENT, type PreviewDelegate } from "./useAttachmentPreview";
import { useAttachmentAnnotations } from "./useAttachmentAnnotations";
import { useAttachments } from "./useAttachments";
import type { LinkActivation } from "./useLinkedFiles";
import type { NativePreviewDispatch } from "./useNativeAttachmentPreview";

export const POPUP_HISTORY_PAGE_SIZE = 5;
export const POPUP_HISTORY_PREFIX = "popup-history:";
export const POPUP_REMOTE_HISTORY_PREFIX = "popup-remote-history:";

export function popupHistoryOwnerId(requestId: string, entryId: string): string {
  return `${POPUP_HISTORY_PREFIX}${requestId}::${entryId}`;
}

export function popupRemoteHistoryOwnerId(requestId: string, assetId: string): string {
  return `${POPUP_REMOTE_HISTORY_PREFIX}${requestId}::${assetId}`;
}

export type SessionHistoryTurn =
  | { kind: "local"; id: string; at: number; entry: HistoryEntry }
  | { kind: "remote"; id: string; at: number; exchange: RemoteSessionExchange };

type ActivePreviewSource =
  | { kind: "local"; entry: HistoryEntry; at: number }
  | { kind: "remoteAsset"; exchange: RemoteSessionExchange; asset: RemoteAttachmentRef; at: number }
  | { kind: "remoteBlock"; exchange: RemoteSessionExchange; at: number };

function fileName(path: string): string {
  return path.split(/[\\/]/).pop() || path;
}

function formatOriginTime(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return "";
  const d = new Date(ms);
  const now = new Date();
  const sameDay =
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate();
  const pad = (n: number) => String(n).padStart(2, "0");
  const hm = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  if (sameDay) return hm;
  return `${d.getMonth() + 1}/${d.getDate()} ${hm}`;
}

function replyImagesOf(entry: HistoryEntry | null, cache: Map<string, ImageAttachment>): ImageAttachment[][] {
  if (!entry) return [];
  return shownReplies(entry).map((answer, q) =>
    answer.images.map((path, i) => {
      const key = `${entry.id}\0${q}\0${i}\0${path}`;
      let image = cache.get(key);
      if (!image) {
        image = { data: path, mediaType: "", filename: fileName(path) };
        cache.set(key, image);
      }
      return image;
    }),
  );
}

function remoteGroupsForAsset(
  exchange: RemoteSessionExchange,
  asset: RemoteAttachmentRef,
): AttachmentAnnotationGroup[] {
  const groups: AttachmentAnnotationGroup[] = [];
  for (const ann of exchange.attachmentAnnotations ?? []) {
    const matchesPicture = !!ann.pictureId && ann.pictureId === asset.assetId;
    const matchesName = !ann.pictureId && ann.name === asset.name;
    if (!matchesPicture && !matchesName) continue;
    const target: AttachmentAnnotationTarget = { kind: "attachment", index: 0, path: asset.assetId };
    if (ann.kind === "image" && ann.marks?.length) {
      groups.push({ kind: "image", target, marks: ann.marks });
    } else if (ann.kind === "text" && ann.entries?.length) {
      groups.push({
        kind: "text",
        target,
        entries: ann.entries.map((e) => ({
          quote: e.quote,
          note: e.note,
          viewMode: "rendered",
          heading: e.location ?? undefined,
        })),
      });
    } else if (ann.kind === "html" && ann.htmlEntries?.length) {
      groups.push({
        kind: "html",
        target,
        viewport: ann.viewport ?? undefined,
        entries: ann.htmlEntries,
      });
    }
  }
  return groups;
}

function remoteHtmlBlockGroups(exchange: RemoteSessionExchange): AttachmentAnnotationGroup[] {
  const groups: AttachmentAnnotationGroup[] = [];
  for (const ann of exchange.attachmentAnnotations ?? []) {
    if (ann.kind !== "html" || ann.blockIndex == null || !ann.htmlEntries?.length) continue;
    groups.push({
      kind: "html",
      target: { kind: "inlineHtml", blockIndex: ann.blockIndex, label: ann.name },
      viewport: ann.viewport ?? undefined,
      entries: ann.htmlEntries,
    });
  }
  return groups;
}

export function usePopupSessionHistory(deps: {
  requestId: ComputedRef<string>;
  createdAtMs: Readonly<Ref<number>>;
  isRemote: Readonly<Ref<boolean>>;
  popupActive: Readonly<Ref<boolean>>;
  projectPath: Readonly<Ref<string>>;
  layout?: PreviewDelegate;
  mayCancelPreviewRead?: () => boolean;
  nativePreviewBlocked: Readonly<Ref<boolean>>;
  submitWithBareEnter: Readonly<Ref<boolean>>;
  dispatchNativePreview?: NativePreviewDispatch;
  registerNativePreviewSync?: (sync: (() => Promise<void>) | null) => void;
  find: Readonly<Ref<{
    findActive: Readonly<Ref<boolean>>;
    findScope: Readonly<Ref<FindScope>>;
    openFind: AttachmentPanelContext["openFind"];
  }>>;
  registerAttachmentFind: AttachmentPanelContext["registerAttachmentFind"];
  refreshFind: () => void;
  currentPreviewOpen: Readonly<Ref<boolean>>;
  onActivatePreview: () => void;
}) {
  const { t, locale } = useI18n();

  const open = ref(false);
  const loading = ref(false);
  const loadingOlder = ref(false);
  const error = ref<string | null>(null);
  const more = ref(false);
  const historyEnabled = ref(true);
  const loadedOnce = ref(false);
  const turns = shallowRef<SessionHistoryTurn[]>([]);
  // Message expansion state per turn id (long messages start folded to ~5-6 lines until clicked).
  const expandedTurnIds = ref<Set<string>>(new Set());
  const longTurnIds = ref<Set<string>>(new Set());

  let fetchGeneration = 0;
  let openingPending = false;
  let openLoadingTimer: number | null = null;

  function clearOpenLoadingTimer() {
    if (openLoadingTimer !== null) {
      window.clearTimeout(openLoadingTimer);
      openLoadingTimer = null;
    }
  }

  // ===== Shared Read-Only Preview Controller =====
  const previewSource = shallowRef<ActivePreviewSource | null>(null);
  const previewOwnerId = computed(() => {
    const reqId = deps.requestId.value;
    const src = previewSource.value;
    if (!reqId || !src) return "";
    if (src.kind === "local") return popupHistoryOwnerId(reqId, src.entry.id);
    if (src.kind === "remoteAsset") return popupRemoteHistoryOwnerId(reqId, src.asset.assetId);
    return reqId;
  });
  const previewIsRemote = computed(() => previewSource.value?.kind !== "local");
  const previewAttachments = computed<FileAttachment[]>(() => {
    const src = previewSource.value;
    if (!src) return [];
    if (src.kind === "local") {
      return [...src.entry.message.files, ...(src.entry.noteReply?.attachments ?? [])];
    }
    if (src.kind === "remoteAsset") {
      return [{
        path: src.asset.assetId,
        name: src.asset.name,
        size: src.asset.size,
        isImage: src.asset.isImage,
      }];
    }
    return [];
  });
  const replyCache = new Map<string, ImageAttachment>();
  const previewReplyImages = computed<ImageAttachment[][]>(() =>
    previewSource.value?.kind === "local" ? replyImagesOf(previewSource.value.entry, replyCache) : [],
  );
  const imageLoader = createLocalImageLoader();

  const previewOriginLabel = computed<string | null>(() => {
    const src = previewSource.value;
    if (!src) return null;
    const time = formatOriginTime(src.at);
    return time
      ? t("popup.sessionHistory.previewOrigin", { time })
      : t("popup.sessionHistory.previewOriginNoTime");
  });

  const previewRemoteInlineAssets = computed<ReadonlyMap<string, InlineAssetRef>>(() => {
    const map = new Map<string, InlineAssetRef>();
    const src = previewSource.value;
    if (src && (src.kind === "remoteAsset" || src.kind === "remoteBlock")) {
      for (const item of src.exchange.inlineAssets ?? []) {
        for (const key of item.refKeys) map.set(key, item);
      }
    }
    return map;
  });

  const previewRemoteTodoRefs = computed<ReadonlyMap<string, TodoRefState>>(() => {
    const map = new Map<string, TodoRefState>();
    const src = previewSource.value;
    if (src && (src.kind === "remoteAsset" || src.kind === "remoteBlock")) {
      for (const item of src.exchange.refs ?? []) {
        if (item.kind === "todo") map.set(item.id, item.state);
      }
    }
    return map;
  });

  const attach = useAttachments({
    attachments: previewAttachments,
    requestId: previewOwnerId,
    remote: previewIsRemote,
    active: computed(() => deps.popupActive.value && previewSource.value !== null),
    layout: deps.layout,
    layoutEvent: POPUP_LAYOUT_EVENT,
    mayCancelRead: () => !!previewOwnerId.value && (deps.mayCancelPreviewRead?.() ?? true),
    replyImages: previewReplyImages,
    replyResolve: (image) => imageLoader.load(image.data),
  });

  const attachmentAnnotations = useAttachmentAnnotations({
    enabled: ref(false),
    readonly: true,
    onOpenTarget: (target) => {
      const src = previewSource.value;
      if (!src || src.kind !== "local") return;
      openLocalAnnotationTarget(src.entry, target);
    },
  });

  function syncPreviewAnnotations(src: ActivePreviewSource | null) {
    attachmentAnnotations.reset();
    if (!src) return;
    if (src.kind === "local") {
      const groups = src.entry.attachmentAnnotations?.length
        ? src.entry.attachmentAnnotations
        : src.entry.draft?.attachmentAnnotations;
      if (groups?.length) attachmentAnnotations.restoreFromGroups(groups);
    } else if (src.kind === "remoteAsset") {
      const groups = remoteGroupsForAsset(src.exchange, src.asset);
      if (groups.length) attachmentAnnotations.restoreFromGroups(groups);
    } else if (src.kind === "remoteBlock") {
      const groups = remoteHtmlBlockGroups(src.exchange);
      if (groups.length) attachmentAnnotations.restoreFromGroups(groups);
    }
  }

  function preparePreviewSource(next: ActivePreviewSource) {
    deps.onActivatePreview();
    previewSource.value = next;
    syncPreviewAnnotations(next);
  }

  function openLocalAttachment(entry: HistoryEntry, index: number, event?: MouseEvent) {
    const sameEntry = previewSource.value?.kind === "local" && previewSource.value.entry.id === entry.id;
    if (sameEntry && attach.previewOpen.value && attach.previewIndex.value === index && !attach.isReplyPreview.value && !attach.isInlineBlockPreview.value && !attach.activeTodoId.value) {
      attach.stopPreview();
      return;
    }
    preparePreviewSource({ kind: "local", entry, at: entry.timestampMs });
    if (event) attach.selectFile(index, event);
    else attach.openAttachment(index);
  }

  function openLocalReplyImage(entry: HistoryEntry, questionIndex: number, imageIndex: number, event?: MouseEvent) {
    const sameEntry = previewSource.value?.kind === "local" && previewSource.value.entry.id === entry.id;
    if (sameEntry && attach.isReplyPreview.value && attach.replyPreviewQuestion.value === questionIndex && attach.selectedReplyImage.value === imageIndex) {
      attach.stopPreview();
      return;
    }
    preparePreviewSource({ kind: "local", entry, at: entry.timestampMs });
    if (event) attach.selectReplyImage(questionIndex, imageIndex, event);
    else attach.openReplyImage(questionIndex, imageIndex);
  }

  function openLocalLinkedFile(entry: HistoryEntry, path: string, event?: LinkActivation) {
    preparePreviewSource({ kind: "local", entry, at: entry.timestampMs });
    if (event) attach.activateLink(path, event);
    else attach.openLinkedFile(path);
  }

  function openLocalInlineBlock(entry: HistoryEntry, block: InlineBlockPayload, opener?: HTMLButtonElement) {
    preparePreviewSource({ kind: "local", entry, at: entry.timestampMs });
    attach.activateBlock(block, opener);
  }

  function openLocalAnnotationTarget(
    entry: HistoryEntry,
    target: AttachmentAnnotationTarget,
    turnRoot?: HTMLElement | null,
  ) {
    preparePreviewSource({ kind: "local", entry, at: entry.timestampMs });
    if (target.kind === "attachment") {
      const allFiles = [...entry.message.files, ...(entry.noteReply?.attachments ?? [])];
      const idx =
        target.index !== undefined
          ? target.index
          : target.path
            ? allFiles.findIndex((f) => f.path === target.path)
            : -1;
      if (idx >= 0) attach.openAttachment(idx);
    } else if (target.kind === "linkedFile") {
      attach.openLinkedFile(target.path);
    } else if (target.kind === "replyImage" && target.imageIndex !== undefined) {
      attach.openReplyImage(target.questionIndex, target.imageIndex);
    } else if (target.kind === "inlineHtml") {
      const root = turnRoot ?? document;
      const el = root.querySelector<HTMLElement>(`[data-html-block-index="${target.blockIndex}"]`);
      const source = el?.querySelector("pre code")?.textContent ?? el?.querySelector("pre")?.textContent ?? "";
      if (el && source) {
        attach.activateBlock({
          id: el.dataset.blockId || `inline-html-${entry.id}-${target.blockIndex}`,
          kind: "html",
          title: target.label || t("common.htmlPreview.title"),
          language: "html",
          text: source,
          blockIndex: target.blockIndex,
          htmlPreview: htmlPreviewOf(el),
        });
      }
    }
  }

  function openRemoteAsset(exchange: RemoteSessionExchange, asset: RemoteAttachmentRef) {
    const sameAsset =
      previewSource.value?.kind === "remoteAsset" &&
      previewSource.value.exchange.id === exchange.id &&
      previewSource.value.asset.assetId === asset.assetId;
    if (sameAsset && attach.previewOpen.value) {
      attach.stopPreview();
      return;
    }
    preparePreviewSource({ kind: "remoteAsset", exchange, asset, at: exchange.at });
    attach.openAttachment(0);
  }

  async function openRemoteLinkedFile(exchange: RemoteSessionExchange, rawPath: string) {
    const reqId = deps.requestId.value;
    if (!reqId) return;
    try {
      const linked = await popupRemoteHistoryLink(reqId, exchange.id, rawPath);
      if (linked.kind === "file") {
        openRemoteAsset(exchange, {
          assetId: linked.file.path,
          name: linked.file.name,
          size: linked.file.size,
          mime: "",
          isImage: linked.file.isImage,
        });
      }
    } catch {
      /* Missing or non-previewable remote inline link: stay quiet like live remote popups. */
    }
  }

  function openRemoteInlineBlock(
    exchange: RemoteSessionExchange,
    block: InlineBlockPayload,
    opener?: HTMLButtonElement,
  ) {
    preparePreviewSource({ kind: "remoteBlock", exchange, at: exchange.at });
    attach.activateBlock(block, opener);
  }

  function openTodoRef(turn: SessionHistoryTurn, todoId: string, opener?: HTMLElement) {
    if (turn.kind === "local") {
      preparePreviewSource({ kind: "local", entry: turn.entry, at: turn.at });
    } else {
      preparePreviewSource({ kind: "remoteBlock", exchange: turn.exchange, at: turn.at });
    }
    attach.activateTodo(todoId, opener);
  }

  // When the live request opens any attachment/block/todo preview, silently release our historical
  // preview item without collapsing the shared window layout.
  watch(deps.currentPreviewOpen, (liveOpen) => {
    if (liveOpen && attach.previewOpen.value) {
      attach.stopPreview(true);
      previewSource.value = null;
      attachmentAnnotations.reset();
    }
  }, { flush: "sync" });

  // Clear preview source once closed by user (× / Esc / back).
  watch(attach.previewOpen, (isOpen) => {
    if (!isOpen) {
      previewSource.value = null;
      attachmentAnnotations.reset();
    }
  });

  function stopPreview(finalizing = false) {
    if (attach.previewOpen.value) attach.stopPreview(finalizing);
    previewSource.value = null;
    attachmentAnnotations.reset();
  }

  const previewPanelContext: AttachmentPanelContext = {
    ...attach,
    ownerId: previewOwnerId,
    previewOriginLabel,
    ownerProject: computed(() =>
      previewSource.value?.kind === "local" ? previewSource.value.entry.project : deps.projectPath.value,
    ),
    remote: previewIsRemote,
    remoteInlineAssets: previewRemoteInlineAssets,
    remoteTodoRefs: previewRemoteTodoRefs,
    popupActive: deps.popupActive,
    nativePreviewBlocked: deps.nativePreviewBlocked,
    submitWithBareEnter: deps.submitWithBareEnter,
    dispatchNativePreview: deps.dispatchNativePreview,
    registerNativePreviewSync: deps.registerNativePreviewSync,
    findSupported: true,
    findActive: computed(() => deps.find.value.findActive.value),
    findScope: computed(() => deps.find.value.findScope.value),
    openFind: (...args) => deps.find.value.openFind(...args),
    refreshFind: deps.refreshFind,
    registerAttachmentFind: deps.registerAttachmentFind,
    attachmentAnnotations,
  };

  // ===== Turn Fetching & Pagination =====
  function normalizePage(page: Awaited<ReturnType<typeof popupSessionHistory>>): {
    items: SessionHistoryTurn[];
    more: boolean;
    enabled: boolean;
  } {
    if (page.origin === "local") {
      // Backend returns newest-first; reverse to chronological oldest -> newest.
      const items: SessionHistoryTurn[] = [...page.items]
        .reverse()
        .map((entry) => ({ kind: "local", id: entry.id, at: entry.timestampMs, entry }));
      return { items, more: page.more, enabled: page.historyEnabled };
    }
    const items: SessionHistoryTurn[] = [...page.items]
      .reverse()
      .map((exchange) => ({ kind: "remote", id: exchange.id, at: exchange.at, exchange }));
    return { items, more: page.more, enabled: true };
  }

  async function loadInitial(): Promise<boolean> {
    const reqId = deps.requestId.value;
    if (!reqId) return false;
    const gen = ++fetchGeneration;
    loading.value = true;
    error.value = null;
    try {
      const cursorMs = Math.max(Date.now(), deps.createdAtMs.value || 0) + 60_000;
      const [raw] = await Promise.all([
        popupSessionHistory(reqId, cursorMs, null, POPUP_HISTORY_PAGE_SIZE),
        // Widen the popup's slim locale catalog concurrently so the first render resolves
        // secondary history keys without flashing raw keys.
        widenLocaleToFull(locale.value === "zh" ? "zh" : "en").catch(() => {}),
      ]);
      if (gen !== fetchGeneration || deps.requestId.value !== reqId) return false;
      const { items, more: hasMore, enabled } = normalizePage(raw);
      turns.value = items;
      more.value = hasMore;
      historyEnabled.value = enabled;
      loadedOnce.value = true;
      return true;
    } catch (err) {
      if (gen !== fetchGeneration || deps.requestId.value !== reqId) return false;
      error.value = err instanceof Error ? err.message : String(err);
      return false;
    } finally {
      if (gen === fetchGeneration) loading.value = false;
    }
  }

  async function loadOlder(): Promise<number> {
    const reqId = deps.requestId.value;
    if (!reqId || loadingOlder.value || loading.value || !more.value) return 0;
    const oldest = turns.value[0];
    if (!oldest) return 0;
    const gen = ++fetchGeneration;
    loadingOlder.value = true;
    error.value = null;
    try {
      const raw = await popupSessionHistory(reqId, oldest.at, oldest.id, POPUP_HISTORY_PAGE_SIZE);
      if (gen !== fetchGeneration || deps.requestId.value !== reqId) return 0;
      const { items, more: hasMore } = normalizePage(raw);
      const seen = new Set(turns.value.map((item) => item.id));
      const fresh = items.filter((item) => !seen.has(item.id));
      if (fresh.length) {
        turns.value = [...fresh, ...turns.value];
      }
      more.value = hasMore;
      return fresh.length;
    } catch (err) {
      if (gen !== fetchGeneration || deps.requestId.value !== reqId) return 0;
      error.value = err instanceof Error ? err.message : String(err);
      return 0;
    } finally {
      if (gen === fetchGeneration) loadingOlder.value = false;
    }
  }

  async function toggle(): Promise<"opened" | "closed"> {
    if (open.value || openingPending) {
      collapse();
      return "closed";
    }
    if (!loadedOnce.value || error.value) {
      openingPending = true;
      const startGen = fetchGeneration;
      // Local history typically resolves in 1-3ms: wait briefly before revealing a loading-only
      // topbar so fast opens mount the finished thread in one atomic render without a layout jump,
      // while slower remote Mac fetches still show loading feedback after 120ms.
      clearOpenLoadingTimer();
      openLoadingTimer = window.setTimeout(() => {
        openLoadingTimer = null;
        if (openingPending) open.value = true;
      }, 120);
      await loadInitial();
      clearOpenLoadingTimer();
      if (!openingPending || fetchGeneration === startGen) {
        openingPending = false;
        return "closed";
      }
      openingPending = false;
      open.value = true;
      return "opened";
    }
    open.value = true;
    return "opened";
  }

  function collapse() {
    openingPending = false;
    clearOpenLoadingTimer();
    open.value = false;
    stopPreview();
  }

  function retry() {
    if (turns.value.length === 0) void loadInitial();
    else void loadOlder();
  }

  // ===== Per-turn message folding helpers (Mode 1: long messages folded to ~5-6 lines) =====
  function registerLongTurn(id: string, isLong: boolean) {
    const has = longTurnIds.value.has(id);
    if (has === isLong) return;
    const next = new Set(longTurnIds.value);
    if (isLong) next.add(id);
    else next.delete(id);
    longTurnIds.value = next;
  }

  function isKnownLongTurn(id: string): boolean {
    return longTurnIds.value.has(id);
  }

  function isTurnExpanded(id: string): boolean {
    return expandedTurnIds.value.has(id);
  }

  function setTurnExpanded(id: string, expanded: boolean) {
    const has = expandedTurnIds.value.has(id);
    if (has === expanded) return;
    const next = new Set(expandedTurnIds.value);
    if (expanded) next.add(id);
    else next.delete(id);
    expandedTurnIds.value = next;
  }

  function toggleTurnExpanded(id: string) {
    setTurnExpanded(id, !isTurnExpanded(id));
  }

  const hasLongTurns = computed(() =>
    turns.value.some((turn) => longTurnIds.value.has(turn.id)),
  );
  const allLongTurnsExpanded = computed(() => {
    const longOnes = turns.value.filter((turn) => longTurnIds.value.has(turn.id));
    return longOnes.length > 0 && longOnes.every((turn) => expandedTurnIds.value.has(turn.id));
  });

  function toggleAllLongTurns() {
    const longOnes = turns.value.filter((turn) => longTurnIds.value.has(turn.id));
    if (!longOnes.length) return;
    const next = new Set(expandedTurnIds.value);
    if (allLongTurnsExpanded.value) {
      for (const turn of longOnes) next.delete(turn.id);
    } else {
      for (const turn of longOnes) next.add(turn.id);
    }
    expandedTurnIds.value = next;
  }

  function reset() {
    fetchGeneration++;
    openingPending = false;
    clearOpenLoadingTimer();
    stopPreview(true);
    open.value = false;
    loading.value = false;
    loadingOlder.value = false;
    error.value = null;
    more.value = false;
    historyEnabled.value = true;
    loadedOnce.value = false;
    turns.value = [];
    expandedTurnIds.value = new Set();
    longTurnIds.value = new Set();
    replyCache.clear();
    imageLoader.reset();
  }

  watch(deps.requestId, (next, prev) => {
    if (next !== prev) reset();
  }, { flush: "sync" });

  function dispose() {
    fetchGeneration++;
    openingPending = false;
    clearOpenLoadingTimer();
    attach.disposeAttachments();
    imageLoader.dispose();
    replyCache.clear();
  }

  return {
    open,
    loading,
    loadingOlder,
    error,
    more,
    historyEnabled,
    loadedOnce,
    turns,
    toggle,
    collapse,
    loadInitial,
    loadOlder,
    retry,
    reset,
    dispose,
    registerLongTurn,
    isKnownLongTurn,
    isTurnExpanded,
    setTurnExpanded,
    toggleTurnExpanded,
    hasLongTurns,
    allLongTurnsExpanded,
    toggleAllLongTurns,
    // Shared preview surface
    previewOpen: attach.previewOpen,
    previewOwnerId,
    previewLayout: attach.previewLayout,
    previewTransition: attach.previewTransition,
    previewPanelContext,
    previewSource,
    previewOriginLabel,
    resizePreview: attach.resizePreview,
    stopPreview,
    handleAttachmentKey: attach.handleAttachmentKey,
    initPreviewListeners: attach.initAttachmentPreviewListeners,
    openLocalAttachment,
    openLocalReplyImage,
    openLocalLinkedFile,
    openLocalInlineBlock,
    openLocalAnnotationTarget,
    openRemoteAsset,
    openRemoteLinkedFile,
    openRemoteInlineBlock,
    openTodoRef,
  };
}

export type PopupSessionHistory = ReturnType<typeof usePopupSessionHistory>;
