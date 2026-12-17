<script setup lang="ts">
// A single project card in the "All todos" overview: header, pending rows, and an integrated
// inline composer at the bottom so todos can be added straight into that project.
import { computed, nextTick, ref } from "vue";
import { useI18n } from "vue-i18n";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import ComposerAttachments from "../../components/ComposerAttachments.vue";
import { todosAdd } from "../../lib/ipc";
import { useLocalImageUrls } from "../../lib/localImageUrls";
import { primaryModifierPressed } from "../../lib/platform";
import { fileToDataUrl } from "../../lib/theme";
import type { ImageAttachment } from "../../lib/types";
import { clipboardImageFiles } from "./todoInteraction";
import type { AllGroup } from "./todoProjects";

const props = defineProps<{
  group: AllGroup;
  submitWithBareEnter: boolean;
  submitKeyLabel: string;
  isCompleting: (id: string) => boolean;
  relativeTime: (ms: number) => string;
  fileDropActive: boolean;
  justAddedId: string | null;
}>();

const emit = defineEmits<{
  "open-project": [key: string, todoId?: string];
  "complete-check": [todoId: string, projectKey: string];
  "open-thread": [projectKey: string, todoId: string];
  added: [projectKey: string, todoId: string];
}>();

const { t } = useI18n();

const CLOUD_PATH =
  "M4.6 12.4h6.3a2.7 2.7 0 0 0 .5-5.35A3.7 3.7 0 0 0 4.3 6.2 3.1 3.1 0 0 0 4.6 12.4z";
const LAPTOP_PATH = "M3.4 4.2h9.2v6.1H3.4zM1.8 12.2h12.4";
const IMAGE_FILE_EXT = /\.(png|jpe?g|gif|webp|bmp|heic|heif|tiff?|svg)$/i;
const INLINE_MIN_PX = 20;
const INLINE_MAX_PX = 112;

interface PastedImageDraft {
  key: string;
  image: ImageAttachment;
}

const composerRef = ref<HTMLElement | null>(null);
const textareaRef = ref<HTMLTextAreaElement | null>(null);
const focused = ref(false);
const text = ref("");
const files = ref<string[]>([]);
const pastedImages = ref<PastedImageDraft[]>([]);
const adding = ref(false);
const attachmentBusy = ref(false);
const error = ref("");
let pastedSeq = 0;

const projectOwner = computed(() => props.group.key);
const imagePreviews = useLocalImageUrls(
  computed(() => files.value.filter((path) => IMAGE_FILE_EXT.test(path))),
  { owner: projectOwner }
);
const fileThumbs = imagePreviews.urls;

const composerImages = computed(() => [
  ...files.value.flatMap((path) => {
    const data = fileThumbs.value[path];
    return data
      ? [
          {
            key: `file:${path}`,
            lazy: true,
            data,
            filename: draftName(path),
            source: "file" as const,
            sourceKey: path,
          },
        ]
      : [];
  }),
  ...pastedImages.value.map((draft) => ({
    key: draft.key,
    data: draft.image.data,
    filename: draft.image.filename ?? t("todosWin.attachment"),
    source: "pasted" as const,
    sourceKey: draft.key,
  })),
]);

const composerFiles = computed(() =>
  files.value
    .filter((path) => !fileThumbs.value[path])
    .map((path) => ({ key: path, path, name: draftName(path) }))
);

const hasDraft = computed(
  () =>
    text.value.trim().length > 0 ||
    files.value.length > 0 ||
    pastedImages.value.length > 0 ||
    error.value.length > 0
);

const expanded = computed(() => focused.value || hasDraft.value);
const dropTargetId = computed(() => `all-new:${props.group.key}`);

function draftName(path: string): string {
  return path.replace(/\\/g, "/").split("/").pop() || path;
}

function syncHeight(): void {
  const el = textareaRef.value;
  if (!el) return;
  el.style.height = "auto";
  el.style.overflow = "hidden";
  const content = el.scrollHeight;
  el.style.overflow = "auto";
  el.style.height = `${Math.min(INLINE_MAX_PX, Math.max(INLINE_MIN_PX, content))}px`;
}

async function focusComposer(): Promise<void> {
  focused.value = true;
  await nextTick();
  const el = textareaRef.value;
  if (!el) return;
  el.focus();
  el.setSelectionRange(el.value.length, el.value.length);
  syncHeight();
}

function onBlur(event: FocusEvent): void {
  const next = event.relatedTarget;
  if (next instanceof Node && composerRef.value?.contains(next)) return;
  focused.value = false;
}

function cancel(): void {
  text.value = "";
  files.value = [];
  pastedImages.value = [];
  error.value = "";
  focused.value = false;
  textareaRef.value?.blur();
}

function appendPaths(paths: string[]): void {
  if (!paths.length) return;
  let exceeded = false;
  for (const path of paths) {
    if (files.value.includes(path)) continue;
    if (files.value.length + pastedImages.value.length >= 20) {
      exceeded = true;
      continue;
    }
    files.value.push(path);
  }
  error.value = exceeded ? t("todosWin.attachmentLimit", { n: 20 }) : "";
  void focusComposer();
}

function removeFile(path: string): void {
  const index = files.value.indexOf(path);
  if (index >= 0) files.value.splice(index, 1);
}

function removeComposerImage(index: number): void {
  const item = composerImages.value[index];
  if (!item) return;
  if (item.source === "file") {
    removeFile(item.sourceKey);
  } else {
    const draftIndex = pastedImages.value.findIndex((draft) => draft.key === item.sourceKey);
    if (draftIndex >= 0) pastedImages.value.splice(draftIndex, 1);
  }
  void focusComposer();
}

function onComposerImageError(index: number, event: Event): void {
  const item = composerImages.value[index];
  if (item?.source === "file") imagePreviews.fail(item.sourceKey, event);
}

function removeComposerFile(index: number): void {
  const item = composerFiles.value[index];
  if (item) removeFile(item.path);
  void focusComposer();
}

async function chooseFiles(): Promise<void> {
  try {
    const result = await openDialog({ multiple: true, directory: false });
    const paths = Array.isArray(result) ? result : result ? [result] : [];
    appendPaths(paths);
  } catch (err) {
    error.value = String(err);
  }
}

async function onPaste(event: ClipboardEvent): Promise<void> {
  const clipFiles = clipboardImageFiles(event.clipboardData?.items);
  if (!clipFiles.length) return;
  event.preventDefault();
  event.stopPropagation();
  if (adding.value || attachmentBusy.value) return;
  if (files.value.length + pastedImages.value.length + clipFiles.length > 20) {
    error.value = t("todosWin.attachmentLimit", { n: 20 });
    return;
  }
  if (clipFiles.some((file) => file.size > 10 * 1024 * 1024)) {
    error.value = t("todosWin.pastedImageTooLarge");
    return;
  }
  attachmentBusy.value = true;
  try {
    const pastedAt = Date.now();
    const images = await Promise.all(
      clipFiles.map(async (file, index) => ({
        data: await fileToDataUrl(file),
        mediaType: file.type || "image/png",
        filename: file.name || `pasted-image-${pastedAt}-${index + 1}.png`,
      }))
    );
    pastedImages.value.push(
      ...images.map((image) => ({
        key: `all-pasted-${++pastedSeq}`,
        image,
      }))
    );
    error.value = "";
  } catch (err) {
    error.value = t("todosWin.operationFailed", { e: String(err) });
  } finally {
    attachmentBusy.value = false;
  }
}

async function submit(): Promise<void> {
  const trimmed = text.value.trim();
  if (!trimmed || adding.value || attachmentBusy.value) return;
  adding.value = true;
  try {
    const created = await todosAdd(
      props.group.key,
      trimmed,
      files.value,
      pastedImages.value.map((draft) => draft.image)
    );
    text.value = "";
    files.value = [];
    pastedImages.value = [];
    error.value = "";
    await nextTick();
    syncHeight();
    emit("added", props.group.key, created.id);
  } catch (err) {
    console.warn("todo add failed", err);
    error.value = String(err);
  } finally {
    adding.value = false;
  }
}

function onKeydown(event: KeyboardEvent): void {
  if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    if (!hasDraft.value) {
      focused.value = false;
    }
    textareaRef.value?.blur();
    return;
  }
  if (event.key !== "Enter") return;
  if (event.isComposing || (event as KeyboardEvent & { keyCode?: number }).keyCode === 229) {
    return;
  }
  const mod = primaryModifierPressed(event);
  const anyMod = event.metaKey || event.ctrlKey || event.shiftKey || event.altKey;
  const isPrimarySendMod = mod && !event.shiftKey && !event.altKey;
  const shouldSubmit = props.submitWithBareEnter ? !anyMod : isPrimarySendMod;
  if (!shouldSubmit) return;
  event.preventDefault();
  void submit();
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
        <span class="td-all-time">{{ relativeTime(e.createdAtMs) }}</span>
      </li>
    </ul>

    <div
      ref="composerRef"
      class="td-all-composer"
      :class="{
        idle: !expanded,
        active: focused,
        'dirty-blurred': expanded && !focused,
        'file-drop-target': fileDropActive,
      }"
      :data-todo-file-drop="dropTargetId"
    >
      <button
        v-if="!expanded"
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

      <template v-else>
        <div class="td-all-input-line">
          <span class="td-all-plus active" aria-hidden="true">
            <svg viewBox="0 0 16 16">
              <path d="M8 3.2v9.6M3.2 8h9.6" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" />
            </svg>
          </span>
          <textarea
            ref="textareaRef"
            v-model="text"
            class="td-all-textarea"
            rows="1"
            :placeholder="t('todosWin.addInlinePlaceholder')"
            @focus="focused = true"
            @blur="onBlur"
            @input="syncHeight"
            @keydown="onKeydown"
            @paste="onPaste"
          />
        </div>
        <div
          v-if="composerImages.length || composerFiles.length"
          class="td-composer-attachments td-all-attachments"
        >
          <ComposerAttachments
            :images="composerImages"
            :files="composerFiles"
            @remove-image="removeComposerImage"
            @remove-file="removeComposerFile"
            @image-error="onComposerImageError"
          />
        </div>
        <p v-if="error" class="td-attachment-error" role="alert">{{ error }}</p>
        <div class="td-all-composer-actions">
          <button
            type="button"
            class="td-all-btn"
            :title="t('todosWin.addAttachment')"
            @mousedown.prevent
            @click="chooseFiles"
          >
            <svg
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="1.75"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <path d="M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48" />
            </svg>
            <span>{{ t("todosWin.attachment") }}</span>
          </button>
          <span class="td-all-spacer" />
          <button
            type="button"
            class="td-all-btn td-all-btn-ghost"
            @mousedown.prevent
            @click="cancel"
          >
            {{ t("todosWin.editCancel") }}
          </button>
          <button
            type="button"
            class="td-all-btn td-all-btn-add"
            :disabled="!text.trim() || adding || attachmentBusy"
            @mousedown.prevent
            @click="submit"
          >
            {{ t("todosWin.add") }}
            <kbd class="sc">{{ submitKeyLabel }}</kbd>
          </button>
        </div>
      </template>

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
.td-all-plus.active {
  color: var(--accent);
  margin-top: 1px;
}
.td-all-plus svg {
  width: 13px;
  height: 13px;
}
.td-all-placeholder {
  font-size: 12.5px;
  line-height: 1.45;
}
.td-all-input-line {
  display: flex;
  align-items: flex-start;
  gap: 8px;
}
.td-all-textarea {
  flex: 1 1 auto;
  width: 100%;
  min-width: 0;
  height: 20px;
  max-height: 112px;
  padding: 0;
  border: none;
  background: transparent;
  color: var(--text-primary);
  font: inherit;
  font-size: 12.5px;
  line-height: 1.48;
  resize: none;
  outline: none;
  overflow-y: auto;
  box-sizing: border-box;
}
.td-all-textarea::placeholder {
  color: var(--text-tertiary);
}
.td-all-attachments {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 6px;
  margin-top: 6px;
  padding-left: 26px;
}
.td-all-attachments :deep(.reply-files) {
  margin-top: 0;
}
.td-attachment-error {
  margin: 6px 0 0;
  padding-left: 26px;
  color: #ff453a;
  font-size: 11px;
}
.td-all-composer-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  padding-top: 7px;
}
.td-all-spacer {
  flex: 1 1 auto;
}
.td-all-btn {
  appearance: none;
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  height: 24px;
  padding: 0 8px;
  border: var(--hairline) solid var(--control-border);
  border-radius: 6px;
  background: var(--control-bg);
  color: var(--text-primary);
  font: inherit;
  font-size: 11.5px;
  font-weight: 600;
  cursor: pointer;
  box-shadow: var(--clickable-shadow);
}
.td-all-btn:hover:not(:disabled) {
  background: var(--control-hover-bg);
}
.td-all-btn:disabled {
  opacity: 0.45;
  cursor: default;
}
.td-all-btn svg {
  width: 12px;
  height: 12px;
}
.td-all-btn-ghost {
  border-color: transparent;
  background: transparent;
  box-shadow: none;
  color: var(--text-secondary);
  font-weight: 500;
  padding: 0 6px;
}
.td-all-btn-ghost:hover:not(:disabled) {
  background: color-mix(in srgb, var(--text-primary) 7%, transparent);
  color: var(--text-primary);
}
.td-all-btn-add {
  border-color: transparent;
  background: #0a84ff;
  color: #fff;
  padding: 0 10px;
}
.td-all-btn-add:hover:not(:disabled) {
  background: #0071e3;
}
.td-all-btn .sc {
  margin-left: 3px;
  font-size: 10.5px;
  line-height: 1;
  opacity: 0.85;
  font-family: inherit;
  border: none;
  background: transparent;
  padding: 0;
  color: inherit;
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
