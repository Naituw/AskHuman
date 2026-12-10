<script setup lang="ts">
// A banner at the top of a page for something that needs a look (an update, a channel that failed),
// with the action that fixes it on the right.
import SIcon from "./SIcon.vue";
import type { IconName } from "./icons";
import { useTargetHighlight } from "./useTargetHighlight";

const ICON: Record<"warn" | "err" | "info" | "ok", IconName> = {
  warn: "warn",
  err: "warn",
  info: "about",
  ok: "check",
};

const props = withDefaults(
  defineProps<{
    tone?: "warn" | "err" | "info" | "ok";
    /** The address of the banner: a deep link scrolls to it and lights it up. */
    id?: string;
  }>(),
  { tone: "warn" },
);
const highlighted = useTargetHighlight(() => props.id);
</script>

<template>
  <div class="sx-callout" :id="id" :class="[tone, { 'settings-target-highlight': highlighted }]" role="status">
    <SIcon class="sx-callout-ic" :name="ICON[tone]" />
    <div class="sx-callout-text"><slot /></div>
    <div v-if="$slots.action" class="sx-callout-act"><slot name="action" /></div>
  </div>
</template>
