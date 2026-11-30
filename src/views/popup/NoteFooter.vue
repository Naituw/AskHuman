<script setup lang="ts">
// A note's footer, and a note group page's: "answer later" on the left, the notes on passages and the one button on the
// right (docs/specs/agent-notes.md D6, docs/specs/agent-note-groups.md H8). It keeps no state: what the button says and does
// comes in as properties and goes out as events, so that a single note and a page of notes draw the same footer. It has no
// sentence of its own (G8): the keycap alone says where the send key is.
import { ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import type { NoteAction } from "./noteGroupLink";

const props = defineProps<{
  /** What the button does: acknowledge (light, with a check), interject or wake (solid). */
  action: NoteAction;
  /** The button's words: the page and a single note say them differently, and while a send is under way it says so. */
  label: string;
  /** A send is under way: the wake confirmation does not hand the focus back while it is. */
  busy: boolean;
  /** The button cannot be pressed: a send is under way, or a picture is still being read. */
  disabled: boolean;
  /** The send key's keycap, or null while it is on a reply field's "Done" instead. */
  keyLabel: string | null;
  /** The wake confirmation is up. */
  wakeOpen: boolean;
  /** The page can take input: when the confirmation closes, the focus goes back where it was only if so. */
  active: boolean;
}>();
const emit = defineEmits<{ send: []; dismissWake: []; confirmWake: [] }>();

const { t } = useI18n();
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
  <!-- A note has nothing to cancel, but like any request it can wait: "answer later" sits where a question's does. -->
  <div class="footer note-footer" data-tauri-drag-region>
    <slot name="later" />
    <span class="spacer"></span>
    <slot name="notes" />
    <button
      class="btn note-send"
      :class="action === 'received' ? 'note-received' : 'btn-primary'"
      type="button"
      :disabled="disabled"
      @click="emit('send')"
    >
      <svg v-if="action === 'received'" class="note-check" viewBox="0 0 24 24" aria-hidden="true"><path d="m5 12.5 4.5 4.5L19 7" /></svg>
      {{ label }}
      <kbd v-if="keyLabel" class="sc">{{ keyLabel }}</kbd>
    </button>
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
          <button ref="wakeSendButton" class="btn btn-primary" type="button" @click="emit('confirmWake')">{{ t("popup.note.wakeSend") }}</button>
        </div>
      </section>
    </template>
  </div>
</template>
