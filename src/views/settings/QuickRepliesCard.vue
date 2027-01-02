<script setup lang="ts">
// Quick replies group (question window page, docs/specs/special-replies.md D27): the list the popup's Quick reply menu and the
// phone's reply menu offer. `null` in the config means "never edited": the card then shows the factory replies in the
// interface language, and the first edit turns them into the user's own list. Rows are plain text inputs that save when
// they lose focus; the handle at the left drags a row (or moves it with ↑ / ↓) and the cross deletes it.
import { computed, nextTick, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { quickReplyDefaults } from "../../lib/ipc";
import type { QuickReplyDefaults } from "../../lib/types";
import { useSettingsContext } from "./context";
import { QUICK_REPLIES_MAX, QUICK_REPLY_MAX_CHARS, sanitizeQuickReplies } from "./quickReplies";
import SGroup from "./shell/SGroup.vue";
import SInfo from "./shell/SInfo.vue";

interface Row {
  /** Stable across reordering, so each input keeps its own focus and caret. */
  id: number;
  text: string;
}

const { t, locale } = useI18n();
const ctx = useSettingsContext();
const { persist } = ctx;
// The page only renders this group once the config has loaded.
const config = computed(() => ctx.config.value!);

const root = ref<HTMLElement | null>(null);
const factory = ref<QuickReplyDefaults>({ en: [], zh: [] });
const factoryList = computed(() => (String(locale.value).startsWith("zh") ? factory.value.zh : factory.value.en));
const usingDefaults = computed(() => config.value.general.quickReplies === null);

let nextId = 1;
const toRows = (texts: readonly string[]): Row[] => texts.map((text) => ({ id: nextId++, text }));
const list = computed(() => config.value.general.quickReplies ?? factoryList.value);
const rows = ref<Row[]>(toRows(list.value));
const full = computed(() => rows.value.length >= QUICK_REPLIES_MAX);
const editing = ref(false);
const dragId = ref<number | null>(null);

// Keep input and handle identities during local edits. Pick up deferred changes on blur.
watch([list, editing, dragId], ([texts, typing, dragging]) => {
  if (typing || dragging !== null) return;
  if (texts.length !== rows.value.length || texts.some((text, i) => text !== rows.value[i].text)) {
    rows.value = toRows(texts);
  }
});
onMounted(async () => {
  try {
    factory.value = await quickReplyDefaults();
  } catch {
    // Without the factory list the card simply starts empty; editing still works.
  }
});

/** Stores what the rows hold (blank ones are left out) and saves the settings. */
function commit() {
  editing.value = false;
  config.value.general.quickReplies = sanitizeQuickReplies(rows.value.map((row) => row.text));
  void persist();
}

function onChange(index: number) {
  const row = rows.value[index];
  if (!row) return;
  // A row that was emptied is a deleted row.
  if (!row.text.trim()) rows.value.splice(index, 1);
  commit();
}

/** Leaving a row blank (a fresh one nobody typed in) drops it; nothing was stored for it. */
function dropIfBlank(id: number) {
  editing.value = false;
  const index = rows.value.findIndex((row) => row.id === id);
  if (index !== -1 && !rows.value[index].text.trim()) rows.value.splice(index, 1);
}

function remove(index: number) {
  rows.value.splice(index, 1);
  commit();
}

async function add() {
  if (full.value) return;
  const row: Row = { id: nextId++, text: "" };
  editing.value = true;
  rows.value.push(row);
  await nextTick();
  root.value?.querySelector<HTMLInputElement>(`[data-row-id="${row.id}"] input`)?.focus();
}

function restore() {
  config.value.general.quickReplies = null;
  editing.value = false;
  void persist();
}

function moveRow(from: number, to: number) {
  if (from === to || to < 0 || to >= rows.value.length) return;
  const [row] = rows.value.splice(from, 1);
  rows.value.splice(to, 0, row);
}

function focusHandle(id: number) {
  root.value?.querySelector<HTMLElement>(`[data-row-id="${id}"] .qrc-handle`)?.focus();
}

/** ↑ / ↓ on a handle moves its row, the way a drag would. */
async function onHandleKey(event: KeyboardEvent, index: number) {
  const delta = event.key === "ArrowUp" ? -1 : event.key === "ArrowDown" ? 1 : 0;
  if (!delta) return;
  event.preventDefault();
  const target = index + delta;
  if (target < 0 || target >= rows.value.length) return;
  const id = rows.value[index].id;
  moveRow(index, target);
  commit();
  await nextTick();
  focusHandle(id);
}

// Dragging: the row under the pointer takes the dragged row's place while the pointer moves; the order is saved on release.
function onHandleDown(event: PointerEvent, index: number) {
  if (event.button !== 0) return;
  (event.currentTarget as HTMLElement).setPointerCapture?.(event.pointerId);
  dragId.value = rows.value[index].id;
}

function rowIndexAt(y: number): number {
  const items = Array.from(root.value?.querySelectorAll<HTMLElement>(".qrc-row") ?? []);
  for (let i = 0; i < items.length; i++) {
    const rect = items[i].getBoundingClientRect();
    if (y < rect.top + rect.height / 2) return i;
  }
  return items.length - 1;
}

function onHandleMove(event: PointerEvent) {
  if (dragId.value === null) return;
  const from = rows.value.findIndex((row) => row.id === dragId.value);
  const to = rowIndexAt(event.clientY);
  if (from !== -1 && to !== -1) moveRow(from, to);
}

function onHandleUp() {
  if (dragId.value === null) return;
  dragId.value = null;
  commit();
}
</script>

<template>
  <SGroup id="quick-replies" data-testid="quick-replies-card">
    <template #title>
      {{ t("settings.quickReplies.title") }}
      <SInfo :text="t('settings.quickReplies.hint', { max: QUICK_REPLIES_MAX })" />
    </template>
    <div ref="root" class="qrc">
      <ul v-if="rows.length" class="qrc-list">
        <li
          v-for="(row, i) in rows"
          :key="row.id"
          class="qrc-row"
          :class="{ dragging: dragId === row.id }"
          :data-row-id="row.id"
          data-testid="quick-reply-row"
        >
          <button
            class="qrc-handle"
            type="button"
            data-testid="quick-reply-handle"
            :title="t('settings.quickReplies.drag')"
            :aria-label="t('settings.quickReplies.drag')"
            @pointerdown="onHandleDown($event, i)"
            @pointermove="onHandleMove"
            @pointerup="onHandleUp"
            @pointercancel="onHandleUp"
            @keydown="onHandleKey($event, i)"
          >
            <svg viewBox="0 0 24 24" width="14" height="14" fill="currentColor" aria-hidden="true">
              <circle cx="9" cy="6" r="1.6" />
              <circle cx="15" cy="6" r="1.6" />
              <circle cx="9" cy="12" r="1.6" />
              <circle cx="15" cy="12" r="1.6" />
              <circle cx="9" cy="18" r="1.6" />
              <circle cx="15" cy="18" r="1.6" />
            </svg>
          </button>
          <input
            v-model="row.text"
            class="input qrc-input"
            type="text"
            data-testid="quick-reply-input"
            :maxlength="QUICK_REPLY_MAX_CHARS"
            :placeholder="t('settings.quickReplies.placeholder')"
            @input="editing = true"
            @change="onChange(i)"
            @blur="dropIfBlank(row.id)"
            @keydown.enter.prevent="($event.target as HTMLInputElement).blur()"
          />
          <button
            class="qrc-remove"
            type="button"
            data-testid="quick-reply-remove"
            :title="t('settings.quickReplies.remove')"
            :aria-label="t('settings.quickReplies.remove')"
            @click="remove(i)"
          >
            <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
              <path d="M6 6l12 12M18 6 6 18" />
            </svg>
          </button>
        </li>
      </ul>
      <div class="qrc-actions">
        <button class="btn" type="button" data-testid="quick-reply-add" :disabled="full" @click="add">
          {{ t("settings.quickReplies.add") }}
        </button>
        <span v-if="full" class="qrc-note qrc-full">{{ t("settings.quickReplies.full", { max: QUICK_REPLIES_MAX }) }}</span>
        <span class="qrc-spacer"></span>
        <button v-if="!usingDefaults" class="btn" type="button" data-testid="quick-reply-restore" @click="restore">
          {{ t("settings.quickReplies.restore") }}
        </button>
      </div>
    </div>
  </SGroup>
</template>

<style scoped>
.qrc {
  padding: 10px 14px 12px;
}
.qrc-list {
  list-style: none;
  margin: 0 0 8px;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.qrc-row {
  display: flex;
  align-items: center;
  gap: 6px;
  border-radius: var(--radius-sm);
}
.qrc-row.dragging {
  opacity: 0.7;
  background: color-mix(in srgb, var(--accent) 10%, transparent);
}
.qrc-input {
  flex: 1 1 auto;
  min-width: 0;
}
.qrc-handle,
.qrc-remove {
  flex: none;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 24px;
  height: 28px;
  padding: 0;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text-tertiary);
  cursor: default;
}
.qrc-handle {
  cursor: grab;
  touch-action: none;
}
.qrc-handle:hover,
.qrc-remove:hover {
  color: var(--text-primary);
  background: var(--sx-hover);
}
.qrc-handle:focus-visible,
.qrc-remove:focus-visible {
  outline: none;
  box-shadow: var(--focus-ring);
}
.qrc-note {
  margin: 0 0 8px;
  color: var(--text-secondary);
  font-size: 12px;
  line-height: 1.5;
}
.qrc-actions {
  display: flex;
  align-items: center;
  gap: 10px;
}
.qrc-full {
  margin: 0;
}
.qrc-spacer {
  flex: 1 1 auto;
}
</style>
