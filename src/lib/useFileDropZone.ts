// Native Tauri file drag-and-drop composables with DPI-safe hit-testing and drag-over highlight.
import { onBeforeUnmount, onMounted, ref, watch, type Ref } from "vue";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { isWindows } from "./platform";

export const NESTED_FILE_DROP_EVENT = "ah-nested-file-drop";
export type NestedFileDropDetail =
  | { type: "over" | "leave" }
  | { type: "drop"; paths: string[] };

export function dispatchNestedFileDrop(
  target: Element | null | undefined,
  detail: NestedFileDropDetail,
): void {
  target?.dispatchEvent(new CustomEvent<NestedFileDropDetail>(NESTED_FILE_DROP_EVENT, { detail }));
}

export function elementAtDropPoint(x: number, y: number): Element | null {
  if (typeof document.elementFromPoint !== "function") return null;
  const dpr = window.devicePixelRatio || 1;
  const candidates: [number, number][] = isWindows
    ? [
        [x / dpr, y / dpr],
        [x, y],
      ]
    : [
        [x, y],
        [x / dpr, y / dpr],
      ];
  for (const [cx, cy] of candidates) {
    const el = document.elementFromPoint(cx, cy);
    if (el) return el;
  }
  return null;
}

export function elementMatchingDropSelector(
  x: number,
  y: number,
  selector: string,
): Element | null {
  return elementAtDropPoint(x, y)?.closest(selector) ?? null;
}

export function useNestedFileDrop(
  target: Readonly<Ref<HTMLElement | null>>,
  options: { enabled?: () => boolean; onDrop: (paths: string[]) => void },
) {
  const isDragOver = ref(false);
  const isEnabled = () => (options.enabled ? options.enabled() : true);
  const onNestedDrop = (event: Event) => {
    const detail = (event as CustomEvent<NestedFileDropDetail>).detail;
    if (!detail) return;
    if (detail.type === "leave" || !isEnabled()) {
      isDragOver.value = false;
      return;
    }
    if (detail.type === "over") {
      isDragOver.value = true;
      return;
    }
    if (detail.type === "drop") {
      isDragOver.value = false;
      if (detail.paths.length > 0) options.onDrop(detail.paths);
    }
  };
  watch(
    target,
    (el, _, onCleanup) => {
      if (!el) return;
      el.addEventListener(NESTED_FILE_DROP_EVENT, onNestedDrop);
      onCleanup(() => {
        el.removeEventListener(NESTED_FILE_DROP_EVENT, onNestedDrop);
        isDragOver.value = false;
      });
    },
    { immediate: true },
  );
  onBeforeUnmount(() => {
    isDragOver.value = false;
  });
  return { isDragOver };
}

export interface FileDropZoneOptions {
  /** CSS selector matched via `elementFromPoint(...).closest(selector)`, or `null` for the whole window. */
  selector: string | null;
  /** Returns true while this surface can accept dropped files. */
  enabled?: () => boolean;
  /** Called with dropped local paths when a valid drop lands inside the zone. */
  onDrop: (paths: string[]) => void;
}

export function pointMatchesDropSelector(
  x: number,
  y: number,
  selector: string | null,
): boolean {
  if (!selector) return true;
  return elementMatchingDropSelector(x, y, selector) !== null;
}

export function useFileDropZone(options: FileDropZoneOptions) {
  const isDragOver = ref(false);
  let unlisten: UnlistenFn | null = null;
  let disposed = false;

  const isEnabled = () => (options.enabled ? options.enabled() : true);
  const clear = () => {
    isDragOver.value = false;
  };

  onMounted(async () => {
    window.addEventListener("blur", clear);
    try {
      const stop = await getCurrentWebview().onDragDropEvent((event) => {
        const payload = event.payload;
        if (payload.type === "leave") {
          isDragOver.value = false;
          return;
        }
        if (!isEnabled()) {
          isDragOver.value = false;
          return;
        }
        const matched = pointMatchesDropSelector(
          payload.position.x,
          payload.position.y,
          options.selector,
        );
        if (payload.type === "enter" || payload.type === "over") {
          isDragOver.value = matched;
          return;
        }
        const accept = matched || (options.selector === null && isDragOver.value);
        isDragOver.value = false;
        if (accept && payload.paths.length > 0) {
          options.onDrop(payload.paths);
        }
      });
      if (disposed) {
        stop();
        return;
      }
      unlisten = stop;
    } catch {
      // Non-Tauri environments (unit tests / browser harnesses) have no native drag stream.
    }
  });

  onBeforeUnmount(() => {
    disposed = true;
    isDragOver.value = false;
    window.removeEventListener("blur", clear);
    unlisten?.();
    unlisten = null;
  });

  return { isDragOver };
}
