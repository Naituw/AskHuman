import { ref, type Ref } from "vue";
import {
  DEFAULT_DOCKED_TEXTAREA_MAX_HEIGHT,
  newComposerDockTargetId,
  projectedDockedComposerHomeHeight,
  type ComposerDockGeometry,
} from "./composerDock";

interface UsePopupComposerGeometryDeps {
  contentRef: Readonly<Ref<HTMLElement | null>>;
  inputRefs: Readonly<Ref<(HTMLTextAreaElement | null)[]>>;
  dockedComposerQ: Readonly<Ref<number | null>>;
  scheduleScrollWork: () => void;
}

// Scroll padding is the space occupied by the translucent header and footer.
// Both manual navigation and the pinned editor use the same readable area.
export function readingInsets(root: HTMLElement) {
  const style = getComputedStyle(root);
  return { start: parseFloat(style.scrollPaddingTop) || 0, end: parseFloat(style.scrollPaddingBottom) || 0 };
}

export function readingViewport(root: HTMLElement) {
  const rect = root.getBoundingClientRect();
  const { start, end } = readingInsets(root);
  const top = rect.top + start;
  const bottom = rect.top + root.clientHeight - end;
  return { top, bottom, height: bottom - top };
}

export function usePopupComposerGeometry(deps: UsePopupComposerGeometryDeps) {
  const { contentRef, inputRefs, dockedComposerQ, scheduleScrollWork } = deps;
  const composerAnchorRefs = ref<(HTMLElement | null)[]>([]);
  const composerHomeRefs = ref<(HTMLElement | null)[]>([]);
  const composerDockRef = ref<HTMLElement | null>(null);
  const composerDockTargetId = newComposerDockTargetId();
  const composerInlineHeights: number[] = [];
  const composerHomeHeights: number[] = [];
  let composerResizeObserver: ResizeObserver | null = null;

  function ensureComposerResizeObserver(): ResizeObserver | null {
    if (composerResizeObserver || typeof ResizeObserver === "undefined") {
      return composerResizeObserver;
    }
    composerResizeObserver = new ResizeObserver((entries) => {
      for (const entry of entries) {
        const el = entry.target as HTMLElement;
        const index = Number(el.dataset.composerIndex);
        if (Number.isNaN(index) || dockedComposerQ.value === index) continue;
        const height = entry.borderBoxSize?.[0]?.blockSize ?? entry.contentRect.height;
        if (el.dataset.composerPart === "anchor") composerInlineHeights[index] = height;
        else if (el.dataset.composerPart === "home") composerHomeHeights[index] = height;
      }
      scheduleScrollWork();
    });
    return composerResizeObserver;
  }

  function replaceObservedComposerRef(
    refs: (HTMLElement | null)[],
    el: HTMLElement | null,
    i: number,
    part: "anchor" | "home"
  ) {
    const old = refs[i];
    if (old === el) {
      // Skip DOM writes and forced reflow on repeated Vue patches once an element's height is known.
      if (!el || dockedComposerQ.value === i) return;
      const known = part === "anchor" ? composerInlineHeights[i] : composerHomeHeights[i];
      if ((known ?? 0) > 0) return;
      const height = el.getBoundingClientRect().height;
      if (part === "anchor") composerInlineHeights[i] = height;
      else composerHomeHeights[i] = height;
      return;
    }
    if (old) composerResizeObserver?.unobserve(old);
    refs[i] = el;
    if (!el) return;
    el.dataset.composerIndex = String(i);
    el.dataset.composerPart = part;
    ensureComposerResizeObserver()?.observe(el);
    const height = el.getBoundingClientRect().height;
    if (dockedComposerQ.value !== i) {
      if (part === "anchor") composerInlineHeights[i] = height;
      else composerHomeHeights[i] = height;
    }
  }

  function setComposerAnchorRef(el: HTMLElement | null, i: number) {
    replaceObservedComposerRef(composerAnchorRefs.value, el, i, "anchor");
  }

  function setComposerHomeRef(el: HTMLElement | null, i: number) {
    replaceObservedComposerRef(composerHomeRefs.value, el, i, "home");
  }

  function setComposerDockRef(el: HTMLElement | null) {
    composerDockRef.value = el;
  }

  function composerAnchorStyle(i: number): Record<string, string> | undefined {
    if (dockedComposerQ.value !== i) return undefined;
    const height = composerInlineHeights[i] ?? 0;
    return height > 0 ? { height: `${height}px` } : undefined;
  }

  /** Whether the editor really sits in this form's dock. No editor mounted means nothing to judge. */
  function composerLanded(editor: Node | null | undefined): boolean {
    if (!editor) return true;
    const dock = composerDockRef.value;
    return !!dock && dock.contains(editor);
  }

  const dockedMaxHeightCache = new WeakMap<HTMLTextAreaElement, number>();
  function readDockedTextareaMaxHeight(textarea: HTMLTextAreaElement | null): number {
    if (!textarea) return DEFAULT_DOCKED_TEXTAREA_MAX_HEIGHT;
    const cached = dockedMaxHeightCache.get(textarea);
    if (cached !== undefined) return cached;
    const parsed = Number.parseFloat(
      getComputedStyle(textarea).getPropertyValue("--composer-docked-textarea-max-height")
    );
    const value = Number.isFinite(parsed) ? parsed : DEFAULT_DOCKED_TEXTAREA_MAX_HEIGHT;
    dockedMaxHeightCache.set(textarea, value);
    return value;
  }

  function composerGeometry(i: number): ComposerDockGeometry | null {
    const root = contentRef.value;
    const anchor = composerAnchorRefs.value[i];
    if (!root || !anchor) return null;
    const viewport = root.getBoundingClientRect();
    const { start, end } = readingInsets(root);
    const anchorRect = anchor.getBoundingClientRect();
    const liveHomeHeight =
      dockedComposerQ.value === i
        ? 0
        : composerHomeRefs.value[i]?.getBoundingClientRect().height ?? 0;
    if (liveHomeHeight > 0) composerHomeHeights[i] = liveHomeHeight;
    const homeHeight = composerHomeHeights[i] ?? 0;
    if (homeHeight <= 0) return null;
    const textarea = inputRefs.value[i];
    const liveTextareaHeight =
      dockedComposerQ.value === i
        ? 0
        : textarea?.getBoundingClientRect().height ?? 0;
    const dockedTextareaMaxHeight = readDockedTextareaMaxHeight(textarea);
    const liveDockedHomeHeight =
      dockedComposerQ.value === i
        ? composerHomeRefs.value[i]?.getBoundingClientRect().height ?? 0
        : 0;
    const dockedHomeHeight =
      liveDockedHomeHeight > 0
        ? liveDockedHomeHeight
        : projectedDockedComposerHomeHeight(
            homeHeight,
            liveTextareaHeight,
            dockedTextareaMaxHeight
          );
    if (dockedHomeHeight <= 0) return null;
    const releasedHeight =
      dockedComposerQ.value === i
        ? composerDockRef.value?.getBoundingClientRect().height ?? 0
        : 0;
    return {
      homeTop: anchorRect.top,
      homeBottom: anchorRect.top + homeHeight,
      dockedHomeHeight,
      viewportTop: viewport.top + start,
      viewportBottom: viewport.bottom - end,
      viewportBottomAfterUndock: viewport.bottom - end + releasedHeight,
    };
  }

  function homeAt(i: number) {
    return { anchor: composerAnchorRefs.value[i], homeHeight: composerHomeHeights[i] ?? 0 };
  }

  function unobserveAll() {
    for (const el of composerAnchorRefs.value) if (el) composerResizeObserver?.unobserve(el);
    for (const el of composerHomeRefs.value) if (el) composerResizeObserver?.unobserve(el);
  }

  function clearMeasurements() {
    composerAnchorRefs.value = [];
    composerHomeRefs.value = [];
    composerInlineHeights.length = 0;
    composerHomeHeights.length = 0;
  }

  function dispose() {
    composerResizeObserver?.disconnect();
    composerResizeObserver = null;
  }

  return {
    composerDockTargetId,
    setComposerAnchorRef,
    setComposerHomeRef,
    setComposerDockRef,
    composerAnchorStyle,
    composerLanded,
    composerGeometry,
    homeAt,
    unobserveAll,
    clearMeasurements,
    dispose,
  };
}
