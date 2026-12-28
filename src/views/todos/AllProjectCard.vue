<script setup lang="ts">
// A single project card in the "All todos" overview: header, pending rows, and an integrated
// inline composer at the bottom so todos can be added straight into that project.
import { nextTick, reactive, ref, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import type { TodoClaim, TodoEntry } from "../../lib/types";
import AllProjectComposer, { type AllProjectDraft } from "./AllProjectComposer.vue";
import TodoClaimBadge from "./TodoClaimBadge.vue";
import type { AllGroup } from "./todoProjects";

const props = defineProps<{
  group: AllGroup;
  drafts: Map<string, AllProjectDraft>;
  submitWithBareEnter: boolean;
  submitKeyLabel: string;
  isCompleting: (id: string) => boolean;
  liveClaim: (entry: TodoEntry) => TodoClaim | null;
  relativeTime: (ms: number) => string;
  fileDropActive: boolean;
  justAddedId: string | null;
}>();

const emit = defineEmits<{
  "open-project": [key: string, todoId?: string];
  "complete-check": [todoId: string, projectKey: string];
  "open-thread": [projectKey: string, todoId: string];
  submit: [projectKey: string];
}>();

const { t } = useI18n();

const CLOUD_PATH =
  "M4.6 12.4h6.3a2.7 2.7 0 0 0 .5-5.35A3.7 3.7 0 0 0 4.3 6.2 3.1 3.1 0 0 0 4.6 12.4z";
const LAPTOP_PATH = "M3.4 4.2h9.2v6.1H3.4zM1.8 12.2h12.4";

// A card can move between active and empty sections or past the pagination boundary.
const draft = shallowRef(props.drafts.get(props.group.key));
const composer = ref<InstanceType<typeof AllProjectComposer> | null>(null);

function activate(): void {
  if (draft.value) return;
  draft.value = reactive({
    text: "", files: [], pastedImages: [], pastedSeq: 0, error: "", focused: false,
    adding: false, attachmentBusy: false, revision: 0,
  });
  props.drafts.set(props.group.key, draft.value);
}

function deactivate(): void {
  props.drafts.delete(props.group.key);
  draft.value = undefined;
}

async function focusComposer(): Promise<void> {
  activate();
  await nextTick();
  await composer.value?.focusComposer();
}

async function appendPaths(paths: string[]): Promise<void> {
  activate();
  await nextTick();
  composer.value?.appendPaths(paths);
}

defineExpose({
  appendPaths,
  focusComposer,
});
</script>

<template>
  <section
    class="td-all-group td-all-card"
    :class="{ 'td-all-card-empty': !group.entries.length }"
    :data-all-project="group.key"
  >
    <div class="td-all-head td-all-card-head">
      <span class="td-all-name" :title="group.path">
        {{ group.name }}<span v-if="group.hint" class="td-hint"> · {{ group.hint }}</span>
      </span>
      <span class="td-all-count">{{ t("todosWin.itemCount", { n: group.count }) }}</span>
      <span v-if="group.scope === 'cloudOnly'" class="td-tag td-tag-cloud">
        <svg viewBox="0 0 16 16" aria-hidden="true">
          <path :d="CLOUD_PATH" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" stroke-dasharray="2 1.6" />
        </svg>
        {{ t("todosWin.allCloudOnlyTag") }}
      </span>
      <span v-else-if="group.scope === 'localOnly'" class="td-tag">
        <svg viewBox="0 0 16 16" aria-hidden="true">
          <path :d="LAPTOP_PATH" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" />
        </svg>
        {{ t("todosWin.localOnlyTag") }}
      </span>
      <button type="button" class="td-all-open" @click.stop="emit('open-project', group.key)">
        {{ group.scope === "cloudOnly" ? t("todosWin.viewProject") : t("todosWin.openProject") }} ›
      </button>
    </div>

    <ul v-if="group.entries.length" class="td-all-list">
      <li
        v-for="e in group.entries"
        :key="e.id"
        class="td-row td-all-row"
        :class="{ completing: isCompleting(e.id), 'just-added': justAddedId === e.id }"
        :data-todo-row-id="e.id"
        @click="emit('open-project', group.key, e.id)"
      >
        <button
          type="button"
          class="td-check"
          :class="{ checked: isCompleting(e.id) }"
          :aria-label="
            isCompleting(e.id) ? t('todosWin.undoComplete') : t('todosWin.complete')
          "
          :aria-pressed="isCompleting(e.id)"
          @click.stop="emit('complete-check', e.id, group.key)"
        >
          <svg v-if="isCompleting(e.id)" viewBox="0 0 16 16" aria-hidden="true">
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
            <circle cx="8" cy="8" r="6.25" fill="none" stroke="currentColor" stroke-width="1.4" />
          </svg>
        </button>
        <span class="td-text td-all-text">{{ e.text }}</span>
        <button
          v-if="e.waiting"
          type="button"
          class="td-waiting-tag"
          :title="e.waiting.question"
          @click.stop="emit('open-thread', group.key, e.id)"
        >
          {{ t("todosWin.thread.waitingTag") }}
        </button>
        <TodoClaimBadge
          v-if="e.claim && liveClaim(e)"
          class="td-claim"
          :agent="e.claim.agentKind"
          :lease-until-ms="e.claim.leaseUntilMs"
        />
        <span class="td-all-time">{{ relativeTime(e.createdAtMs) }}</span>
      </li>
    </ul>

    <div
      class="td-all-composer"
      :class="{
        idle: !draft,
        active: draft?.focused,
        'dirty-blurred': draft && !draft.focused,
        'file-drop-target': fileDropActive,
      }"
      :data-todo-file-drop="`all-new:${group.key}`"
    >
      <button
        v-if="!draft"
        type="button"
        class="td-all-composer-trigger"
        @mousedown.prevent="focusComposer"
        @click="focusComposer"
      >
        <span class="td-all-plus" aria-hidden="true">
          <svg viewBox="0 0 16 16">
            <path d="M8 3.2v9.6M3.2 8h9.6" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" />
          </svg>
        </span>
        <span class="td-all-placeholder">{{ t("todosWin.addInlinePlaceholder") }}</span>
      </button>

      <AllProjectComposer
        v-else
        ref="composer"
        :project="group.key"
        :draft="draft"
        :submit-with-bare-enter="submitWithBareEnter"
        :submit-key-label="submitKeyLabel"
        @submit="emit('submit', group.key)"
        @idle="deactivate"
      />

      <div v-if="fileDropActive" class="td-all-drop-overlay" aria-hidden="true">
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor">
          <path d="M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48" />
        </svg>
        <span>{{ t("todosWin.dropOnNew") }}</span>
      </div>
    </div>
  </section>
</template>

<style scoped>
.td-all-card {
  border-radius: 10px;
  border: var(--hairline) solid var(--border);
  background: color-mix(in srgb, var(--control-bg) 65%, transparent);
  overflow: hidden;
  box-shadow: var(--clickable-shadow);
}
.td-all-card-head {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 8px 12px;
  border-bottom: var(--hairline) solid var(--border);
  background: color-mix(in srgb, var(--text-primary) 2.5%, transparent);
}
.td-all-name {
  min-width: 0;
  font-size: 13px;
  font-weight: 700;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.td-hint {
  font-weight: 500;
  color: var(--text-tertiary);
}
.td-all-count {
  flex: 0 0 auto;
  font-size: 11.5px;
  color: var(--text-tertiary);
}
.td-tag {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 1px 7px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--text-primary) 8%, transparent);
  color: var(--text-secondary);
  font-size: 11px;
  line-height: 1.5;
  white-space: nowrap;
}
.td-tag svg {
  width: 11px;
  height: 11px;
}
.td-tag-cloud {
  background: color-mix(in srgb, #d98a1a 16%, transparent);
  color: #b36b00;
}
.td-all-open {
  flex: 0 0 auto;
  margin-left: auto;
  padding: 0 2px;
  border: none;
  background: transparent;
  color: var(--accent);
  font: inherit;
  font-size: 12px;
  cursor: pointer;
}
.td-all-open:hover {
  text-decoration: underline;
}
.td-all-list {
  list-style: none;
  margin: 0;
  padding: 0;
}
.td-all-row {
  position: relative;
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 12px;
  border-bottom: var(--hairline) solid var(--border);
  background: transparent;
  cursor: pointer;
  transition: background 0.14s ease;
}
.td-all-row:hover {
  background: color-mix(in srgb, var(--text-primary) 4%, transparent);
}
.td-all-row.just-added {
  background: color-mix(in srgb, var(--accent) 16%, transparent);
}
.td-all-row.completing .td-text {
  text-decoration: line-through;
  color: var(--text-secondary);
  opacity: 0.72;
}
.td-check {
  flex: 0 0 auto;
  width: 18px;
  height: 18px;
  padding: 0;
  border: none;
  border-radius: 50%;
  background: transparent;
  color: var(--text-tertiary);
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  justify-content: center;
}
.td-check:hover {
  color: var(--accent);
}
.td-check.checked {
  color: var(--accent);
}
.td-check svg {
  width: 16px;
  height: 16px;
}
.td-text {
  flex: 1 1 auto;
  min-width: 0;
  font-size: 13px;
  line-height: 1.45;
  overflow-wrap: anywhere;
}
.td-all-text {
  display: -webkit-box;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  overflow: hidden;
  white-space: normal;
}
.td-waiting-tag {
  appearance: none;
  flex: 0 0 auto;
  margin-left: 6px;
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
.td-all-time {
  flex: 0 0 auto;
  font-size: 11.5px;
  color: var(--text-tertiary);
  white-space: nowrap;
}

/* Integrated bottom composer */
.td-all-composer {
  position: relative;
  background: transparent;
  transition: background 0.14s ease;
}
.td-all-composer.active {
  padding: 8px 12px;
  background: color-mix(in srgb, var(--accent) 4.5%, var(--control-bg));
  box-shadow: inset 0 1.5px 0 0 color-mix(in srgb, var(--accent) 55%, transparent);
}
.td-all-composer.dirty-blurred {
  padding: 8px 12px;
  background: color-mix(in srgb, var(--text-primary) 2.5%, var(--control-bg));
}
.td-all-composer-trigger {
  appearance: none;
  width: 100%;
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 12px;
  border: none;
  background: transparent;
  color: var(--text-tertiary);
  font: inherit;
  text-align: left;
  cursor: text;
  transition: background 0.12s ease, color 0.12s ease;
}
.td-all-composer-trigger:hover {
  background: color-mix(in srgb, var(--text-primary) 3.5%, transparent);
  color: var(--text-secondary);
}
.td-all-composer-trigger:hover .td-all-plus {
  color: var(--accent);
}
.td-all-composer-trigger:focus-visible {
  outline: none;
  box-shadow: inset 0 0 0 1.5px color-mix(in srgb, var(--accent) 55%, transparent);
}
.td-all-plus {
  flex: 0 0 18px;
  width: 18px;
  height: 18px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: var(--text-tertiary);
  transition: color 0.12s ease;
}
.td-all-plus svg {
  width: 13px;
  height: 13px;
}
.td-all-placeholder {
  font-size: 12.5px;
  line-height: 1.45;
}
.td-all-drop-overlay {
  position: absolute;
  inset: 2px;
  z-index: 12;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 7px;
  border: 1.5px dashed color-mix(in srgb, #0a84ff 78%, transparent);
  border-radius: 7px;
  background: color-mix(in srgb, var(--control-bg) 86%, #0a84ff 14%);
  color: #0a84ff;
  font-size: 12px;
  font-weight: 600;
  pointer-events: none;
}
.td-all-drop-overlay svg {
  width: 16px;
  height: 16px;
  stroke-width: 1.6;
  stroke-linecap: round;
  stroke-linejoin: round;
}
</style>
