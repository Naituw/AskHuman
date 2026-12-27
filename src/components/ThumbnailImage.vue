<script setup lang="ts">
import { ref, watch } from "vue";

const props = defineProps<{ src: string | null; alt?: string; loading?: "lazy" }>();
const emit = defineEmits<{ error: [event: Event] }>();
const failed = ref(false);
watch(() => props.src, () => { failed.value = false; });
</script>

<template>
  <img v-if="src && !failed" :src="src" :alt="alt ?? ''" :loading="loading" decoding="async" draggable="false"
    @error="failed = true; emit('error', $event)" />
  <svg v-else class="thumb-placeholder" viewBox="0 0 24 24" fill="none" stroke="currentColor"
    stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
    <rect x="3" y="5" width="18" height="14" rx="2" />
    <circle cx="9" cy="10" r="1.5" />
    <path d="m21 15-5-5L5 21" />
  </svg>
</template>

<style scoped>
.thumb-placeholder {
  position: absolute;
  inset: 0;
  margin: auto;
  width: 24px;
  height: 24px;
  color: var(--text-tertiary);
}
</style>
