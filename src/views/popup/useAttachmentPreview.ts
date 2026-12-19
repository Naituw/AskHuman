import { computed, nextTick, ref, shallowRef, watch, type Ref, type ComputedRef } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import type { ReadingState } from "./useAttachmentContent";
import type { InlineBlockPayload } from "../../lib/wideBlocks";

// Share the first chunk load across popup members and mount the resolved component
// in the same patch as its geometry. A failed import can be requested again.
export const loadedPanel = shallowRef<typeof import("./AttachmentPreviewPanel.vue").default>();
let panelModule: Promise<typeof import("./AttachmentPreviewPanel.vue")> | undefined;
export function preloadAttachmentPanel() {
  return panelModule ??= import("./AttachmentPreviewPanel.vue").then(module => {
    loadedPanel.value = module.default;
    return module;
  }).catch(error => {
    panelModule = undefined;
    throw error;
  });
}
export const attachmentPanelReady = () => !!loadedPanel.value;

/** A block of the message shown in the panel: a table, code, a diagram or an HTML page. */
export interface BlockPreviewItem { block: InlineBlockPayload; mode: boolean; reading: ReadingState; opener?: HTMLButtonElement }
/** A todo the message refers to, shown with its thread. The panel reads it by id; nothing about it is kept here. */
export interface TodoPreviewItem { todo: string; opener?: HTMLElement }

/** File indices belong to the backend. Reply images, inline blocks and referenced todos are entirely local. */
export type PreviewItem = number | "reply" | BlockPreviewItem | TodoPreviewItem;

export interface PreviewLayout {
  revision: number;
  /** `overlay` is a drawer on the persistent window's right edge: it takes nothing from `mainWidth`. */
  side: "closed" | "right" | "inside" | "overlay";
  mainWidth: number;
  mainHeight: number;
  /** The drawer's width; only an `overlay` layout carries it. */
  previewWidth?: number;
}
export type PreviewDelegate = (open: boolean, mainExtent?: number, finished?: boolean) => Promise<PreviewLayout>;

/** The Popup controller publishes here; the History window has its own event so the two never mix. */
export const POPUP_LAYOUT_EVENT = "popup-preview-layout";
export const HISTORY_LAYOUT_EVENT = "history-preview-layout";

/**
 * `requestId` is the owner id of the attachments on show: the request id in a Popup, `history:<entry id>`
 * in the History window. `layoutEvent` names the event the window's own geometry controller publishes.
 */
export function useAttachmentPreview(requestId: ComputedRef<string>, active?: Readonly<Ref<boolean>>, delegate?: PreviewDelegate, layoutEvent: string = POPUP_LAYOUT_EVENT) {
  const previewItem = shallowRef<PreviewItem | null>(null);
  const previewLayout = ref<PreviewLayout>({ revision: 0, side: "closed", mainWidth: 560, mainHeight: 620 });
  const previewOpen = computed(() => previewItem.value !== null);
  const previewTransition = ref<PreviewLayout | null>(null);
  let version = 0;
  let queue: Promise<unknown> = Promise.resolve();
  let unlisten: UnlistenFn | undefined;
  let disposed = false;
  let resizeEpoch = 0;
  let resizeQueued = false;
  let latestResize: { requestId: string; mainExtent: number; finished: boolean; epoch: number } | undefined;

  function cancelResize() { resizeEpoch++; latestResize = undefined; }
  function usableResize(intent: NonNullable<typeof latestResize>) {
    return !disposed && previewOpen.value && (!active || active.value)
      && intent.requestId === requestId.value && intent.epoch === resizeEpoch;
  }

  function applyLayout(layout: PreviewLayout) {
    if (active && !active.value) return;
    if (!disposed && layout.revision >= previewLayout.value.revision) previewLayout.value = layout;
  }
  function layout(open: boolean, mainExtent?: number) {
    const intent = { requestId: requestId.value, open, mainExtent: mainExtent ?? null, version: ++version };
    if (delegate) {
      // The inbox queues the window change itself and claims ownership before the file watcher runs.
      if (disposed || (active && !active.value)) return;
      void delegate(open).then(layout => {
        if (intent.version === version) applyLayout(layout);
      }).catch(error => {
        if (String(error) !== "preview geometry changed") console.error("Attachment layout failed", error);
      });
      return;
    }
    queue = queue.catch(() => {}).then(async () => {
      if (disposed || (active && !active.value)) return;
      if (open && layoutEvent === POPUP_LAYOUT_EVENT && !attachmentPanelReady()) {
        try {
          await preloadAttachmentPanel();
        } catch (error) {
          if (intent.version === version) stopPreview(true);
          throw error;
        }
        if (intent.version !== version || !previewOpen.value || intent.requestId !== requestId.value
          || disposed || (active && !active.value)) return;
      }
      try {
        for (let attempt = 0; attempt < 3; attempt++) {
          if (mainExtent === undefined) {
            const prepared = await invoke<PreviewLayout>("popup_preview_prepare", intent);
            if (disposed || (active && !active.value)) return;
            previewTransition.value = prepared;
            await nextTick();
            // Two animation frames guarantee the fixed main region has painted before native resize.
            await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
            await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
          }
          if (disposed || (active && !active.value)) return;
          try {
            applyLayout(await invoke<PreviewLayout>("popup_preview_layout", intent));
            return;
          } catch (error) {
            if (String(error) !== "preview geometry changed" || attempt === 2) throw error;
          }
        }
      } finally { previewTransition.value = null; }
    });
    queue.catch((error) => console.error("Attachment layout failed", error));
  }
  function showPreview(item: PreviewItem) {
    const wasOpen = previewOpen.value;
    previewItem.value = item;
    if (!wasOpen) layout(true);
  }
  function stopPreview(finalizing = false) {
    if (!previewOpen.value) return;
    previewItem.value = null;
    cancelResize();
    if (!finalizing) layout(false);
  }
  async function initPreviewLayout() {
    const off = await listen<PreviewLayout>(layoutEvent, e => applyLayout(e.payload));
    if (disposed) off(); else unlisten = off;
  }
  const stopActive = active ? watch(active, value => {
    if (!value) cancelResize();
    else if (!delegate) layout(previewOpen.value);
  }, { flush: "sync" }) : undefined;
  const stopRequest = watch(requestId, cancelResize, { flush: "sync" });
  function disposePreview() {
    stopActive?.();
    stopRequest();
    cancelResize();
    disposed = true;
    previewItem.value = null;
    previewTransition.value = null;
    unlisten?.();
  }
  function resizePreview(mainExtent: number, finished = true) {
    if (!previewOpen.value || disposed || (active && !active.value) || !Number.isFinite(mainExtent)) return;
    latestResize = { requestId: requestId.value, mainExtent, finished, epoch: resizeEpoch };
    if (resizeQueued) return;
    resizeQueued = true;
    // One operation owns the queue. Pointer frames replace its next position while IPC is
    // in flight; they must never enqueue a replay of the whole gesture.
    queue = queue.catch(() => {}).then(async () => {
      try {
        while (latestResize) {
          const intent = latestResize;
          latestResize = undefined;
          if (!usableResize(intent)) continue;
          const result = delegate
            ? await delegate(true, intent.mainExtent, intent.finished)
            : await invoke<PreviewLayout>("popup_preview_layout", {
              requestId: intent.requestId, open: true, mainExtent: intent.mainExtent,
              finished: intent.finished, version: ++version,
            });
          if (usableResize(intent)) applyLayout(result);
        }
      } finally { resizeQueued = false; }
    });
    queue.catch(error => {
      if (String(error) !== "preview geometry changed") console.error("Attachment resize failed", error);
    });
  }
  return { previewItem, previewLayout, previewOpen, previewTransition, showPreview, stopPreview, initPreviewLayout, disposePreview, resizePreview };
}
