<script setup lang="ts">
// The footer's "Annotations N" button and its unified list (docs/specs/message-annotations.md D13,
// docs/specs/attachment-annotations.md A8): groups notes across Message, attachments, linked files,
// and reply images. Clicking any row opens/switches the right preview panel and flashes its target.
import { computed, nextTick, ref, unref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { formatTextLocation } from "../../lib/attachmentAnnotations";
import { summarizeHtmlEntry } from "../../lib/htmlAnnotations";
import { usePopupContext } from "./context";

const { t } = useI18n();
const {
  annotationNotes,
  annotationListOpen,
  annotationListIndex,
  toggleAnnotationList,
  closeAnnotationList,
  locateAnnotation,
  editAnnotation,
  removeAnnotation,
  attachmentAnnotations,
  submitting,
  noteReplyDisabled,
} = usePopupContext();

const menuEl = ref<HTMLElement | null>(null);
const messageNotes = computed(() => unref(annotationNotes) ?? []);
const attachmentGroups = computed(() => attachmentAnnotations?.drawerGroups.value ?? []);
const count = computed(
  () => messageNotes.value.length + (attachmentAnnotations?.attachmentAnnotationCount.value ?? 0),
);
const showMessageGroupHeader = computed(
  () => messageNotes.value.length > 0 && attachmentGroups.value.length > 0,
);

watch(count, n => {
  if (!n && annotationListOpen.value) closeAnnotationList();
  else if (annotationListIndex.value >= n) annotationListIndex.value = n - 1;
});

// The rendered menu includes attachment rows after the message rows.
function onListKey(event: KeyboardEvent) {
  if (!attachmentGroups.value.length || event.isComposing || event.metaKey || event.ctrlKey || event.altKey) return;
  const rows = menuEl.value!.querySelectorAll<HTMLElement>(".an-row");
  const index = Array.from(rows).findIndex(row => row.contains(document.activeElement));
  if (index < 0) return;
  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
    annotationListIndex.value = (index + (event.key === "ArrowDown" ? 1 : -1) + rows.length) % rows.length;
  } else if (index < messageNotes.value.length || event.target instanceof HTMLButtonElement) {
    return;
  } else if (event.key === "Enter" || event.key === " ") {
    rows[index].click();
  } else if (event.key === "Delete" || event.key === "Backspace") {
    rows[index].querySelector<HTMLButtonElement>(".an-icon-btn")?.click();
  } else if (event.key !== "e") return;
  event.preventDefault();
  event.stopPropagation();
}

const WINDOW_MARGIN = 12;
const shiftX = ref(0);
async function keepMenuInside() {
  shiftX.value = 0;
  await nextTick();
  const box = menuEl.value?.getBoundingClientRect();
  if (!box || box.width === 0) return;
  shiftX.value = Math.max(0, WINDOW_MARGIN - box.left);
}
watch(annotationListOpen, (open) => {
  if (open) void keepMenuInside();
  else shiftX.value = 0;
});

watch([annotationListOpen, annotationListIndex], async ([open, index]) => {
  if (!open) return;
  await nextTick();
  const row = menuEl.value?.querySelectorAll<HTMLElement>(".an-row")[index as number];
  row?.focus({ preventScroll: true });
  row?.scrollIntoView?.({ block: "nearest" });
});

function onFocusOut(event: FocusEvent) {
  const next = event.relatedTarget;
  if (next instanceof Node && menuEl.value && !menuEl.value.contains(next)) closeAnnotationList(false);
}

function excerpt(text: string, max = 60): string {
  const chars = Array.from(text);
  return chars.length > max ? `${chars.slice(0, max).join("")}…` : text;
}

function onLocateAttachmentText(noteId: number) {
  attachmentAnnotations?.locateTextNote(noteId);
  closeAnnotationList(false);
}

function onLocateImageMark(target: Parameters<NonNullable<typeof attachmentAnnotations>["locateImageMark"]>[0], markId: string) {
  attachmentAnnotations?.locateImageMark(target, markId);
  closeAnnotationList(false);
}

function onLocateHtmlEntry(target: Parameters<NonNullable<typeof attachmentAnnotations>["locateHtmlEntry"]>[0], entryId: string) {
  attachmentAnnotations?.locateHtmlEntry(target, entryId);
  closeAnnotationList(false);
}
</script>

<template>
  <div v-if="count > 0" class="qr-anchor an-anchor" @click.stop>
    <div v-if="annotationListOpen" class="qr-backdrop" @click="closeAnnotationList()"></div>
    <button
      class="btn qr-trigger an-chip"
      :class="{ open: annotationListOpen }"
      type="button"
      aria-haspopup="menu"
      :aria-expanded="annotationListOpen"
      :aria-label="`${t('popup.annotations.chip')} ${count}`"
      :title="t('popup.annotations.chip')"
      :disabled="submitting || noteReplyDisabled"
      @click="toggleAnnotationList()"
    >
      <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="M21 11.5a8.4 8.4 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.4 8.4 0 0 1-3.8-.9L3 21l1.9-5.7a8.4 8.4 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.4 8.4 0 0 1 3.8-.9h.5a8.5 8.5 0 0 1 8 8z" />
      </svg>
      <span class="an-chip-label">{{ t("popup.annotations.chip") }}</span>
      <span class="an-count">{{ count }}</span>
    </button>

    <div
      v-if="annotationListOpen"
      ref="menuEl"
      class="qr-menu an-list"
      :style="shiftX ? { transform: `translateX(${shiftX}px)` } : undefined"
      role="menu"
      :aria-label="t('popup.annotations.chip')"
      @paste.stop
      @focusout="onFocusOut"
      @keydown="onListKey"
    >
      <div class="qr-head">
        <span>{{ t("popup.annotations.listTitle", { n: count }) }}</span>
        <span class="qr-head-hint">{{ t("popup.annotations.listHint") }}</span>
      </div>

      <!-- Message notes group -->
      <div v-if="showMessageGroupHeader" class="an-group-head">
        <span class="an-group-name">{{ t("popup.annotations.groupMessage") }}</span>
        <span class="an-group-count">{{ messageNotes.length }}</span>
      </div>
      <div
        v-for="(note, i) in messageNotes"
        :key="`msg-${note.id}`"
        class="an-row"
        :class="{ hover: i === annotationListIndex, lost: !note.anchored }"
        role="menuitem"
        tabindex="0"
        :data-annotation-row="note.id"
        @mousemove="annotationListIndex = i"
        @click="locateAnnotation(note.id)"
      >
        <span class="an-num">{{ i + 1 }}</span>
        <span class="an-row-body">
          <span class="an-row-quote">“{{ excerpt(note.quote) }}”</span>
          <span class="an-row-text">{{ note.note }}</span>
          <span v-if="!note.anchored" class="an-row-lost">{{ t("popup.annotations.unlocated") }}</span>
        </span>
        <span class="an-row-actions">
          <button class="an-icon-btn" type="button" :title="t('popup.annotations.editRow')" :aria-label="t('popup.annotations.editRow')" @click.stop="editAnnotation(note.id)">
            <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 20h9" /><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z" /></svg>
          </button>
          <button class="an-icon-btn" type="button" :title="t('popup.annotations.delete')" :aria-label="t('popup.annotations.delete')" @click.stop="removeAnnotation(note.id)">
            <svg viewBox="0 0 12 12" width="10" height="10" aria-hidden="true"><line x1="2" y1="2" x2="10" y2="10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" /><line x1="10" y1="2" x2="2" y2="10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" /></svg>
          </button>
        </span>
      </div>

      <!-- Attachment / linked file / reply image groups -->
      <template v-for="group in attachmentGroups" :key="group.key">
        <div class="an-group-head">
          <span class="an-group-name" :title="group.label">{{ group.label }}</span>
          <span class="an-group-count">
            {{
              group.kind === "text"
                ? group.textNotes.length
                : group.kind === "image"
                  ? group.imageMarks.length
                  : group.htmlEntries.length
            }}
          </span>
        </div>

        <template v-if="group.kind === 'text'">
          <div
            v-for="(note, ti) in group.textNotes"
            :key="`att-txt-${note.id}`"
            class="an-row"
            role="menuitem"
            tabindex="0"
            @click="onLocateAttachmentText(note.id)"
          >
            <span class="an-num">{{ ti + 1 }}</span>
            <span class="an-row-body">
              <span v-if="formatTextLocation(note)" class="an-row-loc">{{ formatTextLocation(note) }}</span>
              <span class="an-row-quote">“{{ excerpt(note.quote) }}”</span>
              <span class="an-row-text">{{ note.note }}</span>
            </span>
            <span class="an-row-actions">
              <button
                class="an-icon-btn"
                type="button"
                :title="t('popup.annotations.delete')"
                :aria-label="t('popup.annotations.delete')"
                @click.stop="attachmentAnnotations?.removeTextNote(note.id)"
              >
                <svg viewBox="0 0 12 12" width="10" height="10" aria-hidden="true"><line x1="2" y1="2" x2="10" y2="10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" /><line x1="10" y1="2" x2="2" y2="10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" /></svg>
              </button>
            </span>
          </div>
        </template>

        <template v-else-if="group.kind === 'image'">
          <div
            v-for="mark in group.imageMarks"
            :key="`att-img-${mark.id}`"
            class="an-row"
            role="menuitem"
            tabindex="0"
            @click="onLocateImageMark(group.target, mark.id)"
          >
            <span class="an-num an-num-img">{{ mark.number }}</span>
            <span class="an-row-body">
              <span class="an-row-loc">{{ t(`popup.imageAnnotate.kind.${mark.geometry.kind}`) }}</span>
              <span v-if="mark.note" class="an-row-text">{{ mark.note }}</span>
              <span v-else class="an-row-empty">{{ t("popup.imageAnnotate.noNote") }}</span>
            </span>
            <span class="an-row-actions">
              <button
                class="an-icon-btn"
                type="button"
                :title="t('popup.annotations.delete')"
                :aria-label="t('popup.annotations.delete')"
                @click.stop="attachmentAnnotations?.removeImageMark(group.target, mark.id)"
              >
                <svg viewBox="0 0 12 12" width="10" height="10" aria-hidden="true"><line x1="2" y1="2" x2="10" y2="10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" /><line x1="10" y1="2" x2="2" y2="10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" /></svg>
              </button>
            </span>
          </div>
        </template>

        <template v-else>
          <div
            v-for="entry in group.htmlEntries"
            :key="`att-html-${entry.id}`"
            class="an-row"
            role="menuitem"
            tabindex="0"
            @click="onLocateHtmlEntry(group.target, entry.id)"
          >
            <span class="an-num">{{ entry.number }}</span>
            <span class="an-row-body">
              <span class="an-row-loc">{{ t(`popup.htmlAnnotate.kind.${entry.kind}`) }} · {{ excerpt(summarizeHtmlEntry(entry).title, 48) }}</span>
              <span v-if="entry.note" class="an-row-text">{{ entry.note }}</span>
              <span v-else class="an-row-empty">{{ t("popup.htmlAnnotate.noNote") }}</span>
            </span>
            <span class="an-row-actions">
              <button
                class="an-icon-btn"
                type="button"
                :title="t('popup.annotations.delete')"
                :aria-label="t('popup.annotations.delete')"
                @click.stop="attachmentAnnotations?.removeHtmlEntry(group.target, entry.id)"
              >
                <svg viewBox="0 0 12 12" width="10" height="10" aria-hidden="true"><line x1="2" y1="2" x2="10" y2="10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" /><line x1="10" y1="2" x2="2" y2="10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" /></svg>
              </button>
            </span>
          </div>
        </template>
      </template>
    </div>
  </div>
</template>
