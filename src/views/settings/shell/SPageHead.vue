<script setup lang="ts">
// The head of a page: the title with its status beside it and an action on the right, and one line of
// what the page is for. A sub-page's way back to its parent is the trail in the bar above (SettingsBar),
// not part of the head.
defineProps<{
  title: string;
  sub?: string;
}>();
</script>

<template>
  <header class="sx-head-wrap">
    <div class="sx-head">
      <div class="sx-head-line">
        <slot name="lead" />
        <h1>{{ title }}</h1>
        <slot name="status" />
        <span class="sx-head-spacer"></span>
        <slot name="action" />
      </div>
      <p v-if="sub || $slots.sub" class="sx-head-sub"><slot name="sub">{{ sub }}</slot></p>
    </div>
  </header>
</template>
