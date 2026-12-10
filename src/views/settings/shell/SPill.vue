<script setup lang="ts">
// A status pill: the state of a whole row or page at a glance (integrated, connected, needs an update).
// A dot is part of a state that can change; a plain pill is a label.
withDefaults(
  defineProps<{
    tone?: "ok" | "warn" | "err" | "info" | "muted";
    dot?: boolean;
    flat?: boolean;
  }>(),
  { tone: "muted" },
);
</script>

<template>
  <span class="sx-pill" :class="[tone, { flat }]"><span v-if="dot" class="dot"></span><slot /></span>
</template>
