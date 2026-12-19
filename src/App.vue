<script setup lang="ts">
import { defineAsyncComponent } from "vue";
import PopupView from "./views/PopupView.vue";
import PopupInboxView from "./views/PopupInboxView.vue";
import { secondaryViewLoader } from "./SecondaryApp.vue";

// Keep both popup routes synchronous, including the default for unrecognized legacy URLs.
const view = new URLSearchParams(window.location.search).get("view") ?? "popup";
const load = secondaryViewLoader(view);
const SecondaryView = load && defineAsyncComponent(load);
</script>

<template>
  <SecondaryView v-if="SecondaryView" />
  <PopupInboxView v-else-if="view === 'popup-inbox'" />
  <PopupView v-else />
</template>
