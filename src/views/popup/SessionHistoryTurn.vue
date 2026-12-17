<script setup lang="ts">
// One completed historical turn inside the Popup's inline session thread:
// renders like a native read-only AskHuman popup turn (no card border, no chat bubble), with
// in-place purple message annotation highlights (<mark class="an-mark">), generous ~5-6 line
// folding for long Agent messages, always-visible read-only replies, and direct handoff to the
// window's shared right-side AttachmentPreviewPanel.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import MarkdownContent from "../../components/MarkdownContent.vue";
import * as annotationsEngine from "../../lib/annotations";
import { formatAttachmentGroupsPlainText } from "../../lib/attachmentAnnotations";
import {
  draftOf,
  noteReplyOf,
  replyIsElsewhere,
} from "../../lib/history";
import { openPath } from "../../lib/ipc";
import { useLocalImageUrls } from "../../lib/localImageUrls";
import type {
  AttachmentAnnotationGroup,
  AttachmentAnnotationTarget,
  HistoryAnswer,
  HistoryEntry,
  InlineAssetRef,
  RemoteSessionExchange,
  TodoRefState,
} from "../../lib/types";
import { provideAttachmentPanel, type AttachmentPanelContext } from "./attachmentPanelContext";
import {
  popupHistoryOwnerId,
  type PopupSessionHistory,
  type SessionHistoryTurn,
} from "./usePopupSessionHistory";

/** Messages taller than this threshold fold to FOLDED_HEIGHT (~5-6 lines) until expanded. */
const FOLD_THRESHOLD_PX = 215;

const props = defineProps<{
  turn: SessionHistoryTurn;
  requestId: string;
  history: PopupSessionHistory;
  expanded: boolean;
}>();

const emit = defineEmits<{
  "toggle-expand": [id: string];
  "click-mark": [payload: { turnId: string; noteIndex: number; rect: DOMRect }];
  "open-annotations": [payload: { turnId: string; rect: DOMRect }];
}>();

const { t } = useI18n();

const isLocal = computed(() => props.turn.kind === "local");
const localEntry = computed<HistoryEntry | null>(() =>
  props.turn.kind === "local" ? props.turn.entry : null,
);
const remoteExchange = computed<RemoteSessionExchange | null>(() =>
  props.turn.kind === "remote" ? props.turn.exchange : null,
);

const isNote = computed(() =>
  localEntry.value ? !!localEntry.value.async : !!remoteExchange.value?.async,
);
const isAwayReport = computed(() =>
  localEntry.value ? !!localEntry.value.awayReport : !!remoteExchange.value?.awayReport,
);
const channel = computed(() =>
  localEntry.value ? localEntry.value.channel : (remoteExchange.value?.channel ?? ""),
);
const isAutoReply = computed(() => channel.value === "away" || channel.value === "mute");
const isMarkdown = computed(() =>
  localEntry.value ? localEntry.value.isMarkdown : !!remoteExchange.value?.markdown,
);
const messageText = computed(() =>
  localEntry.value ? localEntry.value.message.text : (remoteExchange.value?.message ?? ""),
);
const baseDirectory = computed(() => localEntry.value?.project || undefined);

const tagKind = computed<"ask" | "note" | "away">(() => {
  if (isAutoReply.value || isAwayReport.value) return "away";
  if (isNote.value) return "note";
  return "ask";
});

const tagLabel = computed(() => {
  if (channel.value === "away") return t("popup.sessionHistory.tagAway");
  if (channel.value === "mute") return t("popup.sessionHistory.tagMute");
  if (isAwayReport.value) return t("popup.note.awayCardTag");
  if (isNote.value) return t("history.note");
  return t("popup.question.cardTag");
});

const channelLabel = computed(() => {
  switch (channel.value) {
    case "popup": return t("history.channel.popup");
    case "ios": return t("history.channel.ios");
    case "feishu": return t("history.channel.feishu");
    case "dingding": return t("history.channel.dingding");
    case "telegram": return t("history.channel.telegram");
    case "slack": return t("history.channel.slack");
    case "away":
    case "mute":
      return "";
    default:
      return channel.value;
  }
});

const formattedTime = computed(() => {
  const ms = props.turn.at;
  if (!Number.isFinite(ms) || ms <= 0) return "";
  const d = new Date(ms);
  const now = new Date();
  const sameDay =
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate();
  const pad = (n: number) => String(n).padStart(2, "0");
  const hm = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  if (sameDay) return hm;
  if (d.getFullYear() === now.getFullYear()) return `${d.getMonth() + 1}/${d.getDate()} ${hm}`;
  return `${d.getFullYear()}/${d.getMonth() + 1}/${d.getDate()} ${hm}`;
});

// ===== Local & Remote Attachments + Images =====
const localAttachments = computed(() => localEntry.value?.message.files ?? []);
const localNoteReply = computed(() => (localEntry.value ? noteReplyOf(localEntry.value) : null));
const localNoteAttachments = computed(() => localNoteReply.value?.attachments ?? []);
const localDraft = computed(() => (localEntry.value ? draftOf(localEntry.value) : null));
const localElsewhere = computed(() => (localEntry.value ? replyIsElsewhere(localEntry.value) : false));

const localImagePaths = computed(() => {
  const entry = localEntry.value;
  if (!entry) return [];
  return [
    ...entry.message.files.filter((f) => f.isImage).map((f) => f.path),
    ...entry.answers.flatMap((a) => a.images),
    ...(localDraft.value?.answers ?? []).flatMap((a) => a.images),
    ...(localNoteReply.value?.attachments ?? []).filter((f) => f.isImage).map((f) => f.path),
  ];
});
const localImages = useLocalImageUrls(localImagePaths, {
  owner: computed(() => localEntry.value ?? props.turn.id),
  lazy: true,
});
const thumbs = localImages.urls;

const remotePictures = computed(() => remoteExchange.value?.pictures ?? []);
const remoteNonImageAttachmentCount = computed(() => {
  const ex = remoteExchange.value;
  if (!ex) return 0;
  return Math.max(0, (ex.attachments ?? 0) - (ex.pictures?.length ?? 0));
});

// ===== Annotations count & per-attachment badges =====
const localMessageAnnotations = computed(() => localEntry.value?.annotations ?? []);
const localAttachmentAnnotations = computed<AttachmentAnnotationGroup[]>(() =>
  localEntry.value?.attachmentAnnotations?.length
    ? localEntry.value.attachmentAnnotations
    : (localDraft.value?.attachmentAnnotations ?? []),
);

const totalAnnotationCount = computed(() => {
  if (localEntry.value) {
    let total = localMessageAnnotations.value.length;
    for (const group of localAttachmentAnnotations.value) {
      if (group.kind === "text") total += group.entries.length;
      else if (group.kind === "image") total += group.marks.length;
      else total += group.entries.length;
    }
    return total;
  }
  const ex = remoteExchange.value;
  if (!ex) return 0;
  let total = (ex.notes ?? 0) + (ex.noteReply?.notes ?? 0);
  for (const ann of ex.attachmentAnnotations ?? []) {
    if (ann.kind === "image") total += ann.marks?.length ?? 0;
    else if (ann.kind === "html") total += ann.htmlEntries?.length ?? 0;
    else total += ann.entries?.length ?? 0;
  }
  return total;
});

function attachmentAnnotCount(index: number, path: string): number {
  let count = 0;
  for (const group of localAttachmentAnnotations.value) {
    if (group.target.kind !== "attachment") continue;
    const match =
      (group.target.index !== undefined && group.target.index === index) ||
      (group.target.path !== undefined && group.target.path === path);
    if (!match) continue;
    if (group.kind === "text") count += group.entries.length;
    else if (group.kind === "image") count += group.marks.length;
    else count += group.entries.length;
  }
  return count;
}

function replyImageAnnotCount(questionIndex: number, imageIndex: number): number {
  let count = 0;
  for (const group of localAttachmentAnnotations.value) {
    if (
      group.target.kind === "replyImage" &&
      group.target.questionIndex === questionIndex &&
      group.target.imageIndex === imageIndex
    ) {
      if (group.kind === "image") count += group.marks.length;
    }
  }
  return count;
}

function remotePictureAnnotCount(assetId: string): number {
  let count = 0;
  for (const ann of remoteExchange.value?.attachmentAnnotations ?? []) {
    if (ann.pictureId !== assetId) continue;
    if (ann.kind === "image") count += ann.marks?.length ?? 0;
    else if (ann.kind === "html") count += ann.htmlEntries?.length ?? 0;
    else count += ann.entries?.length ?? 0;
  }
  return count;
}

// ===== Per-turn AttachmentPanelContext adapter for MarkdownContent =====
// Lets MarkdownContent inside this historical turn open local file links, remote inline links,
// wide blocks (Mermaid/table/code/HTML), and todo ref chips directly in the shared right preview.
const turnRemoteInlineAssets = computed<ReadonlyMap<string, InlineAssetRef>>(() => {
  const map = new Map<string, InlineAssetRef>();
  for (const item of remoteExchange.value?.inlineAssets ?? []) {
    for (const key of item.refKeys) map.set(key, item);
  }
  return map;
});
const turnRemoteTodoRefs = computed<ReadonlyMap<string, TodoRefState>>(() => {
  const map = new Map<string, TodoRefState>();
  for (const item of remoteExchange.value?.refs ?? []) {
    if (item.kind === "todo") map.set(item.id, item.state);
  }
  return map;
});
const isThisTurnPreviewed = computed(() => {
  const src = props.history.previewSource.value;
  if (!src) return false;
  if (localEntry.value) return src.kind === "local" && src.entry.id === localEntry.value.id;
  if (remoteExchange.value) {
    return (src.kind === "remoteAsset" || src.kind === "remoteBlock") && src.exchange.id === remoteExchange.value.id;
  }
  return false;
});

const basePanel = props.history.previewPanelContext;
const turnPanel: AttachmentPanelContext = {
  ...basePanel,
  ownerId: computed(() =>
    localEntry.value ? popupHistoryOwnerId(props.requestId, localEntry.value.id) : props.requestId,
  ),
  ownerProject: computed(() => localEntry.value?.project ?? ""),
  remote: computed(() => !isLocal.value),
  remoteInlineAssets: turnRemoteInlineAssets,
  remoteTodoRefs: turnRemoteTodoRefs,
  activeBlockId: computed(() => (isThisTurnPreviewed.value ? basePanel.activeBlockId.value : null)),
  activeTodoId: computed(() => (isThisTurnPreviewed.value ? basePanel.activeTodoId.value : null)),
  activeLinkPaths: computed(() => (isThisTurnPreviewed.value ? basePanel.activeLinkPaths.value : new Set<string>())),
  activateLink: (path, event) => {
    if (localEntry.value) props.history.openLocalLinkedFile(localEntry.value, path, event);
    else if (remoteExchange.value) void props.history.openRemoteLinkedFile(remoteExchange.value, path);
  },
  activateBlock: (block, opener) => {
    if (localEntry.value) props.history.openLocalInlineBlock(localEntry.value, block, opener);
    else if (remoteExchange.value) props.history.openRemoteInlineBlock(remoteExchange.value, block, opener);
  },
  activateTodo: (id, opener) => {
    props.history.openTodoRef(props.turn, id, opener);
  },
};
provideAttachmentPanel(turnPanel);

// ===== Long-message height detection (~5-6 lines fold) =====
const msgMeasureEl = ref<HTMLElement | null>(null);
const turnRootEl = ref<HTMLElement | null>(null);
const isLong = ref(props.history.isKnownLongTurn(props.turn.id));
const measured = ref(isLong.value);
let resizeObserver: ResizeObserver | null = null;

function measureMessageHeight() {
  const el = msgMeasureEl.value;
  if (!el || !messageText.value.trim()) {
    measured.value = true;
    isLong.value = false;
    props.history.registerLongTurn(props.turn.id, false);
    return;
  }
  const height = el.scrollHeight;
  const long = height > FOLD_THRESHOLD_PX;
  measured.value = true;
  isLong.value = long;
  props.history.registerLongTurn(props.turn.id, long);
}

// ===== In-place purple <mark class="an-mark"> replay on historical message =====
function applyMessageAnnotations() {
  const root = msgMeasureEl.value;
  const notes = localMessageAnnotations.value;
  if (!root || notes.length === 0) return;
  const placed = notes.map((note, idx) => ({
    id: idx + 1,
    start: 0,
    end: 0,
    quote: annotationsEngine.foldText(note.quote),
  }));
  const relocated = annotationsEngine.relocate(root, placed);
  const marks: annotationsEngine.MarkSpec[] = [];
  for (const r of relocated) {
    if (r.located) marks.push({ id: r.id, start: r.start, end: r.end, n: r.id });
  }
  annotationsEngine.highlight(root, marks);
}

function onMarkdownUpdated() {
  applyMessageAnnotations();
  measureMessageHeight();
}

function onMsgAreaClick(event: MouseEvent) {
  const target = event.target as Element | null;
  const markEl = target?.closest<HTMLElement>(`mark[${annotationsEngine.ID_ATTR}]`);
  if (markEl) {
    const id = Number(markEl.getAttribute(annotationsEngine.ID_ATTR));
    if (Number.isInteger(id) && id >= 1) {
      event.preventDefault();
      event.stopPropagation();
      emit("click-mark", {
        turnId: props.turn.id,
        noteIndex: id - 1,
        rect: markEl.getBoundingClientRect(),
      });
      return;
    }
  }
  // Clicking the clipped message area (not a link/button/mark) expands it in place.
  if (isClipped.value && !target?.closest("a, button, mark")) {
    emit("toggle-expand", props.turn.id);
  }
}

const isClipped = computed(() => isLong.value && !props.expanded);

onMounted(() => {
  applyMessageAnnotations();
  measureMessageHeight();
  if (msgMeasureEl.value && typeof ResizeObserver !== "undefined") {
    resizeObserver = new ResizeObserver(() => measureMessageHeight());
    resizeObserver.observe(msgMeasureEl.value);
  }
});

onBeforeUnmount(() => {
  resizeObserver?.disconnect();
  resizeObserver = null;
});

watch(
  () => [props.turn.id, messageText.value, localMessageAnnotations.value.length],
  () => {
    void nextTick(() => {
      applyMessageAnnotations();
      measureMessageHeight();
    });
  },
);

// Expose DOM helper so SessionHistoryThread can jump + flash a specific purple <mark>.
function locateMessageAnnotation(noteIndex: number): DOMRect | null {
  const root = msgMeasureEl.value;
  if (!root) return null;
  applyMessageAnnotations();
  const id = noteIndex + 1;
  const ok = annotationsEngine.scrollToNote(root, id, true);
  if (!ok) return null;
  annotationsEngine.flash(root, id);
  const first = annotationsEngine.marksOf(root, id)[0];
  return first ? first.getBoundingClientRect() : null;
}

function openAnnotationTarget(target: AttachmentAnnotationTarget) {
  if (!localEntry.value) return;
  props.history.openLocalAnnotationTarget(localEntry.value, target, turnRootEl.value);
}

defineExpose({ locateMessageAnnotation, openAnnotationTarget, turnRootEl });

// ===== Per-question unselected options disclosure (always folded by default) =====
const expandedOptionQs = ref<Set<number>>(new Set());
function toggleQuestionOptions(qi: number) {
  const next = new Set(expandedOptionQs.value);
  if (next.has(qi)) next.delete(qi);
  else next.add(qi);
  expandedOptionQs.value = next;
}

function localSelectedPredefinedCount(q: HistoryEntry["questions"][number], qi: number): number {
  const selected = localAnswerOf(qi)?.selectedOptions ?? [];
  if (selected.length === 0) return 0;
  return q.predefinedOptions.filter((opt) => selected.includes(opt.text)).length;
}

function isLocalAnswerEmpty(a: HistoryAnswer | null): boolean {
  if (!a) return true;
  return (
    a.selectedOptions.length === 0 &&
    (a.userInput ?? "").trim() === "" &&
    a.images.length === 0 &&
    a.files.length === 0
  );
}

function localAnswerOf(i: number): HistoryAnswer | null {
  if (!localEntry.value) return null;
  return localEntry.value.answers[i] ?? null;
}

const localQuestions = computed(() => {
  if (!localEntry.value || isNote.value) return [];
  return localEntry.value.questions;
});

const remoteQuestions = computed(() => {
  if (!remoteExchange.value || isNote.value) return [];
  return remoteExchange.value.qs;
});

function isAttachmentActive(index: number): boolean {
  return (
    isThisTurnPreviewed.value &&
    basePanel.previewIndex.value === index &&
    !basePanel.isReplyPreview.value &&
    !basePanel.isInlineBlockPreview.value &&
    !basePanel.activeTodoId.value
  );
}

function isReplyImageActive(q: number, i: number): boolean {
  return (
    isThisTurnPreviewed.value &&
    basePanel.isReplyPreview.value &&
    basePanel.replyPreviewQuestion.value === q &&
    basePanel.selectedReplyImage.value === i
  );
}

function isRemoteAssetActive(assetId: string): boolean {
  const src = props.history.previewSource.value;
  return (
    !!src &&
    src.kind === "remoteAsset" &&
    src.exchange.id === props.turn.id &&
    src.asset.assetId === assetId &&
    props.history.previewOpen.value
  );
}

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function fileNameOf(path: string): string {
  return path.split(/[\\/]/).pop() || path;
}

function openExternalFile(path: string) {
  openPath(path).catch(() => {});
}

// ===== Copy whole turn as plain text =====
const copied = ref(false);
let copyTimer: number | undefined;
onBeforeUnmount(() => {
  if (copyTimer) window.clearTimeout(copyTimer);
});

function buildPlainText(): string {
  const lines: string[] = [];
  if (messageText.value.trim()) lines.push(messageText.value.trimEnd());
  if (localEntry.value) {
    if (isNote.value) {
      if (localNoteReply.value?.text.trim()) lines.push("", localNoteReply.value.text.trimEnd());
      else lines.push("", t("history.noteReceived"));
    } else {
      localEntry.value.questions.forEach((q, i) => {
        if (q.message.trim()) lines.push("", q.message.trimEnd());
        const a = localAnswerOf(i);
        if (a?.selectedOptions.length) {
          for (const opt of a.selectedOptions) lines.push(`- ${opt}`);
        }
        if (a?.userInput?.trim()) lines.push(a.userInput.trimEnd());
      });
    }
    if (localMessageAnnotations.value.length || localAttachmentAnnotations.value.length) {
      lines.push("", t("history.copyAnnotations"));
      for (const note of localMessageAnnotations.value) {
        lines.push(`> ${note.quote}`, note.note.trimEnd());
      }
      if (localAttachmentAnnotations.value.length) {
        lines.push(formatAttachmentGroupsPlainText(localAttachmentAnnotations.value));
      }
    }
  } else if (remoteExchange.value) {
    if (isNote.value) {
      if (remoteExchange.value.noteReply?.text.trim()) {
        lines.push("", remoteExchange.value.noteReply.text.trimEnd());
      } else {
        lines.push("", t("history.noteReceived"));
      }
    } else {
      for (const q of remoteExchange.value.qs) {
        if (q.text.trim()) lines.push("", q.text.trimEnd());
        for (const opt of q.selected ?? []) lines.push(`- ${opt}`);
        if (q.input?.trim()) lines.push(q.input.trimEnd());
      }
    }
  }
  return lines.join("\n").trim();
}

async function copyTurn() {
  try {
    await navigator.clipboard.writeText(buildPlainText());
  } catch {
    /* Clipboard may be unavailable in restricted contexts. */
  }
  copied.value = true;
  if (copyTimer) window.clearTimeout(copyTimer);
  copyTimer = window.setTimeout(() => { copied.value = false; }, 1500);
}

function onOpenAnnotationsClick(event: MouseEvent) {
  const el = event.currentTarget as HTMLElement | null;
  if (!el) return;
  emit("open-annotations", { turnId: props.turn.id, rect: el.getBoundingClientRect() });
}
</script>

<template>
  <section
    ref="turnRootEl"
    class="sh-turn"
    :class="{ 'is-away': isAutoReply || isAwayReport }"
    :data-sh-turn="turn.id"
  >
    <!-- Native .ng-head turn header -->
    <header class="ng-head sh-head" data-find-skip>
      <span
        class="note-tag"
        :class="{
          'question-card-tag': tagKind === 'ask',
          'sh-away-tag': tagKind === 'away',
        }"
      >
        <svg v-if="tagKind === 'ask'" viewBox="0 0 24 24" aria-hidden="true">
          <circle cx="12" cy="12" r="9" />
          <path d="M9.2 9.3a2.8 2.8 0 0 1 5.4 1c0 1.9-2.8 2.5-2.8 2.5M12 17.2h.01" />
        </svg>
        <svg v-else-if="tagKind === 'away'" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" />
        </svg>
        <svg v-else viewBox="0 0 24 24" aria-hidden="true">
          <rect x="3" y="5" width="18" height="14" rx="3" />
          <path d="m4 8 8 5.5L20 8" />
        </svg>
        {{ tagLabel }}
      </span>
      <time v-if="formattedTime" class="ng-time">{{ formattedTime }}</time>
      <span v-if="channelLabel" class="sh-channel">· {{ channelLabel }}</span>
      <span class="sh-tools">
        <button
          v-if="totalAnnotationCount > 0"
          type="button"
          class="sh-an-chip"
          :title="t('popup.sessionHistory.annotationsTitle', { n: totalAnnotationCount })"
          @click.stop="onOpenAnnotationsClick"
        >
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" />
          </svg>
          <span>{{ t("popup.sessionHistory.annotationsCount", { n: totalAnnotationCount }) }}</span>
        </button>
        <button type="button" class="sh-tool-btn" @click.stop="copyTurn">
          {{ copied ? t("history.copied") : t("history.copy") }}
        </button>
        <button
          v-if="isLong"
          type="button"
          class="sh-tool-btn"
          :aria-expanded="expanded"
          @click.stop="emit('toggle-expand', turn.id)"
        >
          {{ expanded ? t("popup.sessionHistory.collapseMessage") : t("popup.sessionHistory.expandMessage") }}
        </button>
      </span>
    </header>

    <!-- Message body (native Markdown / plain text with generous ~5-6 line fold for long messages) -->
    <div v-if="messageText.trim() || localAttachments.length || remotePictures.length || remoteNonImageAttachmentCount > 0" class="sh-msg-area">
      <div
        v-if="messageText.trim()"
        class="sh-msg-wrap"
        :class="{ 'is-clipped': isClipped, 'is-premeasure': !measured && !expanded }"
        @click="onMsgAreaClick"
        @markdown-content-updated="onMarkdownUpdated"
      >
        <div ref="msgMeasureEl" class="sh-msg-inner">
          <MarkdownContent
            v-if="isMarkdown"
            :source="messageText"
            :base-directory="baseDirectory"
            :remote="!isLocal"
          />
          <pre v-else class="plain-body">{{ messageText }}</pre>
        </div>
      </div>

      <div v-if="isClipped" class="sh-fold-bar" data-find-skip>
        <button
          type="button"
          class="sh-expand-link"
          @click.stop="emit('toggle-expand', turn.id)"
        >
          <span>{{ t("popup.sessionHistory.expandFullMessage") }}</span>
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m6 9 6 6 6-6" /></svg>
        </button>
      </div>

      <!-- Local message attachments (exact live popup .attachments / .attachment look) -->
      <div v-if="localAttachments.length" class="attachments sh-attachments" data-find-skip>
        <div class="att-list">
          <button
            v-for="(file, idx) in localAttachments"
            :key="`${file.path}-${idx}`"
            :ref="file.isImage ? (el) => localImages.observe(el, file.path) : undefined"
            type="button"
            class="attachment"
            :class="[
              file.isImage ? 'sh-att-thumb' : 'sh-att-chip',
              { selected: isAttachmentActive(idx), active: isAttachmentActive(idx) },
            ]"
            :title="file.path"
            @click="localEntry && history.openLocalAttachment(localEntry, idx, $event)"
          >
            <span class="att-icon" :class="{ 'is-image': file.isImage && thumbs[file.path] }">
              <img
                v-if="file.isImage && thumbs[file.path]"
                :src="thumbs[file.path]"
                :alt="file.name"
                loading="lazy"
                decoding="async"
                draggable="false"
                @error="localImages.fail(file.path, $event)"
              />
              <svg v-else viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M14 3v4a1 1 0 0 0 1 1h4" />
                <path d="M17 21H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7l5 5v11a2 2 0 0 1-2 2z" />
              </svg>
            </span>
            <span class="att-meta">
              <span class="att-name">{{ file.name }}</span>
              <span v-if="file.size" class="att-size">{{ formatBytes(file.size) }}</span>
            </span>
            <span v-if="attachmentAnnotCount(idx, file.path) > 0" class="att-an-badge">{{ attachmentAnnotCount(idx, file.path) }}</span>
          </button>
        </div>
      </div>

      <!-- Remote message pictures + non-image file count -->
      <div v-if="remotePictures.length || remoteNonImageAttachmentCount > 0" class="attachments sh-attachments" data-find-skip>
        <div class="att-list">
          <button
            v-for="pic in remotePictures"
            :key="pic.assetId"
            type="button"
            class="attachment sh-att-thumb"
            :class="{ selected: isRemoteAssetActive(pic.assetId), active: isRemoteAssetActive(pic.assetId) }"
            :title="pic.name"
            @click="remoteExchange && history.openRemoteAsset(remoteExchange, pic)"
          >
            <span class="att-icon" :class="{ 'is-image': !!pic.thumb }">
              <img
                v-if="pic.thumb"
                :src="`data:image/jpeg;base64,${pic.thumb}`"
                :alt="pic.name"
                loading="lazy"
                decoding="async"
                draggable="false"
              />
              <svg v-else viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <rect x="3" y="5" width="18" height="14" rx="2" />
                <circle cx="9" cy="10" r="1.5" />
                <path d="m21 15-5-5L5 21" />
              </svg>
            </span>
            <span class="att-meta">
              <span class="att-name">{{ pic.name }}</span>
              <span v-if="pic.size" class="att-size">{{ formatBytes(pic.size) }}</span>
            </span>
            <span v-if="remotePictureAnnotCount(pic.assetId) > 0" class="att-an-badge">{{ remotePictureAnnotCount(pic.assetId) }}</span>
          </button>
          <span v-if="remoteNonImageAttachmentCount > 0" class="sh-meta-pill">
            {{ t("popup.sessionHistory.remoteFilesCount", { n: remoteNonImageAttachmentCount }) }}
          </span>
        </div>
      </div>
    </div>

    <!-- Note outcome (always visible, read-only) -->
    <div v-if="isNote" class="sh-qa-stack">
      <template v-if="localEntry">
        <template v-if="localNoteReply">
          <pre v-if="localNoteReply.text.trim()" class="sh-reply-text is-note">{{ localNoteReply.text }}</pre>
          <div v-if="localNoteAttachments.length" class="attachments sh-attachments" data-find-skip>
            <div class="att-list">
              <button
                v-for="(file, idx) in localNoteAttachments"
                :key="`${file.path}-${idx}`"
                type="button"
                class="attachment sh-att-chip"
                :class="{ selected: isAttachmentActive(localAttachments.length + idx), active: isAttachmentActive(localAttachments.length + idx) }"
                :title="file.path"
                @click="history.openLocalAttachment(localEntry, localAttachments.length + idx, $event)"
              >
                <span class="att-icon">
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M14 3v4a1 1 0 0 0 1 1h4" />
                    <path d="M17 21H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7l5 5v11a2 2 0 0 1-2 2z" />
                  </svg>
                </span>
                <span class="att-meta">
                  <span class="att-name">{{ file.name }}</span>
                  <span v-if="file.size" class="att-size">{{ formatBytes(file.size) }}</span>
                </span>
              </button>
            </div>
          </div>
        </template>
        <p v-else class="sh-note-received">
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M20 6 9 17l-5-5" /></svg>
          {{ t("history.noteReceived") }}
        </p>
      </template>
      <template v-else-if="remoteExchange">
        <template v-if="remoteExchange.noteReply">
          <pre v-if="remoteExchange.noteReply.text.trim()" class="sh-reply-text is-note">{{ remoteExchange.noteReply.text }}</pre>
          <span v-if="(remoteExchange.noteReply.attachments ?? 0) > 0" class="sh-meta-pill">
            {{ t("popup.sessionHistory.remoteFilesCount", { n: remoteExchange.noteReply.attachments }) }}
          </span>
        </template>
        <p v-else class="sh-note-received">
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M20 6 9 17l-5-5" /></svg>
          {{ t("history.noteReceived") }}
        </p>
      </template>
    </div>

    <!-- Local questions + read-only answers (exact live popup classes + folded unselected options) -->
    <div v-else-if="localEntry && localQuestions.length" class="sh-qa-stack">
      <div v-for="(q, qi) in localQuestions" :key="qi" class="sh-q-block">
        <div v-if="q.message.trim()" class="sh-q-head" :class="{ 'has-index': localQuestions.length > 1 }">
          <span v-if="localQuestions.length > 1" class="workspace-index">{{ qi + 1 }}</span>
          <div class="sh-q-prompt">
            <MarkdownContent v-if="isMarkdown" :source="q.message" :base-directory="baseDirectory" />
            <pre v-else class="plain-body">{{ q.message }}</pre>
          </div>
        </div>

        <div class="sh-ans-stack">
          <!-- Native live popup .options / .option rows (all unselected options folded by default, including 0-selected replies) -->
          <button
            v-if="q.predefinedOptions.length && localSelectedPredefinedCount(q, qi) === 0 && !expandedOptionQs.has(qi)"
            type="button"
            class="sh-opt-fold-link"
            @click.stop="toggleQuestionOptions(qi)"
          >
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m9 6 6 6-6 6" /></svg>
            <span>{{ t("popup.sessionHistory.showAllUnselectedOptions", { n: q.predefinedOptions.length }) }}</span>
          </button>
          <div v-else-if="q.predefinedOptions.length" class="options sh-options-group">
            <template v-for="(opt, oi) in q.predefinedOptions" :key="oi">
              <div
                v-if="
                  expandedOptionQs.has(qi) ||
                  (localAnswerOf(qi)?.selectedOptions ?? []).includes(opt.text)
                "
                class="option sh-opt-row"
                :class="{ selected: (localAnswerOf(qi)?.selectedOptions ?? []).includes(opt.text) }"
              >
                <span class="check" aria-hidden="true">
                  {{ (localAnswerOf(qi)?.selectedOptions ?? []).includes(opt.text) ? "✓" : "" }}
                </span>
                <span class="label">
                  <span v-if="opt.recommended" class="rec-badge" data-find-skip>
                    <span class="rec-badge-pill">
                      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <path d="M14 9V5a3 3 0 0 0-3-3l-4 9v11h11.28a2 2 0 0 0 2-1.7l1.38-9a2 2 0 0 0-2-2.3z" />
                        <path d="M7 22H4a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2h3" />
                      </svg>
                      {{ t("popup.recommended") }}
                    </span>
                  </span>
                  <span class="option-copy">{{ opt.text }}</span>
                </span>
              </div>
            </template>
            <button
              v-if="q.predefinedOptions.length > localSelectedPredefinedCount(q, qi)"
              type="button"
              class="sh-opt-more"
              @click.stop="toggleQuestionOptions(qi)"
            >
              {{
                expandedOptionQs.has(qi)
                  ? t("popup.sessionHistory.hideUnselectedOptions")
                  : t("popup.sessionHistory.showUnselectedOptions", {
                      n: q.predefinedOptions.length - localSelectedPredefinedCount(q, qi),
                    })
              }}
            </button>
          </div>

          <!-- Read-only written reply (exact live popup composer surface, no extra caption) -->
          <p v-if="isLocalAnswerEmpty(localAnswerOf(qi))" class="sh-unanswered">
            {{ localElsewhere ? t("history.remote.unansweredElsewhere") : t("history.unanswered") }}
          </p>
          <template v-else>
            <pre
              v-if="(localAnswerOf(qi)?.userInput ?? '').trim()"
              class="sh-reply-text"
              :class="{ 'is-away': isAutoReply }"
            >{{ localAnswerOf(qi)?.userInput }}</pre>

            <div v-if="(localAnswerOf(qi)?.images ?? []).length" class="thumbs sh-reply-thumbs" data-find-skip>
              <div
                v-for="(img, ii) in localAnswerOf(qi)?.images ?? []"
                :key="`${img}-${ii}`"
                :ref="(el) => localImages.observe(el, img)"
                class="thumb previewable sh-att-thumb"
                :class="{ selected: isReplyImageActive(qi, ii), active: isReplyImageActive(qi, ii) }"
                :title="fileNameOf(img)"
              >
                <button
                  type="button"
                  class="thumb-preview"
                  :aria-label="`${t('popup.preview.title')}: ${fileNameOf(img)}`"
                  :aria-pressed="isReplyImageActive(qi, ii)"
                  @click="history.openLocalReplyImage(localEntry, qi, ii, $event)"
                >
                  <img v-if="thumbs[img]" :src="thumbs[img]" :alt="fileNameOf(img)" loading="lazy" decoding="async" draggable="false" @error="localImages.fail(img, $event)" />
                  <span v-else class="sh-att-thumb-fallback">{{ t("history.imageUnavailable") }}</span>
                </button>
                <span v-if="replyImageAnnotCount(qi, ii) > 0" class="thumb-an-badge att-an-badge">{{ replyImageAnnotCount(qi, ii) }}</span>
              </div>
            </div>

            <div v-if="(localAnswerOf(qi)?.files ?? []).length" class="reply-files sh-reply-files" data-find-skip>
              <button
                v-for="(file, fi) in localAnswerOf(qi)?.files ?? []"
                :key="`${file}-${fi}`"
                type="button"
                class="reply-file sh-att-chip"
                :title="file"
                @click="openExternalFile(file)"
              >
                <span class="rf-icon" aria-hidden="true">📄</span>
                <span class="rf-name">{{ fileNameOf(file) }}</span>
              </button>
            </div>
          </template>
        </div>
      </div>
    </div>

    <!-- Remote questions + read-only answers -->
    <div v-else-if="remoteExchange && remoteQuestions.length" class="sh-qa-stack">
      <div v-for="(q, qi) in remoteQuestions" :key="qi" class="sh-q-block">
        <div v-if="q.text.trim()" class="sh-q-head" :class="{ 'has-index': remoteQuestions.length > 1 }">
          <span v-if="remoteQuestions.length > 1" class="workspace-index">{{ qi + 1 }}</span>
          <div class="sh-q-prompt">
            <MarkdownContent v-if="isMarkdown" :source="q.text" remote />
            <pre v-else class="plain-body">{{ q.text }}</pre>
          </div>
        </div>

        <div class="sh-ans-stack">
          <div v-if="(q.selected ?? []).length" class="options sh-options-group">
            <div v-for="(opt, oi) in q.selected ?? []" :key="oi" class="option sh-opt-row selected">
              <span class="check" aria-hidden="true">✓</span>
              <span class="label"><span class="option-copy">{{ opt }}</span></span>
            </div>
          </div>

          <pre
            v-if="(q.input ?? '').trim()"
            class="sh-reply-text"
            :class="{ 'is-away': isAutoReply }"
          >{{ q.input }}</pre>

          <div v-if="(q.pictures ?? []).length || (q.files ?? 0) > 0" class="thumbs sh-reply-thumbs" data-find-skip>
            <div
              v-for="pic in q.pictures ?? []"
              :key="pic.assetId"
              class="thumb previewable sh-att-thumb"
              :class="{ selected: isRemoteAssetActive(pic.assetId), active: isRemoteAssetActive(pic.assetId) }"
              :title="pic.name"
            >
              <button
                type="button"
                class="thumb-preview"
                :aria-label="`${t('popup.preview.title')}: ${pic.name}`"
                :aria-pressed="isRemoteAssetActive(pic.assetId)"
                @click="history.openRemoteAsset(remoteExchange, pic)"
              >
                <img
                  v-if="pic.thumb"
                  :src="`data:image/jpeg;base64,${pic.thumb}`"
                  :alt="pic.name"
                  loading="lazy"
                  decoding="async"
                  draggable="false"
                />
                <span v-else class="sh-att-thumb-fallback">{{ pic.name }}</span>
              </button>
              <span v-if="remotePictureAnnotCount(pic.assetId) > 0" class="thumb-an-badge att-an-badge">{{ remotePictureAnnotCount(pic.assetId) }}</span>
            </div>
            <span v-if="(q.files ?? 0) > 0" class="sh-meta-pill">
              {{ t("popup.sessionHistory.remoteFilesCount", { n: q.files }) }}
            </span>
          </div>

          <p
            v-if="!(q.selected ?? []).length && !(q.input ?? '').trim() && !(q.pictures ?? []).length && !(q.files ?? 0)"
            class="sh-unanswered"
          >
            {{ t("history.unanswered") }}
          </p>
        </div>
      </div>
    </div>
  </section>
</template>
