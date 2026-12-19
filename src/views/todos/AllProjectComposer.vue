<script setup lang="ts">
import { computed, nextTick, onMounted, ref, toRefs, watch } from "vue";
import { useI18n } from "vue-i18n";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import ComposerAttachments from "../../components/ComposerAttachments.vue";
import { useLocalImageUrls } from "../../lib/localImageUrls";
import { primaryModifierPressed } from "../../lib/platform";
import { fileToDataUrl } from "../../lib/theme";
import type { ImageAttachment } from "../../lib/types";
import { clipboardImageFiles } from "./todoInteraction";

const props = defineProps<{
  project: string;
  draft: AllProjectDraft;
  submitWithBareEnter: boolean;
  submitKeyLabel: string;
}>();
const emit = defineEmits<{
  submit: [];
  idle: [];
}>();

const { t } = useI18n();
const IMAGE_FILE_EXT = /\.(png|jpe?g|gif|webp|bmp|heic|heif|tiff?|svg)$/i;
const INLINE_MIN_PX = 20;
const INLINE_MAX_PX = 112;

interface PastedImageDraft {
  key: string;
  image: ImageAttachment;
}

export interface AllProjectDraft {
  text: string;
  files: string[];
  pastedImages: PastedImageDraft[];
  pastedSeq: number;
  error: string;
  focused: boolean;
  adding: boolean;
  attachmentBusy: boolean;
  revision: number;
}

const composerRef = ref<HTMLElement | null>(null);
const textareaRef = ref<HTMLTextAreaElement | null>(null);
const { text, files, pastedImages, pastedSeq, error, focused, adding, attachmentBusy } = toRefs(props.draft);
watch([text, files, pastedImages], () => { props.draft.revision++; }, { deep: true, flush: "sync" });

onMounted(() => {
  if (focused.value) textareaRef.value?.focus({ preventScroll: true });
  syncHeight();
});

const projectOwner = computed(() => props.project);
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

// A submit may finish after this composer has lost focus or moved to another card.
watch(adding, busy => {
  if (busy || hasDraft.value) return;
  if (focused.value) syncHeight();
  else emit("idle");
}, { flush: "post" });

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
  if (!hasDraft.value && !adding.value && !attachmentBusy.value) emit("idle");
}

function cancel(): void {
  text.value = "";
  files.value = [];
  pastedImages.value = [];
  error.value = "";
  emit("idle");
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
        key: `all-pasted-${++pastedSeq.value}`,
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
  emit("submit");
}

defineExpose({
  appendPaths,
  focusComposer,
});
</script>

<template>
  <div ref="composerRef">
    <div class="td-all-input-line">
      <span class="td-all-plus" aria-hidden="true">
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
        :disabled="adding || attachmentBusy"
        @click="cancel"
      >
        {{ t("todosWin.editCancel") }}
      </button>
      <button
        type="button"
        class="td-all-btn td-all-btn-add"
        :disabled="!text.trim() || adding || attachmentBusy"
        @mousedown.prevent
        @click="emit('submit')"
      >
        {{ t("todosWin.add") }}
        <kbd class="sc">{{ submitKeyLabel }}</kbd>
      </button>
    </div>
  </div>
</template>

<style scoped>
.td-all-plus {
  flex: 0 0 18px;
  width: 18px;
  height: 18px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: var(--accent);
  margin-top: 1px;
}
.td-all-plus svg {
  width: 13px;
  height: 13px;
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
</style>
