import { invoke } from "@tauri-apps/api/core";

export interface DragRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

declare global {
  interface Window {
    __ahTitlebarDragMoved?: () => void;
    __ahTitlebarDragResync?: () => void;
  }
}

const MIN_EXTENT = 0.25;
// Covers the 68pt AppKit accessory-backed titlebar band even when zoomed out to ~60%.
export const DEFAULT_BAND_LIMIT_PX = 120;
const DRAG_CLICK_THRESHOLD_PX = 4;

// Borderless auxiliary windows do not use TitleBarStyle::Overlay and stay on standard dragging.
const NON_OVERLAY_VIEWS = new Set(["popup-flight", "popup-peek", "popup-mini", "away-capsule"]);

// Elements inside the titlebar band that must never initiate a native window drag.
const BLOCKER_SELECTOR = [
  '[data-tauri-drag-region="false"]',
  "input",
  "textarea",
  "select",
  "a[href]",
  '[contenteditable]:not([contenteditable="false"])',
  '[draggable="true"]',
  '[role="separator"]',
  ".inbox-divider",
  ".ws-resizer",
  ".attachment-preview-divider",
  '[role="menu"]',
  '[role="listbox"]',
  '[role="dialog"]:not(dialog)',
  ".clear-menu",
  ".inbox-row-menu",
  ".source-popover",
  ".update-popover",
  ".title-history-menu",
  ".workspace-panel-backdrop",
  ".confirm-dialog",
  ".inbox-close-backdrop",
  ".inbox-drawer-backdrop",
].join(", ");

export function isMacOverlayView(view: string): boolean {
  return !NON_OVERLAY_VIEWS.has(view);
}

function intersects(a: DragRect, b: DragRect): boolean {
  return (
    a.x < b.x + b.width - MIN_EXTENT &&
    a.x + a.width > b.x + MIN_EXTENT &&
    a.y < b.y + b.height - MIN_EXTENT &&
    a.y + a.height > b.y + MIN_EXTENT
  );
}

function clipRect(a: DragRect, b: DragRect): DragRect | null {
  const x0 = Math.max(a.x, b.x);
  const y0 = Math.max(a.y, b.y);
  const x1 = Math.min(a.x + a.width, b.x + b.width);
  const y1 = Math.min(a.y + a.height, b.y + b.height);
  if (x1 - x0 <= MIN_EXTENT || y1 - y0 <= MIN_EXTENT) return null;
  return { x: x0, y: y0, width: x1 - x0, height: y1 - y0 };
}

/** Subtract `blockers` from `base`, returning residual rectangles with positive extent. */
export function subtractRects(base: readonly DragRect[], blockers: readonly DragRect[]): DragRect[] {
  let current = base.filter((r) => r.width > MIN_EXTENT && r.height > MIN_EXTENT);
  for (const blocker of blockers) {
    if (blocker.width <= MIN_EXTENT || blocker.height <= MIN_EXTENT || current.length === 0) {
      continue;
    }
    const next: DragRect[] = [];
    for (const r of current) {
      if (!intersects(r, blocker)) {
        next.push(r);
        continue;
      }
      const rx1 = r.x + r.width;
      const ry1 = r.y + r.height;
      const bx0 = Math.max(r.x, blocker.x);
      const by0 = Math.max(r.y, blocker.y);
      const bx1 = Math.min(rx1, blocker.x + blocker.width);
      const by1 = Math.min(ry1, blocker.y + blocker.height);

      // Top strip above blocker.
      if (by0 - r.y > MIN_EXTENT) {
        next.push({ x: r.x, y: r.y, width: r.width, height: by0 - r.y });
      }
      // Bottom strip below blocker.
      if (ry1 - by1 > MIN_EXTENT) {
        next.push({ x: r.x, y: by1, width: r.width, height: ry1 - by1 });
      }
      // Left strip beside blocker.
      if (bx0 - r.x > MIN_EXTENT && by1 - by0 > MIN_EXTENT) {
        next.push({ x: r.x, y: by0, width: bx0 - r.x, height: by1 - by0 });
      }
      // Right strip beside blocker.
      if (rx1 - bx1 > MIN_EXTENT && by1 - by0 > MIN_EXTENT) {
        next.push({ x: bx1, y: by0, width: rx1 - bx1, height: by1 - by0 });
      }
    }
    current = next;
  }
  return current;
}

function isElementVisible(el: Element, win: Window): boolean {
  const style = win.getComputedStyle(el);
  if (style.display === "none" || style.visibility === "hidden" || style.pointerEvents === "none") {
    return false;
  }
  return true;
}

function visibleBandRect(el: Element, win: Window, bandLimitPx: number): DragRect | null {
  if (!isElementVisible(el, win)) return null;
  const domRect = el.getBoundingClientRect();
  if (domRect.width <= MIN_EXTENT || domRect.height <= MIN_EXTENT) return null;
  if (domRect.bottom <= 0 || domRect.top >= bandLimitPx) return null;
  const y0 = Math.max(0, domRect.top);
  const y1 = Math.min(bandLimitPx, domRect.bottom);
  if (y1 - y0 <= MIN_EXTENT) return null;
  let clipped: DragRect = { x: domRect.left, y: y0, width: domRect.width, height: y1 - y0 };

  // Respect ancestor overflow clipping (e.g. collapsed panels or dialog frames).
  let parent = el.parentElement;
  while (parent && parent !== el.ownerDocument.documentElement) {
    const pStyle = win.getComputedStyle(parent);
    if (
      pStyle.overflowX === "hidden" ||
      pStyle.overflowX === "clip" ||
      pStyle.overflowY === "hidden" ||
      pStyle.overflowY === "clip"
    ) {
      const pr = parent.getBoundingClientRect();
      if (pr.width > 0 && pr.height > 0) {
        const next = clipRect(clipped, { x: pr.left, y: pr.top, width: pr.width, height: pr.height });
        if (!next) return null;
        clipped = next;
      }
    }
    parent = parent.parentElement;
  }
  return clipped;
}

function hasDisabledOrInertAncestor(el: Element, stopAt: Element): boolean {
  let cur: Element | null = el.parentElement;
  while (cur && cur !== stopAt.parentElement) {
    if (cur.getAttribute("data-tauri-drag-region") === "false" || cur.hasAttribute("inert")) {
      return true;
    }
    if (cur === stopAt) break;
    cur = cur.parentElement;
  }
  return false;
}

/**
 * Collect allowed draggable rectangles inside `[0, bandLimitPx]` in CSS viewport coordinates.
 *
 * Uses an allowlist built from `[data-tauri-drag-region]` (with `<header>` and `"deep"` regions
 * keeping plain buttons draggable for smooth WindowServer dragging) minus every blocking element
 * (inputs, dividers, menus, popovers, opt-outs, and non-drag children of bare containers).
 */
export function collectTitlebarDragRects(
  doc: Document,
  bandLimitPx = DEFAULT_BAND_LIMIT_PX,
): DragRect[] {
  const win = doc.defaultView;
  const body = doc.body;
  if (!win || !body) return [];

  // A visible open `<dialog>` renders in the browser top layer above the document.
  let scopeRoot: Element = body;
  const openDialogs = doc.querySelectorAll("dialog[open]");
  for (let i = openDialogs.length - 1; i >= 0; i -= 1) {
    const dialog = openDialogs[i];
    if (isElementVisible(dialog, win)) {
      scopeRoot = dialog;
      break;
    }
  }

  const allow: DragRect[] = [];
  const candidates = scopeRoot.querySelectorAll(
    '[data-tauri-drag-region]:not([data-tauri-drag-region="false"])',
  );

  for (const el of candidates) {
    if (el.hasAttribute("inert") || hasDisabledOrInertAncestor(el, scopeRoot)) continue;
    const rect = visibleBandRect(el, win, bandLimitPx);
    if (!rect) continue;

    const attr = el.getAttribute("data-tauri-drag-region");
    if (attr === "deep" || el.tagName === "HEADER" || el.children.length === 0) {
      allow.push(rect);
    } else {
      // Bare non-header drag containers (e.g. `<main class="inbox-body">`, `<nav>`) only drag on
      // their own exposed surface; subtract visible direct children that are not drag regions.
      const childOccluders: DragRect[] = [];
      for (const child of el.children) {
        if (child.hasAttribute("data-tauri-drag-region")) {
          if (child.getAttribute("data-tauri-drag-region") !== "false") continue;
        }
        const childRect = visibleBandRect(child, win, bandLimitPx);
        if (childRect) childOccluders.push(childRect);
      }
      allow.push(...subtractRects([rect], childOccluders));
    }
  }

  if (allow.length === 0) return [];

  const blockers: DragRect[] = [];
  for (const blocker of scopeRoot.querySelectorAll(BLOCKER_SELECTOR)) {
    const rect = visibleBandRect(blocker, win, bandLimitPx);
    if (rect) blockers.push(rect);
  }

  return subtractRects(allow, blockers);
}

export function rectsApproximatelyEqual(a: readonly DragRect[], b: readonly DragRect[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (
      Math.abs(a[i].x - b[i].x) > MIN_EXTENT ||
      Math.abs(a[i].y - b[i].y) > MIN_EXTENT ||
      Math.abs(a[i].width - b[i].width) > MIN_EXTENT ||
      Math.abs(a[i].height - b[i].height) > MIN_EXTENT
    ) {
      return false;
    }
  }
  return true;
}

function pointInRects(x: number, y: number, rects: readonly DragRect[]): boolean {
  for (const r of rects) {
    if (x >= r.x && x <= r.x + r.width && y >= r.y && y <= r.y + r.height) {
      return true;
    }
  }
  return false;
}

export interface MacTitlebarDragHandle {
  syncNow: () => void;
  dispose: () => void;
}

/**
 * Mount the macOS native titlebar drag region synchronizer and drag-move click-suppression guard
 * for the active Overlay window.
 */
export function mountMacTitlebarDrag(
  options: {
    doc?: Document;
    send?: (rects: DragRect[]) => Promise<unknown> | void;
    bandLimitPx?: number;
  } = {},
): MacTitlebarDragHandle {
  const doc = options.doc ?? document;
  const win = doc.defaultView ?? window;
  const bandLimitPx = options.bandLimitPx ?? DEFAULT_BAND_LIMIT_PX;
  const send =
    options.send ??
    ((rects: DragRect[]) => invoke<void>("macos_titlebar_drag_rects", { rects }));

  interface SyncSnapshot {
    rects: DragRect[];
    vw: number;
    vh: number;
  }

  let committed: SyncSnapshot | null = null;
  let inFlight: (SyncSnapshot & { seq: number }) | null = null;
  let sendSeq = 0;
  let currentAllow: DragRect[] = [];
  let rafId = 0;
  let disposed = false;

  const matchesSnapshot = (
    snap: SyncSnapshot | null,
    rects: readonly DragRect[],
    vw: number,
    vh: number,
  ) =>
    snap !== null &&
    snap.vw === vw &&
    snap.vh === vh &&
    rectsApproximatelyEqual(snap.rects, rects);

  const sync = (force: boolean) => {
    if (disposed) return;
    rafId = 0;
    const next = collectTitlebarDragRects(doc, bandLimitPx);
    const vw = win.innerWidth;
    const vh = win.innerHeight;
    currentAllow = next;
    const latest = inFlight ?? committed;
    if (!force && matchesSnapshot(latest, next, vw, vh)) {
      return;
    }
    const seq = ++sendSeq;
    const snapshot: SyncSnapshot = { rects: next, vw, vh };
    committed = null;
    inFlight = { ...snapshot, seq };
    let pending: Promise<unknown>;
    try {
      pending = Promise.resolve(send(next));
    } catch {
      if (inFlight?.seq === seq) inFlight = null;
      return;
    }
    void pending.then(
      (result) => {
        if (inFlight?.seq === seq) inFlight = null;
        if (disposed || seq !== sendSeq) return;
        if (result !== false) {
          committed = snapshot;
        }
      },
      () => {
        if (inFlight?.seq === seq) inFlight = null;
      },
    );
  };

  const syncNow = () => sync(false);

  const scheduleSync = () => {
    if (disposed || rafId) return;
    rafId = win.requestAnimationFrame(syncNow);
  };

  // Track primary presses inside the native titlebar drag region so dragging an unholed header
  // button never fires an accidental `click` on mouse-up.
  let press: { sx: number; sy: number; moved: boolean } | null = null;
  let suppressUntil = 0;
  let clearTimer = 0;

  const markMoved = () => {
    if (press) {
      press.moved = true;
      suppressUntil = Date.now() + 800;
    }
  };

  const prevCallback = win.__ahTitlebarDragMoved;
  const onMoved = () => {
    markMoved();
  };
  win.__ahTitlebarDragMoved = onMoved;
  const prevResyncCallback = win.__ahTitlebarDragResync;
  const onResync = () => {
    sync(true);
  };
  win.__ahTitlebarDragResync = onResync;

  const onPointerDown = (event: PointerEvent) => {
    if (event.button !== 0) return;
    if (clearTimer) {
      win.clearTimeout(clearTimer);
      clearTimer = 0;
    }
    suppressUntil = 0;
    if (event.clientY <= bandLimitPx && pointInRects(event.clientX, event.clientY, currentAllow)) {
      press = { sx: event.screenX, sy: event.screenY, moved: false };
    } else {
      press = null;
    }
  };

  const onPointerMove = (event: PointerEvent) => {
    if (!press || press.moved) return;
    if (Math.hypot(event.screenX - press.sx, event.screenY - press.sy) >= DRAG_CLICK_THRESHOLD_PX) {
      markMoved();
    }
  };

  const onPointerUp = (event: PointerEvent) => {
    if (!press) return;
    if (
      !press.moved &&
      Math.hypot(event.screenX - press.sx, event.screenY - press.sy) >= DRAG_CLICK_THRESHOLD_PX
    ) {
      markMoved();
    }
    if (press.moved) {
      suppressUntil = Date.now() + 500;
    }
    // Keep `press` briefly so the immediately following `click` event sees `press.moved`, then
    // clear it if no `click` fires (for example when dragging ended outside the target element).
    clearTimer = win.setTimeout(() => {
      press = null;
      clearTimer = 0;
    }, 200);
  };

  const onClick = (event: MouseEvent) => {
    // Never suppress keyboard-triggered activation (Enter / Space).
    if (event.detail === 0) return;
    const moved =
      (press?.moved ?? false) ||
      (press !== null &&
        Math.hypot(event.screenX - press.sx, event.screenY - press.sy) >= DRAG_CLICK_THRESHOLD_PX) ||
      Date.now() < suppressUntil;
    press = null;
    suppressUntil = 0;
    if (clearTimer) {
      win.clearTimeout(clearTimer);
      clearTimer = 0;
    }
    if (moved) {
      event.preventDefault();
      event.stopImmediatePropagation();
    }
  };

  doc.addEventListener("pointerdown", onPointerDown, true);
  win.addEventListener("pointermove", onPointerMove, true);
  win.addEventListener("pointerup", onPointerUp, true);
  doc.addEventListener("click", onClick, true);
  win.addEventListener("resize", scheduleSync);
  doc.addEventListener("transitionend", scheduleSync, true);

  let resizeObserver: ResizeObserver | null = null;
  if (typeof ResizeObserver !== "undefined") {
    resizeObserver = new ResizeObserver(scheduleSync);
    resizeObserver.observe(doc.documentElement);
    if (doc.body) resizeObserver.observe(doc.body);
  }

  let mutationObserver: MutationObserver | null = null;
  if (typeof MutationObserver !== "undefined" && doc.body) {
    mutationObserver = new MutationObserver(records => {
      // Only the decoration's own inline style is independent of hit testing and layout.
      if (records.some(record => record.attributeName !== "style" ||
        !(record.target as Element).hasAttribute("data-drag-decoration"))) scheduleSync();
    });
    mutationObserver.observe(doc.body, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ["class", "style", "open", "hidden", "inert", "data-tauri-drag-region", "aria-expanded"],
    });
  }

  // Initial sync after the first paint, plus one immediate measurement so early drags work.
  syncNow();
  scheduleSync();

  const dispose = () => {
    disposed = true;
    if (rafId) {
      win.cancelAnimationFrame(rafId);
      rafId = 0;
    }
    if (clearTimer) {
      win.clearTimeout(clearTimer);
      clearTimer = 0;
    }
    if (win.__ahTitlebarDragMoved === onMoved) {
      win.__ahTitlebarDragMoved = prevCallback;
    }
    if (win.__ahTitlebarDragResync === onResync) {
      win.__ahTitlebarDragResync = prevResyncCallback;
    }
    doc.removeEventListener("pointerdown", onPointerDown, true);
    win.removeEventListener("pointermove", onPointerMove, true);
    win.removeEventListener("pointerup", onPointerUp, true);
    doc.removeEventListener("click", onClick, true);
    win.removeEventListener("resize", scheduleSync);
    doc.removeEventListener("transitionend", scheduleSync, true);
    resizeObserver?.disconnect();
    mutationObserver?.disconnect();
  };

  return { syncNow, dispose };
}
