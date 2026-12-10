<script setup lang="ts">
// A titled group of rows in one card, with an optional footnote under it: the unit every settings
// page is made of. The title may carry an action on the right (a button, a link); a group without a
// title is just the card. A `bare` group has no card of its own: what it holds (the overview's status
// tiles) are cards themselves.
import { useTargetHighlight } from "./useTargetHighlight";

const props = defineProps<{
  title?: string;
  footer?: string;
  /** The address of the group: a deep link or a search hit scrolls to it and lights it up. */
  id?: string;
  bare?: boolean;
}>();
const highlighted = useTargetHighlight(() => props.id);
</script>

<template>
  <section class="sx-group" :id="id" :class="{ 'settings-target-highlight': highlighted }">
    <div v-if="title || $slots.title || $slots.action" class="sx-group-title">
      <h2 v-if="title || $slots.title"><slot name="title">{{ title }}</slot></h2>
      <div v-if="$slots.action" class="sx-group-act"><slot name="action" /></div>
    </div>
    <div v-if="bare" class="sx-bare"><slot /></div>
    <div v-else class="sx-card"><slot /></div>
    <p v-if="footer || $slots.footer" class="sx-group-footer"><slot name="footer">{{ footer }}</slot></p>
  </section>
</template>
