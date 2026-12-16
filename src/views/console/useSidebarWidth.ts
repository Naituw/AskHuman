// The width of the Agent window's sidebar. The user sets it by dragging the edge between the sidebar and the page (or with the
// arrow keys on that edge), and the window keeps it for next time. What is kept is the width that was asked for; what is drawn
// is that width held to what the window can give, so a sidebar dragged wide comes back to its width when the window grows.
import { computed, onBeforeUnmount, onMounted, ref } from "vue";

export const SIDEBAR_DEFAULT = 264;
export const SIDEBAR_MIN = 200;
export const SIDEBAR_MAX = 480;
/** The page beside the sidebar keeps at least this much, so that the sidebar cannot push it out of the window. */
export const PAGE_MIN = 400;

const STORE_KEY = "askhuman.console.sidebarWidth";
const STEP = 16;
const STEP_FAST = 64;

/** The widest the sidebar may be in a window `available` wide; never narrower than the least. Unknown room allows the most. */
export function sidebarMax(available: number): number {
  if (!(available > 0)) return SIDEBAR_MAX;
  return Math.max(SIDEBAR_MIN, Math.min(SIDEBAR_MAX, available - PAGE_MIN));
}

export function clampSidebarWidth(width: number, available: number): number {
  return Math.min(sidebarMax(available), Math.max(SIDEBAR_MIN, Math.round(width)));
}

function readStored(): number {
  try {
    const stored = Number(localStorage.getItem(STORE_KEY));
    if (Number.isFinite(stored) && stored > 0) return stored;
  } catch {
    /* A window without storage starts from the default. */
  }
  return SIDEBAR_DEFAULT;
}

export function useSidebarWidth() {
  const asked = ref(readStored());
  const available = ref(typeof window === "undefined" ? 0 : window.innerWidth);
  const dragging = ref(false);
  const width = computed(() => clampSidebarWidth(asked.value, available.value));
  const max = computed(() => sidebarMax(available.value));

  function store(): void {
    try {
      localStorage.setItem(STORE_KEY, String(asked.value));
    } catch {
      /* The width still holds for this run. */
    }
  }

  function ask(next: number): void {
    asked.value = clampSidebarWidth(next, available.value);
  }

  /** The press on the edge: the sidebar follows the pointer until it is let go, and the width is kept then. */
  function beginDrag(event: PointerEvent): void {
    if (event.button !== 0) return;
    event.preventDefault();
    const handle = event.currentTarget as HTMLElement;
    const startX = event.clientX;
    const startWidth = width.value;
    handle.setPointerCapture?.(event.pointerId);
    dragging.value = true;
    const move = (moved: PointerEvent) => ask(startWidth + moved.clientX - startX);
    let ended = false;
    const end = () => {
      if (ended) return;
      ended = true;
      dragging.value = false;
      handle.removeEventListener("pointermove", move);
      handle.removeEventListener("pointerup", end);
      handle.removeEventListener("pointercancel", end);
      handle.removeEventListener("lostpointercapture", end);
      store();
    };
    handle.addEventListener("pointermove", move);
    handle.addEventListener("pointerup", end);
    handle.addEventListener("pointercancel", end);
    handle.addEventListener("lostpointercapture", end);
  }

  /** The keys of a window splitter: arrows step the edge (Shift for a longer step), Home and End go to its ends. */
  function onKeydown(event: KeyboardEvent): void {
    const step = event.shiftKey ? STEP_FAST : STEP;
    const target =
      event.key === "ArrowLeft" ? width.value - step
      : event.key === "ArrowRight" ? width.value + step
      : event.key === "Home" ? SIDEBAR_MIN
      : event.key === "End" ? max.value
      : null;
    if (target === null) return;
    event.preventDefault();
    ask(target);
    store();
  }

  /** A double click on the edge gives the sidebar its own width back. */
  function reset(): void {
    asked.value = SIDEBAR_DEFAULT;
    store();
  }

  const syncAvailable = () => {
    available.value = window.innerWidth;
  };
  onMounted(() => {
    syncAvailable();
    window.addEventListener("resize", syncAvailable);
  });
  onBeforeUnmount(() => window.removeEventListener("resize", syncAvailable));

  return { width, max, dragging, beginDrag, onKeydown, reset };
}
