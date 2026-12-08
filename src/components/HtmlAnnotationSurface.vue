<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import HtmlSandboxFrame from "./HtmlSandboxFrame.vue";
import { MAX_ATTACHMENT_NOTE_CHARS } from "../lib/attachmentAnnotations";
import { primaryModifierPressed } from "../lib/platform";
import {
  summarizeHtmlEntry,
  type HtmlAnchorRect,
  type HtmlAnnotationKind,
  type HtmlAnnotationTool,
  type HtmlSandboxAnnotatorMessage,
  type HtmlViewport,
  type SandboxDraftHighlight,
  type SandboxRenderEntry,
} from "../lib/htmlAnnotations";
import type { LocalHtmlAnnotationEntry } from "../views/popup/useAttachmentAnnotations";

const props = withDefaults(
  defineProps<{
    source: string;
    title?: string;
    annotatable?: boolean;
    readonly?: boolean;
    tool?: HtmlAnnotationTool;
    entries: LocalHtmlAnnotationEntry[];
    activeEntryId?: string | null;
    canAdd?: boolean;
  }>(),
  {
    annotatable: false,
    readonly: false,
    tool: "browse",
    activeEntryId: null,
    canAdd: true,
  },
);

const emit = defineEmits<{
  "update:tool": [tool: HtmlAnnotationTool];
  "add-entry": [payload: HtmlAnnotationKind, viewport: HtmlViewport | undefined, note: string | undefined];
  "update-note": [entryId: string, note: string];
  "delete-entry": [entryId: string];
  "select-entry": [entryId: string | null];
}>();

const { t } = useI18n();
const stageEl = ref<HTMLElement | null>(null);
const frameRef = ref<InstanceType<typeof HtmlSandboxFrame> | null>(null);
const popoverEl = ref<HTMLElement | null>(null);
const noteInputEl = ref<HTMLTextAreaElement | null>(null);

interface EditorState {
  mode: "create" | "edit" | "readonly";
  entryId: string | null;
  number: number;
  payload: HtmlAnnotationKind;
  viewport?: HtmlViewport;
  noteDraft: string;
  anchorRect: HtmlAnchorRect;
}

const editor = ref<EditorState | null>(null);
const popoverPos = ref<{ x: number; y: number } | null>(null);
const hintBanner = ref<{
  code: "non_selectable_canvas" | "button_text_fallback";
  fallbackPayload?: Extract<HtmlSandboxAnnotatorMessage, { type: "hint" }>["fallbackPayload"];
} | null>(null);
let hintTimer: ReturnType<typeof setTimeout> | undefined;

const enableSandboxAnnotator = computed(
  () => props.annotatable || props.entries.length > 0,
);

const sandboxEntries = computed<SandboxRenderEntry[]>(() =>
  props.entries.map((e) => ({
    id: e.id,
    number: e.number,
    kind: e.kind,
    selector: e.kind === "area" ? undefined : e.selector,
    bbox: e.bbox,
    quote: e.kind === "text" ? e.quote : undefined,
    prefix: e.kind === "text" ? e.prefix : undefined,
    suffix: e.kind === "text" ? e.suffix : undefined,
  })),
);

const draftHighlight = computed<SandboxDraftHighlight | null>(() => {
  const ed = editor.value;
  if (!ed || ed.mode !== "create" || !ed.payload.bbox) return null;
  return { kind: ed.payload.kind, bbox: ed.payload.bbox };
});

const editorSummary = computed(() => {
  const ed = editor.value;
  if (!ed) return null;
  const summary = summarizeHtmlEntry({ ...ed.payload, number: ed.number, note: ed.noteDraft });
  const snippet = ed.payload.kind === "element" ? ed.payload.htmlSnippet : undefined;
  return { ...summary, snippet };
});

const noteRequired = computed(() => editor.value?.payload.kind === "text");
const canSaveEditor = computed(() => {
  const ed = editor.value;
  if (!ed || ed.mode === "readonly") return false;
  if (ed.payload.kind === "text") return ed.noteDraft.trim().length > 0;
  return true;
});

function clearHint() {
  clearTimeout(hintTimer);
  hintBanner.value = null;
}

function showHint(
  code: "non_selectable_canvas" | "button_text_fallback",
  fallbackPayload?: Extract<HtmlSandboxAnnotatorMessage, { type: "hint" }>["fallbackPayload"],
) {
  clearTimeout(hintTimer);
  hintBanner.value = { code, fallbackPayload };
  hintTimer = setTimeout(() => {
    hintBanner.value = null;
  }, 5500);
}

function placePopover() {
  const ed = editor.value;
  const stage = stageEl.value;
  if (!ed || !stage) {
    popoverPos.value = null;
    return;
  }
  const margin = 10;
  const gap = 10;
  const stageW = stage.clientWidth || 400;
  const stageH = stage.clientHeight || 300;
  const cardW = popoverEl.value?.offsetWidth || Math.min(312, Math.max(220, stageW - margin * 2));
  const cardH = popoverEl.value?.offsetHeight || 168;
  const a = ed.anchorRect;
  const clampX = (x: number) => Math.max(margin, Math.min(stageW - cardW - margin, x));
  const clampY = (y: number) => Math.max(margin, Math.min(stageH - cardH - margin, y));

  // Strictly outside 4-side placement: bottom -> top -> right -> left.
  const bottomY = a.top + a.height + gap;
  if (bottomY + cardH <= stageH - margin) {
    popoverPos.value = { x: clampX(a.left), y: Math.max(margin, bottomY) };
    return;
  }
  const topY = a.top - gap - cardH;
  if (topY >= margin) {
    popoverPos.value = { x: clampX(a.left), y: topY };
    return;
  }
  const rightX = a.left + a.width + gap;
  if (rightX + cardW <= stageW - margin) {
    popoverPos.value = { x: rightX, y: clampY(a.top) };
    return;
  }
  const leftX = a.left - gap - cardW;
  if (leftX >= margin) {
    popoverPos.value = { x: leftX, y: clampY(a.top) };
    return;
  }
  popoverPos.value = { x: clampX(a.left), y: clampY(bottomY) };
}

function openCreateEditor(
  payload: HtmlAnnotationKind,
  anchorRect: HtmlAnchorRect,
  viewport: HtmlViewport,
) {
  if (!props.annotatable || props.readonly || !props.canAdd) return;
  clearHint();
  editor.value = {
    mode: "create",
    entryId: null,
    number: props.entries.length + 1,
    payload,
    viewport,
    noteDraft: "",
    anchorRect,
  };
  emit("select-entry", null);
  void nextTick(() => {
    placePopover();
    noteInputEl.value?.focus({ preventScroll: true });
  });
}

function openExistingEditor(entryId: string, anchorRect: HtmlAnchorRect) {
  const entry = props.entries.find((e) => e.id === entryId);
  if (!entry) return;
  clearHint();
  const { id: _id, number, note, ...payload } = entry;
  editor.value = {
    mode: props.readonly || !props.annotatable ? "readonly" : "edit",
    entryId: entry.id,
    number,
    payload: payload as HtmlAnnotationKind,
    noteDraft: note ?? "",
    anchorRect,
  };
  emit("select-entry", entry.id);
  void nextTick(() => {
    placePopover();
    if (editor.value?.mode === "edit") {
      noteInputEl.value?.focus({ preventScroll: true });
    }
  });
}

function closeEditor() {
  editor.value = null;
  popoverPos.value = null;
  emit("select-entry", null);
}

function saveEditor() {
  const ed = editor.value;
  if (!ed || !canSaveEditor.value) return;
  const trimmed = ed.noteDraft.trim().slice(0, MAX_ATTACHMENT_NOTE_CHARS);
  if (ed.mode === "create") {
    emit("add-entry", ed.payload, ed.viewport, trimmed || undefined);
  } else if (ed.mode === "edit" && ed.entryId) {
    emit("update-note", ed.entryId, trimmed);
  }
  closeEditor();
}

function deleteEditor() {
  const ed = editor.value;
  if (!ed || !ed.entryId) return;
  emit("delete-entry", ed.entryId);
  closeEditor();
}

function onEditorKeydown(event: KeyboardEvent) {
  if (event.isComposing || event.keyCode === 229) return;
  if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    closeEditor();
    return;
  }
  if (event.key === "Enter" && (primaryModifierPressed(event) || !event.shiftKey)) {
    event.preventDefault();
    event.stopPropagation();
    saveEditor();
  }
}

function onAnnotatorEvent(ev: HtmlSandboxAnnotatorMessage) {
  if (ev.type === "pickElement") {
    openCreateEditor(
      {
        kind: "element",
        label: ev.label,
        selector: ev.selector,
        ...(ev.htmlSnippet ? { htmlSnippet: ev.htmlSnippet } : {}),
        bbox: ev.bbox,
      },
      ev.anchorRect,
      ev.viewport,
    );
    return;
  }
  if (ev.type === "pickArea") {
    openCreateEditor(
      {
        kind: "area",
        bbox: ev.bbox,
        ...(ev.container ? { container: ev.container } : {}),
        elements: ev.elements,
        totalElements: ev.totalElements,
      },
      ev.anchorRect,
      ev.viewport,
    );
    return;
  }
  if (ev.type === "pickText") {
    openCreateEditor(
      {
        kind: "text",
        quote: ev.quote,
        ...(ev.prefix ? { prefix: ev.prefix } : {}),
        ...(ev.suffix ? { suffix: ev.suffix } : {}),
        label: ev.label,
        selector: ev.selector,
        bbox: ev.bbox,
      },
      ev.anchorRect,
      ev.viewport,
    );
    return;
  }
  if (ev.type === "badgeClick") {
    openExistingEditor(ev.id, ev.anchorRect);
    return;
  }
  if (ev.type === "scroll") {
    if (editor.value && editor.value.mode !== "create" && ev.activeAnchorRect) {
      editor.value = { ...editor.value, anchorRect: ev.activeAnchorRect };
      placePopover();
    } else if (editor.value && editor.value.mode === "create") {
      closeEditor();
    }
    return;
  }
  if (ev.type === "hint") {
    showHint(ev.code, ev.fallbackPayload);
  }
}

function acceptButtonTextFallback() {
  const fp = hintBanner.value?.fallbackPayload;
  if (!fp) return;
  openCreateEditor(
    {
      kind: "text",
      quote: fp.quote,
      label: fp.label,
      selector: fp.selector,
      bbox: fp.bbox,
    },
    fp.anchorRect,
    fp.viewport,
  );
}

function focusAnnotation(id: string) {
  frameRef.value?.focusAnnotation(id);
}

watch(
  () => props.source,
  () => {
    closeEditor();
    clearHint();
  },
);

watch(
  () => props.entries,
  (list) => {
    if (editor.value?.entryId && !list.some((e) => e.id === editor.value?.entryId)) {
      closeEditor();
    }
  },
);

onBeforeUnmount(() => {
  clearTimeout(hintTimer);
});

const tools: Array<{ id: HtmlAnnotationTool; keyHint: string }> = [
  { id: "browse", keyHint: "V" },
  { id: "element", keyHint: "E" },
  { id: "area", keyHint: "B" },
  { id: "text", keyHint: "T" },
];

defineExpose({ focusAnnotation, closeEditor });
</script>

<template>
  <div class="html-ann-surface">
    <div v-if="annotatable && !readonly" class="html-ann-toolbar" role="toolbar" :aria-label="t('popup.htmlAnnotate.toolbar')">
      <div class="html-ann-segmented" role="radiogroup">
        <button
          v-for="item in tools"
          :key="item.id"
          type="button"
          class="html-ann-seg-btn"
          :class="{ active: tool === item.id }"
          role="radio"
          :aria-checked="tool === item.id"
          :title="`${t(`popup.htmlAnnotate.tool.${item.id}`)} (${item.keyHint})`"
          @click="emit('update:tool', item.id)"
        >
          {{ t(`popup.htmlAnnotate.tool.${item.id}`) }}
        </button>
      </div>
      <span v-if="entries.length > 0" class="html-ann-count-badge">{{ entries.length }}</span>
    </div>

    <div v-if="hintBanner" class="html-ann-hint" role="status">
      <span class="html-ann-hint-text">
        {{
          hintBanner.code === "non_selectable_canvas"
            ? t("popup.htmlAnnotate.hintCanvas")
            : t("popup.htmlAnnotate.hintButtonText")
        }}
      </span>
      <button
        v-if="hintBanner.code === 'button_text_fallback'"
        type="button"
        class="html-ann-hint-action"
        @click="acceptButtonTextFallback"
      >
        {{ t("popup.htmlAnnotate.annotateButtonText") }}
      </button>
      <button
        type="button"
        class="html-ann-hint-action"
        @click="clearHint(); emit('update:tool', 'element')"
      >
        {{ t("popup.htmlAnnotate.tool.element") }}
      </button>
      <button
        v-if="hintBanner.code === 'non_selectable_canvas'"
        type="button"
        class="html-ann-hint-action"
        @click="clearHint(); emit('update:tool', 'area')"
      >
        {{ t("popup.htmlAnnotate.tool.area") }}
      </button>
    </div>

    <div ref="stageEl" class="html-ann-stage" @click="editor && editor.mode === 'readonly' && closeEditor()">
      <HtmlSandboxFrame
        ref="frameRef"
        :source="source"
        mode="panel"
        :title="title"
        :enable-annotator="enableSandboxAnnotator"
        :tool="tool"
        :readonly="readonly || !annotatable"
        :entries="sandboxEntries"
        :active-id="editor?.entryId ?? activeEntryId"
        :draft="draftHighlight"
        @annotator-event="onAnnotatorEvent"
      />

      <!-- Host-rendered frosted glass popover strictly outside the sandboxed iframe -->
      <div
        v-if="editor && editorSummary"
        ref="popoverEl"
        class="html-ann-popover"
        role="dialog"
        :aria-label="t('popup.annotations.dialog')"
        :style="popoverPos ? { left: `${popoverPos.x}px`, top: `${popoverPos.y}px` } : { opacity: 0, pointerEvents: 'none' }"
        @click.stop
      >
        <div class="html-ann-pop-head">
          <span class="html-ann-pop-num">{{ editor.number }}</span>
          <div class="html-ann-pop-meta">
            <div class="html-ann-pop-title" :title="editorSummary.snippet || editorSummary.title">
              {{ editorSummary.title }}
            </div>
            <div v-if="editorSummary.subtitle" class="html-ann-pop-sub" :title="editorSummary.subtitle">
              {{ editorSummary.subtitle }}
            </div>
          </div>
          <button v-if="editor.mode === 'readonly'" type="button" class="html-ann-pop-close" @click="closeEditor">×</button>
        </div>

        <template v-if="editor.mode === 'readonly'">
          <p v-if="editor.noteDraft" class="html-ann-pop-readonly-note">{{ editor.noteDraft }}</p>
          <p v-else class="html-ann-pop-readonly-empty">{{ t("popup.htmlAnnotate.noNote") }}</p>
        </template>
        <template v-else>
          <textarea
            ref="noteInputEl"
            v-model="editor.noteDraft"
            class="html-ann-pop-input"
            rows="2"
            :maxlength="MAX_ATTACHMENT_NOTE_CHARS"
            :placeholder="noteRequired ? t('popup.annotations.placeholder') : t('popup.htmlAnnotate.optionalPlaceholder')"
            @keydown="onEditorKeydown"
          ></textarea>
          <div class="html-ann-pop-actions">
            <button
              v-if="editor.mode === 'edit'"
              type="button"
              class="html-ann-btn-danger"
              @click="deleteEditor"
            >
              {{ t("popup.annotations.delete") }}
            </button>
            <span class="html-ann-pop-spacer"></span>
            <button type="button" class="html-ann-btn" @click="closeEditor">
              {{ t("popup.annotations.cancel") }}
            </button>
            <button
              type="button"
              class="html-ann-btn-primary"
              :disabled="!canSaveEditor"
              @click="saveEditor"
            >
              {{ t("popup.annotations.save") }}
            </button>
          </div>
        </template>
      </div>
    </div>
  </div>
</template>

<style scoped>
.html-ann-surface {
  display: flex;
  flex-direction: column;
  flex: 1 1 auto;
  min-height: 0;
  position: relative;
}

.html-ann-toolbar {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
  padding: 6px 10px;
  border-bottom: 1px solid var(--border-subtle, rgba(128, 128, 128, 0.16));
  background: var(--surface-secondary, rgba(128, 128, 128, 0.06));
  flex: 0 0 auto;
}

.html-ann-segmented {
  display: inline-flex;
  align-items: center;
  padding: 2px;
  border-radius: 8px;
  background: rgba(128, 128, 128, 0.14);
  gap: 2px;
}

.html-ann-seg-btn {
  border: none;
  background: transparent;
  color: var(--text-secondary, inherit);
  font-size: 12px;
  font-weight: 500;
  padding: 4px 10px;
  border-radius: 6px;
  cursor: pointer;
  transition: background 120ms ease, color 120ms ease, box-shadow 120ms ease;
}

.html-ann-seg-btn:hover {
  color: var(--text-primary, inherit);
}

.html-ann-seg-btn.active {
  background: var(--surface-elevated, #ffffff);
  color: var(--text-primary, #1d1d1f);
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.12);
}

:global([data-theme="dark"]) .html-ann-seg-btn.active {
  background: rgba(255, 255, 255, 0.16);
  color: rgba(255, 255, 255, 0.96);
}

.html-ann-count-badge {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 20px;
  height: 20px;
  padding: 0 6px;
  border-radius: 999px;
  background: #ff3b30;
  color: #fff;
  font-size: 11px;
  font-weight: 700;
}

.html-ann-hint {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  padding: 6px 10px;
  font-size: 12px;
  background: rgba(255, 59, 48, 0.08);
  border-bottom: 1px solid rgba(255, 59, 48, 0.22);
  color: var(--text-primary, inherit);
}

.html-ann-hint-text {
  flex: 1 1 auto;
}

.html-ann-hint-action {
  border: 1px solid rgba(255, 59, 48, 0.36);
  background: transparent;
  color: inherit;
  border-radius: 6px;
  padding: 2px 8px;
  font-size: 11.5px;
  font-weight: 500;
  cursor: pointer;
}

.html-ann-stage {
  position: relative;
  display: flex;
  flex-direction: column;
  flex: 1 1 auto;
  min-height: 0;
  overflow: hidden;
}

.html-ann-popover {
  position: absolute;
  z-index: 40;
  width: 304px;
  max-width: calc(100% - 20px);
  padding: 10px 12px;
  border-radius: 12px;
  border: 1px solid rgba(128, 128, 128, 0.24);
  background: var(--surface-popover, rgba(255, 255, 255, 0.92));
  backdrop-filter: blur(20px) saturate(160%);
  -webkit-backdrop-filter: blur(20px) saturate(160%);
  box-shadow: 0 10px 28px rgba(0, 0, 0, 0.18);
  display: flex;
  flex-direction: column;
  gap: 8px;
}

:global([data-theme="dark"]) .html-ann-popover {
  background: rgba(34, 34, 38, 0.92);
  border-color: rgba(255, 255, 255, 0.16);
  box-shadow: 0 12px 32px rgba(0, 0, 0, 0.45);
}

.html-ann-pop-head {
  display: flex;
  align-items: flex-start;
  gap: 8px;
}

.html-ann-pop-num {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 20px;
  height: 20px;
  padding: 0 5px;
  border-radius: 999px;
  background: #ff3b30;
  color: #fff;
  font-size: 11px;
  font-weight: 700;
}

.html-ann-pop-meta {
  flex: 1 1 auto;
  min-width: 0;
}

.html-ann-pop-title {
  font-size: 12.5px;
  font-weight: 600;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.html-ann-pop-sub {
  font-size: 11px;
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  opacity: 0.65;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.html-ann-pop-close {
  border: none;
  background: transparent;
  color: inherit;
  opacity: 0.65;
  cursor: pointer;
  font-size: 15px;
  line-height: 1;
  padding: 0 2px;
}

.html-ann-pop-input {
  width: 100%;
  box-sizing: border-box;
  resize: vertical;
  min-height: 52px;
  max-height: 140px;
  padding: 7px 9px;
  border-radius: 8px;
  border: 1px solid rgba(128, 128, 128, 0.28);
  background: rgba(128, 128, 128, 0.08);
  color: inherit;
  font: inherit;
  font-size: 12.5px;
  line-height: 1.45;
  outline: none;
}

.html-ann-pop-input:focus {
  border-color: var(--accent, #007aff);
}

.html-ann-pop-actions {
  display: flex;
  align-items: center;
  gap: 6px;
}

.html-ann-pop-spacer {
  flex: 1 1 auto;
}

.html-ann-btn,
.html-ann-btn-primary,
.html-ann-btn-danger {
  border: none;
  border-radius: 7px;
  padding: 5px 10px;
  font-size: 12px;
  font-weight: 500;
  cursor: pointer;
}

.html-ann-btn {
  background: rgba(128, 128, 128, 0.14);
  color: inherit;
}

.html-ann-btn-primary {
  background: var(--accent, #007aff);
  color: #fff;
}

.html-ann-btn-primary:disabled {
  opacity: 0.45;
  cursor: default;
}

.html-ann-btn-danger {
  background: transparent;
  color: #ff3b30;
}

.html-ann-pop-readonly-note {
  margin: 0;
  font-size: 12.5px;
  line-height: 1.45;
  white-space: pre-wrap;
}

.html-ann-pop-readonly-empty {
  margin: 0;
  font-size: 12px;
  opacity: 0.6;
  font-style: italic;
}
</style>
