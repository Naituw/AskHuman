<script setup lang="ts">
import { ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { primaryShortcutLabel } from "../../lib/platform";

const props = defineProps<{
  /** A send is under way: the wake confirmation does not hand the focus back while it is. */
  busy: boolean;
  /** The wake confirmation is up. */
  wakeOpen: boolean;
  /** The page can take input: when the confirmation closes, the focus goes back where it was only if so. */
  active: boolean;
}>();
const emit = defineEmits<{ dismissWake: []; confirmWake: [] }>();

const { t } = useI18n();
const wakeShortcut = primaryShortcutLabel("↵");
const wakeCancelButton = ref<HTMLButtonElement | null>(null);
const wakeSendButton = ref<HTMLButtonElement | null>(null);
let wakeReturnFocus: HTMLElement | null = null;
watch(wakeCancelButton, (button, previous) => {
  if (button) {
    wakeReturnFocus = document.activeElement as HTMLElement | null;
    button.focus();
  } else if (previous) {
    if (props.active && !props.busy) wakeReturnFocus?.focus({ preventScroll: true });
    wakeReturnFocus = null;
  }
}, { flush: "post" });
</script>

<template>
  <template v-if="wakeOpen">
    <div class="qr-backdrop" @click="emit('dismissWake')"></div>
    <section
      class="note-wake-confirm"
      role="alertdialog"
      aria-modal="true"
      :aria-label="t('popup.note.wakeTitle')"
      @keydown.tab.prevent="($event.target === wakeCancelButton ? wakeSendButton : wakeCancelButton)?.focus()"
    >
      <h3>{{ t("popup.note.wakeTitle") }}</h3>
      <p>{{ t("popup.note.wakeDescription") }}</p>
      <div class="note-wake-actions">
        <button ref="wakeCancelButton" class="btn" type="button" @click="emit('dismissWake')">{{ t("common.cancel") }}</button>
        <button ref="wakeSendButton" class="btn btn-primary" type="button" @click="emit('confirmWake')">
          {{ t("popup.note.wakeSend") }}<kbd class="sc">{{ wakeShortcut }}</kbd>
        </button>
      </div>
    </section>
  </template>
</template>
