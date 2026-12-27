<script setup lang="ts">
// One completed historical turn inside the Popup's inline session thread:
// renders like a native read-only AskHuman popup turn (no card border, no chat bubble), with
// in-place purple message annotation highlights (<mark class="an-mark">), generous ~5-6 line
// folding for long Agent messages, always-visible read-only replies, and direct handoff to the
// window's shared right-side AttachmentPreviewPanel.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { attachmentRows, visualAttachmentIndices } from "./useAttachments";
import { remoteThumbDataUrl } from "../../lib/inlineImageLayout";
import MarkdownContent from "../../components/MarkdownContent.vue";
import BrandBadge from "../setup/BrandBadge.vue";
import { resolveAgentBadgeId } from "../setup/brandBadges";
import * as annotationsEngine from "../../lib/annotations";
import { formatAttachmentGroupsPlainText } from "../../lib/attachmentAnnotations";
import {
  draftOf,
  noteReplyOf,
  replyIsElsewhere,
} from "../../lib/history";
import { fileNameOfPath } from "../../lib/historyAttachmentOwner";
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
import { desktopPlatform } from "../../lib/platform";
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
  agentKind?: string | null;
  agentLabel?: string;
  sourceName?: string;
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

const effectiveAgentKind = computed(() =>
  localEntry.value?.agentKind ?? props.agentKind ?? null,
);
const agentBadgeId = computed(() => resolveAgentBadgeId(effectiveAgentKind.value));
const agentDisplayName = computed(() => {
  const kind = effectiveAgentKind.value;
  if (kind) {
    const localized = t(`agents.kind.${kind}`);
    if (localized !== `agents.kind.${kind}`) return localized;
  }
  const source = localEntry.value?.source?.trim();
  if (source) return source;
  if (props.agentLabel?.trim()) return props.agentLabel.trim();
  if (props.sourceName?.trim()) return props.sourceName.trim();
  return kind || "Agent";
});

const kindPillLabel = computed(() => {
  if (channel.value === "away") return t("popup.sessionHistory.tagAway");
  if (channel.value === "mute") return t("popup.sessionHistory.tagMute");
  if (isAwayReport.value) return t("popup.note.awayCardTag");
  if (isNote.value) return t("history.note");
  return "";
});

const channelLabel = computed(() => {
  switch (channel.value) {
    case "popup": return t("history.channel.popup");
    case "ios": {
      const entry = localEntry.value ?? remoteExchange.value;
      return entry?.deviceName?.trim() || localEntry.value?.remote?.by?.trim()
        || (entry?.platform === "android" ? "Android" : entry?.platform === "ios" ? "iOS" : t("history.channel.ios"));
    }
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

function formatTimestamp(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms) || ms <= 0) return "";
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
}

const askTimeMs = computed<number | null>(() => {
  const raw = localEntry.value ? localEntry.value.askedAtMs : remoteExchange.value?.askedAt;
  return raw != null && Number.isFinite(raw) && raw > 0 ? raw : null;
});
const formattedAskTime = computed(() => formatTimestamp(askTimeMs.value));
const formattedReplyTime = computed(() => formatTimestamp(props.turn.at));

// ===== Local & Remote Attachments + Images =====
const localAttachments = computed(() => localEntry.value?.message.files ?? []);
const localNoteReply = computed(() => (localEntry.value ? noteReplyOf(localEntry.value) : null));
const localNoteAttachments = computed(() => localNoteReply.value?.attachments ?? []);
const messageRows = computed(() => attachmentRows(localAttachments.value));
const noteRows = computed(() => attachmentRows(localNoteAttachments.value));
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
  if (!src || !props.history.previewOpen.value) return false;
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
  showLinkMenu: (path) => {
    if (remoteExchange.value) void props.history.showRemoteLinkedFileMenu(remoteExchange.value, path);
    else if (localEntry.value) void props.history.showLocalLinkedFileMenu(localEntry.value, path);
    else basePanel.showLinkMenu(path);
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

function localVisibleOptions(q: HistoryEntry["questions"][number], qi: number) {
  const selected = localAnswerOf(qi)?.selectedOptions ?? [];
  // Omit unselected project todo rows from historical option disclosures; keep them only when selected.
  return q.predefinedOptions.filter((opt) => !opt.todoId || selected.includes(opt.text));
}

function localSelectedPredefinedCount(q: HistoryEntry["questions"][number], qi: number): number {
  const selected = localAnswerOf(qi)?.selectedOptions ?? [];
  if (selected.length === 0) return 0;
  return localVisibleOptions(q, qi).filter((opt) => selected.includes(opt.text)).length;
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

// Pure "Received" note acknowledgements carry no human reply/attachments/annotations and are
// rendered as Agent-only cards so consecutive notes stay quiet and tightly grouped.
const hasHumanCard = computed(() => {
  if (isNote.value) {
    if (localEntry.value) {
      const hasText = Boolean(localNoteReply.value?.text.trim());
      const hasAtt = localNoteAttachments.value.length > 0;
      return hasText || hasAtt || totalAnnotationCount.value > 0;
    }
    if (remoteExchange.value) {
      const r = remoteExchange.value.noteReply;
      const hasText = Boolean(r?.text.trim());
      const hasAtt = (r?.attachments ?? 0) > 0;
      return hasText || hasAtt || totalAnnotationCount.value > 0;
    }
    return false;
  }
  return localQuestions.value.length > 0 || remoteQuestions.value.length > 0 || totalAnnotationCount.value > 0;
});

const agentHeaderTime = computed(() =>
  formattedAskTime.value || (!hasHumanCard.value ? formattedReplyTime.value : ""),
);

const turnAttachmentOrder = computed(() => localEntry.value
  ? [
    ...visualAttachmentIndices(localAttachments.value),
    ...visualAttachmentIndices(localNoteAttachments.value).map((i) => i + localAttachments.value.length),
  ]
  : remotePictures.value.map((_, index) => index));

function onAttachmentArrow(event: KeyboardEvent, index: number) {
  if (event.isComposing || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
  const step = event.key === "ArrowRight" || event.key === "ArrowDown" ? 1
    : event.key === "ArrowLeft" || event.key === "ArrowUp" ? -1 : 0;
  if (!step) return;
  event.preventDefault();
  event.stopPropagation();
  const order = turnAttachmentOrder.value;
  const next = order[order.indexOf(index) + step];
  if (next === undefined) return;
  turnRootEl.value?.querySelector<HTMLElement>(`[data-sh-attachment="${next}"]`)?.focus();
  if (localEntry.value) props.history.openLocalAttachment(localEntry.value, next, undefined, false);
  else if (remoteExchange.value) props.history.openRemoteAsset(remoteExchange.value, remotePictures.value[next], false);
}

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
  return fileNameOfPath(path);
}

function openExternalFile(path: string, event?: MouseEvent) {
  props.history.openLocalExternalFile(path, event);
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
    :class="{ 'is-away': isAutoReply, 'is-agent-only': !hasHumanCard }"
    :data-sh-turn="turn.id"
  >
    <!-- Left-aligned soft Agent Card (header + message body + attachments) -->
    <div
      class="sh-agent-card"
      :class="{
        'is-note-card': isNote && !isAwayReport,
        'is-away-card': isAwayReport,
        'is-header-only': !messageText.trim() && !localAttachments.length && !remotePictures.length && remoteNonImageAttachmentCount === 0,
      }"
    >
      <header class="ng-head sh-head sh-agent-head" data-find-skip>
        <span class="sh-agent-identity">
          <BrandBadge :id="agentBadgeId" :label="agentDisplayName" size="row" />
          <span class="sh-speaker-name">{{ agentDisplayName }}</span>
          <span
            v-if="kindPillLabel"
            class="sh-turn-kind"
            :class="{ 'is-away': isAutoReply || isAwayReport }"
          >
            {{ kindPillLabel }}
          </span>
        </span>
        <time v-if="agentHeaderTime" class="ng-time">{{ agentHeaderTime }}</time>
        <span class="sh-tools">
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
        <div v-for="row in messageRows" :key="String(row.images)" :class="row.images ? 'att-image-cards' : 'att-list'">
          <div
            v-for="{ file, index: idx } in row.items"
            :key="`${file.path}-${idx}`"
            :ref="file.isImage ? (el) => localImages.observe(el, file.path) : undefined"
            role="button"
            tabindex="0"
            class="attachment"
            :data-sh-attachment="idx"
            @keydown="onAttachmentArrow($event, idx)"
            :class="[
              file.isImage ? 'sh-att-thumb att-image-card' : 'sh-att-chip',
              {
                selected: isAttachmentActive(idx),
                active: isAttachmentActive(idx),
                missing: history.isLocalPathMissing(file.path),
              },
            ]"
            draggable="true"
            :title="file.path"
            @pointerdown.left="history.onLocalAttachmentPointerDown(file.path)"
            @click="localEntry && history.openLocalAttachment(localEntry, idx, $event)"
            @keydown.enter.self.prevent.stop="openExternalFile(file.path)"
            @keydown.space.self.prevent.stop="localEntry && history.openLocalAttachment(localEntry, idx)"
            @dragstart="localEntry && history.onLocalAttachmentDragStart(localEntry.id, file, $event)"
            @contextmenu="localEntry && history.showLocalAttachmentMenu(localEntry, idx, $event)"
          >
            <span :class="file.isImage ? 'att-card-media' : 'att-icon'">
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
                <path v-if="file.isImage" d="M3 5h18v14H3zM3 18l8-8 10 9M8 9h1" />
                <path v-else d="M17 21H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7l5 5v11a2 2 0 0 1-2 2z" />
              </svg>
            </span>
            <span :class="file.isImage ? 'att-card-foot' : 'att-meta'">
              <span class="att-name">{{ file.name }}</span>
              <span v-if="history.isLocalPathMissing(file.path)" class="att-size">{{ t("popup.preview.missing") }}</span>
              <span v-else-if="file.size" class="att-size">{{ formatBytes(file.size) }}</span>
            </span>
            <span v-if="attachmentAnnotCount(idx, file.path) > 0" class="att-an-badge" :class="{ 'att-card-an-badge': file.isImage }">{{ attachmentAnnotCount(idx, file.path) }}</span>
          </div>
        </div>
      </div>

      <!-- Remote message pictures + non-image file count -->
      <div v-if="remotePictures.length || remoteNonImageAttachmentCount > 0" class="attachments sh-attachments" data-find-skip>
        <div v-if="remotePictures.length" class="att-image-cards">
          <div
            v-for="(pic, idx) in remotePictures"
            :key="pic.assetId"
            role="button"
            tabindex="0"
            class="attachment att-image-card sh-att-thumb"
            :data-sh-attachment="idx"
            @keydown="onAttachmentArrow($event, idx)"
            :class="{
              selected: isRemoteAssetActive(pic.assetId),
              active: isRemoteAssetActive(pic.assetId),
              missing: history.remoteAssetState(pic) === 'gone',
              'remote-pending': history.remoteAssetState(pic) === 'remote' || history.remoteAssetState(pic) === 'loading',
              'remote-loading': history.remoteAssetState(pic) === 'loading',
              'remote-too-large': history.remoteAssetState(pic) === 'tooLarge',
            }"
            :draggable="history.remoteAssetState(pic) === 'ready'"
            :title="pic.name"
            @pointerdown.left="history.onRemoteAssetPointerDown(pic)"
            @click="remoteExchange && history.openRemoteAsset(remoteExchange, pic)"
            @keydown.enter.self.prevent="remoteExchange && history.openRemoteAsset(remoteExchange, pic)"
            @keydown.space.self.prevent="remoteExchange && history.openRemoteAsset(remoteExchange, pic)"
            @dragstart="history.onRemoteAssetDragStart(pic, $event)"
            @contextmenu.prevent="history.showRemoteAssetMenu(pic)"
          >
            <span class="att-card-media">
              <img
                v-if="remoteThumbDataUrl(pic.thumb)"
                :src="remoteThumbDataUrl(pic.thumb)"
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
              <button
                v-if="history.remoteAssetState(pic) === 'remote' || history.remoteAssetState(pic) === 'loading'"
                type="button"
                class="att-card-dl att-icon-action"
                :title="history.remoteAssetState(pic) === 'loading' ? t('popup.preview.fetching') : t('popup.preview.fetchToLocal')"
                :aria-label="history.remoteAssetState(pic) === 'loading' ? t('popup.preview.fetching') : t('popup.preview.fetchToLocal')"
                @click.stop="history.fetchRemoteAsset(pic, remoteExchange?.id)"
              >
                <svg v-if="history.remoteAssetState(pic) === 'loading'" class="att-cloud-spin" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                  <path d="M10 3a7 7 0 1 1-4.95 2.05" />
                </svg>
                <svg v-else class="att-cloud-glyph" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                  <path d="M6.2 13.5H5.3A3.05 3.05 0 0 1 5.05 7.42 4.45 4.45 0 0 1 13.62 6.55 3.15 3.15 0 0 1 14.65 13.5H13.8" />
                  <path d="M10 10.1v6.7" />
                  <path d="M7.65 14.45 10 16.8l2.35-2.35" />
                </svg>
              </button>
            </span>
            <span class="att-card-foot">
              <span class="att-name">{{ pic.name }}</span>
              <span v-if="history.remoteAssetState(pic) === 'gone'" class="att-size">{{ t("popup.preview.missing") }}</span>
              <span v-else-if="history.remoteAssetState(pic) === 'tooLarge'" class="att-size">{{ pic.size ? `${formatBytes(pic.size)} · ` : "" }}{{ t("popup.preview.tooLargeShort") }}</span>
              <span v-else-if="pic.size" class="att-size">{{ formatBytes(pic.size) }}</span>
            </span>
            <span v-if="remotePictureAnnotCount(pic.assetId) > 0" class="att-an-badge att-card-an-badge">{{ remotePictureAnnotCount(pic.assetId) }}</span>
          </div>
        </div>
        <div v-if="remoteNonImageAttachmentCount > 0" class="att-list">
          <span class="sh-meta-pill">
            {{ t("popup.sessionHistory.remoteFilesCount", { n: remoteNonImageAttachmentCount }) }}
          </span>
        </div>
      </div>
    </div>
    </div>

    <!-- Right-aligned soft accent Human Card (unified blue style for asks & note replies; omitted for ack-only notes) -->
    <div v-if="hasHumanCard" class="sh-qa-stack sh-human-card">
      <header class="sh-human-head" data-find-skip>
        <span class="sh-human-identity">
          <span class="sh-human-avatar" aria-hidden="true">
            <svg viewBox="0 0 24 24">
              <circle cx="12" cy="8.2" r="3.8" />
              <path d="M4.6 20c.7-3.7 3.5-5.8 7.4-5.8s6.7 2.1 7.4 5.8c.1.5-.3 1-.8 1H5.4c-.5 0-.9-.5-.8-1z" />
            </svg>
          </span>
          <span class="sh-human-name">{{ t("popup.sessionHistory.humanSpeaker") }}</span>
        </span>
        <span v-if="formattedReplyTime || channelLabel" class="sh-human-meta">
          <time v-if="formattedReplyTime">{{ formattedReplyTime }}</time>
          <span v-if="channelLabel">· {{ channelLabel }}</span>
        </span>
        <span class="sh-human-tools">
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
        </span>
      </header>

      <!-- Note reply content -->
      <template v-if="isNote">
        <template v-if="localEntry && localNoteReply">
          <pre v-if="localNoteReply.text.trim()" class="sh-reply-text">{{ localNoteReply.text }}</pre>
          <div v-if="localNoteAttachments.length" class="attachments sh-attachments" data-find-skip>
            <div v-for="row in noteRows" :key="String(row.images)" :class="row.images ? 'att-image-cards' : 'att-list'">
              <div
                v-for="{ file, index: idx } in row.items"
                :key="`${file.path}-${idx}`"
                :ref="file.isImage ? (el) => localImages.observe(el, file.path) : undefined"
                role="button"
                tabindex="0"
                class="attachment"
                :data-sh-attachment="localAttachments.length + idx"
                @keydown="onAttachmentArrow($event, localAttachments.length + idx)"
                :class="[
                  file.isImage ? 'sh-att-thumb att-image-card' : 'sh-att-chip',
                  {
                    selected: isAttachmentActive(localAttachments.length + idx),
                    active: isAttachmentActive(localAttachments.length + idx),
                    missing: history.isLocalPathMissing(file.path),
                  },
                ]"
                draggable="true"
                :title="file.path"
                @pointerdown.left="history.onLocalAttachmentPointerDown(file.path)"
                @click="history.openLocalAttachment(localEntry, localAttachments.length + idx, $event)"
                @keydown.enter.self.prevent.stop="openExternalFile(file.path)"
                @keydown.space.self.prevent.stop="history.openLocalAttachment(localEntry, localAttachments.length + idx)"
                @dragstart="history.onLocalAttachmentDragStart(localEntry.id, file, $event)"
                @contextmenu="history.showLocalAttachmentMenu(localEntry, localAttachments.length + idx, $event)"
              >
                <span :class="file.isImage ? 'att-card-media' : 'att-icon'">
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
                    <path v-if="file.isImage" d="M3 5h18v14H3zM3 18l8-8 10 9M8 9h1" />
                    <path v-else d="M17 21H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7l5 5v11a2 2 0 0 1-2 2z" />
                  </svg>
                </span>
                <span :class="file.isImage ? 'att-card-foot' : 'att-meta'">
                  <span class="att-name">{{ file.name }}</span>
                  <span v-if="history.isLocalPathMissing(file.path)" class="att-size">{{ t("popup.preview.missing") }}</span>
                  <span v-else-if="file.size" class="att-size">{{ formatBytes(file.size) }}</span>
                </span>
              </div>
            </div>
          </div>
        </template>
        <template v-else-if="remoteExchange?.noteReply">
          <pre v-if="remoteExchange.noteReply.text.trim()" class="sh-reply-text">{{ remoteExchange.noteReply.text }}</pre>
          <span v-if="(remoteExchange.noteReply.attachments ?? 0) > 0" class="sh-meta-pill">
            {{ t("popup.sessionHistory.remoteFilesCount", { n: remoteExchange.noteReply.attachments }) }}
          </span>
        </template>
      </template>

      <!-- Local questions + read-only answers -->
      <template v-else-if="localEntry && localQuestions.length">
        <div v-for="(q, qi) in localQuestions" :key="qi" class="sh-q-block">
          <div v-if="q.message.trim()" class="sh-q-head has-index">
            <span
              class="workspace-index"
              :class="{ 'is-single': localQuestions.length === 1 }"
              aria-hidden="true"
            >{{ localQuestions.length > 1 ? qi + 1 : "?" }}</span>
            <div class="sh-q-prompt">
              <MarkdownContent v-if="isMarkdown" :source="q.message" :base-directory="baseDirectory" />
              <pre v-else class="plain-body">{{ q.message }}</pre>
            </div>
          </div>

          <div class="sh-ans-stack">
            <!-- Selected predefined options stay above the written reply; 0-selected fold link sits below the reply. -->
            <div
              v-if="localVisibleOptions(q, qi).length && localSelectedPredefinedCount(q, qi) > 0"
              class="options sh-options-group"
            >
              <template v-for="(opt, oi) in localVisibleOptions(q, qi)" :key="oi">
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
                v-if="localVisibleOptions(q, qi).length > localSelectedPredefinedCount(q, qi)"
                type="button"
                class="sh-opt-more"
                @click.stop="toggleQuestionOptions(qi)"
              >
                {{
                  expandedOptionQs.has(qi)
                    ? t("popup.sessionHistory.hideUnselectedOptions")
                    : t("popup.sessionHistory.showUnselectedOptions", {
                        n: localVisibleOptions(q, qi).length - localSelectedPredefinedCount(q, qi),
                      })
                }}
              </button>
            </div>

            <!-- Read-only written reply -->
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
                  :class="{
                    selected: isReplyImageActive(qi, ii),
                    active: isReplyImageActive(qi, ii),
                    missing: history.isLocalPathMissing(img),
                  }"
                  draggable="true"
                  :title="img"
                  @pointerdown.left="history.onLocalAttachmentPointerDown(img)"
                  @dragstart="history.onLocalAttachmentDragStart(localEntry.id, { path: img, name: fileNameOf(img) }, $event)"
                  @contextmenu="history.showLocalReplyMenu(localEntry, 'answer', 'image', qi, ii, $event)"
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
                <div
                  v-for="(file, fi) in localAnswerOf(qi)?.files ?? []"
                  :key="`${file}-${fi}`"
                  role="button"
                  tabindex="0"
                  class="reply-file sh-att-chip"
                  :class="{ missing: history.isLocalPathMissing(file) }"
                  draggable="true"
                  :title="file"
                  @pointerdown.left="history.onLocalAttachmentPointerDown(file)"
                  @click="openExternalFile(file, $event)"
                  @keydown.enter.self.prevent.stop="openExternalFile(file)"
                  @keydown.space.self.prevent.stop="openExternalFile(file)"
                  @dragstart="history.onLocalAttachmentDragStart(localEntry.id, { path: file, name: fileNameOf(file) }, $event)"
                  @contextmenu="history.showLocalReplyMenu(localEntry, 'answer', 'file', qi, fi, $event)"
                >
                  <span class="rf-icon" aria-hidden="true">📄</span>
                  <span class="rf-name">{{ fileNameOf(file) }}</span>
                </div>
              </div>
            </template>

            <!-- 0-selected predefined options disclosure placed BELOW the written reply -->
            <template v-if="localVisibleOptions(q, qi).length && localSelectedPredefinedCount(q, qi) === 0">
              <button
                v-if="!expandedOptionQs.has(qi)"
                type="button"
                class="sh-opt-fold-link"
                @click.stop="toggleQuestionOptions(qi)"
              >
                <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m9 6 6 6-6 6" /></svg>
                <span>{{ t("popup.sessionHistory.showAllUnselectedOptions", { n: localVisibleOptions(q, qi).length }) }}</span>
              </button>
              <div v-else class="options sh-options-group">
                <div v-for="(opt, oi) in localVisibleOptions(q, qi)" :key="oi" class="option sh-opt-row">
                  <span class="check" aria-hidden="true"></span>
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
                <button
                  type="button"
                  class="sh-opt-more"
                  @click.stop="toggleQuestionOptions(qi)"
                >
                  {{ t("popup.sessionHistory.hideUnselectedOptions") }}
                </button>
              </div>
            </template>
          </div>
        </div>
      </template>

      <!-- Remote questions + read-only answers -->
      <template v-else-if="remoteExchange && remoteQuestions.length">
        <div v-for="(q, qi) in remoteQuestions" :key="qi" class="sh-q-block">
          <div v-if="q.text.trim()" class="sh-q-head has-index">
            <span
              class="workspace-index"
              :class="{ 'is-single': remoteQuestions.length === 1 }"
              aria-hidden="true"
            >{{ remoteQuestions.length > 1 ? qi + 1 : "?" }}</span>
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
                :class="{
                  selected: isRemoteAssetActive(pic.assetId),
                  active: isRemoteAssetActive(pic.assetId),
                  missing: history.remoteAssetState(pic) === 'gone',
                  'remote-pending': history.remoteAssetState(pic) === 'remote' || history.remoteAssetState(pic) === 'loading',
                  'remote-loading': history.remoteAssetState(pic) === 'loading',
                  'remote-too-large': history.remoteAssetState(pic) === 'tooLarge',
                }"
                :draggable="history.remoteAssetState(pic) === 'ready'"
                :title="pic.name"
                @pointerdown.left="history.onRemoteAssetPointerDown(pic)"
                @dragstart="history.onRemoteAssetDragStart(pic, $event)"
                @contextmenu.prevent="history.showRemoteAssetMenu(pic)"
              >
                <button
                  type="button"
                  class="thumb-preview"
                  :aria-label="`${t('popup.preview.title')}: ${pic.name}`"
                  :aria-pressed="isRemoteAssetActive(pic.assetId)"
                  @click="history.openRemoteAsset(remoteExchange, pic)"
                >
                  <img
                    v-if="remoteThumbDataUrl(pic.thumb)"
                    :src="remoteThumbDataUrl(pic.thumb)"
                    :alt="pic.name"
                    loading="lazy"
                    decoding="async"
                    draggable="false"
                  />
                  <span v-else class="sh-att-thumb-fallback">{{ pic.name }}</span>
                </button>
                <button
                  v-if="history.remoteAssetState(pic) === 'remote' || history.remoteAssetState(pic) === 'loading'"
                  type="button"
                  class="thumb-cloud-action"
                  :title="history.remoteAssetState(pic) === 'loading' ? t('popup.preview.fetching') : t('popup.preview.fetchToLocal')"
                  :aria-label="history.remoteAssetState(pic) === 'loading' ? t('popup.preview.fetching') : t('popup.preview.fetchToLocal')"
                  @click.stop="history.fetchRemoteAsset(pic, remoteExchange?.id)"
                >
                  <svg v-if="history.remoteAssetState(pic) === 'loading'" class="att-cloud-spin" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                    <path d="M10 3a7 7 0 1 1-4.95 2.05" />
                  </svg>
                  <svg v-else viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M6.2 13.5H5.3A3.05 3.05 0 0 1 5.05 7.42 4.45 4.45 0 0 1 13.62 6.55 3.15 3.15 0 0 1 14.65 13.5H13.8" />
                    <path d="M10 10.1v6.7" />
                    <path d="M7.65 14.45 10 16.8l2.35-2.35" />
                  </svg>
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
      </template>
    </div>
    <div
      v-if="localEntry && history.localRefusedDrag?.value && history.localRefusedDrag.value.entryId === localEntry.id"
      class="attachment-browser-error"
      role="alert"
    >
      <span>{{ history.localRefusedDrag.value.name }} — {{ t("popup.preview.missing") }}</span>
    </div>
    <div
      v-if="localEntry && history.localBrowserError?.value && history.localBrowserError.value.entryId === localEntry.id"
      class="attachment-browser-error"
      role="alert"
    >
      <span>{{ history.localBrowserError.value.name }} — {{ t(`popup.preview.${history.localBrowserError.value.reason}`) }}</span>
      <button type="button" @click="openExternalFile(history.localBrowserError.value.path)">{{ t("popup.preview.openOriginal") }}</button>
      <button type="button" class="notice-dismiss" :aria-label="t('popup.preview.close')" @click="history.dismissLocalBrowserError()">×</button>
    </div>
    <div
      v-if="remoteExchange && history.remoteSavedNotice?.value && history.remoteSavedNotice.value.exchangeId === remoteExchange.id"
      class="attachment-saved-notice"
      role="status"
    >
      <span>{{ t("popup.preview.savedTo", { name: history.remoteSavedNotice.value.fileName }) }}</span>
      <button type="button" @click="history.revealRemoteAssetSaved(history.remoteSavedNotice.value.assetId)">{{ t(`popup.preview.reveal.${desktopPlatform}`) }}</button>
      <button type="button" class="notice-dismiss" :aria-label="t('popup.preview.close')" @click="history.dismissRemoteSavedNotice()">×</button>
    </div>
    <div
      v-if="remoteExchange && history.remoteErrorNotice?.value && history.remoteErrorNotice.value.exchangeId === remoteExchange.id"
      class="attachment-browser-error"
      role="alert"
    >
      <span>{{ history.remoteErrorNotice.value.name ? `${history.remoteErrorNotice.value.name} — ` : "" }}{{ t(`popup.preview.${history.remoteErrorNotice.value.reason}`) }}</span>
      <button type="button" class="notice-dismiss" :aria-label="t('popup.preview.close')" @click="history.dismissRemoteErrorNotice()">×</button>
    </div>
  </section>
</template>
