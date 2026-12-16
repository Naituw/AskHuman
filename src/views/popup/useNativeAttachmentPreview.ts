import { onScopeDispose, ref, watch, type Ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { isMac } from "../../lib/platform";
// Shared across panel remounts, so a delayed update cannot resurrect a closed native view.
let version = 0;
interface NativePreviewUpdate {
  requestId: string;
  index: number | null;
  version: number;
  rect: { x: number; y: number; width: number; height: number } | null;
  bareEnter: boolean;
  // The radius of the corner the view shares with a rounded card around it; absent when there is none.
  radius: number | null;
}
export type NativePreviewDispatch = (requestId: string, prepare: () => NativePreviewUpdate | null) => Promise<void>;

// The radius with which an element's bottom right corner clips what is inside its border, which is the corner a
// native view filling that corner has to share: an AppKit view is square and nothing else can round it.
function clippedCorner(element: HTMLElement | null | undefined): number | null {
  if (!element) return null;
  const style = getComputedStyle(element);
  const clips = (overflow: string) => ["hidden", "clip", "auto", "scroll"].includes(overflow);
  if (!clips(style.getPropertyValue("overflow-x")) || !clips(style.getPropertyValue("overflow-y"))) return null;
  const corner = style.getPropertyValue("border-bottom-right-radius");
  if (corner.includes("%")) return null;
  const border = Math.max(parseFloat(style.getPropertyValue("border-right-width")) || 0, parseFloat(style.getPropertyValue("border-bottom-width")) || 0);
  const radius = parseFloat(corner) - border;
  return radius > 0 ? radius : null;
}

export function useNativeAttachmentPreview(deps: {
  requestId: Ref<string>; index: Ref<number | null>; element: Ref<HTMLElement | null>;
  // The element whose rounded corner clips the view, when the view sits in a card.
  corner?: Ref<HTMLElement | null>;
  active: Ref<boolean>; blocked: Ref<boolean>; bareEnter: Ref<boolean>; revision: Ref<number>;
  dispatch?: NativePreviewDispatch;
}) {
  const failed = ref(false);
  let observer: ResizeObserver | undefined;
  let frame = 0;
  let disposed = false;
  function update(show: boolean) {
    if (!isMac || disposed) return Promise.resolve();
    const token = ++version;
    const requestId = deps.requestId.value;
    let visible = false;
    function prepare() {
      if (show && (disposed || requestId !== deps.requestId.value || !deps.active.value || deps.blocked.value)) return null;
      const rect = show ? deps.element.value?.getBoundingClientRect() : null;
      const measured = !!rect && rect.width > 0 && rect.height > 0;
      visible = measured;
      return {
        requestId, index: measured ? deps.index.value : null, version: token,
        rect: measured ? { x: rect.x, y: rect.y, width: rect.width, height: rect.height } : null,
        bareEnter: deps.bareEnter.value,
        radius: measured ? clippedCorner(deps.corner?.value) : null,
      };
    }
    const sent = deps.dispatch ? deps.dispatch(requestId, prepare) : invoke<void>("popup_preview_native", prepare()!);
    return sent.catch(() => {
      if (!disposed && token === version && visible) { failed.value = true; void update(false); }
    });
  }
  function syncNativePreview() {
    cancelAnimationFrame(frame); frame = 0;
    return update(deps.active.value && !deps.blocked.value && !failed.value);
  }
  function schedule() {
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(() => {
      frame = 0;
      if (!disposed) void syncNativePreview();
    });
  }
  const stopElement = watch(deps.element, element => {
    observer?.disconnect();
    if (element && isMac) { observer = new ResizeObserver(schedule); observer.observe(element); }
    schedule();
  }, { flush: "post" });
  const stopActive = watch([deps.requestId, deps.index, deps.active], () => {
    failed.value = false;
    // Hide synchronously on a file switch; the replacement DOM is measured after its next paint.
    update(false); schedule();
  }, { flush: "sync" });
  const stopBlocked = watch(deps.blocked, blocked => {
    if (blocked) { cancelAnimationFrame(frame); update(false); } else schedule();
  }, { flush: "sync" });
  const stopLayout = watch([deps.revision, deps.bareEnter], schedule, { flush: "post" });
  onScopeDispose(() => {
    cancelAnimationFrame(frame); observer?.disconnect();
    stopElement(); stopActive(); stopBlocked(); stopLayout(); void update(false); disposed = true;
  });
  return { nativeFailed: failed, syncNativePreview };
}
