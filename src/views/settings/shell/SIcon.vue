<script setup lang="ts">
// One of the settings window's icons (shell/icons.ts), drawn in the colour of the text around it.
import { ICON_PATHS, type IconName } from "./icons";

defineProps<{ name: IconName }>();
</script>

<template>
  <svg
    viewBox="0 0 16 16"
    fill="none"
    stroke="currentColor"
    stroke-width="1.6"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
  >
    <path v-for="d in ICON_PATHS[name]" :key="d" :d="d" />
  </svg>
</template>
