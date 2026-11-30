<script setup lang="ts">
// The footer's "Annotations N" button on a note group page, and its list (docs/specs/agent-note-groups.md H10): the notes on
// passages of every card, grouped by the card they belong to, each numbered from 1 as its card's marks are. The rows do what a
// single note's list does (find the passage, edit, delete); the keyboard rules live in the page's controller.
import { computed, nextTick, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { usePopupContext } from "./context";

const { t } = useI18n();
const { noteGroup } = usePopupContext();
const list = noteGroup!.noteList;
const sending = noteGroup!.sending;

const menuEl = ref<HTMLElement | null>(null);
/** Each card's notes with the place of its first row in the whole list: the highlighted row is counted over every card's. */
const cards = computed(() => {
  let start = 0;
  return list.groups.value.map(card => {
    const placed = { ...card, start };
    start += card.notes.length;
    return placed;
  });
});

// The list hangs from the button's right edge; slide it back inside when the window is too narrow for it.
const WINDOW_MARGIN = 12;
const shiftX = ref(0);
async function keepMenuInside() {
  shiftX.value = 0;
  await nextTick();
  const box = menuEl.value?.getBoundingClientRect();
  if (!box || box.width === 0) return;
  shiftX.value = Math.max(0, WINDOW_MARGIN - box.left);
}
watch(list.open, open => {
  if (open) void keepMenuInside();
  else shiftX.value = 0;
});

// Roving focus: the highlighted row owns the focus, so Enter and the screen reader follow the arrows.
watch([list.open, list.index], async ([open, index]) => {
  if (!open) return;
  await nextTick();
  const row = menuEl.value?.querySelectorAll<HTMLElement>(".an-row")[index];
  row?.focus({ preventScroll: true });
  row?.scrollIntoView?.({ block: "nearest" });
});

// Tab (or a click on another control) moving the focus out of the list closes it; the window losing focus does not.
function onFocusOut(event: FocusEvent) {
  const next = event.relatedTarget;
  if (next instanceof Node && menuEl.value && !menuEl.value.contains(next)) list.close(false);
}

/** The quote can run to 2000 characters; a row shows one line of it. */
function excerpt(text: string, max = 60): string {
  const chars = Array.from(text);
  return chars.length > max ? `${chars.slice(0, max).join("")}…` : text;
}
</script>

<template>
  <div v-if="list.count.value > 0" class="qr-anchor an-anchor" @click.stop>
    <div v-if="list.open.value" class="qr-backdrop" @click="list.close()"></div>
    <button
      class="btn qr-trigger an-chip"
      :class="{ open: list.open.value }"
      type="button"
      aria-haspopup="menu"
      :aria-expanded="list.open.value"
      :aria-label="`${t('popup.annotations.chip')} ${list.count.value}`"
      :title="t('popup.annotations.chip')"
      :disabled="sending"
      @click="list.toggle()"
    >
      <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="M21 11.5a8.4 8.4 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.4 8.4 0 0 1-3.8-.9L3 21l1.9-5.7a8.4 8.4 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.4 8.4 0 0 1 3.8-.9h.5a8.5 8.5 0 0 1 8 8z" />
      </svg>
      <span class="an-chip-label">{{ t("popup.annotations.chip") }}</span>
      <span class="an-count">{{ list.count.value }}</span>
    </button>

    <div
      v-if="list.open.value"
      ref="menuEl"
      class="qr-menu an-list"
      :style="shiftX ? { transform: `translateX(${shiftX}px)` } : undefined"
      role="menu"
      :aria-label="t('popup.annotations.chip')"
      @paste.stop
      @focusout="onFocusOut"
    >
      <div class="qr-head">
        <span>{{ t("popup.annotations.listTitle", { n: list.count.value }) }}</span>
        <span class="qr-head-hint">{{ t("popup.annotations.listHint") }}</span>
      </div>
      <template v-for="card in cards" :key="card.id">
        <!-- Which note the rows below belong to: when it came, and how it begins. -->
        <div class="an-card" :data-annotation-card="card.id">
          <span v-if="card.heading.time" class="an-card-time">{{ card.heading.time }}</span>
          <span class="an-card-excerpt">{{ card.heading.excerpt }}</span>
        </div>
        <div
          v-for="(note, i) in card.notes"
          :key="`${card.id}:${note.id}`"
          class="an-row"
          :class="{ hover: card.start + i === list.index.value, lost: !note.anchored }"
          role="menuitem"
          tabindex="0"
          :data-annotation-row="note.id"
          @mousemove="list.index.value = card.start + i"
          @click="list.locate(card.id, note.id)"
        >
          <span class="an-num">{{ i + 1 }}</span>
          <span class="an-row-body">
            <span class="an-row-quote">“{{ excerpt(note.quote) }}”</span>
            <span class="an-row-text">{{ note.note }}</span>
            <span v-if="!note.anchored" class="an-row-lost">{{ t("popup.annotations.unlocated") }}</span>
          </span>
          <span class="an-row-actions">
            <button class="an-icon-btn" type="button" :title="t('popup.annotations.editRow')" :aria-label="t('popup.annotations.editRow')" @click.stop="list.edit(card.id, note.id)">
              <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 20h9" /><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z" /></svg>
            </button>
            <button class="an-icon-btn" type="button" :title="t('popup.annotations.delete')" :aria-label="t('popup.annotations.delete')" @click.stop="list.remove(card.id, note.id)">
              <svg viewBox="0 0 12 12" width="10" height="10" aria-hidden="true"><line x1="2" y1="2" x2="10" y2="10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" /><line x1="10" y1="2" x2="2" y2="10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" /></svg>
            </button>
          </span>
        </div>
      </template>
    </div>
  </div>
</template>
