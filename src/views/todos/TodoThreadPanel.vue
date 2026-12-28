<script setup lang="ts">
// The thread of one todo (docs/specs/todo-collaboration.md D4-D6): what Agents and the person wrote on
// it, the questions Agents left for the person, and the box to write back.
import { computed, nextTick, onMounted, reactive, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import BrandBadge from "../setup/BrandBadge.vue";
import { hasAgentBadge, resolveAgentBadgeId } from "../setup/brandBadges";
import ComposerAttachments from "../../components/ComposerAttachments.vue";
import { useInterjectAttachments, type AttachmentDraft } from "../interject/useInterjectAttachments";
import { useNestedFileDrop } from "../../lib/useFileDropZone";
import { primaryModifierPressed } from "../../lib/platform";
import { todosAnswer, todosNote, todosThreadRemove } from "../../lib/ipc";
import type { TodoActor, TodoEntry, TodoThreadItem } from "../../lib/types";

type QuestionItem = Extract<TodoThreadItem, { kind: "question" }>;

interface AnswerDraft {
  selected: string[];
  text: string;
}

const props = defineProps<{
  project: string;
  entry: TodoEntry;
  /** Hosted in another panel (beside a message): that panel has the close button and the window's title bar. */
  embedded?: boolean;
  /** Shown as it was and cannot be written on: a todo that is done. */
  readonly?: boolean;
  /** Characters one note or answer holds (the backend's limit). */
  textMax: number;
  /** Send with a bare Enter instead of the primary modifier + Enter. */
  submitWithBareEnter: boolean;
  submitKeyLabel: string;
  /** "In progress · Cursor" while an Agent holds the todo, else null. */
  claimLabel: string | null;
  agentLabel: (kind?: string | null) => string;
  relativeTime: (ms: number) => string;
  absoluteTime: (ms: number) => string;
}>();

const emit = defineEmits<{
  close: [];
  /** The todo changed on disk: the owner reloads it. */
  changed: [];
}>();

const { t } = useI18n();

const items = computed<TodoThreadItem[]>(() => props.entry.thread ?? []);
const scroller = ref<HTMLElement | null>(null);

function who(actor: TodoActor): string {
  return actor.kind === "human"
    ? t("todosWin.thread.you")
    : props.agentLabel(actor.agentKind) || actor.agentKind;
}

// ----- Answers -----
const EMPTY_DRAFT: AnswerDraft = { selected: [], text: "" };
const answerDrafts = reactive<Record<string, AnswerDraft>>({});
/** The question being answered right now (one request at a time). */
const answering = ref<string | null>(null);

function draftOf(id: string): AnswerDraft {
  return answerDrafts[id] ?? EMPTY_DRAFT;
}

function writableDraft(id: string): AnswerDraft {
  if (!answerDrafts[id]) answerDrafts[id] = { selected: [], text: "" };
  return answerDrafts[id];
}

/** One choice at a time; picking the chosen one again takes it back. */
function pick(item: QuestionItem, option: string): void {
  const draft = writableDraft(item.id);
  draft.selected = draft.selected.includes(option) ? [] : [option];
}

function onAnswerInput(item: QuestionItem, event: Event): void {
  writableDraft(item.id).text = (event.target as HTMLTextAreaElement).value;
}

function canAnswer(item: QuestionItem): boolean {
  const draft = draftOf(item.id);
  return draft.selected.length > 0 || draft.text.trim().length > 0;
}

const error = ref("");

async function submitAnswer(item: QuestionItem): Promise<void> {
  if (!canAnswer(item) || answering.value) return;
  const draft = draftOf(item.id);
  const text = draft.text.trim();
  answering.value = item.id;
  try {
    await todosAnswer(props.project, props.entry.id, item.id, [...draft.selected], text || null);
    delete answerDrafts[item.id];
    error.value = "";
  } catch (err) {
    error.value = t("todosWin.operationFailed", { e: String(err) });
  } finally {
    answering.value = null;
    // Also after a refusal: somebody may have answered first, and then that is what to show.
    emit("changed");
  }
}

function onAnswerKeydown(item: QuestionItem, event: KeyboardEvent): void {
  if (!isSubmitKey(event)) return;
  event.preventDefault();
  void submitAnswer(item);
}

// ----- Taking an item off the thread (two clicks, like deleting a todo) -----
const confirmRemoveId = ref<string | null>(null);

async function removeItem(item: TodoThreadItem): Promise<void> {
  if (confirmRemoveId.value !== item.id) {
    confirmRemoveId.value = item.id;
    return;
  }
  confirmRemoveId.value = null;
  try {
    await todosThreadRemove(props.project, props.entry.id, item.id);
    delete answerDrafts[item.id];
    error.value = "";
  } catch (err) {
    error.value = t("todosWin.operationFailed", { e: String(err) });
  }
  emit("changed");
}

// ----- Writing a note -----
const draft = ref("");
const sending = ref(false);
const MAX_FILES = 20;
const MAX_PASTED_IMAGE_BYTES = 10 * 1024 * 1024;
const attachmentDraft = ref<AttachmentDraft>({ paths: [], pasted: [], pastedSequence: 0 });
const attachments = useInterjectAttachments(attachmentDraft, {
  maxCount: () => MAX_FILES,
  maxPastedImageBytes: () => MAX_PASTED_IMAGE_BYTES,
  limitMessage: (n) => t("todosWin.attachmentLimit", { n }),
  imageTooLargeMessage: () => t("todosWin.pastedImageTooLarge"),
});
const canAttach = computed(() => !props.readonly && !sending.value && !attachments.busy.value);
const composerEl = ref<HTMLElement | null>(null);
const { isDragOver } = useNestedFileDrop(composerEl, {
  enabled: () => canAttach.value,
  onDrop: (paths) => attachments.appendPaths(paths),
});

watch(
  () => props.entry.id,
  () => {
    attachments.reset();
    error.value = "";
  },
);

function onComposerPaste(event: ClipboardEvent): void {
  if (!canAttach.value) return;
  void attachments.onPaste(event);
}

async function send(): Promise<void> {
  const text = draft.value.trim();
  if (!text || sending.value || attachments.busy.value) return;
  sending.value = true;
  try {
    const filePaths = [...attachments.filePaths.value];
    const pastedImages = [...attachments.pastedImages.value];
    if (pastedImages.length) {
      await todosNote(props.project, props.entry.id, text, filePaths, pastedImages);
    } else {
      await todosNote(props.project, props.entry.id, text, filePaths);
    }
    draft.value = "";
    attachments.reset();
    error.value = "";
    emit("changed");
  } catch (err) {
    error.value = t("todosWin.operationFailed", { e: String(err) });
  } finally {
    sending.value = false;
  }
}

/** The popup's submit shortcut: the primary modifier + Enter, or a bare Enter when so configured. */
function isSubmitKey(event: KeyboardEvent): boolean {
  if (event.key !== "Enter") return false;
  // An Enter that confirms an IME composition is not a send.
  if (event.isComposing || (event as KeyboardEvent & { keyCode?: number }).keyCode === 229) {
    return false;
  }
  const anyModifier = event.metaKey || event.ctrlKey || event.shiftKey || event.altKey;
  return props.submitWithBareEnter
    ? !anyModifier
    : primaryModifierPressed(event) && !event.shiftKey && !event.altKey;
}

function onComposerKeydown(event: KeyboardEvent): void {
  if (!isSubmitKey(event)) return;
  event.preventDefault();
  void send();
}

// ----- Keep the newest item in view -----
async function scrollToEnd(): Promise<void> {
  await nextTick();
  const el = scroller.value;
  if (el) el.scrollTop = el.scrollHeight;
}

onMounted(() => void scrollToEnd());
watch(
  () => items.value.map((item) => item.id).join("|"),
  () => void scrollToEnd()
);

/** A refused remove confirmation must not wait forever: any click elsewhere cancels it. */
function onPanelClick(): void {
  confirmRemoveId.value = null;
}
</script>

<template>
  <aside
    class="td-detail"
    :class="{ embedded }"
    role="complementary"
    :aria-label="t('todosWin.thread.title')"
    @click="onPanelClick"
  >
    <header class="td-detail-head">
      <div class="td-detail-heading">
        <span class="td-detail-kicker">{{ t("todosWin.thread.title") }}</span>
        <p class="td-detail-todo" :title="entry.text">{{ entry.text }}</p>
        <div v-if="entry.waiting || claimLabel || entry.reminderOnly || entry.agentKind" class="td-detail-tags">
          <span v-if="entry.waiting" class="td-waiting-tag">{{ t("todosWin.thread.waitingTag") }}</span>
          <span v-if="claimLabel" class="td-detail-claim">
            <BrandBadge v-if="hasAgentBadge(entry.claim?.agentKind)" :id="resolveAgentBadgeId(entry.claim?.agentKind)" size="chip" />
            {{ claimLabel }}
          </span>
          <span v-if="entry.reminderOnly" class="td-detail-reminder">{{ t("todosWin.reminderOnly") }}</span>
          <span v-if="entry.agentKind" class="td-detail-source">
            {{ t("todosWin.createdBy", { agent: agentLabel(entry.agentKind) }) }}
          </span>
        </div>
      </div>
      <slot v-if="embedded" name="actions" />
      <button
        v-else
        type="button"
        class="td-detail-close"
        :title="t('todosWin.thread.close')"
        :aria-label="t('todosWin.thread.close')"
        @click.stop="emit('close')"
      >
        <svg viewBox="0 0 12 12" aria-hidden="true">
          <path d="M3 3 L9 9 M9 3 L3 9" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" />
        </svg>
      </button>
    </header>

    <div ref="scroller" class="td-thread" data-testid="thread">
      <slot name="before" />
      <p v-if="!items.length && !readonly" class="td-thread-empty">{{ t("todosWin.thread.empty") }}</p>
      <article
        v-for="item in items"
        :key="item.id"
        class="td-item"
        :class="[
          `td-item-${item.kind}`,
          item.by.kind === 'human' ? 'by-human' : 'by-agent',
          { open: item.kind === 'question' && !item.answer },
        ]"
        :data-item-id="item.id"
      >
        <header class="td-item-head">
          <span class="td-item-who">{{ who(item.by) }}</span>
          <time class="td-item-time" :title="absoluteTime(item.atMs)">{{ relativeTime(item.atMs) }}</time>
          <button
            v-if="!readonly"
            type="button"
            class="td-item-remove"
            :class="{ confirm: confirmRemoveId === item.id }"
            :title="t('todosWin.thread.removeItem')"
            :aria-label="t('todosWin.thread.removeItem')"
            @click.stop="removeItem(item)"
          >
            <template v-if="confirmRemoveId === item.id">{{ t("todosWin.deleteConfirm") }}</template>
            <svg v-else viewBox="0 0 12 12" aria-hidden="true">
              <path d="M3 3 L9 9 M9 3 L3 9" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" />
            </svg>
          </button>
        </header>

        <template v-if="item.kind === 'note'">
          <p class="td-item-text">{{ item.text }}</p>
          <ul v-if="item.files.length" class="td-item-files">
            <li v-for="file in item.files" :key="file.id" class="td-item-file" :title="file.name">
              <span aria-hidden="true">📄</span>
              <span class="td-item-file-name">{{ file.name }}</span>
            </li>
          </ul>
        </template>

        <template v-else>
          <p class="td-item-text td-question-text">{{ item.question }}</p>
          <template v-if="item.answer">
            <ul v-if="item.options.length" class="td-options" :aria-label="t('todosWin.thread.options')">
              <li
                v-for="option in item.options"
                :key="option.text"
                class="td-option"
                :class="{ chosen: item.answer.selected.includes(option.text) }"
              >
                {{ option.text }}
              </li>
            </ul>
            <div class="td-answer">
              <span class="td-answer-who">{{ t("todosWin.thread.answeredBy", { who: who(item.answer.by) }) }}</span>
              <time class="td-item-time" :title="absoluteTime(item.answer.atMs)">
                {{ relativeTime(item.answer.atMs) }}
              </time>
              <p v-if="item.answer.selected.length" class="td-answer-picked">
                {{ item.answer.selected.join(", ") }}
              </p>
              <p v-if="item.answer.text" class="td-item-text td-answer-text">{{ item.answer.text }}</p>
            </div>
          </template>
          <template v-else-if="readonly">
            <ul v-if="item.options.length" class="td-options" :aria-label="t('todosWin.thread.options')">
              <li v-for="option in item.options" :key="option.text" class="td-option">{{ option.text }}</li>
            </ul>
            <p class="td-item-text td-unanswered">{{ t("todosWin.thread.unanswered") }}</p>
          </template>
          <div v-else class="td-ask">
            <div v-if="item.options.length" class="td-options" role="group" :aria-label="t('todosWin.thread.options')">
              <button
                v-for="option in item.options"
                :key="option.text"
                type="button"
                class="td-option td-option-pick"
                :class="{ picked: draftOf(item.id).selected.includes(option.text), recommended: option.recommended }"
                :aria-pressed="draftOf(item.id).selected.includes(option.text)"
                @click.stop="pick(item, option.text)"
              >
                <span class="td-option-text">{{ option.text }}</span>
                <span v-if="option.recommended" class="td-option-rec">{{ t("todosWin.thread.recommended") }}</span>
              </button>
            </div>
            <textarea
              class="td-answer-input"
              rows="2"
              :maxlength="textMax"
              :value="draftOf(item.id).text"
              :placeholder="item.options.length ? t('todosWin.thread.answerNote') : t('todosWin.thread.answerPlaceholder')"
              :aria-label="t('todosWin.thread.answerPlaceholder')"
              @input="onAnswerInput(item, $event)"
              @keydown="onAnswerKeydown(item, $event)"
              @click.stop
            />
            <div class="td-ask-actions">
              <button
                type="button"
                class="td-thread-btn td-thread-btn-primary td-answer-send"
                :disabled="!canAnswer(item) || answering === item.id"
                @click.stop="submitAnswer(item)"
              >
                {{ t("todosWin.thread.answer") }}
                <kbd class="sc">{{ submitKeyLabel }}</kbd>
              </button>
            </div>
          </div>
        </template>
      </article>
    </div>

    <footer
      v-if="!readonly"
      ref="composerEl"
      class="td-composer"
      :class="{ 'is-drop-target': isDragOver }"
      data-todo-thread-drop="1"
      @paste="onComposerPaste"
    >
      <textarea
        v-model="draft"
        class="td-composer-input"
        rows="3"
        :maxlength="textMax"
        :placeholder="t('todosWin.thread.composerPlaceholder')"
        :aria-label="t('todosWin.thread.composerPlaceholder')"
        @keydown="onComposerKeydown"
        @click.stop
      />
      <ComposerAttachments
        class="td-thread-attachments"
        :images="attachments.composerImages.value"
        :files="attachments.composerFiles.value"
        @image-error="attachments.onComposerImageError"
        @remove-image="(index) => !sending && attachments.removeComposerImage(index)"
        @remove-file="(index) => !sending && attachments.removeComposerFile(index)"
      />
      <p v-if="error || attachments.error.value" class="td-thread-error" role="alert">
        {{ error || attachments.error.value }}
      </p>
      <div class="td-composer-actions">
        <button
          type="button"
          class="td-thread-btn td-composer-attach"
          :title="t('todosWin.addAttachment')"
          :aria-label="t('todosWin.addAttachment')"
          :disabled="!canAttach"
          @mousedown.prevent
          @click.stop="attachments.chooseFiles"
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48" />
          </svg>
          <span>{{ t("todosWin.attachment") }}</span>
        </button>
        <button
          type="button"
          class="td-thread-btn td-thread-btn-primary td-composer-send"
          :disabled="!draft.trim() || sending || attachments.busy.value"
          @click.stop="send"
        >
          {{ t("todosWin.thread.send") }}
          <kbd class="sc">{{ submitKeyLabel }}</kbd>
        </button>
      </div>
    </footer>
  </aside>
</template>

<style scoped>
.td-detail {
  flex: 0 0 360px;
  width: 360px;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
  border-left: var(--hairline) solid var(--border);
  background: var(--bg);
  color: var(--text-primary);
}
/* Beside a message the host panel gives the width and has its own title bar. */
.td-detail.embedded {
  flex: 1 1 auto;
  width: auto;
  border-left: none;
}
/* Narrow windows: the panel slides over the list instead of squeezing it. */
@media (max-width: 899px) {
  .td-detail:not(.embedded) {
    position: absolute;
    top: 0;
    right: 0;
    bottom: 0;
    z-index: 28;
    flex: none;
    width: min(380px, 100%);
    background: var(--surface-overlay, var(--bg));
    box-shadow: -8px 0 24px rgba(0, 0, 0, 0.2);
  }
}
.td-detail-head {
  flex: 0 0 auto;
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 12px 14px 10px 16px;
  border-bottom: var(--hairline) solid var(--border);
}
.macos .td-detail:not(.embedded) .td-detail-head {
  padding-top: 30px;
}
.td-detail-heading {
  flex: 1 1 auto;
  min-width: 0;
}
.td-detail-kicker {
  font-size: 11px;
  font-weight: 600;
  letter-spacing: 0.04em;
  text-transform: uppercase;
  color: var(--text-tertiary, var(--text-secondary));
}
.td-detail-todo {
  margin: 2px 0 0;
  font-size: 13px;
  font-weight: 600;
  line-height: 1.35;
  display: -webkit-box;
  -webkit-line-clamp: 3;
  line-clamp: 3;
  -webkit-box-orient: vertical;
  overflow: hidden;
  overflow-wrap: anywhere;
}
/* Beside a message the todo's own words are what the reader came for: give them room. */
.td-detail.embedded .td-detail-todo {
  -webkit-line-clamp: 8;
  line-clamp: 8;
}
.td-detail-tags {
  display: flex;
  flex-wrap: wrap;
  gap: 4px 6px;
  margin-top: 6px;
  font-size: 11px;
}
.td-waiting-tag,
.td-detail-claim,
.td-detail-reminder {
  padding: 1px 6px;
  border-radius: 5px;
  font-weight: 600;
  line-height: 1.3;
}
.td-waiting-tag {
  background: #0a84ff;
  color: #fff;
}
.td-detail-source {
  color: var(--text-secondary);
  align-self: center;
}
.td-detail-claim {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  background: color-mix(in srgb, #0a84ff 14%, transparent);
  color: #0a84ff;
}
.td-detail-reminder {
  background: color-mix(in srgb, #ff9f0a 16%, transparent);
  color: #c77700;
}
.td-detail-close {
  appearance: none;
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 24px;
  height: 24px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
}
.td-detail-close:hover,
.td-detail-close:focus-visible {
  background: var(--control-hover-bg);
  color: var(--text-primary);
}
.td-detail-close svg {
  width: 12px;
  height: 12px;
}

.td-thread {
  flex: 1 1 auto;
  min-height: 0;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 12px 14px;
}
.td-thread-empty {
  margin: auto 8px;
  text-align: center;
  font-size: 12px;
  line-height: 1.5;
  color: var(--text-secondary);
}
.td-item {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 8px 10px;
  border: 1px solid transparent;
  border-radius: var(--radius-sm, 8px);
  background: var(--bg-elevated);
}
.td-item.by-human {
  background: color-mix(in srgb, #0a84ff 8%, var(--bg-elevated));
}
.td-item.open {
  border-color: color-mix(in srgb, #0a84ff 55%, transparent);
  box-shadow: inset 0 0 0 1px color-mix(in srgb, #0a84ff 14%, transparent);
}
.td-item-head {
  display: flex;
  align-items: center;
  gap: 6px;
  min-height: 18px;
  font-size: 11px;
  color: var(--text-muted, #8e8e93);
}
.td-item-who {
  font-weight: 600;
  color: var(--text-secondary);
}
.td-item-time {
  cursor: default;
}
.td-item-remove {
  appearance: none;
  margin-left: auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 18px;
  height: 18px;
  padding: 0 4px;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-muted, #8e8e93);
  font-size: 11px;
  opacity: 0;
  cursor: pointer;
}
.td-item:hover .td-item-remove,
.td-item-remove:focus-visible,
.td-item-remove.confirm {
  opacity: 1;
}
.td-item-remove:hover {
  background: color-mix(in srgb, #ff453a 16%, transparent);
  color: #ff453a;
}
.td-item-remove.confirm {
  background: color-mix(in srgb, #ff453a 16%, transparent);
  color: #ff453a;
  font-weight: 600;
}
.td-item-remove svg {
  width: 10px;
  height: 10px;
}
.td-item-text {
  margin: 0;
  font-size: 12.5px;
  line-height: 1.5;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.td-question-text {
  font-weight: 600;
}
.td-unanswered {
  color: var(--text-tertiary);
  font-style: italic;
}
.td-item-files {
  list-style: none;
  margin: 2px 0 0;
  padding: 0;
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
}
.td-item-file {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  max-width: 100%;
  padding: 1px 6px;
  border: var(--hairline) solid var(--control-border);
  border-radius: 5px;
  font-size: 11px;
  color: var(--text-secondary);
}
.td-item-file-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.td-options {
  list-style: none;
  margin: 2px 0 0;
  padding: 0;
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.td-option {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  max-width: 100%;
  padding: 3px 9px;
  border: var(--hairline) solid var(--control-border);
  border-radius: 7px;
  background: var(--control-bg);
  color: var(--text-secondary);
  font: inherit;
  font-size: 12px;
  line-height: 1.35;
  text-align: left;
}
.td-option.chosen {
  border-color: transparent;
  background: color-mix(in srgb, #0a84ff 18%, transparent);
  color: #0a84ff;
  font-weight: 600;
}
.td-option-pick {
  appearance: none;
  color: var(--text-primary);
  box-shadow: var(--clickable-shadow);
  cursor: pointer;
}
.td-option-pick:hover {
  background: var(--control-hover-bg);
}
.td-option-pick:focus-visible {
  outline: none;
  box-shadow: var(--focus-ring), var(--clickable-shadow);
}
.td-option-pick.picked {
  border-color: transparent;
  background: #0a84ff;
  color: #fff;
}
.td-option-text {
  overflow-wrap: anywhere;
}
.td-option-rec {
  flex: 0 0 auto;
  padding: 0 5px;
  border-radius: 4px;
  background: color-mix(in srgb, #30d158 20%, transparent);
  color: #1f9d45;
  font-size: 10px;
  font-weight: 600;
}
.td-option-pick.picked .td-option-rec {
  background: rgba(255, 255, 255, 0.25);
  color: #fff;
}
.td-ask {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.td-answer-input,
.td-composer-input {
  display: block;
  width: 100%;
  min-width: 0;
  box-sizing: border-box;
  resize: none;
  border: var(--hairline) solid var(--control-border);
  border-radius: 7px;
  background: var(--control-bg);
  color: var(--text-primary);
  font: inherit;
  font-size: 12px;
  line-height: 1.45;
  padding: 6px 8px;
  box-shadow: var(--clickable-shadow);
}
.td-answer-input:focus-visible,
.td-composer-input:focus-visible {
  outline: none;
  box-shadow: var(--focus-ring), var(--clickable-shadow);
}
.td-ask-actions {
  display: flex;
  justify-content: flex-end;
}
.td-answer {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 2px 6px;
  margin-top: 2px;
  padding-top: 6px;
  border-top: var(--hairline) solid var(--border);
  font-size: 11px;
  color: var(--text-muted, #8e8e93);
}
.td-answer-who {
  font-weight: 600;
  color: var(--text-secondary);
}
.td-answer-picked {
  flex: 1 0 100%;
  margin: 0;
  font-size: 12.5px;
  font-weight: 600;
  color: var(--text-primary);
}
.td-answer-text {
  flex: 1 0 100%;
  color: var(--text-primary);
}

.td-composer {
  flex: 0 0 auto;
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px 14px 12px;
  border-top: var(--hairline) solid var(--border);
  transition: background-color 140ms ease, box-shadow 140ms ease;
}
.td-composer.is-drop-target {
  background: color-mix(in srgb, var(--accent) 7%, var(--bg));
  box-shadow: inset 0 0 0 1.5px var(--accent);
}
.td-thread-attachments {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 6px;
}
.td-thread-attachments :deep(.reply-files) {
  margin-top: 0;
}
.td-composer-actions {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.td-thread-error {
  margin: 0;
  font-size: 11px;
  line-height: 1.4;
  color: #ff453a;
}
.td-thread-btn {
  appearance: none;
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  border: var(--hairline) solid var(--control-border);
  background: var(--control-bg);
  color: var(--text-primary);
  font-size: 12px;
  font-weight: 600;
  padding: 5px 11px;
  border-radius: 7px;
  cursor: pointer;
  box-shadow: var(--clickable-shadow);
}
.td-thread-btn svg {
  width: 13px;
  height: 13px;
}
.td-thread-btn:hover:not(:disabled) {
  background: var(--control-hover-bg);
}
.td-thread-btn:disabled {
  opacity: 0.45;
  cursor: default;
}
.td-thread-btn-primary {
  border-color: transparent;
  background: #0a84ff;
  color: #fff;
}
.td-thread-btn-primary:hover:not(:disabled) {
  background: #0071e3;
}
.td-thread-btn .sc {
  margin-left: 2px;
  font-size: 11px;
  line-height: 1;
  opacity: 0.85;
  font-family: inherit;
  border: none;
  background: transparent;
  padding: 0;
  color: inherit;
}
</style>
