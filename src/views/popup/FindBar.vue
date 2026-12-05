<script setup lang="ts">
// The find bar below the pane toolbar. It drives whichever find session it is given, so a note visit can keep one bar
// (and its focused input) while the note that stands for the page changes.
import { nextTick, onBeforeUnmount, onMounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import type { FindScope } from "./attachmentFind";
import type { FindBarState } from "./useFindSession";

const { find, previewOpen, openOriginal } = defineProps<{
  find: FindBarState;
  previewOpen: boolean;
  openOriginal?: () => void;
}>();

const { t } = useI18n();
const inputEl = ref<HTMLInputElement | null>(null);
onMounted(() => {
  find.findInputEl.value = inputEl.value;
  void nextTick(() => { inputEl.value?.focus({ preventScroll: true }); inputEl.value?.select(); });
});
onBeforeUnmount(() => {
  if (find.findInputEl.value === inputEl.value) find.findInputEl.value = null;
});
</script>

<template>
    <div
      class="popup-find-bar"
      role="search"
      :aria-label="t('popup.find.label')"
      @mousedown.stop
      @click.stop
    >
      <select class="popup-find-scope" :value="find.findScope.value" :aria-label="t('popup.find.scope')" @change="find.openFind(false, ($event.target as HTMLSelectElement).value as FindScope)">
        <option value="question">{{ t('popup.find.question') }}</option>
        <option value="attachment" :disabled="!previewOpen">{{ t('popup.find.attachment') }}</option>
      </select>
      <input
        ref="inputEl"
        class="popup-find-input"
        :class="{ empty: find.findNoMatch.value }"
        type="search"
        enterkeyhint="search"
        autocomplete="off"
        autocorrect="off"
        spellcheck="false"
        :placeholder="t(find.findScope.value === 'attachment' ? 'popup.find.attachmentPlaceholder' : 'popup.find.placeholder')"
        :aria-keyshortcuts="t('popup.find.ariaShortcut')"
        :value="find.findQuery.value"
        @input="find.onFindQueryInput(($event.target as HTMLInputElement).value)"
      />
      <span
        class="popup-find-count"
        :class="{ empty: find.findNoMatch.value }"
        aria-live="polite"
      >{{ find.findCountLabel.value }}</span>
      <button
        type="button"
        class="popup-find-btn"
        :title="t('popup.find.prev')"
        :aria-label="t('popup.find.prev')"
        :disabled="find.findStatus.value !== 'ready' || !find.findTotal.value"
        @click="find.goFind(-1)"
      >
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="m18 15-6-6-6 6" />
        </svg>
      </button>
      <button
        type="button"
        class="popup-find-btn"
        :title="t('popup.find.next')"
        :aria-label="t('popup.find.next')"
        :disabled="find.findStatus.value !== 'ready' || !find.findTotal.value"
        @click="find.goFind(1)"
      >
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="m6 9 6 6 6-6" />
        </svg>
      </button>
      <button
        type="button"
        class="popup-find-btn popup-find-case"
        :class="{ active: find.findCaseSensitive.value }"
        :title="t('popup.find.caseSensitive')"
        :aria-label="t('popup.find.caseSensitive')"
        :aria-pressed="find.findCaseSensitive.value"
        :disabled="!['ready', 'searching'].includes(find.findStatus.value)"
        @click="find.toggleFindCase"
      >
        Aa
      </button>
      <button
        type="button"
        class="popup-find-btn"
        :title="t('popup.find.close')"
        :aria-label="t('popup.find.close')"
        @click="find.closeFind"
      >
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M18 6 6 18" />
          <path d="m6 6 12 12" />
        </svg>
      </button>
      <span v-if="find.findStatus.value !== 'ready'" class="popup-find-status" role="status">
        {{ t(`popup.find.status.${find.findStatus.value}`) }}
        <button v-if="openOriginal && !['loading', 'searching'].includes(find.findStatus.value)" type="button" @click="openOriginal?.()">{{ t('popup.preview.openOriginal') }}</button>
      </span>
    </div>
</template>
