// Attachment preview for the History window (docs/specs/popup-attachment-preview-panel.md §10).
//
// The window has one preview controller for whichever entry is on screen. Its owner id is `history:<entry id>`:
// the backend resolves the files from the history record by that id, so no path ever comes from this side. The
// panel, the reading state and the native system preview are the Popup's own, driven through useAttachments.
import { computed, inject, onBeforeUnmount, onMounted, provide, ref, shallowRef, watch, type InjectionKey, type Ref } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { createLocalImageLoader } from "../../lib/localImageUrls";
import type { HtmlFindKey } from "../../lib/htmlFind";
import type { FileAttachment, HistoryEntry, ImageAttachment } from "../../lib/types";
import { shownReplies } from "../../lib/history";
import { htmlPreviewOf } from "../../lib/wideBlocks";
import type { AttachmentPanelContext } from "../popup/attachmentPanelContext";
import { HISTORY_LAYOUT_EVENT } from "../popup/useAttachmentPreview";
import { useAttachmentAnnotations } from "../popup/useAttachmentAnnotations";
import { useAttachments } from "../popup/useAttachments";
import { useHistoryFind } from "./useHistoryFind";

/** Owner ids of history entries start with this; the backend tells them from Popup request ids by it. */
export const HISTORY_OWNER_PREFIX = "history:";

export function historyOwnerId(entryId: string | null | undefined): string {
  return `${HISTORY_OWNER_PREFIX}${entryId ?? ""}`;
}

/** Below this width of the main region the entry list steps aside, leaving the detail and the panel. */
export const LIST_COLLAPSE_BELOW = 560;

function fileName(path: string): string {
  return path.split(/[\\/]/).pop() || path;
}

/**
 * Reply images as the preview controller sees them. The history keeps paths, so `data` carries the path and
 * `replyResolve` maps it to a display URL. The objects are kept per (question, position, path): the controller
 * tracks the selected image by identity, so a reload of the same entry must hand back the same objects.
 */
function replyImagesOf(entry: HistoryEntry | null, cache: Map<string, ImageAttachment>): ImageAttachment[][] {
  if (!entry) return [];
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
  // The backend lists the files of a history record in this order: the Agent's, then those of a reply to a note.
  const attachments = computed<FileAttachment[]>(() => [
    ...(owner.value?.message.files ?? []),
    ...(owner.value?.noteReply?.attachments ?? []),
  ]);
  const replyCache = new Map<string, ImageAttachment>();
  const replyImages = shallowRef<ImageAttachment[][]>(replyImagesOf(owner.value, replyCache));
  const loader = createLocalImageLoader();
  let disposed = false;

  const attach = useAttachments({
    attachments,
    requestId: ownerId,
    layoutEvent: HISTORY_LAYOUT_EVENT,
    replyImages,
    replyResolve: image => loader.load(image.data),
    replyImageElement: (q, i) => document.querySelector<HTMLElement>(`.thumb-preview[data-question-index="${q}"][data-image-index="${i}"]`),
  });

  // Read-only replay controller for attachment/image annotations recorded in History (spec P4).
  const attachmentAnnotations = useAttachmentAnnotations({
    enabled: ref(false),
    readonly: true,
    onOpenTarget: (target) => {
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
    } else owner.value = next;
    replyImages.value = replyImagesOf(next, replyCache);
    syncEntryAnnotations(next);
  }, { flush: "sync" });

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
    window.removeEventListener("keydown", onKeydown);
    unlistenNativeKey?.();
    attach.disposeAttachments();
    loader.dispose();
  });

  // The panel renders from this.
  const panel: AttachmentPanelContext = {
    ...attach,
    ownerId,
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
  };

  return { attach, panel, ownerId, attachmentAnnotations, find, onFindFrameKey };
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
