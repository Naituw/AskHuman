// Popup attachments and reply images: activation, keyboard focus and preview routing.
import { computed, reactive, ref, shallowReactive, shallowRef, watch, type ComputedRef, type Ref } from "vue";
import type { InlineBlockPayload } from "../../lib/wideBlocks";
import {
  attachmentsExist,
  fileIconDataUrl,
  openPath,
  popupRemoteAttachmentDownload,
  popupRemoteAttachmentFetch,
  popupRemoteAttachmentOpen,
  popupRemoteAttachmentRevealSaved,
  popupRemoteAttachmentSaveAs,
  popupRemoteAttachmentStates,
  type RemoteSavedInfo,
} from "../../lib/ipc";
import { startDrag } from "@crabnebula/tauri-plugin-drag";
import type { FileAttachment, ImageAttachment, InlineAssetRef, RemoteAttachmentRef } from "../../lib/types";
import { cachedRemoteImageUrl } from "../../lib/markdownImages";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { isMac, primaryModifierPressed } from "../../lib/platform";
import { newReadingState, useAttachmentContent, type PreviewContent } from "./useAttachmentContent";
import { useAttachmentPreview, type PreviewDelegate } from "./useAttachmentPreview";
import { useLinkedFiles } from "./useLinkedFiles";
import { useReplyImagePreview } from "./useReplyImagePreview";
import fallbackDragIcon from "../../../src-tauri/icons/32x32.png?inline";

export type PanelContent = PreviewContent | { kind: "inlineBlock"; block: InlineBlockPayload };
export type RemoteAttachmentVisualState = "remote" | "loading" | "ready" | "tooLarge" | "gone";

// The native drag plugin requires PNG even when the attached image is another format.
const FALLBACK_ICON = fallbackDragIcon;

// Drag images never participate in chip rendering. Share a bounded cache across visits in this window.
const dragIcons = new Map<string, string>();
const loadingIcons = new Set<string>();
export async function prepareDragIcon(path: string, requestId?: string) {
  if (!isMac || dragIcons.has(path) || loadingIcons.has(path)) return;
  loadingIcons.add(path);
  try {
    const icon = requestId ? await fileIconDataUrl(path, requestId) : await fileIconDataUrl(path);
    if (dragIcons.size >= 64) dragIcons.delete(dragIcons.keys().next().value!);
    dragIcons.set(path, icon);
  } catch {
    // The native drag can always use the bundled PNG.
  } finally { loadingIcons.delete(path); }
}

export function cachedDragIcon(path: string): string {
  return dragIcons.get(path) || FALLBACK_ICON;
}

export function classifyRemoteError(err: unknown): string {
  const msg = String(err ?? "").toLowerCase();
  if (
    msg.includes("toolarge") ||
    msg.includes("too_large") ||
    msg.includes("transfer limit") ||
    msg.includes("size limit")
  ) {
    return "tooLarge";
  }
  if (
    msg.includes("no longer available") ||
    msg.includes("no longer exists") ||
    msg.includes("not found") ||
    msg.includes("notfound") ||
    msg.includes("not_found") ||
    msg.includes("does not exist") ||
    msg.trim() === "gone"
  ) {
    return "missing";
  }
  return "downloadFailed";
}

function parseRemoteHistoryOwner(ownerId: string): { parentRequestId: string; assetId: string } | null {
  const prefix = "popup-remote-history:";
  if (!ownerId.startsWith(prefix)) return null;
  const rest = ownerId.slice(prefix.length);
  const sep = rest.indexOf("::");
  if (sep <= 0 || sep + 2 >= rest.length) return null;
  return { parentRequestId: rest.slice(0, sep), assetId: rest.slice(sep + 2) };
}

export function attachmentRows(files: readonly FileAttachment[]) {
  const items = files.map((file, index) => ({ file, index }));
  const imageAttachments = items.filter(({ file }) => file.isImage);
  const fileAttachments = items.filter(({ file }) => !file.isImage);
  return [
    { images: true, items: imageAttachments },
    { images: false, items: fileAttachments },
  ].filter(row => row.items.length);
}

export function visualAttachmentIndices(files: readonly FileAttachment[]) {
  return attachmentRows(files).flatMap(row => row.items.map(entry => entry.index));
}

export function useAttachments(deps: {
  attachments: ComputedRef<FileAttachment[]>;
  /** Optional override when attachments are rendered across multiple sections (e.g. note + note reply). */
  attachmentOrder?: ComputedRef<number[]>;
  /** Owner id of the attachments on show: the request id in a Popup, `history:<entry id>` in History. */
  requestId: ComputedRef<string>;
  remote?: Readonly<Ref<boolean>>;
  /** Explicit attachments followed by unique inline assets in wire order. */
  remoteAttachments?: Readonly<Ref<readonly RemoteAttachmentRef[]>>;
  remoteInlineAssets?: Readonly<Ref<ReadonlyMap<string, InlineAssetRef>>>;
  /** Optional listeners for remote session history events sharing this window's subscription. */
  onRemoteHistoryAssetReady?: (parentRequestId: string, assetId: string, exportPath: string) => void;
  onRemoteHistoryQuickLook?: (parentRequestId: string, assetId: string) => void;
  onRemoteHistorySaved?: (parentRequestId: string, assetId: string, info: RemoteSavedInfo, exportPath: string) => void;
  onRemoteHistoryActionFailed?: (parentRequestId: string, assetId: string, reason: string) => void;
  /** Optional fallback listeners for other owner ids sharing this window (e.g. history reply items or inactive local turns). */
  onOwnerQuickLook?: (ownerId: string, index: number) => void;
  onOwnerCopyPath?: (ownerId: string, index: number) => void;
  onOwnerOpenBrowser?: (ownerId: string, index: number) => void;
  onOwnerActionFailed?: (ownerId: string, index: number) => void;
  active?: Readonly<Ref<boolean>>;
  layout?: PreviewDelegate;
  mayCancelRead?: () => boolean;
  /** Event the window's own geometry controller publishes layouts on (the Popup's by default). */
  layoutEvent?: string;
  replyImages?: Readonly<Ref<ImageAttachment[][]>>;
  /** Maps a reply image to the URL to display (History keeps paths, not data URLs). */
  replyResolve?: (image: ImageAttachment) => Promise<string>;
  replyRelease?: () => void;
  replyImageElement?: (qIndex: number, index: number) => HTMLElement | null;
}) {
  const { attachments } = deps;
  const preview = useAttachmentPreview(deps.requestId, deps.active, deps.layout, deps.layoutEvent);
  const item = preview.previewItem;
  const isReplyPreview = computed(() => item.value === "reply");
  const blockItem = computed(() => typeof item.value === "object" && item.value !== null && "block" in item.value ? item.value : null);
  const todoItem = computed(() => typeof item.value === "object" && item.value !== null && "todo" in item.value ? item.value : null);
  const activeTodoId = computed(() => todoItem.value?.todo ?? null);
  const activeBlock = computed(() => blockItem.value?.block ?? null);
  const blockMode = computed({
    get: () => blockItem.value?.mode ?? false,
    set: (mode: boolean) => { if (blockItem.value) blockItem.value.mode = mode; },
  });
  const activeBlockId = computed(() => activeBlock.value?.id ?? null);
  const isInlineBlockPreview = computed(() => activeBlock.value !== null);
  const selectedFile = computed(() => typeof item.value === "number" ? item.value : null);
  // Files the text links to follow the real attachments in the owner's index space (docs/specs/popup-file-links.md).
  // `selectedFile` may point at one of them, so every lookup of "the file at an index" goes through `fileAt`.
  const linked = useLinkedFiles({
    ownerId: deps.requestId,
    remote: deps.remote,
    shown: item,
    attachmentAt: index => attachments.value[index] ?? null,
    show: preview.showPreview,
    collapse: () => stopPreview(),
    showMenu: index => showPreviewMenu(index),
  });
  const fileAt = linked.fileAt;
  const content = useAttachmentContent(deps.requestId, selectedFile, deps.active, deps.mayCancelRead);
  const reply = useReplyImagePreview(deps.replyImages ?? ref([]),
    computed(() => isReplyPreview.value && (deps.active?.value ?? true)),
    index => {
      if (index !== null) return;
      linked.forgetReply();
      if (isReplyPreview.value) stopPreview();
    }, deps.replyResolve, deps.replyRelease);
  const attachmentVisualOrder = computed(() =>
    deps.attachmentOrder ? deps.attachmentOrder.value : visualAttachmentIndices(attachments.value));
  const previewIndex = computed(() => isReplyPreview.value ? reply.index.value : selectedFile.value);
  function activateBlock(block: InlineBlockPayload, opener?: HTMLButtonElement) {
    if (block.id === activeBlockId.value && blockItem.value) {
      if (!block.htmlSelection) return stopPreview();
      blockItem.value.mode = false;
      blockItem.value.block = block;
    }
    else linked.visit(shallowReactive({ block, opener, reading: reactive(newReadingState()), mode: block.wrapped ?? block.cardView ?? false }));
  }

  /** A reference to a todo was clicked: its panel opens like a block's, and a second click closes it. */
  function activateTodo(id: string, opener?: HTMLElement) {
    if (id === activeTodoId.value) stopPreview();
    else linked.visit({ todo: id, opener });
  }

  let disposed = false;
  let menuListener: UnlistenFn | undefined;
  const focusedFile = ref<number | null>(null);
  const previewActionError = ref(false);
  const browserActionError = ref<string | null>(null);
  const browserErrorIndex = ref<number | null>(null);
  const browserOpening = ref(false);
  let browserToken = 0;

  // Remote Mac-to-Mac attachment state: materialized local export paths (for deterministic 0ms drag),
  // active silent/explicit fetches, per-index download busy/error state, and saved files.
  const remoteReadyPaths = shallowRef<Readonly<Record<number, string>>>({});
  const remoteFetching = shallowRef<ReadonlySet<number>>(new Set());
  const remoteSaved = shallowRef<Readonly<Record<number, RemoteSavedInfo>>>({});
  const remoteSavedBannerIndex = ref<number | null>(null);
  const remoteDownloadingIndices = shallowRef<ReadonlySet<number>>(new Set());
  const remoteErrors = shallowRef<Readonly<Record<number, string>>>({});
  const remoteErrorBannerIndex = ref<number | null>(null);
  const remoteDownloading = computed(() =>
    selectedFile.value !== null && remoteDownloadingIndices.value.has(selectedFile.value),
  );
  const remoteDownloadError = computed(() =>
    selectedFile.value !== null ? (remoteErrors.value[selectedFile.value] ?? null) : null,
  );
  let remoteStatesToken = 0;
  let remoteOpGen = 0;

  function setRemoteError(index: number, reason: string) {
    remoteErrors.value = { ...remoteErrors.value, [index]: reason };
    remoteErrorBannerIndex.value = index;
  }

  function clearRemoteError(index: number) {
    if (index in remoteErrors.value) {
      const next = { ...remoteErrors.value };
      delete next[index];
      remoteErrors.value = next;
    }
    if (remoteErrorBannerIndex.value === index) {
      remoteErrorBannerIndex.value = null;
    }
  }

  function setRemoteDownloading(index: number, busy: boolean, gen?: number) {
    if (busy) {
      if (!remoteDownloadingIndices.value.has(index)) {
        const next = new Set(remoteDownloadingIndices.value);
        next.add(index);
        remoteDownloadingIndices.value = next;
      }
      return;
    }
    if (disposed || (gen !== undefined && gen !== remoteOpGen)) return;
    if (remoteDownloadingIndices.value.has(index)) {
      const next = new Set(remoteDownloadingIndices.value);
      next.delete(index);
      remoteDownloadingIndices.value = next;
    }
  }

  function isRemoteDownloading(index: number): boolean {
    return remoteDownloadingIndices.value.has(index);
  }

  function markRemoteReady(index: number, exportPath: string) {
    // A new ready event can replace a failed thumbnail even at the same export path.
    remoteReadyPaths.value = { ...remoteReadyPaths.value, [index]: exportPath };
    if (remoteFetching.value.has(index)) {
      const next = new Set(remoteFetching.value);
      next.delete(index);
      remoteFetching.value = next;
    }
    clearRemoteError(index);
  }

  function markRemoteSaved(index: number, info: RemoteSavedInfo, exportPath?: string) {
    if (exportPath) markRemoteReady(index, exportPath);
    remoteSaved.value = { ...remoteSaved.value, [index]: info };
    remoteSavedBannerIndex.value = index;
    clearRemoteError(index);
  }

  async function refreshRemoteStates() {
    const id = deps.requestId.value;
    if (!deps.remote?.value || !id) {
      remoteReadyPaths.value = {};
      remoteSaved.value = {};
      remoteFetching.value = new Set();
      return;
    }
    const token = ++remoteStatesToken;
    try {
      const states = await popupRemoteAttachmentStates(id);
      if (disposed || token !== remoteStatesToken || id !== deps.requestId.value) return;
      if (states && typeof states === "object") {
        // Replace rather than merge so deleted/pruned exports are reconciled immediately.
        remoteReadyPaths.value = states.readyPaths ? { ...states.readyPaths } : {};
        remoteSaved.value = states.savedFiles ? { ...states.savedFiles } : {};
      }
    } catch {
      /* Ignore transient state queries before the remote request is active. */
    }
  }

  const remoteCachedImageUrls = shallowRef<Record<string, string>>({});
  const requestedImages = new Set<string>();
  const inlineAssetIds = computed(() => new Set(
    Array.from(deps.remoteInlineAssets?.value.values() ?? [], item => item.asset?.assetId),
  ));
  const assetIndices = computed(() => {
    const indices = new Map<string, number>();
    deps.remoteAttachments?.value.forEach(({ assetId }, index) => indices.set(assetId, index));
    for (const [index, file] of linked.files.value) indices.set(file.path, index);
    return indices;
  });
  const activeLinkPaths = computed(() => {
    const index = selectedFile.value;
    const assetId = index === null ? undefined : deps.remoteAttachments?.value[index]?.assetId;
    return assetId ? new Set([...linked.activePaths.value, assetId]) : linked.activePaths.value;
  });
  function remoteAssetStateById(assetId: string) {
    const index = assetIndices.value.get(assetId);
    return index === undefined ? null : remoteAttachmentState(index);
  }

  const stopRemoteStatesWatch = watch(
    [deps.requestId, () => !!deps.remote?.value, () => deps.active?.value ?? true],
    ([id, isRemote, visible], [oldId]) => {
      if (id !== oldId || !isRemote) {
        remoteStatesToken++;
        remoteOpGen++;
        requestedImages.clear();
        remoteCachedImageUrls.value = {};
        remoteReadyPaths.value = {};
        remoteFetching.value = new Set();
        remoteSaved.value = {};
        remoteSavedBannerIndex.value = null;
        remoteDownloadingIndices.value = new Set();
        remoteErrors.value = {};
        remoteErrorBannerIndex.value = null;
      }
      if (isRemote && visible && id) void refreshRemoteStates();
    },
    { immediate: true },
  );

  // Sync materialized export state when preview finishes loading (covers environments where the
  // ready event races or is omitted by mocks).
  const stopPreviewReadyWatch = watch(
    [() => content.previewLoading.value, () => content.previewContent.value, selectedFile],
    ([loading, previewVal, idx]) => {
      if (!deps.remote?.value || loading || idx === null || !previewVal) return;
      if (previewVal.kind === "unavailable" && (previewVal.reason === "tooLarge" || previewVal.reason === "missing" || previewVal.reason === "readFailed")) {
        return;
      }
      if (!remoteReadyPaths.value[idx]) void refreshRemoteStates();
    },
  );

  function remoteAttachmentState(index: number): RemoteAttachmentVisualState {
    if (!deps.remote?.value) return "ready";
    const meta = deps.remoteAttachments?.value?.[index];
    if (meta?.gone) return "gone";
    if (meta?.tooLarge) return "tooLarge";
    if (remoteReadyPaths.value[index]) return "ready";
    if (remoteFetching.value.has(index) || (selectedFile.value === index && content.previewLoading.value)) {
      return "loading";
    }
    return "remote";
  }

  async function fetchRemoteAttachment(index: number) {
    const id = deps.requestId.value;
    if (!deps.remote?.value || !id || disposed) return;
    const state = remoteAttachmentState(index);
    if (state === "ready" || state === "loading" || state === "tooLarge" || state === "gone") return;
    const opGen = remoteOpGen;
    clearRemoteError(index);
    const next = new Set(remoteFetching.value);
    next.add(index);
    remoteFetching.value = next;
    try {
      const res = await popupRemoteAttachmentFetch(id, index);
      if (!disposed && opGen === remoteOpGen && id === deps.requestId.value && res?.exportPath) {
        markRemoteReady(index, res.exportPath);
      }
    } catch (error) {
      if (!disposed && opGen === remoteOpGen && id === deps.requestId.value) {
        setRemoteError(index, classifyRemoteError(error));
      }
    } finally {
      if (!disposed && opGen === remoteOpGen && id === deps.requestId.value && remoteFetching.value.has(index)) {
        const cleaned = new Set(remoteFetching.value);
        cleaned.delete(index);
        remoteFetching.value = cleaned;
      }
    }
  }

  async function downloadRemoteAttachment(index = selectedFile.value) {
    const id = deps.requestId.value;
    if (!deps.remote?.value || !id || index === null || disposed || remoteDownloadingIndices.value.has(index)) return;
    const opGen = remoteOpGen;
    setRemoteDownloading(index, true);
    clearRemoteError(index);
    try {
      const res = await popupRemoteAttachmentDownload(id, index);
      if (!disposed && opGen === remoteOpGen && id === deps.requestId.value && res) {
        markRemoteSaved(index, { path: res.path, fileName: res.fileName }, res.exportPath);
      }
    } catch (error) {
      if (!disposed && opGen === remoteOpGen && id === deps.requestId.value) {
        setRemoteError(index, classifyRemoteError(error));
      }
    } finally {
      setRemoteDownloading(index, false, opGen);
    }
  }

  async function saveRemoteAttachmentAs(index = selectedFile.value) {
    const id = deps.requestId.value;
    if (!deps.remote?.value || !id || index === null || disposed || remoteDownloadingIndices.value.has(index)) return;
    const opGen = remoteOpGen;
    setRemoteDownloading(index, true);
    clearRemoteError(index);
    try {
      const res = await popupRemoteAttachmentSaveAs(id, index);
      if (!disposed && opGen === remoteOpGen && id === deps.requestId.value && res) {
        markRemoteSaved(index, { path: res.path, fileName: res.fileName }, res.exportPath);
      }
    } catch (error) {
      if (!disposed && opGen === remoteOpGen && id === deps.requestId.value) {
        setRemoteError(index, classifyRemoteError(error));
      }
    } finally {
      setRemoteDownloading(index, false, opGen);
    }
  }

  async function openRemoteAttachment(index = selectedFile.value) {
    const id = deps.requestId.value;
    if (!deps.remote?.value || !id || index === null || disposed) return;
    const opGen = remoteOpGen;
    try {
      const res = await popupRemoteAttachmentOpen(id, index);
      if (!disposed && opGen === remoteOpGen && id === deps.requestId.value && res?.exportPath) {
        markRemoteReady(index, res.exportPath);
      }
    } catch (error) {
      if (!disposed && opGen === remoteOpGen && id === deps.requestId.value) {
        setRemoteError(index, classifyRemoteError(error));
      }
    }
  }

  async function revealRemoteSaved(index = selectedFile.value) {
    const id = deps.requestId.value;
    if (!deps.remote?.value || !id || index === null) return;
    try {
      return await popupRemoteAttachmentRevealSaved(id, index);
    } catch (error) {
      if (!disposed && id === deps.requestId.value) {
        if (index in remoteSaved.value) {
          const next = { ...remoteSaved.value };
          delete next[index];
          remoteSaved.value = next;
        }
        if (remoteSavedBannerIndex.value === index) remoteSavedBannerIndex.value = null;
        setRemoteError(index, classifyRemoteError(error));
      }
    }
  }

  function dismissRemoteSavedNotice() {
    remoteSavedBannerIndex.value = null;
  }

  function dismissRemoteErrorNotice() {
    if (remoteErrorBannerIndex.value !== null) {
      clearRemoteError(remoteErrorBannerIndex.value);
    }
  }

  const stopErrorWatch = watch(
    [deps.requestId, selectedFile, reply.questionIndex, reply.index],
    ([nextId, nextIdx], [prevId]) => {
      previewActionError.value = false; browserActionError.value = null; browserErrorIndex.value = null;
      if (nextId !== prevId) {
        remoteSavedBannerIndex.value = null;
        remoteErrorBannerIndex.value = null;
      } else if (nextIdx !== null && remoteSavedBannerIndex.value !== null && remoteSavedBannerIndex.value !== nextIdx) {
        // Switching to another file in preview clears a previously viewed preview saved banner.
        remoteSavedBannerIndex.value = null;
      }
    },
  );
  const stopBrowserWatch = watch(deps.requestId, () => { browserToken++; browserOpening.value = false; }, { flush: "sync" });
  const thumbs = ref<Record<string, string>>({});
  function failThumb(path: string, event?: Event) {
    const url = thumbs.value[path];
    if (!url || (event?.target instanceof HTMLImageElement && event.target.getAttribute("src") !== url)) return;
    delete thumbs.value[path];
    if (!deps.remote?.value) return;
    const index = attachments.value.findIndex(file => file.path === path);
    const assetId = deps.remoteAttachments?.value[index]?.assetId;
    if (!assetId) return;
    requestedImages.delete(index + ":thumb");
    if (remoteCachedImageUrls.value[assetId] === url) {
      requestedImages.delete(index + ":full");
      const next = { ...remoteCachedImageUrls.value };
      delete next[assetId];
      remoteCachedImageUrls.value = next;
    }
  }
  const stopImageWatch = watch([remoteReadyPaths, assetIndices, inlineAssetIds], ([paths, indices, inline]) => {
    const id = deps.requestId.value;
    if (!deps.remote?.value || parseRemoteHistoryOwner(id)) return;
    const generation = remoteOpGen;
    function prepare(assetId: string, index: number, card?: FileAttachment) {
      const key = index + (card ? ":thumb" : ":full");
      if (requestedImages.has(key)) return;
      requestedImages.add(key);
      void cachedRemoteImageUrl(id, index, !!card).catch(() => "").then(url => {
        if (disposed || generation !== remoteOpGen || id !== deps.requestId.value) return;
        if (!url) { requestedImages.delete(key); return; }
        if (card) thumbs.value[card.path] = url;
        else remoteCachedImageUrls.value = { ...remoteCachedImageUrls.value, [assetId]: url };
      });
    }
    for (const [assetId, index] of indices) {
      if (!paths[index] || !(deps.remoteAttachments?.value[index] ?? fileAt(index))?.isImage) continue;
      // A card and an inline Markdown image can share an index but need different resolutions.
      const card = attachments.value[index];
      if (card) prepare(assetId, index, card);
      if (!card || inline.has(assetId)) prepare(assetId, index);
    }
  });
  const attRefs = ref<HTMLElement[]>([]);
  const draggingOut = ref(false);
  let suppressClickUntil = 0;

  // Attachments whose file is gone, by path. A file that was there when the request arrived may be cleaned up later (a screenshot
  // in a temp folder, say) and the system silently refuses to drag a missing file, so the list is looked at when it is shown (the
  // chips are marked) and a file is looked at once more when a drag of it starts.
  const missing = shallowRef<ReadonlySet<string>>(new Set());
  /** The attachment a drag was refused for; the line under the list says why until it times out or the owner changes. */
  const refusedDrag = ref<FileAttachment | null>(null);
  let refusedTimer: ReturnType<typeof setTimeout> | undefined;
  let missingToken = 0;
  /** The paths among `files` that are gone, or null when the look failed (a failed look says nothing about the files). */
  async function lookForMissing(files: FileAttachment[]): Promise<Set<string> | null> {
    if (deps.remote?.value) return null;
    try {
      const present = await attachmentsExist(files.map(file => file.path));
      if (!Array.isArray(present) || present.length !== files.length) return null;
      return new Set(files.filter((_, i) => present[i] === false).map(file => file.path));
    } catch { return null; }
  }
  async function refreshMissing() {
    const token = ++missingToken, files = [...attachments.value];
    if (!files.length) { if (missing.value.size) missing.value = new Set(); return; }
    const gone = await lookForMissing(files);
    if (gone && !disposed && token === missingToken) missing.value = gone;
  }
  const stopMissingWatch = watch(
    () => `${deps.requestId.value}\0${attachments.value.map(file => file.path).join("\0")}`,
    () => { clearTimeout(refusedTimer); refusedDrag.value = null; void refreshMissing(); },
    { immediate: true },
  );
  function refuseDrag(file: FileAttachment) {
    clearTimeout(refusedTimer);
    refusedDrag.value = file;
    refusedTimer = setTimeout(() => { refusedDrag.value = null; }, 6000);
  }

  function setAttRef(el: Element | null, i: number) {
    if (el) attRefs.value[i] = el as HTMLElement;
  }
  function showDirect(item: number | "reply") {
    linked.cancelPending();
    preview.showPreview(item);
  }
  function selectFile(index: number, event?: MouseEvent) {
    // Respond immediately to the first click; additional clicks in the same gesture do nothing.
    if (Date.now() < suppressClickUntil || (event && event.detail > 1)) return;
    focusedFile.value = index;
    // ⌘ (macOS) / Ctrl: the original file in the system's default program, like Enter on the chip; the panel stays as it is.
    if (event && primaryModifierPressed(event)) {
      if (deps.remote?.value) return;
      const file = fileAt(index);
      if (file) openFile(file);
      return;
    }
    if (selectedFile.value === index) stopPreview();
    else showDirect(index);
  }
  function showPreview(index: number) {
    if (isReplyPreview.value) {
      if (reply.questionIndex.value !== null && reply.select(reply.questionIndex.value, index)) showDirect("reply");
    } else if (index >= 0 && index < attachments.value.length) showDirect(index);
  }
  function showQuestionPreview(index: number) {
    // The menu's quick look names a linked file by its index too: `fileAt` knows the ones this window registered.
    if (index < 0 || !fileAt(index)) return;
    showDirect(index);
  }
  function selectReplyImage(qIndex: number, index: number, event?: MouseEvent) {
    if (event && event.detail > 1) return;
    if (isReplyPreview.value && preview.previewOpen.value && reply.questionIndex.value === qIndex && reply.index.value === index) stopPreview();
    else if (reply.select(qIndex, index)) showDirect("reply");
  }
  /** Non-toggling opener used when jumping from the unified annotations drawer. */
  function openAttachment(index: number) {
    if (index >= 0 && index < attachments.value.length) {
      focusedFile.value = index;
      showDirect(index);
    }
  }
  function openLinkedFile(path: string) {
    linked.activate(path, { detail: 1, metaKey: false, ctrlKey: false }, false, false);
  }
  function openReplyImage(qIndex: number, index: number) {
    if (reply.select(qIndex, index)) showDirect("reply");
  }
  function openFile(file: FileAttachment) {
    if (deps.remote?.value) return;
    openPath(file.path).catch(() => {});
  }
  const primaryBrowser = computed(() => content.previewContent.value?.kind === "markdown" && !content.currentReadingState.value?.raw);
  async function openBrowser(index = selectedFile.value) {
    if (deps.remote?.value) return;
    if (index === null || !fileAt(index) || disposed || browserOpening.value) return;
    const id = deps.requestId.value, token = ++browserToken;
    browserActionError.value = null; browserOpening.value = true;
    try {
      await invoke<void>("popup_preview_open_browser", { requestId: id, index });
    } catch (error) {
      if (!disposed && token === browserToken && id === deps.requestId.value) {
        browserErrorIndex.value = index;
        browserActionError.value = ["limit", "encoding", "readFailed", "unsupported"].includes(String(error)) ? String(error) : "browserFailed";
      }
    } finally { if (!disposed && token === browserToken) browserOpening.value = false; }
  }
  function openPreviewFile() {
    if (primaryBrowser.value) void openBrowser();
    else if (previewFile.value) openFile(previewFile.value);
  }
  function stopPreview(finalizing = false) {
    const i = selectedFile.value;
    const replyTarget = isReplyPreview.value && reply.questionIndex.value !== null
      ? deps.replyImageElement?.(reply.questionIndex.value, reply.index.value)
      : null;
    const origin = blockItem.value ?? linked.previousBlock();
    const todoOpener = todoItem.value?.opener;
    const focus = document.activeElement;
    const returnFocus = !finalizing && (focus?.closest(".attachment-preview") || (origin && focus === document.body));
    linked.cancelPending();
    preview.stopPreview(finalizing);
    // The focus goes back to the opener, but the page stays where the reader scrolled to while the preview was open.
    if (returnFocus) {
      const blockTarget = origin?.opener?.isConnected ? origin.opener : origin
        ? document.querySelector<HTMLButtonElement>(
          `.markdown-body[data-block-owner="${CSS.escape(deps.requestId.value)}"] [data-block-id="${CSS.escape(origin.block.id)}"] .blk-expand`,
        ) : null;
      // A todo on show goes back to its own chip, even when a block was on show before it.
      if (todoOpener?.isConnected) todoOpener.focus({ preventScroll: true });
      else if (blockTarget) blockTarget.focus({ preventScroll: true });
      else if (replyTarget) replyTarget.focus({ preventScroll: true });
      else if (i !== null) attRefs.value[i]?.focus({ preventScroll: true });
    }
  }
  function onBackgroundClick(_: MouseEvent) { /* Reading remains active while answering. */ }
  function handleAttachmentKey(e: KeyboardEvent): boolean {
    if (e.isComposing || e.keyCode === 229 || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return false;
    if (e.key === "Escape" && preview.previewOpen.value) {
      stopPreview(); e.preventDefault(); return true;
    }
    const target = e.target instanceof Element ? e.target : document.activeElement;
    const replyItem = target?.closest<HTMLElement>(".thumb-preview");
    if (replyItem) {
      const q = Number(replyItem.dataset.questionIndex), i = Number(replyItem.dataset.imageIndex);
      const count = deps.replyImages?.value[q]?.length ?? 0;
      if (!count || !["ArrowRight", "ArrowDown", "ArrowLeft", "ArrowUp"].includes(e.key)) return false;
      const next = Math.max(0, Math.min(count - 1, i + (["ArrowRight", "ArrowDown"].includes(e.key) ? 1 : -1)));
      if (reply.select(q, next)) {
        showDirect("reply");
        deps.replyImageElement?.(q, next)?.focus();
      }
      e.preventDefault(); return true;
    }
    const item = target?.closest(".attachment");
    const toolbar = target?.closest(".attachment-preview-toolbar");
    if (!item && !toolbar) return false;
    // Let a focused inner cloud-download button handle Enter/Space natively without opening preview.
    if (item && target?.closest("button.att-icon-action") && (e.key === "Enter" || e.key === " ")) {
      return false;
    }
    const i = item ? Number((item as HTMLElement).dataset.attachmentIndex) : previewIndex.value;
    const count = item || !isReplyPreview.value ? attachments.value.length : reply.items.value.length;
    if (i === null || !Number.isInteger(i) || i < 0 || i >= count) return false;
    focusedFile.value = i;
    if (item && e.key === "Enter") {
      if (deps.remote?.value) selectFile(i);
      else openFile(attachments.value[i]);
    }
    else if (item && e.key === " ") selectFile(i);
    else if (e.key === "ArrowRight" || e.key === "ArrowLeft" || (item && (e.key === "ArrowDown" || e.key === "ArrowUp"))) {
      const step = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : -1;
      const order = !item && isReplyPreview.value ? reply.items.value.map((_, index) => index)
        : attachmentVisualOrder.value;
      const next = order[order.indexOf(i) + step] ?? i;
      if (item) { focusedFile.value = next; attRefs.value[next]?.focus(); }
      if (item) showQuestionPreview(next); else showPreview(next);
    } else return false;
    e.preventDefault(); return true;
  }
  function formatBytes(n: number): string {
    if (n < 1024) return `${n} B`;
    if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
    return `${(n / (1024 * 1024)).toFixed(1)} MB`;
  }
  async function loadThumbs() {
    const requestId = deps.requestId.value;
    let budget = 0;
    const pending = attachments.value
      .map((file, index) => ({ file, index }))
      .filter(({ file }) => !thumbs.value[file.path]);
    if (!pending.length) return;
    // Fetch thumbnails with bounded concurrency (4) instead of a serial IPC waterfall.
    const concurrency = Math.min(4, pending.length);
    let cursor = 0;
    const worker = async () => {
      while (cursor < pending.length) {
        if (disposed || budget >= 8 * 1024 * 1024) return;
        const { file, index } = pending[cursor++];
        if (thumbs.value[file.path]) continue;
        try {
          const url = await invoke<string | null>("popup_preview_thumbnail", { requestId, index });
          if (disposed || requestId !== deps.requestId.value) return;
          if (url && !thumbs.value[file.path] && budget + url.length * 2 <= 8 * 1024 * 1024) {
            thumbs.value[file.path] = url;
            budget += url.length * 2;
          }
        } catch { /* Keep the generic icon. */ }
      }
    };
    await Promise.all(Array.from({ length: concurrency }, worker));
  }
  function onAttachmentPointerDown(event: PointerEvent) {
    const chip = (event.target as Element).closest<HTMLElement>(".attachment[data-attachment-index]");
    if (!chip) return;
    const idx = Number(chip.dataset.attachmentIndex);
    if (deps.remote?.value) {
      const exportPath = remoteReadyPaths.value[idx];
      if (exportPath) void prepareDragIcon(exportPath);
      return;
    }
    const file = attachments.value[idx];
    if (file && !missing.value.has(file.path)) void prepareDragIcon(file.path);
  }
  function onAttachmentContextMenu(_file: FileAttachment, i: number, e: MouseEvent) {
    e.preventDefault();
    focusedFile.value = i;
    showPreviewMenu(i);
  }
  function showPreviewMenu(index = selectedFile.value) {
    if (index !== null) invoke("popup_preview_menu", { requestId: deps.requestId.value, index }).catch(error => console.error("Attachment menu failed", error));
  }
  function revealFile(index = selectedFile.value) {
    if (deps.remote?.value) return revealRemoteSaved(index);
    if (index !== null) return invoke<void>("popup_preview_reveal", { requestId: deps.requestId.value, index });
  }
  async function initAttachmentPreviewListeners() {
    const [, off, copyOff, errorOff, browserOff, remoteReadyOff, remoteSavedOff] = await Promise.all([
      preview.initPreviewLayout(),
      listen<{ requestId: string; index: number }>("popup-preview-show", e => {
        if (disposed) return;
        if ((deps.active?.value ?? true) && e.payload.requestId === deps.requestId.value) {
          showQuestionPreview(e.payload.index);
          return;
        }
        if (deps.onRemoteHistoryQuickLook) {
          const parsed = parseRemoteHistoryOwner(e.payload.requestId);
          if (parsed) {
            deps.onRemoteHistoryQuickLook(parsed.parentRequestId, parsed.assetId);
            return;
          }
        }
        deps.onOwnerQuickLook?.(e.payload.requestId, e.payload.index);
      }),
      listen<{ requestId: string; index: number }>("popup-preview-copy-path", e => {
        if (disposed) return;
        if ((deps.active?.value ?? true) && e.payload.requestId === deps.requestId.value) {
          const file = fileAt(e.payload.index);
          if (file) void navigator.clipboard.writeText(file.path).catch(() => {});
          return;
        }
        deps.onOwnerCopyPath?.(e.payload.requestId, e.payload.index);
      }),
      listen<{ requestId: string; index: number; reason?: string }>("popup-preview-action-failed", e => {
        if (disposed) return;
        if (deps.onRemoteHistoryActionFailed) {
          const parsed = parseRemoteHistoryOwner(e.payload.requestId);
          if (parsed) {
            deps.onRemoteHistoryActionFailed(
              parsed.parentRequestId,
              parsed.assetId,
              classifyRemoteError(e.payload.reason),
            );
          }
        }
        if (e.payload.requestId !== deps.requestId.value) {
          deps.onOwnerActionFailed?.(e.payload.requestId, e.payload.index);
          return;
        }
        if (deps.remote?.value) {
          setRemoteError(e.payload.index, classifyRemoteError(e.payload.reason));
        } else if ((deps.active?.value ?? true) && e.payload.index === selectedFile.value) {
          previewActionError.value = true;
        }
      }),
      listen<{ requestId: string; index: number }>("popup-preview-open-browser", e => {
        if (disposed) return;
        if ((deps.active?.value ?? true) && e.payload.requestId === deps.requestId.value) {
          void openBrowser(e.payload.index);
          return;
        }
        deps.onOwnerOpenBrowser?.(e.payload.requestId, e.payload.index);
      }),
      listen<{
        requestId: string;
        parentRequestId?: string;
        assetId?: string;
        index: number;
        exportPath: string;
      }>("popup-remote-attachment-ready", e => {
        if (disposed || !e.payload.exportPath) return;
        if (e.payload.requestId === deps.requestId.value) {
          markRemoteReady(e.payload.index, e.payload.exportPath);
        }
        if (e.payload.parentRequestId && e.payload.assetId) {
          deps.onRemoteHistoryAssetReady?.(e.payload.parentRequestId, e.payload.assetId, e.payload.exportPath);
        }
      }),
      listen<{ requestId: string; index: number; path: string; fileName: string; exportPath: string }>("popup-remote-attachment-saved", e => {
        if (disposed) return;
        if (e.payload.requestId === deps.requestId.value) {
          markRemoteSaved(
            e.payload.index,
            { path: e.payload.path, fileName: e.payload.fileName },
            e.payload.exportPath,
          );
        }
        if (deps.onRemoteHistorySaved) {
          const parsed = parseRemoteHistoryOwner(e.payload.requestId);
          if (parsed) {
            deps.onRemoteHistorySaved(
              parsed.parentRequestId,
              parsed.assetId,
              { path: e.payload.path, fileName: e.payload.fileName },
              e.payload.exportPath,
            );
          }
        }
      }),
    ]);
    const offs = [off, copyOff, errorOff, browserOff, remoteReadyOff, remoteSavedOff];
    if (disposed) {
      offs.forEach(fn => fn());
    } else {
      const previous = menuListener;
      menuListener = () => {
        previous?.();
        offs.forEach(fn => fn());
      };
    }
  }
  const stopRequest = watch(deps.requestId, () => {
    if (isReplyPreview.value || isInlineBlockPreview.value || activeTodoId.value !== null) preview.stopPreview(true);
    reply.reset();
  }, { flush: "sync" });
  function disposeAttachments() {
    disposed = true; browserToken++; missingToken++; remoteStatesToken++; clearTimeout(refusedTimer); stopMissingWatch();
    stopImageWatch(); stopRemoteStatesWatch(); stopPreviewReadyWatch();
    stopRequest(); reply.dispose(); stopBrowserWatch(); stopErrorWatch(); menuListener?.(); linked.disposeLinked();
    content.disposeContent(); preview.disposePreview();
  }
  async function onAttachmentDragStart(file: FileAttachment, e: DragEvent, explicitIndex?: number) {
    e.preventDefault();
    if (deps.remote?.value) {
      const elIdx = (e.currentTarget as HTMLElement | null)?.dataset?.attachmentIndex;
      const idx = explicitIndex ?? (elIdx !== undefined ? Number(elIdx) : selectedFile.value);
      const exportPath = idx !== null && Number.isInteger(idx) && idx >= 0 ? remoteReadyPaths.value[idx] : undefined;
      if (!exportPath) return;
      suppressClickUntil = Date.now() + 500;
      draggingOut.value = true;
      void prepareDragIcon(exportPath);
      startDrag({ item: [exportPath], icon: cachedDragIcon(exportPath) }, () => {
        suppressClickUntil = Date.now() + 300;
        setTimeout(() => (draggingOut.value = false), 300);
      }).catch(error => {
        draggingOut.value = false;
        console.error("Remote attachment drag failed", error);
        void refreshRemoteStates();
      });
      return;
    }
    suppressClickUntil = Date.now() + 500;
    // A file marked gone is refused at once; any other is looked at again, since it may have gone after the list was checked.
    if (!missing.value.has(file.path)) {
      const gone = await lookForMissing([file]);
      if (gone?.has(file.path)) missing.value = new Set([...missing.value, file.path]);
    }
    if (missing.value.has(file.path)) { refuseDrag(file); return; }
    draggingOut.value = true;
    // A preview drag can start without a chip press. Never hold the drag for Finder.
    void prepareDragIcon(file.path);
    startDrag({ item: [file.path], icon: cachedDragIcon(file.path) }, () => {
      suppressClickUntil = Date.now() + 300;
      setTimeout(() => (draggingOut.value = false), 300);
    }).catch(error => { draggingOut.value = false; console.error("Attachment drag failed", error); });
  }
  const previewFile = computed(() => selectedFile.value === null ? null : fileAt(selectedFile.value));
  const browserErrorFile = computed(() => browserErrorIndex.value === null ? null : fileAt(browserErrorIndex.value));
  return {
    ...preview, ...content, previewIndex, attachmentVisualOrder, activateBlock, activeBlock, activeBlockId, blockMode, isInlineBlockPreview, activeTodoId, activateTodo, showPreview, stopPreview, showPreviewMenu, revealFile, selectedFile, focusedFile, previewFile, previewActionError,
    remoteCachedImageUrls, remoteAssetStateById, visitRemoteDocumentImage: linked.visitRemoteDocumentImage,
    remoteReadyPaths, remoteFetching, remoteSaved, remoteSavedBannerIndex,
    remoteDownloading, remoteDownloadingIndices, isRemoteDownloading,
    remoteDownloadError, remoteErrors, remoteErrorBannerIndex,
    remoteAttachmentState, fetchRemoteAttachment, downloadRemoteAttachment, saveRemoteAttachmentAs, openRemoteAttachment, revealRemoteSaved, dismissRemoteSavedNotice, dismissRemoteErrorNotice,
    fileAt, isLinkedPreview: linked.isLinkedPreview, canGoBack: linked.canGoBack, goBack: linked.goBack,
    activateLink: linked.activate, showLinkMenu: linked.showLinkMenu, activeLinkPaths,
    isReplyPreview, selectReplyImage, openAttachment, openLinkedFile, openReplyImage, replyPreviewQuestion: reply.questionIndex,
    selectedReplyImage: computed(() => isReplyPreview.value && preview.previewOpen.value ? reply.index.value : null),
    previewName: computed(() => activeBlock.value?.title ?? (isReplyPreview.value ? reply.image.value?.filename : previewFile.value?.name)),
    previewCount: computed(() => isReplyPreview.value ? reply.items.value.length : attachments.value.length),
    previewKey: computed(() => activeBlockId.value ?? (activeTodoId.value !== null ? `todo-${activeTodoId.value}` : isReplyPreview.value ? reply.key.value : `question-${selectedFile.value}`)),
    panelContent: computed<PanelContent | null>(() => activeBlock.value ? { kind: "inlineBlock", block: activeBlock.value }
      : isReplyPreview.value ? reply.content.value : content.previewContent.value),
    panelLoading: computed(() => !isInlineBlockPreview.value && (isReplyPreview.value ? reply.loading.value : content.previewLoading.value)),
    panelReadingState: computed(() => blockItem.value?.reading ?? (isReplyPreview.value ? reply.readingState.value : content.currentReadingState.value)),
    thumbs, failThumb, draggingOut, missing, refusedDrag, setAttRef, selectFile, openFile, openBrowser, openPreviewFile, primaryBrowser, browserOpening, browserActionError, browserErrorIndex, browserErrorFile, onBackgroundClick,
    handleAttachmentKey, formatBytes, loadThumbs, onAttachmentPointerDown, onAttachmentContextMenu, onAttachmentDragStart,
    initAttachmentPreviewListeners, disposeAttachments,
  };
}
