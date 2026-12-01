<script setup lang="ts">
import { ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import type { PopupContext } from "./context";

const props = defineProps<{ owner: PopupContext; targetId: string }>();
const { t } = useI18n();
const section = ref<HTMLElement | null>(null);
watch([() => props.owner, section], ([owner, el], _, onCleanup) => {
  owner.setComposerDockRef(el);
  onCleanup(() => owner.setComposerDockRef(null));
}, { flush: "post" });
</script>

<template>
  <section
    ref="section"
    v-show="owner.dockedComposerQ.value !== null"
    class="composer-dock"
    role="region"
    :aria-label="t('popup.composer.dockedLabel')"
  >
    <button
      v-if="owner.isMulti.value && owner.composerOwnerQ.value !== null"
      class="composer-dock-home"
      type="button"
      :title="t('popup.composer.returnToQuestion')"
      :aria-label="t('popup.composer.returnToQuestion')"
      @click="owner.returnComposerHome"
    >
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="m15 18-6-6 6-6" />
        <path d="M9 12h10" />
      </svg>
      <span>{{ t("popup.question.indexed", { i: owner.composerOwnerQ.value + 1, n: owner.total.value }) }}</span>
    </button>
    <div :id="targetId" class="composer-dock-target"></div>
  </section>
</template>
