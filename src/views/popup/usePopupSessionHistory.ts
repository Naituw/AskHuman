// Inline session history for Popup windows (persistent inbox & classic standalone):
// fetches earlier completed exchanges of the current session (local HistoryEntry or remote Mac
// SessionExchange via history.session.get), manages pagination and message folding, and owns a
// shared read-only attachment preview controller that plugs cleanly into the window's right-side
// AttachmentPreviewPanel.
import { computed, reactive, ref, shallowRef, watch, type ComputedRef, type Ref } from "vue";
import { useI18n } from "vue-i18n";
import { widenLocaleToFull } from "../../i18n";
import { draftOf, shownReplies } from "../../lib/history";
import { remoteThumbDataUrl } from "../../lib/inlineImageLayout";
import {
  classifyBrowserOpenError,
  fileNameOfPath,
  parsePopupHistoryOwner,
  POPUP_HISTORY_PREFIX,
  POPUP_REMOTE_HISTORY_PREFIX,
  popupHistoryOwnerId,
  popupHistoryReplyOwnerId,
  probeMissingPaths,
  replyPathAt,
  type HistoryReplyKind,
  type HistoryReplyScope,
} from "../../lib/historyAttachmentOwner";
import {
  attachmentsExist,
  openPath,
  popupPreviewLink,
  popupRemoteAttachmentFetch,
  popupRemoteAttachmentRevealSaved,
  popupRemoteAttachmentStates,
  popupRemoteHistoryLink,
  popupSessionHistory,
} from "../../lib/ipc";
import { primaryModifierPressed } from "../../lib/platform";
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
  RemoteAgentRef,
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
export {
  POPUP_HISTORY_PREFIX,
  POPUP_REMOTE_HISTORY_PREFIX,
  popupHistoryOwnerId,
  popupHistoryReplyOwnerId,
};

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

function remotePictures(exchange: RemoteSessionExchange) {
  return [...(exchange.pictures ?? []), ...exchange.qs.flatMap(q => q.pictures ?? [])];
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
  remoteHostId?: Readonly<Ref<string>>;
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

  const previewRemoteAgentRefs = computed<ReadonlyMap<string, RemoteAgentRef>>(() => {
    const map = new Map<string, RemoteAgentRef>();
    const src = previewSource.value;
    if (src && (src.kind === "remoteAsset" || src.kind === "remoteBlock")) {
      for (const item of src.exchange.refs ?? []) {
        if (item.kind === "agent" && item.id) map.set(item.id, item);
      }
    }
    return map;
  });

  const previewRemoteAttachments = computed<RemoteAttachmentRef[]>(() =>
    previewSource.value?.kind === "remoteAsset" ? [previewSource.value.asset] : [],
  );

  // Per-asset cached export paths, in-flight silent fetches, and off-preview notices for remote history assets.
  const remoteReadyPaths = shallowRef<Readonly<Record<string, string>>>({});
  const remoteHistoryThumbs = ref<Record<string, string>>({});
  const failedWireThumbs = reactive(new Set<string>());
  // One attempt per export path covers pending reads, cache misses and failed decodes.
  const attemptedRemoteThumbs = new Map<string, string>();
  const remoteFetching = shallowRef<ReadonlySet<string>>(new Set());
  const remoteSavedNotice = ref<{ exchangeId: string; assetId: string; fileName: string; path: string } | null>(null);
  const remoteErrorNotice = ref<{ exchangeId: string; assetId: string; name: string; reason: string } | null>(null);
  // Local history missing-file tracking, drag refusal, browser-open errors, and off-preview linked-file menus.
  const localMissing = shallowRef<ReadonlySet<string>>(new Set());
  const localRefusedDrag = ref<{ entryId: string; path: string; name: string } | null>(null);
  const localBrowserError = ref<{ entryId: string; path: string; name: string; reason: string } | null>(null);
  const localLinkedByKey = new Map<string, string>();
  let localRefusedTimer: ReturnType<typeof setTimeout> | undefined;
  let localMissingGen = 0;
  let localLinkMenuToken = 0;
  let localSuppressClickUntil = 0;
  let remoteHistoryStatesToken = 0;
  let remoteLinkNavToken = 0;
  let remoteLinkMenuToken = 0;
  let disposed = false;

  function findLocalTurnEntry(entryId: string): HistoryEntry | null {
    for (const turn of turns.value) {
      if (turn.kind === "local" && turn.entry.id === entryId) return turn.entry;
    }
    return null;
  }

  function localEntryPaths(entry: HistoryEntry): string[] {
    return [
      ...entry.message.files.map((f) => f.path),
      ...(entry.noteReply?.attachments ?? []).map((f) => f.path),
      ...entry.answers.flatMap((a) => [...a.images, ...a.files]),
      ...(draftOf(entry)?.answers ?? []).flatMap((a) => [...a.images, ...a.files]),
    ];
  }

  async function hydrateLocalMissingPaths(entries: readonly HistoryEntry[]) {
    const reqId = deps.requestId.value;
    if (deps.isRemote.value || !reqId || !entries.length) return;
    const unique = Array.from(new Set(entries.flatMap(localEntryPaths))).filter(Boolean);
    if (!unique.length) return;
    const gen = localMissingGen;
    try {
      const gone = await probeMissingPaths(unique, (batch) => attachmentsExist(batch, reqId));
      if (disposed || gen !== localMissingGen || reqId !== deps.requestId.value || !gone) return;
      const next = new Set(localMissing.value);
      let changed = false;
      for (const p of unique) {
        if (gone.has(p)) {
          if (!next.has(p)) { next.add(p); changed = true; }
        } else if (next.delete(p)) {
          changed = true;
        }
      }
      if (changed) localMissing.value = next;
    } catch {
      /* Failed probes say nothing about whether the files exist. */
    }
  }

  function isLocalPathMissing(path: string): boolean {
    return localMissing.value.has(path);
  }

  function refuseLocalDrag(entryId: string, file: { path: string; name: string }) {
    clearTimeout(localRefusedTimer);
    localRefusedDrag.value = { entryId, path: file.path, name: file.name };
    localRefusedTimer = setTimeout(() => { localRefusedDrag.value = null; }, 6000);
  }

  function dismissLocalBrowserError() {
    localBrowserError.value = null;
  }

  function resolveLocalOwnerFile(
    ownerId: string,
    index: number,
  ): { entry: HistoryEntry; path: string; name: string } | null {
    const parsed = parsePopupHistoryOwner(ownerId);
    if (!parsed || parsed.parentRequestId !== deps.requestId.value) return null;
    const entry = findLocalTurnEntry(parsed.entryId);
    if (!entry) return null;
    if (parsed.target === "attachments") {
      const allFiles = [...entry.message.files, ...(entry.noteReply?.attachments ?? [])];
      const att = allFiles[index];
      if (att) return { entry, path: att.path, name: att.name };
      const linkedPath = localLinkedByKey.get(`${entry.id}\0${index}`);
      if (linkedPath) return { entry, path: linkedPath, name: fileNameOfPath(linkedPath) };
      return null;
    }
    const path = replyPathAt(entry, parsed.scope, parsed.kind, parsed.questionIndex, index);
    if (!path) return null;
    return { entry, path, name: fileNameOfPath(path) };
  }

  function findRemoteTurnAsset(assetId: string): { exchange: RemoteSessionExchange; asset: RemoteAttachmentRef } | null {
    for (const turn of turns.value) {
      if (turn.kind !== "remote") continue;
      const ex = turn.exchange;
      for (const pic of remotePictures(ex)) {
        if (pic.assetId === assetId) return { exchange: ex, asset: pic };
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
    onOwnerQuickLook: (ownerId, index) => {
      if (disposed || !deps.popupActive.value) return;
      const parsed = parsePopupHistoryOwner(ownerId);
      if (!parsed || parsed.parentRequestId !== deps.requestId.value) return;
      const entry = findLocalTurnEntry(parsed.entryId);
      if (!entry) return;
      if (parsed.target === "attachments") {
        const allFiles = [...entry.message.files, ...(entry.noteReply?.attachments ?? [])];
        if (index >= 0 && index < allFiles.length) {
          openLocalAttachment(entry, index, undefined, false);
          return;
        }
        const linkedPath = localLinkedByKey.get(`${entry.id}\0${index}`);
        if (linkedPath) openLocalLinkedFile(entry, linkedPath);
        return;
      }
      if (parsed.kind === "image") {
        openLocalReplyImage(entry, parsed.questionIndex, index, undefined, false);
        return;
      }
      const path = replyPathAt(entry, parsed.scope, "file", parsed.questionIndex, index);
      if (path) openLocalLinkedFile(entry, path);
    },
    onOwnerCopyPath: (ownerId, index) => {
      if (disposed || !deps.popupActive.value) return;
      const resolved = resolveLocalOwnerFile(ownerId, index);
      if (resolved) void navigator.clipboard.writeText(resolved.path).catch(() => {});
    },
    onOwnerOpenBrowser: (ownerId, index) => {
      if (disposed || !deps.popupActive.value) return;
      const resolved = resolveLocalOwnerFile(ownerId, index);
      if (!resolved) return;
      const reqId = deps.requestId.value;
      localBrowserError.value = null;
      void invoke<void>("popup_preview_open_browser", { requestId: ownerId, index }).catch((err) => {
        if (!disposed && reqId === deps.requestId.value) {
          localBrowserError.value = {
            entryId: resolved.entry.id,
            path: resolved.path,
            name: resolved.name,
            reason: classifyBrowserOpenError(err),
          };
        }
      });
    },
    onOwnerActionFailed: (ownerId, index) => {
      if (disposed || !deps.popupActive.value) return;
      const current = activeLocalReplyImage.value;
      if (!current) return;
      const expected = popupHistoryReplyOwnerId(
        deps.requestId.value,
        current.entryId,
        current.scope,
        "image",
        current.questionIndex,
      );
      if (ownerId === expected && index === current.imageIndex) {
        attach.previewActionError.value = true;
      }
    },
    active: computed(() => deps.popupActive.value && previewSource.value !== null),
    layout: deps.layout,
    layoutEvent: POPUP_LAYOUT_EVENT,
    mayCancelRead: () => deps.mayCancelPreviewRead?.() ?? true,
    replyImages: previewReplyImages,
    replyResolve: (image) => imageLoader.load(image.data),
    replyRelease: imageLoader.reset,
  });

  function remoteThumbFor(pic: RemoteAttachmentRef): string | null {
    const wire = !failedWireThumbs.has(pic.assetId) && remoteThumbDataUrl(pic.thumb);
    return wire || remoteHistoryThumbs.value[pic.assetId] || null;
  }

  function failRemoteThumb(assetId: string, event: Event) {
    const pic = findRemoteTurnAsset(assetId)?.asset;
    if (!pic || (event.target instanceof HTMLImageElement && event.target.getAttribute("src") !== remoteThumbFor(pic))) return;
    if (pic.thumb && !failedWireThumbs.has(assetId)) failedWireThumbs.add(assetId);
    else delete remoteHistoryThumbs.value[assetId];
  }

  async function loadRemoteHistoryThumb(assetId: string, exportPath: string) {
    if (attemptedRemoteThumbs.get(assetId) === exportPath) return;
    attemptedRemoteThumbs.set(assetId, exportPath);
    const thumbs = remoteHistoryThumbs.value;
    const requestId = popupRemoteHistoryOwnerId(deps.requestId.value, assetId);
    try {
      const url = await invoke<string | null>("popup_preview_thumbnail", { requestId, index: 0 });
      if (url && !disposed && thumbs === remoteHistoryThumbs.value && remoteReadyPaths.value[assetId] === exportPath) {
        thumbs[assetId] = url;
      }
    } catch { /* Keep the placeholder. */ }
  }

  watch([turns, remoteReadyPaths, failedWireThumbs], ([items, paths]) => {
    for (const turn of items) {
      if (turn.kind !== "remote") continue;
      for (const pic of remotePictures(turn.exchange)) {
        const { assetId } = pic;
        if (!pic.isImage || !paths[assetId] || remoteHistoryThumbs.value[assetId]) continue;
        if (!pic.thumb || failedWireThumbs.has(assetId)) void loadRemoteHistoryThumb(assetId, paths[assetId]);
      }
    }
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

  function onLocalAttachmentPointerDown(path: string) {
    const reqId = deps.requestId.value;
    if (!reqId || deps.isRemote.value || localMissing.value.has(path)) return;
    void prepareDragIcon(path, reqId);
  }

  async function onLocalAttachmentDragStart(
    entryId: string,
    file: { path: string; name: string },
    event: DragEvent,
  ) {
    event.preventDefault();
    const reqId = deps.requestId.value;
    if (!reqId || deps.isRemote.value) return;
    localSuppressClickUntil = Date.now() + 500;
    if (!localMissing.value.has(file.path)) {
      try {
        const present = await attachmentsExist([file.path], reqId);
        if (disposed || reqId !== deps.requestId.value || !deps.popupActive.value) return;
        if (Array.isArray(present) && present.length === 1 && present[0] === false) {
          localMissing.value = new Set([...localMissing.value, file.path]);
        }
      } catch {
        if (disposed || reqId !== deps.requestId.value || !deps.popupActive.value) return;
        /* A failed check never blocks dragging a path that may still exist. */
      }
    }
    if (disposed || reqId !== deps.requestId.value || !deps.popupActive.value) return;
    if (localMissing.value.has(file.path)) {
      refuseLocalDrag(entryId, file);
      return;
    }
    deps.onDraggingOutChange?.(true);
    void prepareDragIcon(file.path, reqId);
    startDrag({ item: [file.path], icon: cachedDragIcon(file.path) }, () => {
      localSuppressClickUntil = Date.now() + 300;
      setTimeout(() => deps.onDraggingOutChange?.(false), 300);
    }).catch((err) => {
      deps.onDraggingOutChange?.(false);
      console.error("Local history attachment drag failed", err);
    });
  }

  function showLocalAttachmentMenu(entry: HistoryEntry, index: number, event: MouseEvent) {
    event.preventDefault();
    const reqId = deps.requestId.value;
    if (!reqId || deps.isRemote.value) return;
    const ownerId = popupHistoryOwnerId(reqId, entry.id);
    invoke("popup_preview_menu", { requestId: ownerId, index }).catch((err) => {
      console.error("Local history attachment menu failed", err);
    });
  }

  function showLocalReplyMenu(
    entry: HistoryEntry,
    scope: HistoryReplyScope,
    kind: HistoryReplyKind,
    questionIndex: number,
    itemIndex: number,
    event: MouseEvent,
  ) {
    event.preventDefault();
    const reqId = deps.requestId.value;
    if (!reqId || deps.isRemote.value) return;
    const ownerId = popupHistoryReplyOwnerId(reqId, entry.id, scope, kind, questionIndex);
    invoke("popup_preview_menu", { requestId: ownerId, index: itemIndex }).catch((err) => {
      console.error("Local history reply attachment menu failed", err);
    });
  }

  async function showLocalLinkedFileMenu(entry: HistoryEntry, path: string) {
    const reqId = deps.requestId.value;
    if (!reqId || deps.isRemote.value) return;
    if (
      previewSource.value?.kind === "local" &&
      previewSource.value.entry.id === entry.id &&
      attach.previewOpen.value
    ) {
      attach.showLinkMenu(path);
      return;
    }
    const ownerId = popupHistoryOwnerId(reqId, entry.id);
    const token = ++localLinkMenuToken;
    try {
      const linked = await popupPreviewLink(ownerId, path);
      if (disposed || token !== localLinkMenuToken || reqId !== deps.requestId.value) return;
      if (linked && linked.kind === "file") {
        localLinkedByKey.set(`${entry.id}\0${linked.index}`, linked.file.path);
        await invoke("popup_preview_menu", { requestId: ownerId, index: linked.index });
      }
    } catch (err) {
      console.error("Local history linked file menu failed", err);
    }
  }

  function openLocalExternalFile(path: string, event?: MouseEvent) {
    if (event && (Date.now() < localSuppressClickUntil || event.detail > 1)) return;
    if (deps.isRemote.value) return;
    openPath(path).catch(() => {});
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

  let pendingAsyncSource: ActivePreviewSource | null = null;
  function samePreviewOwner(a: ActivePreviewSource | null, b: ActivePreviewSource): boolean {
    if (!a || a.kind !== b.kind) return false;
    if (a.kind === "local" && b.kind === "local") return a.entry.id === b.entry.id;
    if (a.kind === "remoteAsset" && b.kind === "remoteAsset") {
      return a.exchange.id === b.exchange.id && a.asset.assetId === b.asset.assetId;
    }
    if (a.kind === "remoteBlock" && b.kind === "remoteBlock") return a.exchange.id === b.exchange.id;
    return false;
  }
  function preparePreviewSource(next: ActivePreviewSource, asyncOpen = false) {
    remoteLinkNavToken++;
    remoteLinkMenuToken++;
    deps.onActivatePreview();
    const closingForHandoff = !samePreviewOwner(previewSource.value, next) && attach.previewOpen.value;
    if (closingForHandoff) {
      // Clear the previous owner's selection (including numeric attachment indices) without
      // collapsing the window layout so the incoming owner never inherits a stale index.
      attach.stopPreview(true);
    }
    pendingAsyncSource = asyncOpen && closingForHandoff ? next : null;
    previewSource.value = next;
    syncPreviewAnnotations(next);
  }

  function openLocalAttachment(entry: HistoryEntry, index: number, event?: MouseEvent, allowToggle = true) {
    if (event && (Date.now() < localSuppressClickUntil || event.detail > 1)) return;
    if (event && primaryModifierPressed(event)) {
      const allFiles = [...entry.message.files, ...(entry.noteReply?.attachments ?? [])];
      const file = allFiles[index];
      if (file) openLocalExternalFile(file.path);
      return;
    }
    const sameEntry = previewSource.value?.kind === "local" && previewSource.value.entry.id === entry.id;
    if (sameEntry && attach.previewOpen.value && attach.previewIndex.value === index && !attach.isReplyPreview.value && !attach.isInlineBlockPreview.value && !attach.activeTodoId.value) {
      if (allowToggle) attach.stopPreview();
      return;
    }
    preparePreviewSource({ kind: "local", entry, at: entry.timestampMs });
    if (event) attach.selectFile(index, event);
    else attach.openAttachment(index);
  }

  function openLocalReplyImage(
    entry: HistoryEntry,
    questionIndex: number,
    imageIndex: number,
    event?: MouseEvent,
    allowToggle = true,
  ) {
    if (event && (Date.now() < localSuppressClickUntil || event.detail > 1)) return;
    const sameEntry = previewSource.value?.kind === "local" && previewSource.value.entry.id === entry.id;
    if (sameEntry && attach.previewOpen.value && attach.isReplyPreview.value && attach.replyPreviewQuestion.value === questionIndex && attach.selectedReplyImage.value === imageIndex) {
      if (allowToggle) attach.stopPreview();
      return;
    }
    preparePreviewSource({ kind: "local", entry, at: entry.timestampMs });
    if (event) attach.selectReplyImage(questionIndex, imageIndex, event);
    else attach.openReplyImage(questionIndex, imageIndex);
  }

  function openLocalLinkedFile(entry: HistoryEntry, path: string, event?: LinkActivation) {
    if (event && event.detail > 1) return;
    if (event && primaryModifierPressed(event)) {
      openLocalExternalFile(path);
      return;
    }
    preparePreviewSource({ kind: "local", entry, at: entry.timestampMs }, true);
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
    preparePreviewSource(
      { kind: "local", entry, at: entry.timestampMs },
      target.kind === "linkedFile",
    );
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
  // preview item (including any in-flight async link registration) without collapsing the layout.
  watch(deps.currentPreviewOpen, (liveOpen) => {
    if (liveOpen) {
      remoteLinkNavToken++;
      remoteLinkMenuToken++;
      pendingAsyncSource = null;
      if (attach.previewOpen.value) attach.stopPreview(true);
      previewSource.value = null;
      attachmentAnnotations.reset();
    }
  }, { flush: "sync" });

  // Clear preview source after user close (× / Esc / back). Keep default flush so `stopPreview`
  // dispatches `layout(false)` while `active` is still true; in standalone popups (no delegate),
  // wait until `previewLayout.side` settles to `"closed"` so the async close transaction completes.
  watch(
    [attach.previewOpen, () => attach.previewLayout.value.side],
    ([isOpen, side]) => {
      if (isOpen) {
        pendingAsyncSource = null;
        return;
      }
      if (pendingAsyncSource && pendingAsyncSource === previewSource.value) {
        return;
      }
      if (!deps.layout && side !== "closed") return;
      pendingAsyncSource = null;
      previewSource.value = null;
      attachmentAnnotations.reset();
    },
  );

  function stopPreview(finalizing = false) {
    remoteLinkNavToken++;
    remoteLinkMenuToken++;
    pendingAsyncSource = null;
    if (attach.previewOpen.value) attach.stopPreview(finalizing);
    previewSource.value = null;
    attachmentAnnotations.reset();
  }

  const activeLocalReplyImage = computed(() => {
    const src = previewSource.value;
    if (!src || src.kind !== "local" || !attach.isReplyPreview.value) return null;
    const q = attach.replyPreviewQuestion.value;
    const ii = attach.selectedReplyImage.value;
    if (q === null || ii === null) return null;
    const scope: HistoryReplyScope = "answer";
    const path = replyPathAt(src.entry, scope, "image", q, ii);
    if (!path) return null;
    return { entryId: src.entry.id, scope, questionIndex: q, imageIndex: ii, path };
  });

  const previewPanelContext: AttachmentPanelContext = {
    ...attach,
    ownerId: previewOwnerId,
    previewOriginLabel,
    ownerProject: computed(() =>
      previewSource.value?.kind === "local" ? previewSource.value.entry.project : deps.projectPath.value,
    ),
    remote: previewIsRemote,
    remoteHostId: deps.remoteHostId,
    remoteInlineAssets: previewRemoteInlineAssets,
    remoteTodoRefs: previewRemoteTodoRefs,
    remoteAgentRefs: previewRemoteAgentRefs,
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
    replyPreviewFileActions: {
      available: computed(() => Boolean(activeLocalReplyImage.value)),
      open: () => {
        const current = activeLocalReplyImage.value;
        if (current) openLocalExternalFile(current.path);
      },
      showMenu: () => {
        const current = activeLocalReplyImage.value;
        const reqId = deps.requestId.value;
        if (!current || !reqId) return;
        const ownerId = popupHistoryReplyOwnerId(
          reqId,
          current.entryId,
          current.scope,
          "image",
          current.questionIndex,
        );
        invoke("popup_preview_menu", { requestId: ownerId, index: current.imageIndex }).catch((err) => {
          console.error("Local history reply image menu failed", err);
        });
      },
      reveal: () => {
        const current = activeLocalReplyImage.value;
        const reqId = deps.requestId.value;
        if (!current || !reqId) return;
        const ownerId = popupHistoryReplyOwnerId(
          reqId,
          current.entryId,
          current.scope,
          "image",
          current.questionIndex,
        );
        return invoke<void>("popup_preview_reveal", { requestId: ownerId, index: current.imageIndex });
      },
      onDragStart: (event) => {
        const current = activeLocalReplyImage.value;
        if (!current) {
          event.preventDefault();
          return;
        }
        void onLocalAttachmentDragStart(
          current.entryId,
          { path: current.path, name: fileNameOfPath(current.path) },
          event,
        );
      },
    },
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
      else void hydrateLocalMissingPaths(items.flatMap((turn) => (turn.kind === "local" ? [turn.entry] : [])));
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
        if (!deps.isRemote.value) {
          void hydrateLocalMissingPaths(fresh.flatMap((turn) => (turn.kind === "local" ? [turn.entry] : [])));
        }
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
    localMissingGen++;
    localLinkMenuToken++;
    remoteHistoryStatesToken++;
    remoteLinkNavToken++;
    remoteLinkMenuToken++;
    pendingAsyncSource = null;
    clearTimeout(localRefusedTimer);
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
    localMissing.value = new Set();
    localRefusedDrag.value = null;
    localBrowserError.value = null;
    localLinkedByKey.clear();
    remoteReadyPaths.value = {};
    remoteHistoryThumbs.value = {};
    attemptedRemoteThumbs.clear();
    failedWireThumbs.clear();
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
    localMissingGen++;
    localLinkMenuToken++;
    remoteHistoryStatesToken++;
    remoteLinkNavToken++;
    remoteLinkMenuToken++;
    pendingAsyncSource = null;
    clearTimeout(localRefusedTimer);
    openingPending = false;
    clearOpenLoadingTimer();
    attach.disposeAttachments();
    imageLoader.dispose();
    replyCache.clear();
    localLinkedByKey.clear();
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
    openLocalExternalFile,
    localMissing,
    localRefusedDrag,
    localBrowserError,
    isLocalPathMissing,
    dismissLocalBrowserError,
    onLocalAttachmentPointerDown,
    onLocalAttachmentDragStart,
    showLocalAttachmentMenu,
    showLocalReplyMenu,
    showLocalLinkedFileMenu,
    openRemoteAsset,
    openRemoteLinkedFile,
    openRemoteInlineBlock,
    openTodoRef,
    remoteReadyPaths,
    remoteThumbFor,
    failRemoteThumb,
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
