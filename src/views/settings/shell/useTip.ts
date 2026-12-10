// The window's one floating tip. Whatever carries a `data-tip` (the "i" after a row's title) shows
// that text in a bubble above itself on hover or keyboard focus. The bubble is a single element of
// the window rather than one per control, so no card or fold clips it and it can flip below the
// control when there is no room above. The window wires the returned handlers to its root element;
// a tip needs no listener of its own.
import { nextTick, reactive, type Ref } from "vue";

export interface TipState {
  text: string;
  /** Position of the bubble inside the host, in pixels. */
  left: number;
  top: number;
  on: boolean;
}

const GAP = 8;
const EDGE = 8;

/** `host` is the positioned element the bubble is drawn in; `bubble` is the bubble element itself. */
export function useTip(host: Ref<HTMLElement | null>, bubble: Ref<HTMLElement | null>) {
  const tip = reactive<TipState>({ text: "", left: 0, top: 0, on: false });
  let target: HTMLElement | null = null;

  async function show(el: HTMLElement) {
    const text = el.getAttribute("data-tip");
    if (!text) return;
    target = el;
    tip.on = false;
    tip.text = text;
    // The bubble has to hold the new text before its size can place it.
    await nextTick();
    const root = host.value;
    const box = bubble.value;
    if (target !== el || !root || !box) return;
    const bounds = root.getBoundingClientRect();
    const anchor = el.getBoundingClientRect();
    const width = box.offsetWidth;
    const height = box.offsetHeight;
    const centred = anchor.left + anchor.width / 2 - width / 2 - bounds.left;
    tip.left = Math.max(EDGE, Math.min(centred, bounds.width - width - EDGE));
    const above = anchor.top - height - GAP - bounds.top;
    tip.top = above < EDGE ? anchor.bottom + GAP - bounds.top : above;
    tip.on = true;
  }

  function hide() {
    target = null;
    tip.on = false;
  }

  function carrier(event: Event): HTMLElement | null {
    const node = event.target;
    return node instanceof Element ? node.closest<HTMLElement>("[data-tip]") : null;
  }

  function onOver(event: Event) {
    const el = carrier(event);
    if (el && el !== target) void show(el);
  }

  function onOut(event: Event) {
    const el = carrier(event);
    if (!el || el !== target) return;
    // Moving between the parts of the same control is not leaving it.
    const next = (event as MouseEvent | FocusEvent).relatedTarget;
    if (next instanceof Node && el.contains(next)) return;
    hide();
  }

  return { tip, hide, onOver, onOut };
}
