// Attachment preview for the History window (docs/specs/popup-attachment-preview-panel.md §10).
//
// The window has one preview controller for whichever entry is on screen. Its owner id is `history:<entry id>`:
// the backend resolves the files from the history record by that id, so no path ever comes from this side. The
// panel, the reading state and the native system preview are the Popup's own, driven through useAttachments.
import { computed, inject, onBeforeUnmount, onMounted, provide, ref, shallowRef, watch, type InjectionKey, type Ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { startDrag } from "@crabnebula/tauri-plugin-drag";
import { attachmentsExist, openPath } from "../../lib/ipc";
import { createLocalImageLoader } from "../../lib/localImageUrls";
import type { HtmlFindKey } from "../../lib/htmlFind";
import type { FileAttachment, HistoryEntry, ImageAttachment, InlineAssetRef } from "../../lib/types";
import { draftOf, shownReplies } from "../../lib/history";
import {
  classifyBrowserOpenError,
  fileNameOfPath,
  HISTORY_OWNER_PREFIX,
  historyOwnerId,
  historyReplyOwnerId,
  parseHistoryReplyOwner,
  probeMissingPaths,
  replyPathAt,
  type HistoryReplyKind,
  type HistoryReplyScope,
} from "../../lib/historyAttachmentOwner";
import { htmlPreviewOf } from "../../lib/wideBlocks";
import type { AttachmentPanelContext } from "../popup/attachmentPanelContext";
import { HISTORY_LAYOUT_EVENT } from "../popup/useAttachmentPreview";
import { useAttachmentAnnotations } from "../popup/useAttachmentAnnotations";
import { cachedDragIcon, prepareDragIcon, useAttachments, visualAttachmentIndices } from "../popup/useAttachments";
import { useHistoryFind } from "./useHistoryFind";

/** Owner ids of history entries start with this; the backend tells them from Popup request ids by it. */
export { HISTORY_OWNER_PREFIX, historyOwnerId, historyReplyOwnerId };

/** Below this width of the main region the entry list steps aside, leaving the detail and the panel. */
export const LIST_COLLAPSE_BELOW = 560;

function fileName(path: string): string {
  return fileNameOfPath(path);
}

function replyPathsOf(entry: HistoryEntry | null): string[] {
  if (!entry || entry.remote) return [];
  return Array.from(
    new Set([
      ...entry.answers.flatMap((answer) => [...answer.images, ...answer.files]),
      ...(draftOf(entry)?.answers ?? []).flatMap((answer) => [...answer.images, ...answer.files]),
    ]),
  ).filter(Boolean);
}

/**
 * Reply images as the preview controller sees them. The history keeps paths, so `data` carries the path and
 * `replyResolve` maps it to a display URL. The objects are kept per (question, position, path): the controller
 * tracks the selected image by identity, so a reload of the same entry must hand back the same objects.
 */
function replyImagesOf(entry: HistoryEntry | null, cache: Map<string, ImageAttachment>): ImageAttachment[][] {
  if (!entry || entry.remote) return [];
  return shownReplies(entry).map((answer, q) => answer.images.map((path, i) => {
    const key = `${q}\u0000${i}\u0000${path}`;
    let image = cache.get(key);
    if (!image) { image = { data: path, mediaType: "", filename: fileName(path) }; cache.set(key, image); }
    return image;
  }));
}

interface NativeKey {
  requestId: string; index: number; key: string; metaKey: boolean;
  shiftKey?: boolean; ctrlKey?: boolean; altKey?: boolean;
  /** What is selected in the native view, when it reports ⌘F. */
  selection?: string;
}

export function useHistoryPreview(deps: {
  /** The entry on screen, or null. */
  entry: Readonly<Ref<HistoryEntry | null>>;
  /** A window-level overlay (the delete confirmation) is up: keys and the native view yield to it. */
  blocked: Readonly<Ref<boolean>>;
  /** The pane that scrolls the record: the find searches and paints inside it. */
  contentRef: Readonly<Ref<HTMLElement | null>>;
  /** An asynchronously loaded panel can take find focus once its input can mount. */
  panelReady?: Readonly<Ref<boolean>>;
}) {
  // The preview follows this, not `deps.entry`: it moves to a new entry only after the panel has collapsed.
  const owner = shallowRef<HistoryEntry | null>(deps.entry.value);
  const ownerId = computed(() => historyOwnerId(owner.value?.id));
  const isRemote = computed(() => Boolean(owner.value?.remote));
  const remoteHostId = computed(() => owner.value?.remote?.hostId ?? "");
  const remoteHostName = computed(() => owner.value?.remote?.hostName || owner.value?.remote?.hostId || "");
  const remoteInlineAssets = computed<ReadonlyMap<string, InlineAssetRef>>(() => {
    const map = new Map<string, InlineAssetRef>();
    for (const item of owner.value?.remote?.inlineAssets ?? []) {
      for (const key of item.refKeys ?? []) map.set(key, item);
    }
    return map;
  });
  // Remote asset IDs belong only to the read-only detail, never to the file preview controller.
  // The backend lists the files of a history record in this order: the Agent's, then those of a reply to a note.
  const attachments = computed<FileAttachment[]>(() => isRemote.value ? [] : [
    ...(owner.value?.message.files ?? []),
    ...(owner.value?.noteReply?.attachments ?? []),
  ]);
  const replyCache = new Map<string, ImageAttachment>();
  const replyImages = shallowRef<ImageAttachment[][]>(replyImagesOf(owner.value, replyCache));
  const loader = createLocalImageLoader();
  let disposed = false;

  // Missing-file tracking, drag refusal, and browser-open errors for reply & draft attachments.
  const missingReplyPaths = shallowRef<ReadonlySet<string>>(new Set());
  const refusedReplyDrag = ref<{ path: string; name: string } | null>(null);
  const replyBrowserError = ref<{ path: string; name: string; reason: string } | null>(null);
  let refusedReplyTimer: ReturnType<typeof setTimeout> | undefined;
  let missingReplyToken = 0;
  let replySuppressClickUntil = 0;

  async function refreshMissingReplyPaths(entry: HistoryEntry | null) {
    const token = ++missingReplyToken;
    const paths = replyPathsOf(entry);
    if (!paths.length) {
      if (missingReplyPaths.value.size) missingReplyPaths.value = new Set();
      return;
    }
    try {
      const gone = await probeMissingPaths(paths, (batch) => attachmentsExist(batch));
      if (disposed || token !== missingReplyToken || !gone) {
        return;
      }
      missingReplyPaths.value = gone;
    } catch {
      /* A failed probe says nothing about whether the files exist. */
    }
  }

  function isReplyPathMissing(path: string): boolean {
    return missingReplyPaths.value.has(path);
  }

  function refuseReplyDrag(path: string) {
    clearTimeout(refusedReplyTimer);
    refusedReplyDrag.value = { path, name: fileName(path) };
    refusedReplyTimer = setTimeout(() => { refusedReplyDrag.value = null; }, 6000);
  }

  function dismissReplyBrowserError() {
    replyBrowserError.value = null;
  }

  function onReplyPointerDown(path: string) {
    if (owner.value?.remote || missingReplyPaths.value.has(path)) return;
    void prepareDragIcon(path);
  }

  async function onReplyDragStart(path: string, event: DragEvent) {
    event.preventDefault();
    if (owner.value?.remote) return;
    const entryId = owner.value?.id;
    replySuppressClickUntil = Date.now() + 500;
    if (!missingReplyPaths.value.has(path)) {
      try {
        const present = await attachmentsExist([path]);
        if (disposed || owner.value?.id !== entryId) return;
        if (Array.isArray(present) && present.length === 1 && present[0] === false) {
          missingReplyPaths.value = new Set([...missingReplyPaths.value, path]);
        }
      } catch {
        if (disposed || owner.value?.id !== entryId) return;
        /* A failed check never blocks dragging a path that may still exist. */
      }
    }
    if (disposed || owner.value?.id !== entryId) return;
    if (missingReplyPaths.value.has(path)) {
      refuseReplyDrag(path);
      return;
    }
    void prepareDragIcon(path);
    startDrag({ item: [path], icon: cachedDragIcon(path) }, () => {
      replySuppressClickUntil = Date.now() + 300;
    }).catch((error) => {
      console.error("History reply attachment drag failed", error);
    });
  }

  function onReplyContextMenu(
    scope: HistoryReplyScope,
    kind: HistoryReplyKind,
    questionIndex: number,
    itemIndex: number,
    event: MouseEvent,
  ) {
    event.preventDefault();
    const entry = owner.value;
    if (!entry || entry.remote) return;
    const replyOwner = historyReplyOwnerId(entry.id, scope, kind, questionIndex);
    invoke("popup_preview_menu", { requestId: replyOwner, index: itemIndex }).catch((error) => {
      console.error("History reply attachment menu failed", error);
    });
  }

  function openReplyFile(path: string, event?: MouseEvent) {
    if (event && (Date.now() < replySuppressClickUntil || event.detail > 1)) return;
    if (owner.value?.remote) return;
    openPath(path).catch(() => {});
  }

  function openReplyImageClick(questionIndex: number, imageIndex: number, event?: MouseEvent) {
    if (event && (Date.now() < replySuppressClickUntil || event.detail > 1)) return;
    attach.selectReplyImage(questionIndex, imageIndex, event);
  }

  const attachmentOrder = computed<number[]>(() => {
    if (isRemote.value) return [];
    const messageFiles = owner.value?.message.files ?? [];
    const replyFiles = owner.value?.noteReply?.attachments ?? [];
    return [
      ...visualAttachmentIndices(messageFiles),
      ...visualAttachmentIndices(replyFiles).map((i) => i + messageFiles.length),
    ];
  });
  const attach = useAttachments({
    attachments,
    attachmentOrder,
    requestId: ownerId,
    layoutEvent: HISTORY_LAYOUT_EVENT,
    replyImages,
    replyResolve: image => loader.load(image.data),
    replyImageElement: (q, i) => document.querySelector<HTMLElement>(`.thumb-preview[data-question-index="${q}"][data-image-index="${i}"]`),
    onOwnerQuickLook: (rawOwnerId, index) => {
      const entry = owner.value;
      if (disposed || !entry || entry.remote) return;
      const parsed = parseHistoryReplyOwner(rawOwnerId);
      if (!parsed || parsed.entryId !== entry.id) return;
      if (parsed.kind === "image") {
        attach.openReplyImage(parsed.questionIndex, index);
        return;
      }
      const path = replyPathAt(entry, parsed.scope, "file", parsed.questionIndex, index);
      if (path) attach.openLinkedFile(path);
    },
    onOwnerCopyPath: (rawOwnerId, index) => {
      const entry = owner.value;
      if (disposed || !entry || entry.remote) return;
      const parsed = parseHistoryReplyOwner(rawOwnerId);
      if (!parsed || parsed.entryId !== entry.id) return;
      const path = replyPathAt(entry, parsed.scope, parsed.kind, parsed.questionIndex, index);
      if (path) void navigator.clipboard.writeText(path).catch(() => {});
    },
    onOwnerOpenBrowser: (rawOwnerId, index) => {
      const entry = owner.value;
      if (disposed || !entry || entry.remote) return;
      const parsed = parseHistoryReplyOwner(rawOwnerId);
      if (!parsed || parsed.entryId !== entry.id) return;
      const path = replyPathAt(entry, parsed.scope, parsed.kind, parsed.questionIndex, index);
      if (!path) return;
      const entryId = entry.id;
      replyBrowserError.value = null;
      void invoke<void>("popup_preview_open_browser", { requestId: rawOwnerId, index }).catch((error) => {
        if (!disposed && owner.value?.id === entryId) {
          replyBrowserError.value = {
            path,
            name: fileName(path),
            reason: classifyBrowserOpenError(error),
          };
        }
      });
    },
    onOwnerActionFailed: (rawOwnerId, index) => {
      const current = activeReplyImage.value;
      if (disposed || !current) return;
      const expected = historyReplyOwnerId(
        current.entryId,
        current.scope,
        "image",
        current.questionIndex,
      );
      if (rawOwnerId === expected && index === current.imageIndex) {
        attach.previewActionError.value = true;
      }
    },
  });

  // Read-only replay controller for attachment/image annotations recorded in History (spec P4).
  const attachmentAnnotations = useAttachmentAnnotations({
    enabled: ref(false),
    readonly: true,
    onOpenTarget: (target) => {
      if (isRemote.value && target.kind !== "inlineHtml") return;
      if (target.kind === "attachment") {
        const idx =
          target.index !== undefined
            ? target.index
            : target.path
              ? attachments.value.findIndex((f) => f.path === target.path)
              : -1;
        if (idx >= 0) attach.openAttachment(idx);
      } else if (target.kind === "linkedFile") {
        attach.openLinkedFile(target.path);
      } else if (target.kind === "replyImage" && target.imageIndex !== undefined) {
        attach.openReplyImage(target.questionIndex, target.imageIndex);
      } else if (target.kind === "inlineHtml") {
        const el = document.querySelector<HTMLElement>(`[data-html-block-index="${target.blockIndex}"]`);
        const source = el?.querySelector("pre code")?.textContent ?? el?.querySelector("pre")?.textContent ?? "";
        if (el && source) {
          attach.activateBlock({
            id: el.dataset.blockId || `inline-html-${target.blockIndex}`,
            kind: "html",
            title: target.label || `HTML preview #${target.blockIndex + 1}`,
            language: "html",
            text: source,
            blockIndex: target.blockIndex,
            htmlPreview: htmlPreviewOf(el),
          });
        }
      }
    },
  });
  function syncEntryAnnotations(entry: HistoryEntry | null) {
    attachmentAnnotations.reset();
    const groups = entry?.attachmentAnnotations?.length
      ? entry.attachmentAnnotations
      : entry?.draft?.attachmentAnnotations;
    if (groups?.length) attachmentAnnotations.restoreFromGroups(groups);
  }
  syncEntryAnnotations(owner.value);

  // Another entry means another owner id. Collapse first, while the panel still belongs to the old owner, so
  // that the window releases its layout under the id it was opened with; the new entry always starts closed.
  // (A reloaded copy of the same entry just swaps the record: the open preview stays where it is.)
  watch(deps.entry, next => {
    if (next?.id !== owner.value?.id) {
      if (attach.previewOpen.value) attach.stopPreview();
      owner.value = next;
      replyCache.clear();
      loader.reset();
      clearTimeout(refusedReplyTimer);
      refusedReplyDrag.value = null;
      replyBrowserError.value = null;
    } else owner.value = next;
    replyImages.value = replyImagesOf(next, replyCache);
    syncEntryAnnotations(next);
  }, { flush: "sync" });

  watch(
    () => `${owner.value?.id ?? ""}\0${replyPathsOf(owner.value).join("\0")}`,
    () => {
      void refreshMissingReplyPaths(owner.value);
    },
    { immediate: true },
  );

  // In-page find over the record on screen and, through the panel, over the attachment on show.
  const find = useHistoryFind({
    contentRef: deps.contentRef,
    record: deps.entry,
    recordId: computed(() => deps.entry.value?.id ?? null),
    previewOpen: computed(() => attach.previewOpen.value && (deps.panelReady?.value ?? true)),
    previewKey: attach.previewKey,
  });

  // The find takes its shortcuts first: with its bar open, Escape closes the bar before it closes the panel.
  function onKeydown(e: KeyboardEvent) {
    if (deps.blocked.value) return;
    if (deps.entry.value && find.handleFindKeydown(e)) return;
    attach.handleAttachmentKey(e);
  }

  // A find shortcut typed inside an HTML card in the record never reaches the window's key handler: the card
  // forwards it, and it is acted on as long as the window takes keys at all.
  function onFindFrameKey(event: Event) {
    if (deps.blocked.value || !deps.entry.value) return;
    const { key, selection } = (event as CustomEvent<{ key: HtmlFindKey; selection: string }>).detail;
    find.handleFrameKey(key, selection);
  }

  // The native system preview owns the keyboard while it is focused; the backend forwards the few keys the
  // page cares about. Escape closes the panel and ⌘W closes the window, as everywhere else.
  let unlistenNativeKey: UnlistenFn | undefined;
  async function initNativeKeys() {
    const off = await listen<NativeKey>("popup-preview-native-key", event => {
      const key = event.payload;
      if (disposed || deps.blocked.value) return;
      if (key.requestId !== ownerId.value || key.index !== attach.previewIndex.value || attach.previewContent.value?.kind !== "native") return;
      // Whatever is typed or clicked in the native view makes the attachment the region ⌘F searches.
      find.noteFindRegion("attachment");
      if (key.key === "interaction") return;
      if (key.key === "w" && key.metaKey) void getCurrentWebviewWindow().close();
      else if (key.key === "f" && key.metaKey && !key.altKey && !key.shiftKey) find.openFind(true, "attachment", key.selection);
      else if (key.key === "f" || key.key === "g" || key.key === "Escape") {
        onKeydown(new KeyboardEvent("keydown", {
          key: key.key, metaKey: key.metaKey, shiftKey: key.shiftKey, ctrlKey: key.ctrlKey, altKey: key.altKey, cancelable: true,
        }));
      }
    });
    if (disposed) off(); else unlistenNativeKey = off;
  }

  onMounted(() => {
    window.addEventListener("keydown", onKeydown);
    attach.initAttachmentPreviewListeners().catch(error => console.error("History preview listeners failed", error));
    initNativeKeys().catch(error => console.error("History preview key listener failed", error));
  });
  onBeforeUnmount(() => {
    disposed = true;
    missingReplyToken++;
    clearTimeout(refusedReplyTimer);
    window.removeEventListener("keydown", onKeydown);
    unlistenNativeKey?.();
    attach.disposeAttachments();
    loader.dispose();
  });

  const activeReplyImage = computed(() => {
    const entry = owner.value;
    if (!entry || entry.remote || !attach.isReplyPreview.value) return null;
    const q = attach.replyPreviewQuestion.value;
    const ii = attach.selectedReplyImage.value;
    if (q === null || ii === null) return null;
    const scope: HistoryReplyScope = draftOf(entry) ? "draft" : "answer";
    const path = replyPathAt(entry, scope, "image", q, ii);
    if (!path) return null;
    return { entryId: entry.id, scope, questionIndex: q, imageIndex: ii, path };
  });

  // The panel renders from this.
  const panel: AttachmentPanelContext = {
    ...attach,
    ownerId,
    remote: isRemote,
    remoteReadOnly: isRemote,
    remoteHostId,
    remoteHostName,
    remoteInlineAssets,
    ownerProject: computed(() => owner.value?.project ?? ""),
    popupActive: ref(true),
    nativePreviewBlocked: deps.blocked,
    submitWithBareEnter: ref(false),
    findSupported: true,
    findActive: find.findActive,
    findScope: find.findScope,
    openFind: find.openFind,
    refreshFind: find.refreshFind,
    registerAttachmentFind: adapter => {
      find.registerAttachmentFind(adapter);
      return () => find.registerAttachmentFind(null);
    },
    attachmentAnnotations,
    replyPreviewFileActions: {
      available: computed(() => Boolean(activeReplyImage.value)),
      open: () => {
        const current = activeReplyImage.value;
        if (current) openReplyFile(current.path);
      },
      showMenu: () => {
        const current = activeReplyImage.value;
        if (!current) return;
        const replyOwner = historyReplyOwnerId(
          current.entryId,
          current.scope,
          "image",
          current.questionIndex,
        );
        invoke("popup_preview_menu", { requestId: replyOwner, index: current.imageIndex }).catch((error) => {
          console.error("History reply image menu failed", error);
        });
      },
      reveal: () => {
        const current = activeReplyImage.value;
        if (!current) return;
        const replyOwner = historyReplyOwnerId(
          current.entryId,
          current.scope,
          "image",
          current.questionIndex,
        );
        return invoke<void>("popup_preview_reveal", { requestId: replyOwner, index: current.imageIndex });
      },
      onDragStart: (event) => {
        const current = activeReplyImage.value;
        if (!current) {
          event.preventDefault();
          return;
        }
        void onReplyDragStart(current.path, event);
      },
    },
  };

  return {
    attach,
    panel,
    ownerId,
    attachmentAnnotations,
    find,
    onFindFrameKey,
    missingReplyPaths,
    refusedReplyDrag,
    replyBrowserError,
    isReplyPathMissing,
    dismissReplyBrowserError,
    onReplyPointerDown,
    onReplyDragStart,
    onReplyContextMenu,
    openReplyFile,
    openReplyImageClick,
  };
}

export type HistoryPreview = ReturnType<typeof useHistoryPreview>;

export const HistoryPreviewKey: InjectionKey<HistoryPreview> = Symbol("history-preview");

export function provideHistoryPreview(preview: HistoryPreview): HistoryPreview {
  provide(HistoryPreviewKey, preview);
  return preview;
}

export function useHistoryPreviewContext(): HistoryPreview {
  const preview = inject(HistoryPreviewKey);
  if (!preview) throw new Error("history preview not provided");
  return preview;
}
