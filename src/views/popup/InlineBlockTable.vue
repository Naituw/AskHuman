<script setup lang="ts">
import { ref, watchEffect } from "vue";
import { hasStickyFirstColumn } from "../../lib/inlineWideBlocks";

const props = defineProps<{ html?: string; card: boolean }>();
const root = ref<HTMLElement | null>(null);
const sticky = ref(false);
// The table and the panel can resize independently (images, divider, card mode).
watchEffect(onCleanup => {
  const element = root.value;
  const table = element?.querySelector("table");
  if (!element || !table || props.card) { sticky.value = false; return; }
  const measure = () => { sticky.value = hasStickyFirstColumn(table, element.clientWidth); };
  measure();
  const observer = new ResizeObserver(measure);
  observer.observe(element);
  observer.observe(table);
  observer.observe(table.rows[0].cells[0]);
  onCleanup(() => observer.disconnect());
}, { flush: "post" });
</script>
<template>
  <!-- The message supplies a snapshot of the hydrated table with temporary highlights removed. -->
  <div ref="root" class="markdown-body inline-block-table table-block" :class="{ 'is-card': card, 'has-sticky-col': sticky }" v-html="html" />
</template>
