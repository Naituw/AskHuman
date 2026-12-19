<script setup lang="ts">
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import { absoluteTimeLabel } from "../../lib/relativeTime";
import type { TodoClaim, TodoDoneEntry, TodoEntry } from "../../lib/types";
import TodoAttachmentList from "./TodoAttachmentList.vue";
import TodoClaimBadge from "./TodoClaimBadge.vue";

const props = defineProps<{
  entry: TodoEntry | TodoDoneEntry;
  project: string;
  relativeTime: (ms: number) => string;
  copied: boolean;
  origin: string | null;
  previewSelectedId: string | null;
  agentLabel: (kind?: string | null) => string;
  index?: number;
  sortable?: boolean;
  dragging?: boolean;
  completing?: boolean;
  selected?: boolean;
  dropTarget?: boolean;
  attachmentBusy?: boolean;
  attachmentError?: string;
  confirmRemoveId?: string | null;
  attachmentHint?: string | null;
  confirmDelete?: boolean;
  editText?: string;
  editSaving?: boolean;
  setEditInputRef?: (el: unknown) => void;
  claim?: TodoClaim | null;
  threadOpen?: boolean;
  canCreateTask?: boolean;
}>();

const emit = defineEmits<{
  select: [id: string, focus?: boolean];
  sortStart: [index: number, event: PointerEvent];
  sortEnter: [index: number];
  check: [id: string];
  restore: [id: string];
  remove: [id: string];
  copy: [id: string, text: string];
  edit: [entry: TodoEntry];
  "update:editText": [text: string];
  editKeydown: [event: KeyboardEvent];
  save: [];
  cancel: [];
  attach: [entry: TodoEntry];
  removeAttachment: [entry: TodoEntry, attachmentId: string];
  cancelRemove: [];
  preview: [id: string, attachmentIds: string[]];
  release: [entry: TodoEntry];
  toggleReminder: [entry: TodoEntry];
  openThread: [id: string];
  toggleThread: [id: string];
  createTask: [entry: TodoEntry];
}>();

const { t } = useI18n();
const LAPTOP_PATH = "M3.4 4.2h9.2v6.1H3.4zM1.8 12.2h12.4";
const e = computed<TodoEntry>(() => props.entry);
const done = computed(() => "doneAtMs" in props.entry ? props.entry : null);
const timestamp = computed(() => done.value?.doneAtMs ?? e.value.createdAtMs);
const time = computed(() => props.relativeTime(timestamp.value));
const hovered = ref(false);
const focused = ref(false);
const draft = computed({
  get: () => props.editText ?? "",
  set: (value: string) => emit("update:editText", value),
});

/** Who finished a todo, for the history row: an Agent that reported it, or a task it was started as. */
function doneByLabel(h: TodoDoneEntry): string {
  if (h.doneHow === "agent" && h.doneBy) {
    return t("todosWin.doneByAgent", { agent: props.agentLabel(h.doneBy) });
  }
  if (h.doneHow === "dispatched") return t("todosWin.doneDispatched");
  return "";
}

</script>

<template>
  <li
    class="td-row"
    :class="{
      'td-hist-row': done,
      dragging,
      completing,
      selected,
      'file-drop-target': dropTarget,
      'attachment-busy': attachmentBusy,
    }"
    :data-todo-file-drop="done ? undefined : e.id"
    :data-todo-row-id="done ? undefined : e.id"
    :tabindex="done ? undefined : 0"
    :aria-label="done ? undefined : e.text"
    @click="!done && emit('select', e.id, true)"
    @focus="!done && emit('select', e.id)"
    @pointerdown.capture="!done && emit('select', e.id)"
    @pointerenter="index !== undefined && emit('sortEnter', index)"
  >
    <span
      class="td-handle-slot"
      :class="{ active: sortable }"
    >
      <span
        v-if="sortable"
        class="td-handle"
        :title="t('todosWin.dragHint')"
        @pointerdown="emit('sortStart', index!, $event)"
      >
        <svg viewBox="0 0 10 14" aria-hidden="true">
          <circle cx="3" cy="3" r="1.1" fill="currentColor" />
          <circle cx="7" cy="3" r="1.1" fill="currentColor" />
          <circle cx="3" cy="7" r="1.1" fill="currentColor" />
          <circle cx="7" cy="7" r="1.1" fill="currentColor" />
          <circle cx="3" cy="11" r="1.1" fill="currentColor" />
          <circle cx="7" cy="11" r="1.1" fill="currentColor" />
        </svg>
      </span>
    </span>

    <button
      v-if="done"
      type="button"
      class="td-check td-check-hist"
      :aria-label="t('todosWin.restore')"
      @click.stop="emit('restore', e.id)"
    >
      <svg class="td-check-done" viewBox="0 0 16 16" aria-hidden="true">
        <circle cx="8" cy="8" r="7" fill="currentColor" />
        <path
          d="M5 8.2 L7.1 10.3 L11.2 5.8"
          fill="none"
          stroke="#fff"
          stroke-width="1.6"
          stroke-linecap="round"
          stroke-linejoin="round"
        />
      </svg>
      <svg class="td-check-restore" viewBox="0 0 16 16" aria-hidden="true">
        <circle cx="8" cy="8" r="7" fill="currentColor" />
        <!-- Restore glyph inset inside the disc so it does not fill the circle. -->
        <path
          d="M7 5.1 L5.4 6.8 L7 8.5 M5.4 6.8 H9.6 A2.1 2.1 0 0 1 9.6 11 H7.4"
          fill="none"
          stroke="#fff"
          stroke-width="1.25"
          stroke-linecap="round"
          stroke-linejoin="round"
        />
      </svg>
    </button>
    <button
      v-else
      type="button"
      class="td-check"
      :class="{ checked: completing }"
      :aria-label="
        completing ? t('todosWin.undoComplete') : t('todosWin.complete')
      "
      :aria-pressed="completing"
      @click.stop="emit('check', e.id)"
    >
      <svg v-if="completing" viewBox="0 0 16 16" aria-hidden="true">
        <circle cx="8" cy="8" r="7" fill="currentColor" />
        <path
          d="M5 8.2 L7.1 10.3 L11.2 5.8"
          fill="none"
          stroke="#fff"
          stroke-width="1.6"
          stroke-linecap="round"
          stroke-linejoin="round"
        />
      </svg>
      <svg v-else viewBox="0 0 16 16" aria-hidden="true">
        <circle
          cx="8"
          cy="8"
          r="6.25"
          fill="none"
          stroke="currentColor"
          stroke-width="1.4"
        />
      </svg>
    </button>

    <div class="td-main">
      <div class="td-top">
        <textarea
          v-if="editText !== undefined"
          :ref="setEditInputRef"
          v-model="draft"
          class="td-edit"
          rows="1"
          :disabled="editSaving"
          :aria-label="t('todosWin.editLabel')"
          @click.stop
          @keydown="emit('editKeydown', $event)"
        />
        <span v-else class="td-text">{{ e.text }}</span>
        <button
          v-if="confirmDelete"
          type="button"
          class="td-del-confirm"
          @click.stop="emit('remove', e.id)"
        >
          {{ t("todosWin.deleteConfirm") }}
        </button>
        <button
          v-else-if="!done"
          type="button"
          class="td-del"
          :title="t('todosWin.delete')"
          :aria-label="t('todosWin.delete')"
          @click.stop="emit('remove', e.id)"
        >
          <svg viewBox="0 0 12 12" aria-hidden="true">
            <path
              d="M3 3 L9 9 M9 3 L3 9"
              stroke="currentColor"
              stroke-width="1.4"
              stroke-linecap="round"
            />
          </svg>
        </button>
      </div>
      <button
        v-if="e.waiting"
        type="button"
        class="td-waiting-line"
        :title="e.waiting.question"
        @click.stop="emit('openThread', e.id)"
      >
        <span class="td-waiting-tag">
          {{ t("todosWin.thread.waitingTag") }}<template v-if="e.waiting.open > 1"> · {{ e.waiting.open }}</template>
        </span>
        <span class="td-waiting-question">{{ e.waiting.question }}</span>
      </button>
      <TodoAttachmentList
        v-if="e.attachments?.length"
        :project="project"
        :todo-id="e.id"
        :attachments="e.attachments"
        :removable="!done"
        :busy="attachmentBusy"
        :confirm-remove-id="confirmRemoveId"
        :preview-selected-id="previewSelectedId"
        @remove="emit('removeAttachment', e, $event)"
        @cancel-remove="emit('cancelRemove')"
        @preview-started="emit('preview', e.id, $event)"
      />
      <p
        v-if="attachmentError"
        class="td-attachment-error td-row-attachment-error"
        role="alert"
      >
        {{ attachmentError }}
      </p>
      <div class="td-meta">
        <span
          class="td-time-anchor"
          tabindex="0"
          @mouseenter="hovered = true"
          @mouseleave="hovered = false"
          @focus="focused = true"
          @blur="focused = false"
        >
          <span class="td-time">{{ time }}</span>
          <span v-if="(hovered || focused) && timestamp" class="td-time-tip" role="tooltip">
            {{ absoluteTimeLabel(timestamp) }}
          </span>
        </span>
        <span v-if="agentLabel(e.agentKind)" class="td-source">
          · {{ done ? agentLabel(e.agentKind) : t("todosWin.createdBy", { agent: agentLabel(e.agentKind) }) }}
        </span>
        <span v-if="done && doneByLabel(done)" class="td-source">
          · {{ doneByLabel(done) }}
        </span>
        <template v-if="claim">
          <TodoClaimBadge
            class="td-claim"
            :agent="claim.agentKind"
            :title="
              t('todosWin.claimedTitle', {
                agent: agentLabel(claim.agentKind) || claim.agentKind,
                time: absoluteTimeLabel(claim.leaseUntilMs),
              })
            "
          />
          <button
            type="button"
            class="td-claim-release"
            :title="t('todosWin.releaseClaimTitle')"
            @click.stop="emit('release', e)"
          >
            {{ t("todosWin.releaseClaim") }}
          </button>
        </template>
        <button
          v-if="e.reminderOnly"
          type="button"
          class="td-reminder-tag"
          :title="t('todosWin.reminderOnlyOn')"
          :aria-pressed="true"
          @click.stop="emit('toggleReminder', e)"
        >
          {{ t("todosWin.reminderOnly") }}
        </button>
        <span
          v-if="origin !== null"
          class="td-origin"
          :title="done ? undefined : t('todosWin.createdOn', { device: origin })"
        >
          ·
          <svg viewBox="0 0 16 16" aria-hidden="true"><path :d="LAPTOP_PATH" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" /></svg>
          {{ origin }}
        </span>
        <span v-if="attachmentHint" class="td-att-hint">{{ attachmentHint }}</span>
        <button
          type="button"
          class="td-copy"
          :class="{ done: copied }"
          :title="
            copied ? t('todosWin.copied') : t('todosWin.copy')
          "
          :aria-label="
            copied ? t('todosWin.copied') : t('todosWin.copy')
          "
          @click.stop="emit('copy', e.id, editText ?? e.text)"
        >
          <svg
            v-if="copied"
            viewBox="0 0 12 12"
            aria-hidden="true"
          >
            <path
              d="M2.5 6.2 L5 8.7 L9.5 3.5"
              fill="none"
              stroke="currentColor"
              stroke-width="1.4"
              stroke-linecap="round"
              stroke-linejoin="round"
            />
          </svg>
          <svg v-else viewBox="0 0 12 12" aria-hidden="true">
            <rect
              x="4"
              y="4"
              width="6"
              height="6"
              rx="1.2"
              fill="none"
              stroke="currentColor"
              stroke-width="1.2"
            />
            <path
              d="M3 8 V3.2 A1.2 1.2 0 0 1 4.2 2 H8"
              fill="none"
              stroke="currentColor"
              stroke-width="1.2"
              stroke-linecap="round"
            />
          </svg>
        </button>
        <template v-if="!done">
          <!-- Edit (right of copy) → becomes Save + Cancel while editing. -->
          <template v-if="editText !== undefined">
            <button
              type="button"
              class="td-edit-action td-edit-save"
              :disabled="editSaving || !editText.trim()"
              @click.stop="emit('save')"
            >
              {{ t("todosWin.save") }}
            </button>
            <button
              type="button"
              class="td-edit-action td-edit-cancel"
              :disabled="editSaving"
              @click.stop="emit('cancel')"
            >
              {{ t("todosWin.editCancel") }}
            </button>
          </template>
          <button
            v-else
            type="button"
            class="td-edit-btn"
            :title="t('todosWin.edit')"
            :aria-label="t('todosWin.edit')"
            :disabled="completing"
            @click.stop="emit('edit', e)"
          >
            <svg viewBox="0 0 12 12" aria-hidden="true">
              <path
                d="M8.4 1.6 L10.4 3.6 L4.2 9.8 L2 10 L2.2 7.8 Z"
                fill="none"
                stroke="currentColor"
                stroke-width="1.2"
                stroke-linejoin="round"
              />
              <path
                d="M7.3 2.7 L9.3 4.7"
                fill="none"
                stroke="currentColor"
                stroke-width="1.2"
                stroke-linecap="round"
              />
            </svg>
          </button>
          <button
            type="button"
            class="td-edit-btn td-attach-btn"
            :title="t('todosWin.addAttachment')"
            :aria-label="t('todosWin.addAttachment')"
            :disabled="completing || attachmentBusy"
            @click.stop="emit('attach', e)"
          >
            <svg
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="1.7"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <path d="M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48" />
            </svg>
          </button>
          <!-- Thread (spec todo-collaboration D7): opens the panel; shows how much is written there. -->
          <button
            type="button"
            class="td-edit-btn td-thread-chip"
            :class="{ has: (e.thread?.length ?? 0) > 0, open: threadOpen }"
            :title="t('todosWin.thread.open')"
            :aria-label="t('todosWin.thread.open')"
            :aria-pressed="threadOpen"
            @click.stop="emit('toggleThread', e.id)"
          >
            <svg
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="1.7"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" />
            </svg>
            <span v-if="e.thread?.length" class="td-thread-count">{{ e.thread.length }}</span>
          </button>
          <!-- Reminder only (spec todo-collaboration D18): off here, the tag above turns it off again. -->
          <button
            v-if="!e.reminderOnly"
            type="button"
            class="td-edit-btn td-remind-btn"
            :title="t('todosWin.reminderOnlyOff')"
            :aria-label="t('todosWin.reminderOnly')"
            :aria-pressed="false"
            :disabled="completing"
            @click.stop="emit('toggleReminder', e)"
          >
            <svg
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="1.7"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9" />
              <path d="M10.3 21a1.94 1.94 0 0 0 3.4 0" />
            </svg>
          </button>
          <button
            v-if="canCreateTask"
            type="button"
            class="td-newtask"
            :title="t('todosWin.newTask')"
            :aria-label="t('todosWin.newTask')"
            :disabled="completing"
            @click.stop="emit('createTask', e)"
          >
            <svg viewBox="0 0 12 12" aria-hidden="true">
              <path
                d="M3.2 1.8 L9.8 6 L3.2 10.2 Z"
                fill="none"
                stroke="currentColor"
                stroke-width="1.2"
                stroke-linejoin="round"
              />
            </svg>
          </button>
        </template>
      </div>
    </div>
    <div
      v-if="dropTarget"
      class="td-file-drop-overlay"
      aria-hidden="true"
    >
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor">
        <path d="M12 16V5M8 9l4-4 4 4" />
        <path d="M5 14v4a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-4" />
      </svg>
      <span>{{ t("todosWin.dropOnTodo") }}</span>
    </div>
  </li>
</template>

<style scoped>
.td-row {
  position: relative;
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 9px 12px;
  border: 1px solid transparent;
  border-radius: var(--radius-sm, 8px);
  background: var(--bg-elevated);
  transition: border-color 0.12s ease, background 0.12s ease, box-shadow 0.12s ease;
}
.td-row.file-drop-target {
  border-color: color-mix(in srgb, #0a84ff 72%, transparent);
  background: color-mix(in srgb, #0a84ff 7%, var(--bg-elevated));
  box-shadow: inset 0 0 0 1px color-mix(in srgb, #0a84ff 22%, transparent);
}
.td-row.selected {
  border-color: color-mix(in srgb, #0a84ff 48%, transparent);
  background: color-mix(in srgb, #0a84ff 7%, var(--bg-elevated));
  box-shadow: inset 0 0 0 1px color-mix(in srgb, #0a84ff 12%, transparent);
  outline: none;
}
.td-row:focus-visible {
  outline: none;
  box-shadow: var(--focus-ring);
}
.td-row.dragging {
  opacity: 0.55;
  border-style: dashed;
  border-color: var(--control-border);
}
.td-row.completing .td-text {
  text-decoration: line-through;
  color: var(--text-secondary);
  opacity: 0.72;
}
.td-row.completing .td-meta {
  opacity: 0.55;
}

.td-handle-slot {
  flex: 0 0 14px;
  width: 14px;
  height: 20px;
  margin: 1px -2px 0 -4px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
}
.td-handle {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 14px;
  height: 20px;
  color: var(--text-secondary);
  opacity: 0.55;
  cursor: grab;
  touch-action: none;
  user-select: none;
}
.td-handle:active {
  cursor: grabbing;
}
.td-row:hover .td-handle,
.td-row.selected .td-handle {
  opacity: 1;
}
.td-handle svg {
  width: 10px;
  height: 14px;
}

.td-check {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 20px;
  height: 20px;
  margin-top: 1px;
  padding: 0;
  border: none;
  border-radius: 50%;
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
}
.td-check:hover {
  color: #0a84ff;
}
.td-check.checked {
  color: #0a84ff;
}
.td-check svg {
  width: 16px;
  height: 16px;
  display: block;
}
.td-check-hist {
  /* Solid checked disc, slightly muted; same 16px glyph size for both states. */
  color: color-mix(in srgb, var(--text-secondary) 55%, transparent);
  position: relative;
  border-radius: 50%;
}
.td-check-hist .td-check-done,
.td-check-hist .td-check-restore {
  width: 16px;
  height: 16px;
}
.td-check-hist .td-check-done {
  display: block;
}
.td-check-hist .td-check-restore {
  display: none;
}
/* Hover: same circle size, only icon + blue tint on the solid fill — no bg plate. */
.td-check-hist:hover {
  color: color-mix(in srgb, #0a84ff 72%, var(--text-secondary));
  background: transparent;
}
.td-check-hist:hover .td-check-done {
  display: none;
}
.td-check-hist:hover .td-check-restore {
  display: block;
}

.td-main {
  flex: 1 1 auto;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 3px;
}
.td-top {
  display: flex;
  align-items: flex-start;
  gap: 8px;
}
.td-text {
  flex: 1 1 auto;
  min-width: 0;
  font-size: 13px;
  line-height: 1.45;
  white-space: pre-wrap;
  word-break: break-word;
}
/* Inline edit field: control look; height driven by JS (min ~2 lines, max ~6). */
.td-edit {
  flex: 1 1 auto;
  min-width: 0;
  /* Do not set CSS min-height here — it clamps scrollHeight and blocks auto-grow. */
  max-height: 132px;
  height: 48px; /* initial floor before first JS measure */
  resize: none;
  overflow-y: auto;
  margin: -2px 0 0;
  padding: 6px 8px;
  border: var(--hairline) solid color-mix(in srgb, #0a84ff 50%, var(--control-border));
  border-radius: 7px;
  background: var(--control-bg);
  color: var(--text-primary);
  font: inherit;
  font-size: 13px;
  line-height: 1.45;
  white-space: pre-wrap;
  word-break: break-word;
  box-sizing: border-box;
  box-shadow: var(--clickable-shadow);
}
.td-edit:focus,
.td-edit:focus-visible {
  outline: none;
  border-color: color-mix(in srgb, #0a84ff 70%, var(--control-border));
  box-shadow: var(--focus-ring), var(--clickable-shadow);
}
/* Pencil — same hover-only visibility as .td-copy (right of copy). */
.td-edit-btn {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 18px;
  height: 18px;
  padding: 0;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-secondary);
  opacity: 0;
  cursor: pointer;
}
.td-row:hover .td-edit-btn,
.td-row.selected .td-edit-btn {
  opacity: 0.75;
}
.td-edit-btn:hover:not(:disabled),
.td-edit-btn:focus-visible:not(:disabled) {
  opacity: 1;
  color: #0a84ff;
  background: color-mix(in srgb, #0a84ff 14%, transparent);
}
.td-edit-btn:disabled {
  opacity: 0;
  cursor: default;
}
.td-row:hover .td-edit-btn:disabled,
.td-row.selected .td-edit-btn:disabled {
  opacity: 0.3;
}
.td-edit-btn svg {
  width: 12px;
  height: 12px;
}
.td-newtask {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 18px;
  height: 18px;
  padding: 0;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-secondary);
  opacity: 0;
  cursor: pointer;
}
.td-row:hover .td-newtask,
.td-row.selected .td-newtask {
  opacity: 0.75;
}
.td-newtask:hover:not(:disabled),
.td-newtask:focus-visible:not(:disabled) {
  opacity: 1;
  color: #30d158;
  background: color-mix(in srgb, #30d158 14%, transparent);
}
.td-newtask:disabled {
  opacity: 0;
  cursor: default;
}
.td-row:hover .td-newtask:disabled,
.td-row.selected .td-newtask:disabled {
  opacity: 0.3;
}
.td-newtask svg {
  width: 12px;
  height: 12px;
}
/* Save / Cancel replace the edit control while a row is being edited. */
.td-edit-action {
  flex: 0 0 auto;
  appearance: none;
  height: 18px;
  padding: 0 7px;
  border: var(--hairline) solid var(--control-border);
  border-radius: 5px;
  background: var(--control-bg);
  color: var(--text-primary);
  font-size: 11px;
  font-weight: 600;
  line-height: 1;
  white-space: nowrap;
  cursor: pointer;
}
.td-edit-action:disabled {
  opacity: 0.45;
  cursor: default;
}
.td-edit-save {
  border-color: transparent;
  background: #0a84ff;
  color: #fff;
}
.td-edit-save:hover:not(:disabled) {
  background: #0071e3;
}
.td-edit-cancel:hover:not(:disabled) {
  background: var(--control-hover-bg);
}
.td-meta {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 4px 6px;
  min-height: 18px;
  color: var(--text-muted, #8e8e93);
  font-size: 11px;
  line-height: 1.3;
}
.td-time-anchor {
  position: relative;
  display: inline-flex;
  align-items: center;
}
.td-time {
  cursor: default;
}
.td-time-tip {
  position: absolute;
  left: 0;
  bottom: calc(100% + 6px);
  z-index: 20;
  width: max-content;
  max-width: min(280px, calc(100vw - 28px));
  padding: 5px 8px;
  border: var(--hairline) solid var(--border);
  border-radius: 6px;
  background: var(--surface-overlay);
  box-shadow: 0 4px 14px rgba(0, 0, 0, 0.2);
  color: var(--text-primary);
  font-size: 11px;
  font-weight: 400;
  line-height: 1.35;
  white-space: nowrap;
  pointer-events: none;
}
.td-source {
  color: var(--text-muted, #8e8e93);
}
/* Which Mac a todo came from / was finished on (iCloud mode). */
.td-origin {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  color: var(--text-muted, #8e8e93);
}
.td-origin svg {
  width: 11px;
  height: 11px;
}
.td-claim-release,
.td-reminder-tag {
  appearance: none;
  height: 16px;
  padding: 0 6px;
  border: var(--hairline) solid var(--control-border);
  border-radius: 5px;
  background: transparent;
  color: var(--text-secondary);
  font-size: 11px;
  line-height: 1;
  white-space: nowrap;
  cursor: pointer;
}
.td-claim-release:hover,
.td-claim-release:focus-visible {
  background: var(--control-hover-bg);
  color: var(--text-primary);
}
/* Reminder for the person only: amber, always visible, click to turn off. */
.td-reminder-tag {
  border-color: transparent;
  background: color-mix(in srgb, #ff9f0a 16%, transparent);
  color: #c77700;
  font-weight: 600;
}
.td-reminder-tag:hover,
.td-reminder-tag:focus-visible {
  background: color-mix(in srgb, #ff9f0a 26%, transparent);
}
/* A question waits for the person: the one accent-filled pill on a row, with the question beside it. */
.td-waiting-tag {
  appearance: none;
  flex: 0 0 auto;
  height: 16px;
  padding: 0 6px;
  border: none;
  border-radius: 5px;
  background: #0a84ff;
  color: #fff;
  font-size: 11px;
  font-weight: 600;
  line-height: 16px;
  white-space: nowrap;
  cursor: pointer;
}
.td-waiting-tag:hover,
.td-waiting-tag:focus-visible {
  background: #0071e3;
}
.td-waiting-line {
  appearance: none;
  display: flex;
  align-items: center;
  gap: 6px;
  width: 100%;
  min-width: 0;
  padding: 0;
  border: none;
  background: transparent;
  color: var(--text-secondary);
  font: inherit;
  font-size: 12px;
  line-height: 1.4;
  text-align: left;
  cursor: pointer;
}
.td-waiting-line .td-waiting-tag {
  cursor: inherit;
}
.td-waiting-line:hover .td-waiting-question,
.td-waiting-line:focus-visible .td-waiting-question {
  color: var(--text-primary);
}
.td-waiting-question {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
/* Speech bubble + how many items the thread holds; visible without hover once there is a thread. */
.td-thread-chip {
  width: auto;
  min-width: 18px;
  gap: 3px;
  padding: 0 3px;
}
.td-thread-chip.has,
.td-thread-chip.open {
  opacity: 0.85;
}
.td-thread-chip.open {
  color: #0a84ff;
  background: color-mix(in srgb, #0a84ff 14%, transparent);
}
.td-thread-count {
  font-size: 10.5px;
  font-weight: 600;
  line-height: 1;
}
.td-remind-btn:hover:not(:disabled),
.td-remind-btn:focus-visible:not(:disabled) {
  color: #c77700;
  background: color-mix(in srgb, #ff9f0a 16%, transparent);
}
.td-att-hint {
  padding: 0 6px;
  border: var(--hairline) dashed var(--text-tertiary);
  border-radius: 5px;
  color: var(--text-secondary);
}

.td-copy {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 18px;
  height: 18px;
  padding: 0;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-secondary);
  opacity: 0;
  cursor: pointer;
}
.td-row:hover .td-copy,
.td-row.selected .td-copy {
  opacity: 0.75;
}
.td-copy:hover {
  opacity: 1;
  background: color-mix(in srgb, #0a84ff 14%, transparent);
  color: #0a84ff;
}
.td-copy.done {
  opacity: 1;
  color: #30d158;
}
.td-copy svg {
  width: 12px;
  height: 12px;
}
.td-del {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 20px;
  height: 20px;
  margin-top: 1px;
  padding: 0;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
  opacity: 0;
}
.td-row:hover .td-del,
.td-row.selected .td-del {
  opacity: 1;
}
.td-del:hover {
  background: color-mix(in srgb, #ff453a 14%, transparent);
  color: #ff453a;
}
.td-del svg {
  width: 12px;
  height: 12px;
}
.td-del-confirm {
  flex: 0 0 auto;
  margin-top: 1px;
  padding: 1px 8px;
  border: 1px solid color-mix(in srgb, #ff453a 45%, transparent);
  border-radius: 6px;
  background: color-mix(in srgb, #ff453a 12%, transparent);
  color: #ff453a;
  font-size: 11px;
  font-weight: 600;
  white-space: nowrap;
  cursor: pointer;
}
.td-del-confirm:hover {
  background: color-mix(in srgb, #ff453a 22%, transparent);
}
.td-hist-row {
  opacity: 0.78;
}
.td-hist-row .td-text {
  color: var(--text-secondary);
}
.td-row-attachment-error {
  margin-top: 2px;
}
.td-attach-btn {
  width: auto;
  min-width: 24px;
  padding: 0 4px;
  font-size: 12px;
}
.td-attachment-error {
  margin: 0;
  color: #ff453a;
  font-size: 11px;
}
</style>
