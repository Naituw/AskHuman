<script setup lang="ts">
// A small "i" that explains a setting on hover or focus, for the long print that would crowd the row.
// The text is shown by the window's one floating tip (useTip.ts), so no card clips it.
import SIcon from "./SIcon.vue";

defineProps<{ text: string }>();
</script>

<template>
  <span class="sx-info" role="img" tabindex="0" :data-tip="text" :aria-label="text">
    <SIcon name="about" />
  </span>
</template>
