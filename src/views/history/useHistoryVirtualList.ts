import { computed, nextTick, onBeforeUnmount, ref, shallowRef, watch, type ObjectDirective, type Ref } from "vue";

const ESTIMATE = 84;
const OVERSCAN = 10;
const INSET = 6;
type Size = { width: number; height: number };

export function rowOffsets(rows: readonly { id: string }[], sizes: ReadonlyMap<string, Size>, width: number) {
  const offsets = [INSET];
  for (const { id } of rows) {
    const size = sizes.get(id);
    offsets.push(offsets[offsets.length - 1] + (size?.width === width ? size.height : ESTIMATE));
  }
  return offsets;
}

/** The final sentinel also anchors any title-only results below the requests. */
export function indexAt(offsets: readonly number[], top: number) {
  let lo = 0;
  let hi = offsets.length - 1;
  while (lo < hi) {
    const mid = Math.ceil((lo + hi) / 2);
    if (offsets[mid] <= top) lo = mid;
    else hi = mid - 1;
  }
  return lo;
}

export function visibleRange(offsets: readonly number[], top: number, height: number) {
  const count = offsets.length - 1;
  const start = Math.max(0, indexAt(offsets, top) - OVERSCAN);
  const end = Math.min(count, indexAt(offsets, top + height) + 1 + OVERSCAN);
  return { start, end, before: offsets[start], after: offsets[count] - offsets[end] + INSET };
}

export function useHistoryVirtualList<T extends { id: string }>(
  rows: Readonly<Ref<T[]>>,
  snapshot: Readonly<Ref<T[]>> = rows,
) {
  const list = ref<HTMLElement | null>(null);
  const sizes = new Map<string, Size>();
  const mounted = new Map<HTMLElement, string>();
  let width = 0;
  const height = ref(0);
  const top = ref(0);
  const offsets = shallowRef(rowOffsets(rows.value, sizes, width));
  const positions = computed(() => new Map(rows.value.map((row, index) => [row.id, index])));
  const range = computed<ReturnType<typeof visibleRange>>(previous => {
    const next = visibleRange(offsets.value, top.value, height.value);
    return previous && previous.start === next.start && previous.end === next.end &&
      previous.before === next.before && previous.after === next.after ? previous : next;
  });
  const visible = computed(() => rows.value.slice(range.value.start, range.value.end));

  let target: { id: string; index: number; alignBottom: boolean } | null = null;

  function onScroll() {
    if (!target && list.value) top.value = list.value.scrollTop;
  }

  function commitScroll() {
    const el = list.value;
    if (!el || target) return;
    el.scrollTop = top.value;
    top.value = el.scrollTop;
  }

  function scroll(topPx: number) {
    top.value = Math.max(0, topPx);
    void nextTick(commitScroll);
  }

  function targetTop(index: number, alignBottom: boolean) {
    const y = offsets.value;
    const start = y[index];
    const desired = alignBottom ? Math.min(start, y[index + 1] - height.value) : start;
    return Math.max(0, Math.min(desired, y[y.length - 1] + INSET - height.value));
  }

  async function scrollToIndex(index: number) {
    if (index === 0) {
      target = null;
      return scroll(0);
    }
    const start = offsets.value[index];
    const bottom = top.value + height.value;
    if (!target && start >= top.value && offsets.value[index + 1] <= bottom) return;
    const seek = { id: rows.value[index].id, index, alignBottom: start >= top.value && start < bottom };
    target = seek;
    top.value = targetTop(index, seek.alignBottom);

    // Each changed window mounts another set of rows. Resolve its heights against the same
    // destination, then commit once the spacers match. Reading scrollTop sooner would include
    // the browser's temporary end clamp as well as our correction for the same shorter rows.
    let rendered;
    do {
      rendered = range.value;
      await nextTick();
      if (target !== seek) return;
      readSizes();
      top.value = targetTop(seek.index, seek.alignBottom);
    } while (rendered !== range.value);
    target = null;
    commitScroll();
  }

  watch(snapshot, entries => {
    const retained = new Set(entries.map(entry => entry.id));
    for (const id of sizes.keys()) if (!retained.has(id)) sizes.delete(id);
  });

  watch(rows, (next, previous) => {
    const old = offsets.value;
    const anchor = indexAt(old, top.value);
    const updated = rowOffsets(next, sizes, width);
    offsets.value = updated;
    if (target) {
      const index = positions.value.get(target.id);
      if (index !== undefined) {
        target.index = index;
        top.value = targetTop(index, target.alignBottom);
        return;
      }
      target = null;
    }
    if (!top.value) return;
    // The title-only section follows the final sentinel. Keep the offset inside that section.
    if (anchor === previous.length) {
      const delta = updated[next.length] - old[anchor];
      if (delta) scroll(top.value + delta);
      return;
    }
    // A refresh can prepend requests or remove the anchor. Keep the next surviving request in place.
    for (let i = anchor; i < previous.length; i++) {
      const index = positions.value.get(previous[i].id);
      if (index === undefined) continue;
      const delta = updated[index] - old[i];
      if (delta) scroll(top.value + delta);
      return;
    }
    scroll(Math.min(top.value, updated[next.length]));
  });

  function readSizes() {
    const el = list.value;
    if (!el || !el.clientHeight) return;
    height.value = el.clientHeight;
    let changed = width !== el.clientWidth;
    width = el.clientWidth;
    for (const [node, id] of mounted) {
      const measured = node.getBoundingClientRect().height;
      const size = sizes.get(id);
      if (!measured || (size?.width === width && size.height === measured)) continue;
      sizes.set(id, { width, height: measured });
      changed = true;
    }
    if (changed) offsets.value = rowOffsets(rows.value, sizes, width);
  }

  function measure() {
    if (target) return;
    const old = offsets.value;
    readSizes();
    if (old === offsets.value || !list.value) return;
    const current = top.value;
    const anchor = indexAt(old, current);
    // Only sizes strictly before the first visible row affect its top edge, in either scroll direction.
    const delta = offsets.value[anchor] - old[anchor];
    if (delta) scroll(current + delta);
  }

  const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
  const vMeasure: ObjectDirective<HTMLElement, string> = {
    mounted(node, { value }) {
      mounted.set(node, value);
      observer?.observe(node);
    },
    unmounted(node) {
      mounted.delete(node);
      observer?.unobserve(node);
    },
  };
  watch(list, (el, old) => {
    if (old) observer?.unobserve(old);
    if (el) {
      observer?.observe(el);
      measure();
    }
  }, { flush: "post" });
  onBeforeUnmount(() => observer?.disconnect());

  return { list, positions, range, visible, vMeasure, onScroll, scrollToIndex };
}
