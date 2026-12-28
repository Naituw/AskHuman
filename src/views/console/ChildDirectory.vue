<script setup lang="ts">
import { computed } from "vue";
import { basename } from "./model";

const props = defineProps<{ path: string }>();
const tooltip = computed(() => `${basename(props.path)}\n${props.path}`);
</script>

<template>
  <span class="child-directory" role="img" :title="tooltip" :aria-label="tooltip">
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M2.5 6a2 2 0 0 1 2-2H9l2.5 3h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-15a2 2 0 0 1-2-2zM3 10h18" />
    </svg>
  </span>
</template>

<style scoped>
.child-directory {
  display: inline-grid;
  place-items: center;
  flex: none;
  width: 17px;
  height: 20px;
  color: var(--text-secondary);
  cursor: help;
}
.child-directory:hover { color: var(--text-primary); }
svg {
  width: 13px;
  height: 13px;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.7;
  stroke-linecap: round;
  stroke-linejoin: round;
}
</style>
