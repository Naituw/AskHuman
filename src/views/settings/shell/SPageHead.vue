<script setup lang="ts">
// The head of a page: the title with its status beside it and an action on the right. A page is not
// introduced by a line of text under its title; what is on it should explain itself. A sub-page's way
// back to its parent is the trail in the bar above (SettingsBar), not part of the head.
defineProps<{
  title: string;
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
    </div>
  </header>
</template>
