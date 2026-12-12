<script setup lang="ts">
import { useI18n } from "vue-i18n";
import { usePopupContext } from "./context";

const { t } = useI18n();
const { messageText, copiedMessage, copyMessage, viewSource } = usePopupContext();
</script>

<template>
  <div v-if="messageText.trim()" class="msg-tools">
    <button
      class="mt-btn"
      :class="{ done: copiedMessage }"
      type="button"
      :title="copiedMessage ? t('common.copied') : t('popup.view.copyMessage')"
      :aria-label="t('popup.view.copyMessage')"
      @click="copyMessage"
    >
      <svg class="mt-ico mt-copy" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="9" y="9" width="13" height="13" rx="2" /><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" /></svg>
      <svg class="mt-ico mt-check" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5" /></svg>
    </button>
    <button
      class="mt-btn"
      :class="{ active: viewSource }"
      type="button"
      :title="viewSource ? t('popup.view.viewRendered') : t('popup.view.viewSource')"
      :aria-label="viewSource ? t('popup.view.viewRendered') : t('popup.view.viewSource')"
      @click="viewSource = !viewSource"
    >
      <svg class="mt-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><polyline points="18 16 22 12 18 8" /><polyline points="6 8 2 12 6 16" /><line x1="14.5" y1="4" x2="9.5" y2="20" /></svg>
    </button>
  </div>
</template>
