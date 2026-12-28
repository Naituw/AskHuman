<script setup lang="ts">
import { ref, watchEffect } from "vue";
import {
  applyTableFitLayout,
  clearTableFitLayout,
  measureTableFit,
  prepareTableFitMeasurement,
} from "../../lib/inlineWideBlocks";

const props = defineProps<{ html?: string; card: boolean }>();
const root = ref<HTMLElement | null>(null);
const sticky = ref(false);
const fit = ref(false);
// The table and the panel can resize independently (images, divider, card mode).
watchEffect(onCleanup => {
  const element = root.value;
  const table = element?.querySelector("table");
  if (!element || !table || props.card) {
    if (element && table) clearTableFitLayout(element, table);
    sticky.value = false;
    fit.value = false;
    return;
  }
  const targets: Element[] = [element, table];
  const firstCell = table.rows[0]?.cells[0];
  if (firstCell) targets.push(firstCell);
  const widths = new Map<Element, number>();
  const syncWidths = () => {
    for (const target of targets) widths.set(target, target.getBoundingClientRect().width);
  };
  const measure = () => {
    prepareTableFitMeasurement(element, table);
    const percentBasis = element.getBoundingClientRect().width;
    const result = measureTableFit(table, element.clientWidth);
    applyTableFitLayout(element, table, result.fitCols, result.fits, percentBasis);
    fit.value = result.fits;
    sticky.value = result.sticky;
    syncWidths();
  };
  measure();
  const observer = new ResizeObserver(entries => {
    let changed = false;
    for (const { target, borderBoxSize } of entries) {
      const width = borderBoxSize?.[0]?.inlineSize ?? target.getBoundingClientRect().width;
      if (widths.get(target) === width) continue;
      widths.set(target, width);
      changed = true;
    }
    if (changed) measure();
  });
  for (const target of targets) observer.observe(target, { box: "border-box" });
  onCleanup(() => {
    observer.disconnect();
    clearTableFitLayout(element, table);
    fit.value = false;
  });
}, { flush: "post" });
</script>
<template>
  <!-- The message supplies a snapshot of the hydrated table with temporary highlights removed. -->
  <div ref="root" class="markdown-body inline-block-table table-block" :class="{ 'is-card': card, 'has-sticky-col': sticky, 'is-fit-table': fit }" v-html="html" />
</template>
