// Inline session history for Popup windows (persistent inbox & classic standalone):
// fetches earlier completed exchanges of the current session (local HistoryEntry or remote Mac
// SessionExchange via history.session.get), manages pagination and message folding, and owns a
// shared read-only attachment preview controller that plugs cleanly into the window's right-side
// AttachmentPreviewPanel.
import { computed, ref, shallowRef, watch, type ComputedRef, type Ref } from "vue";
import { useI18n } from "vue-i18n";
import { widenLocaleToFull } from "../../i18n";
import { shownReplies } from "../../lib/history";
import {
  popupRemoteAttachmentFetch,
  popupRemoteAttachmentRevealSaved,
  popupRemoteAttachmentStates,
  popupRemoteHistoryLink,
  popupSessionHistory,
} from "../../lib/ipc";
import { invoke } from "@tauri-apps/api/core";
import { startDrag } from "@crabnebula/tauri-plugin-drag";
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
import {
  cachedDragIcon,
  classifyRemoteError,
  prepareDragIcon,
  useAttachments,
  type RemoteAttachmentVisualState,
} from "./useAttachments";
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

export function underlyingPopupOwnerId(ownerId: string): string {
  if (ownerId.startsWith(POPUP_HISTORY_PREFIX)) {
    const rest = ownerId.slice(POPUP_HISTORY_PREFIX.length);
    const sep = rest.indexOf("::");
    return sep > 0 ? rest.slice(0, sep) : ownerId;
  }
  if (ownerId.startsWith(POPUP_REMOTE_HISTORY_PREFIX)) {
    const rest = ownerId.slice(POPUP_REMOTE_HISTORY_PREFIX.length);
    const sep = rest.indexOf("::");
    return sep > 0 ? rest.slice(0, sep) : ownerId;
  }
  return ownerId;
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
  onDraggingOutChange?: (dragging: boolean) => void;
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

  const previewRemoteAttachments = computed<RemoteAttachmentRef[]>(() =>
    previewSource.value?.kind === "remoteAsset" ? [previewSource.value.asset] : [],
  );

  // Per-asset cached export paths, in-flight silent fetches, and off-preview notices for remote history assets.
  const remoteReadyPaths = shallowRef<Readonly<Record<string, string>>>({});
  const remoteFetching = shallowRef<ReadonlySet<string>>(new Set());
  const remoteSavedNotice = ref<{ exchangeId: string; assetId: string; fileName: string; path: string } | null>(null);
  const remoteErrorNotice = ref<{ exchangeId: string; assetId: string; name: string; reason: string } | null>(null);
  let remoteHistoryStatesToken = 0;
  let remoteLinkNavToken = 0;
  let remoteLinkMenuToken = 0;
  let disposed = false;

  function findRemoteTurnAsset(assetId: string): { exchange: RemoteSessionExchange; asset: RemoteAttachmentRef } | null {
    for (const turn of turns.value) {
      if (turn.kind !== "remote") continue;
      const ex = turn.exchange;
      for (const pic of ex.pictures ?? []) {
        if (pic.assetId === assetId) return { exchange: ex, asset: pic };
      }
      for (const q of ex.qs ?? []) {
        for (const pic of q.pictures ?? []) {
          if (pic.assetId === assetId) return { exchange: ex, asset: pic };
        }
      }
      for (const inline of ex.inlineAssets ?? []) {
        if (inline.asset?.assetId === assetId) return { exchange: ex, asset: inline.asset };
      }
    }
    return null;
  }

  const attach = useAttachments({
    attachments: previewAttachments,
    requestId: previewOwnerId,
    remote: previewIsRemote,
    remoteAttachments: previewRemoteAttachments,
    onRemoteHistoryAssetReady: (parentRequestId, assetId, exportPath) => {
      if (!disposed && parentRequestId === deps.requestId.value) {
        markHistoryRemoteReady(assetId, exportPath);
      }
    },
    onRemoteHistoryQuickLook: (parentRequestId, assetId) => {
      if (disposed || !deps.popupActive.value || parentRequestId !== deps.requestId.value) return;
      const found = findRemoteTurnAsset(assetId);
      if (found) openRemoteAsset(found.exchange, found.asset, false);
    },
    onRemoteHistorySaved: (parentRequestId, assetId, info, exportPath) => {
      if (disposed || parentRequestId !== deps.requestId.value) return;
      if (exportPath) markHistoryRemoteReady(assetId, exportPath);
      const previewingThis =
        previewSource.value?.kind === "remoteAsset" &&
        previewSource.value.asset.assetId === assetId &&
        attach.previewOpen.value;
      if (previewingThis) return;
      const found = findRemoteTurnAsset(assetId);
      if (found) {
        remoteErrorNotice.value = null;
        remoteSavedNotice.value = {
          exchangeId: found.exchange.id,
          assetId,
          fileName: info.fileName,
          path: info.path,
        };
      }
    },
    onRemoteHistoryActionFailed: (parentRequestId, assetId, reason) => {
      if (disposed || parentRequestId !== deps.requestId.value) return;
      const previewingThis =
        previewSource.value?.kind === "remoteAsset" &&
        previewSource.value.asset.assetId === assetId &&
        attach.previewOpen.value;
      if (previewingThis) return;
      const found = findRemoteTurnAsset(assetId);
      if (found) {
        remoteErrorNotice.value = {
          exchangeId: found.exchange.id,
          assetId,
          name: found.asset.name,
          reason,
        };
      }
    },
    active: computed(() => deps.popupActive.value && previewSource.value !== null),
    layout: deps.layout,
    layoutEvent: POPUP_LAYOUT_EVENT,
    mayCancelRead: () => deps.mayCancelPreviewRead?.() ?? true,
    replyImages: previewReplyImages,
    replyResolve: (image) => imageLoader.load(image.data),
  });

  function markHistoryRemoteReady(assetId: string, exportPath: string) {
    if (remoteReadyPaths.value[assetId] !== exportPath) {
      remoteReadyPaths.value = { ...remoteReadyPaths.value, [assetId]: exportPath };
    }
    if (remoteFetching.value.has(assetId)) {
      const next = new Set(remoteFetching.value);
      next.delete(assetId);
      remoteFetching.value = next;
    }
    if (remoteErrorNotice.value?.assetId === assetId) {
      remoteErrorNotice.value = null;
    }
  }

  async function hydrateRemoteHistoryReadyPaths() {
    const reqId = deps.requestId.value;
    if (!deps.isRemote.value || !reqId) return;
    const token = ++remoteHistoryStatesToken;
    try {
      const states = await popupRemoteAttachmentStates(reqId);
      if (disposed || token !== remoteHistoryStatesToken || reqId !== deps.requestId.value) return;
      // Replace rather than merge so deleted or pruned export files do not stay draggable.
      remoteReadyPaths.value = states?.historyReadyPaths ? { ...states.historyReadyPaths } : {};
    } catch {
      /* Ignore transient state queries before the remote request is active. */
    }
  }

  function remoteAssetState(asset: RemoteAttachmentRef): RemoteAttachmentVisualState {
    if (asset.gone) return "gone";
    if (asset.tooLarge) return "tooLarge";
    if (remoteReadyPaths.value[asset.assetId]) return "ready";
    const loadingInPreview =
      previewSource.value?.kind === "remoteAsset" &&
      previewSource.value.asset.assetId === asset.assetId &&
      attach.panelLoading.value;
    if (remoteFetching.value.has(asset.assetId) || loadingInPreview) return "loading";
    return "remote";
  }

  async function fetchRemoteAsset(asset: RemoteAttachmentRef, exchangeId?: string) {
    const reqId = deps.requestId.value;
    if (!reqId || !deps.isRemote.value || disposed) return;
    const state = remoteAssetState(asset);
    if (state === "ready" || state === "loading" || state === "tooLarge" || state === "gone") return;
    if (remoteErrorNotice.value?.assetId === asset.assetId) remoteErrorNotice.value = null;
    const next = new Set(remoteFetching.value);
    next.add(asset.assetId);
    remoteFetching.value = next;
    try {
      const ownerId = popupRemoteHistoryOwnerId(reqId, asset.assetId);
      const res = await popupRemoteAttachmentFetch(ownerId, 0);
      if (!disposed && reqId === deps.requestId.value && res?.exportPath) {
        markHistoryRemoteReady(asset.assetId, res.exportPath);
      }
    } catch (err) {
      if (!disposed && reqId === deps.requestId.value) {
        const targetExchangeId = exchangeId ?? findRemoteTurnAsset(asset.assetId)?.exchange.id ?? "";
        if (targetExchangeId) {
          remoteErrorNotice.value = {
            exchangeId: targetExchangeId,
            assetId: asset.assetId,
            name: asset.name,
            reason: classifyRemoteError(err),
          };
        }
      }
    } finally {
      if (!disposed && reqId === deps.requestId.value && remoteFetching.value.has(asset.assetId)) {
        const cleaned = new Set(remoteFetching.value);
        cleaned.delete(asset.assetId);
        remoteFetching.value = cleaned;
      }
    }
  }

  async function revealRemoteAssetSaved(assetId: string) {
    const reqId = deps.requestId.value;
    if (!reqId || !deps.isRemote.value) return;
    const ownerId = popupRemoteHistoryOwnerId(reqId, assetId);
    try {
      return await popupRemoteAttachmentRevealSaved(ownerId, 0);
    } catch (err) {
      if (!disposed && reqId === deps.requestId.value) {
        const prev = remoteSavedNotice.value;
        if (prev?.assetId === assetId) remoteSavedNotice.value = null;
        const found = findRemoteTurnAsset(assetId);
        const exchangeId = prev?.exchangeId ?? found?.exchange.id ?? "";
        if (exchangeId) {
          remoteErrorNotice.value = {
            exchangeId,
            assetId,
            name: found?.asset.name ?? prev?.fileName ?? "",
            reason: classifyRemoteError(err),
          };
        }
      }
    }
  }

  function dismissRemoteSavedNotice() {
    remoteSavedNotice.value = null;
  }

  function dismissRemoteErrorNotice() {
    remoteErrorNotice.value = null;
  }

  function onRemoteAssetPointerDown(asset: RemoteAttachmentRef) {
    const exportPath = remoteReadyPaths.value[asset.assetId];
    if (exportPath) void prepareDragIcon(exportPath);
  }

  function onRemoteAssetDragStart(asset: RemoteAttachmentRef, event: DragEvent) {
    event.preventDefault();
    const exportPath = remoteReadyPaths.value[asset.assetId];
    if (!exportPath) return;
    deps.onDraggingOutChange?.(true);
    void prepareDragIcon(exportPath);
    startDrag({ item: [exportPath], icon: cachedDragIcon(exportPath) }, () => {
      setTimeout(() => deps.onDraggingOutChange?.(false), 300);
    }).catch((err) => {
      deps.onDraggingOutChange?.(false);
      console.error("Remote history attachment drag failed", err);
      void hydrateRemoteHistoryReadyPaths();
    });
  }

  function showRemoteAssetMenu(asset: RemoteAttachmentRef) {
    const reqId = deps.requestId.value;
    if (!reqId || !deps.isRemote.value) return;
    const ownerId = popupRemoteHistoryOwnerId(reqId, asset.assetId);
    invoke("popup_preview_menu", { requestId: ownerId, index: 0 }).catch((err) => {
      console.error("Remote history attachment menu failed", err);
    });
  }

  async function showRemoteLinkedFileMenu(exchange: RemoteSessionExchange, rawPath: string) {
    const reqId = deps.requestId.value;
    if (!reqId || !deps.isRemote.value) return;
    const token = ++remoteLinkMenuToken;
    try {
      const linked = await popupRemoteHistoryLink(reqId, exchange.id, rawPath);
      if (disposed || token !== remoteLinkMenuToken || reqId !== deps.requestId.value) return;
      if (linked.kind === "file") {
        const ownerId = popupRemoteHistoryOwnerId(reqId, linked.file.path);
        await invoke("popup_preview_menu", { requestId: ownerId, index: 0 });
      }
    } catch {
      /* Ignore missing or non-file remote history links. */
    }
  }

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
    remoteLinkNavToken++;
    remoteLinkMenuToken++;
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

  function openRemoteAsset(
    exchange: RemoteSessionExchange,
    asset: RemoteAttachmentRef,
    allowToggle = true,
  ) {
    remoteLinkNavToken++;
    const sameAsset =
      previewSource.value?.kind === "remoteAsset" &&
      previewSource.value.exchange.id === exchange.id &&
      previewSource.value.asset.assetId === asset.assetId;
    if (sameAsset && attach.previewOpen.value) {
      if (allowToggle) attach.stopPreview();
      return;
    }
    preparePreviewSource({ kind: "remoteAsset", exchange, asset, at: exchange.at });
    attach.openAttachment(0);
  }

  async function openRemoteLinkedFile(exchange: RemoteSessionExchange, rawPath: string) {
    const reqId = deps.requestId.value;
    if (!reqId) return;
    const token = ++remoteLinkNavToken;
    try {
      const linked = await popupRemoteHistoryLink(reqId, exchange.id, rawPath);
      if (disposed || token !== remoteLinkNavToken || reqId !== deps.requestId.value) return;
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
    if (liveOpen) {
      remoteLinkNavToken++;
      remoteLinkMenuToken++;
      if (attach.previewOpen.value) {
        attach.stopPreview(true);
        previewSource.value = null;
        attachmentAnnotations.reset();
      }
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
    remoteLinkNavToken++;
    remoteLinkMenuToken++;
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
      if (deps.isRemote.value) void hydrateRemoteHistoryReadyPaths();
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
    remoteHistoryStatesToken++;
    remoteLinkNavToken++;
    remoteLinkMenuToken++;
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
    remoteReadyPaths.value = {};
    remoteFetching.value = new Set();
    remoteSavedNotice.value = null;
    remoteErrorNotice.value = null;
    replyCache.clear();
    imageLoader.reset();
  }

  watch(deps.requestId, (next, prev) => {
    if (next !== prev) reset();
  }, { flush: "sync" });

  function dispose() {
    disposed = true;
    fetchGeneration++;
    remoteHistoryStatesToken++;
    remoteLinkNavToken++;
    remoteLinkMenuToken++;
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
    remoteReadyPaths,
    remoteSavedNotice,
    remoteErrorNotice,
    remoteAssetState,
    fetchRemoteAsset,
    revealRemoteAssetSaved,
    dismissRemoteSavedNotice,
    dismissRemoteErrorNotice,
    onRemoteAssetPointerDown,
    onRemoteAssetDragStart,
    showRemoteAssetMenu,
    showRemoteLinkedFileMenu,
  };
}

export type PopupSessionHistory = ReturnType<typeof usePopupSessionHistory>;
