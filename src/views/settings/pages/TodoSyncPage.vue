<script setup lang="ts">
import { useI18n } from "vue-i18n";
import TodoSyncCard from "../TodoSyncCard.vue";
import SPageHead from "../shell/SPageHead.vue";

const { t } = useI18n();
</script>

<template>
  <SPageHead :title="t('settings.experimental.todoSync.title')" />
  <TodoSyncCard />
</template>
