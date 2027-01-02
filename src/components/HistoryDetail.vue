<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from "vue";
import { useI18n } from "vue-i18n";
import MarkdownContent from "./MarkdownContent.vue";
import DeviceIcon from "./DeviceIcon.vue";
import HistoryAttachments from "./HistoryAttachments.vue";
import BrandBadge from "../views/setup/BrandBadge.vue";
import { resolveAgentBadgeId } from "../views/setup/brandBadges";
import { remoteThumbDataUrl } from "../lib/inlineImageLayout";
import { useLocalImageUrls } from "../lib/localImageUrls";
import { copyToClipboard } from "../lib/clipboard";
import { openPath } from "../lib/ipc";
import { fileNameOfPath } from "../lib/historyAttachmentOwner";
import {
  formatAttachmentGroupsPlainText,
  formatTextLocation,
  targetLabel,
} from "../lib/attachmentAnnotations";
import { summarizeHtmlEntry } from "../lib/htmlAnnotations";
import { htmlPreviewOf } from "../lib/wideBlocks";
import type { AttachmentAnnotationGroup, AttachmentAnnotationTarget, HistoryAnswer, HistoryEntry } from "../lib/types";
import {
  agentKindOf,
  customSourceOf,
  draftOf as draftOfEntry,
  historySessionOf,
  noteReplyOf,
  remoteOf,
  replyIsElsewhere,
  shortSessionId,
  workspaceNameOf,
} from "../lib/history";
import { useHistoryPreviewContext } from "../views/history/useHistoryPreview";

const props = defineProps<{ entry: HistoryEntry; sessionTitle?: string }>();
const emit = defineEmits<{ "session-id-copied": [ok: boolean] }>();
const { t, locale } = useI18n();

// —— 来源 meta（agent 家族 / 自定义来源名 / workspace）——
const agentKind = computed(() => agentKindOf(props.entry));
const agentLabel = computed(() => {
  const k = agentKind.value;
  if (!k) return "";
  const label = t(`agents.kind.${k}`);
  return label === `agents.kind.${k}` ? k : label;
});
const customSource = computed(() => customSourceOf(props.entry, agentLabel.value));
const workspaceName = computed(() => workspaceNameOf(props.entry));
const sessionRef = computed(() => historySessionOf(props.entry));
const recordedSessionTitle = computed(() => props.entry.sessionTitle?.trim() ?? "");
const currentSessionTitle = computed(() => props.sessionTitle?.trim() ?? "");
const primarySessionTitle = computed(
  () => recordedSessionTitle.value || currentSessionTitle.value
);
const renamedCurrentTitle = computed(() =>
  recordedSessionTitle.value &&
  currentSessionTitle.value &&
  recordedSessionTitle.value !== currentSessionTitle.value
    ? currentSessionTitle.value
    : ""
);
const shortAgentSessionId = computed(() =>
  sessionRef.value.type === "agent" ? shortSessionId(sessionRef.value.sessionId) : ""
);
const sessionTitleSummary = computed(() => {
  if (!primarySessionTitle.value) return "";
  if (!renamedCurrentTitle.value) return primarySessionTitle.value;
  return `${primarySessionTitle.value}${t("history.sessionCurrentInline", {
    title: renamedCurrentTitle.value,
  })}`;
});
const sessionLabel = computed(() => {
  const session = sessionRef.value;
  if (session.type === "agent") {
    const id = shortAgentSessionId.value;
    return sessionTitleSummary.value ? `${sessionTitleSummary.value} · ${id}` : id;
  }
  if (session.type === "mcp") {
    return t("history.sessionMcpDetail", { id: shortSessionId(session.instanceId) });
  }
  return "";
});
const sessionTooltip = computed(() => {
  const session = sessionRef.value;
  if (session.type === "agent") {
    return [agentLabel.value, sessionTitleSummary.value, session.sessionId]
      .filter(Boolean)
      .join(" · ");
  }
  if (session.type === "mcp") {
    return `${t("history.sessionMcpFull")} · ${session.instanceId} · ${session.project}`;
  }
  return "";
});
const sessionPlainText = computed(() => {
  const session = sessionRef.value;
  if (session.type === "agent") {
    return [sessionTitleSummary.value, session.sessionId].filter(Boolean).join(" · ");
  }
  if (session.type === "mcp") {
    return `${t("history.sessionMcpFull")} · ${session.instanceId}`;
  }
  return "";
});
// A request another Mac asked and this one only received: where it came from, and how it ended.
const remote = computed(() => remoteOf(props.entry));
// What the Agent's relative links resolve against lives on the Mac that asked, so a remote request has none here.
const baseDirectory = computed(() => (remote.value ? "" : props.entry.project));
const hasMeta = computed(
  () =>
    isNote.value ||
    !!remote.value ||
    !!agentLabel.value ||
    !!customSource.value ||
    !!sessionLabel.value ||
    !!workspaceName.value
);

function openWorkspace() {
  // The directory of a remote request is on the Mac that asked it.
  if (props.entry.project && !remote.value) openPath(props.entry.project).catch(() => {});
}

const isMulti = computed(() => props.entry.questions.length > 1);
const isCancel = computed(() => props.entry.action === "cancel");
// A note is what the Agent did not wait on (docs/specs/agent-notes.md N3). Its question is an empty one with the single
// option "Received", the way clients that do not know notes show it, so the detail leaves the question out and tells
// what became of the note instead.
const isNote = computed(() => props.entry.async === true);
const noteReply = computed(() => noteReplyOf(props.entry));
const shownQuestions = computed(() => (isNote.value ? [] : props.entry.questions));
const shownAnnotations = computed(() => (isNote.value ? noteReply.value?.annotations : props.entry.annotations) ?? []);
const shownAttachmentAnnotations = computed<AttachmentAnnotationGroup[]>(() =>
  isNote.value ? [] : (props.entry.attachmentAnnotations ?? [])
);
const draftAttachmentAnnotations = computed<AttachmentAnnotationGroup[]>(() =>
  draft.value?.attachmentAnnotations ?? []
);

const showMessage = computed(
  () =>
    props.entry.message.text.trim() !== "" ||
    props.entry.message.files.length > 0
);

function channelName(id: string): string {
  const key = `history.channel.${id}`;
  const name = t(key);
  return name === key ? t("history.channel.unknown") : name;
}

const statusText = computed(() => {
  const r = remote.value;
  // What this Mac did itself reads like any reply; the other endings are told in the words of a remote request.
  if (r && r.outcome !== "answered") {
    return r.outcome === "answeredElsewhere" && r.by
      ? t("history.remote.status.answeredBy", { by: r.by })
      : t(`history.remote.status.${r.outcome}`);
  }
  const ch = props.entry.channel === "ios"
    ? (props.entry.deviceName?.trim() || (props.entry.platform === "android" ? "Android" : props.entry.platform === "ios" ? "iOS" : channelName(props.entry.channel)))
    : channelName(props.entry.channel);
  if (isNote.value) return t("history.statusNoteHandled", { channel: ch });
  return isCancel.value
    ? t("history.statusCancelled", { channel: ch })
    : t("history.statusSubmitted", { channel: ch });
});

// A reply from another device is neither this Mac's nor a cancellation.
const bannerTone = computed(() =>
  replyIsElsewhere(props.entry) ? "elsewhere" : isCancel.value ? "cancel" : ""
);

/** What stands where a question has no reply: that another device holds it, or that nothing was sent. */
const unansweredText = computed(() => {
  if (replyIsElsewhere(props.entry)) return t("history.remote.noReply");
  return remote.value?.outcome === "answered" ? t("history.noReply") : t("history.unanswered");
});

const absoluteTime = computed(() => {
  const d = new Date(props.entry.timestampMs);
  try {
    return new Intl.DateTimeFormat(locale.value, {
      dateStyle: "medium",
      timeStyle: "short",
    }).format(d);
  } catch {
    return d.toLocaleString();
  }
});

function answerOf(i: number): HistoryAnswer | null {
  return props.entry.answers[i] ?? null;
}

// —— 调用方断开时没提交的内容（docs/specs/popup-draft-on-cancel.md D8）：只读，不是回答 ——
const draft = computed(() => draftOfEntry(props.entry));
/** The draft of question `i` when it holds something; a question nothing was typed in shows no box. */
function draftAnswerOf(i: number): HistoryAnswer | null {
  const answer = draft.value?.answers[i] ?? null;
  return isAnswerEmpty(answer) ? null : answer;
}
const hasDraftNotes = computed(
  () => (draft.value?.annotations?.length ?? 0) > 0 || draftAttachmentAnnotations.value.length > 0
);

// —— 复制整条记录为纯文本（便于直接粘贴给 agent）——
const copied = ref(false);

function buildPlainText(): string {
  const e = props.entry;
  const lines: string[] = [];
  lines.push(`${statusText.value} · ${absoluteTime.value}`);
  const meta: string[] = [];
  if (agentLabel.value) meta.push(agentLabel.value);
  if (customSource.value) meta.push(customSource.value);
  if (sessionPlainText.value) {
    meta.push(t("history.copySession", { session: sessionPlainText.value }));
  }
  if (remote.value) meta.push(t("history.remote.from", { host: remote.value.hostName }));
  else if (e.project) meta.push(e.project);
  if (meta.length) lines.push(meta.join(" · "));

  if (e.message.text.trim()) {
    lines.push("", t("history.copyMessage"), e.message.text.trimEnd());
  }
  if (e.message.files.length) {
    lines.push("", t("history.attachments", { n: e.message.files.length }));
    for (const f of e.message.files) lines.push(`- ${f.name}`);
  }

  if (isNote.value) lines.push(...noteLines());
  else e.questions.forEach((q, i) => {
    lines.push("");
    lines.push(
      isMulti.value
        ? t("history.questionIndexed", { i: i + 1, n: e.questions.length })
        : t("history.question")
    );
    if (q.message.trim()) lines.push(q.message.trimEnd());

    if (q.predefinedOptions.length) {
      const a = answerOf(i);
      const sel = a?.selectedOptions ?? [];
      lines.push(t("history.copyOptions"));
      for (const opt of q.predefinedOptions) {
        const mark = sel.includes(opt.text) ? "x" : " ";
        const rec = opt.recommended ? ` (${t("popup.recommended")})` : "";
        lines.push(`- [${mark}] ${opt.text}${rec}`);
      }
    }
    const a = answerOf(i);
    if (isAnswerEmpty(a)) {
      lines.push(unansweredText.value);
      return;
    }
    lines.push(...replyLines(a));
  });

  if (shownAnnotations.value.length || shownAttachmentAnnotations.value.length) {
    lines.push("", t("history.copyAnnotations"));
    if (shownAnnotations.value.length) lines.push(...annotationLines(shownAnnotations.value));
    if (shownAttachmentAnnotations.value.length) {
      if (shownAnnotations.value.length) lines.push("");
      lines.push(formatAttachmentGroupsPlainText(shownAttachmentAnnotations.value));
    }
  }

  if (draft.value) lines.push("", ...draftLines());

  return lines.join("\n");
}

/** What became of a note, as the lines a copy holds: that it was received, or the reply and the way it went. */
function noteLines(): string[] {
  if (replyIsElsewhere(props.entry)) return [];
  const reply = noteReply.value;
  if (!reply) return ["", t("history.noteReceived")];
  const lines = ["", t("history.copyNoteReply", { route: t(`history.noteRoute.${reply.delivery}`) })];
  if (reply.text.trim()) lines.push(reply.text.trimEnd());
  if (reply.attachments.length) {
    lines.push(t("history.copyReplyFiles"));
    for (const file of reply.attachments) lines.push(`- ${file.path}`);
  }
  return lines;
}

/** The reply text, pictures and files of one answer (or draft), as the lines a copy holds. */
function replyLines(a: HistoryAnswer | null): string[] {
  const lines: string[] = [];
  if ((a?.userInput ?? "").trim()) {
    lines.push(t("history.copyReply"), (a?.userInput ?? "").trimEnd());
  }
  if ((a?.images ?? []).length) {
    lines.push(t("history.copyReplyImages"));
    for (const img of a?.images ?? []) lines.push(`- ${img}`);
  }
  if ((a?.files ?? []).length) {
    lines.push(t("history.copyReplyFiles"));
    for (const f of a?.files ?? []) lines.push(`- ${f}`);
  }
  return lines;
}

/** Same shape as the [user_annotations] block the Agent received: the quote line, the note, a blank line between. */
function annotationLines(notes: ReadonlyArray<{ quote: string; note: string }>): string[] {
  const lines: string[] = [];
  notes.forEach((note, i) => {
    if (i > 0) lines.push("");
    lines.push(`> ${note.quote}`, note.note.trimEnd());
  });
  return lines;
}

/** What the draft holds, question by question and then its notes; empty when there is no draft. */
function draftLines(): string[] {
  const d = draft.value;
  if (!d) return [];
  const lines: string[] = [t("history.copyDraftHeading")];
  props.entry.questions.forEach((_, i) => {
    const a = draftAnswerOf(i);
    if (!a) return;
    lines.push("");
    if (isMulti.value) lines.push(t("history.questionIndexed", { i: i + 1, n: props.entry.questions.length }));
    if (a.selectedOptions.length) {
      lines.push(t("history.copySelectedOptions"));
      for (const option of a.selectedOptions) lines.push(`- ${option}`);
    }
    lines.push(...replyLines(a));
  });
  if (d.annotations?.length) {
    lines.push("", t("history.copyAnnotations"), ...annotationLines(d.annotations));
  }
  return lines;
}

const copiedSessionId = ref(false);
let copiedSessionIdTimer: ReturnType<typeof setTimeout> | null = null;
const copyableAgentSessionId = computed(() =>
  sessionRef.value.type === "agent" ? sessionRef.value.sessionId : ""
);

async function copySessionId() {
  const id = copyableAgentSessionId.value;
  if (!id) return;
  const ok = await copyToClipboard(id);
  emit("session-id-copied", ok);
  if (ok) {
    copiedSessionId.value = true;
    if (copiedSessionIdTimer) clearTimeout(copiedSessionIdTimer);
    copiedSessionIdTimer = setTimeout(() => {
      copiedSessionId.value = false;
      copiedSessionIdTimer = null;
    }, 1500);
  }
}

async function copyEntry() {
  try {
    await navigator.clipboard.writeText(buildPlainText());
  } catch {
    /* 忽略：剪贴板不可用时静默 */
  }
  copied.value = true;
  setTimeout(() => (copied.value = false), 1500);
}

const copiedDraft = ref(false);

async function copyDraft() {
  try {
    await navigator.clipboard.writeText(draftLines().join("\n"));
  } catch {
    /* 忽略：剪贴板不可用时静默 */
  }
  copiedDraft.value = true;
  setTimeout(() => (copiedDraft.value = false), 1500);
}

function isAnswerEmpty(a: HistoryAnswer | null): boolean {
  if (!a) return true;
  return (
    a.selectedOptions.length === 0 &&
    (a.userInput ?? "").trim() === "" &&
    a.images.length === 0 &&
    a.files.length === 0
  );
}

function fileName(path: string): string {
  return fileNameOfPath(path);
}

function open(path: string, event?: MouseEvent) {
  openReplyFile(path, event);
}

// —— 附件交互与弹窗完全一致：单击 / 空格在窗口内展开与收起预览，方向键切换，右键菜单，拖出 ——
// 状态与行为来自历史窗口唯一的预览控制器（useHistoryPreview）；预览面板在 HistoryView 的右栏。
const {
  attach: preview,
  refusedReplyDrag,
  replyBrowserError,
  isReplyPathMissing,
  dismissReplyBrowserError,
  onReplyPointerDown,
  onReplyDragStart,
  onReplyContextMenu,
  openReplyFile,
  openReplyImageClick,
} = useHistoryPreviewContext();
const attachments = computed(() => props.entry.message.files);
const { replyPreviewQuestion, selectedReplyImage } = preview;

function answerOwnsPath(answer: HistoryAnswer | null, path: string): boolean {
  if (!answer) return false;
  return answer.images.includes(path) || answer.files.includes(path);
}

function openAnnotatedTarget(target: AttachmentAnnotationTarget) {
  if (remote.value && target.kind !== "inlineHtml") return;
  if (target.kind === "attachment") {
    const idx =
      target.index !== undefined
        ? target.index
        : target.path
          ? attachments.value.findIndex((f) => f.path === target.path)
          : -1;
    if (idx >= 0) preview.openAttachment(idx);
  } else if (target.kind === "linkedFile") {
    preview.openLinkedFile(target.path);
  } else if (target.kind === "replyImage" && target.imageIndex !== undefined) {
    preview.openReplyImage(target.questionIndex, target.imageIndex);
  } else if (target.kind === "inlineHtml") {
    const el = document.querySelector<HTMLElement>(`[data-html-block-index="${target.blockIndex}"]`);
    const source = el?.querySelector("pre code")?.textContent ?? el?.querySelector("pre")?.textContent ?? "";
    if (el && source) {
      preview.activateBlock({
        id: el.dataset.blockId || `inline-html-${target.blockIndex}`,
        kind: "html",
        title: target.label || t("common.htmlPreview.title"),
        language: "html",
        text: source,
        blockIndex: target.blockIndex,
        htmlPreview: htmlPreviewOf(el),
      });
    }
  }
}

onBeforeUnmount(() => {
  if (copiedSessionIdTimer) {
    clearTimeout(copiedSessionIdTimer);
    copiedSessionIdTimer = null;
  }
});

const imagePaths = computed(() => remote.value ? [] : [
  ...props.entry.answers.flatMap(answer => answer.images),
  ...(draft.value?.answers ?? []).flatMap(answer => answer.images),
  ...props.entry.message.files.filter(file => file.isImage).map(file => file.path),
  ...(noteReply.value?.attachments ?? []).filter(file => file.isImage).map(file => file.path),
]);
const images = useLocalImageUrls(imagePaths, { owner: computed(() => props.entry), lazy: true, thumbnail: true });
const thumbs = computed(() => {
  if (!remote.value) return images.urls.value;
  const { hostId, attachmentThumbs } = remote.value;
  const prefix = `remote:${hostId}:`;
  const urls: Record<string, string> = {};
  for (const file of [...attachments.value, ...(noteReply.value?.attachments ?? [])]) {
    const assetId = file.path.startsWith(prefix) ? file.path.slice(prefix.length) : file.path;
    const url = remoteThumbDataUrl(attachmentThumbs?.[assetId] ?? attachmentThumbs?.[file.path]);
    if (url) urls[file.path] = url;
  }
  return urls;
});
</script>

<template>
  <div class="detail">
    <!-- Status banner -->
    <div class="status-banner" :class="bannerTone">
      <span class="status-dot"></span>
      <span class="status-text">{{ statusText }}</span>
      <span class="status-time">{{ absoluteTime }}</span>
      <button
        class="copy-btn"
        type="button"
        :title="t('history.copy')"
        @click.stop="copyEntry"
      >
        <svg v-if="copied" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5" /></svg>
        <svg v-else viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="9" y="9" width="13" height="13" rx="2" /><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" /></svg>
        <span>{{ copied ? t("history.copied") : t("history.copy") }}</span>
      </button>
    </div>

    <!-- What was typed but not submitted when the ask was cancelled, and whether a new question took it (spec D8) -->
    <div v-if="draft" class="draft-line">
      <span class="draft-tag">{{ t("history.draft") }}</span>
      <span class="draft-line-text">{{ t("history.draftNote") }}</span>
      <span class="draft-line-state" :class="{ loaded: !!draft.claimedBy }">{{ draft.claimedBy ? t("history.draftLoaded") : t("history.draftNotLoaded") }}</span>
      <button
        class="copy-btn"
        type="button"
        :title="t('history.copyDraft')"
        @click.stop="copyDraft"
      >
        <svg v-if="copiedDraft" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5" /></svg>
        <svg v-else viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="9" y="9" width="13" height="13" rx="2" /><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" /></svg>
        <span>{{ copiedDraft ? t("history.copied") : t("history.copyDraft") }}</span>
      </button>
    </div>

    <!-- Source meta: agent family / session / custom source name / workspace -->
    <div v-if="hasMeta" class="meta-row">
      <span
        v-if="remote"
        class="meta-chip meta-host"
        :title="t('history.remote.fromTitle', { host: remote.hostName })"
      >
        <DeviceIcon :icon="remote.hostIcon" />
        <span class="meta-host-name">{{ t("history.remote.from", { host: remote.hostName }) }}</span>
      </span>
      <span v-if="isNote" class="meta-chip note-chip" :data-away-report="entry.awayReport || undefined">
        <svg v-if="entry.awayReport" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.7"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" /></svg>
        {{ t(entry.awayReport ? "popup.note.awayCardTag" : "history.note") }}
      </span>
      <span v-if="agentLabel" class="meta-chip meta-agent">
        <BrandBadge :id="resolveAgentBadgeId(agentKind)" size="chip" />
        <span>{{ agentLabel }}</span>
      </span>
      <button
        v-if="sessionLabel && copyableAgentSessionId"
        type="button"
        class="meta-chip meta-session is-copyable"
        :class="{ 'has-current': !!renamedCurrentTitle, 'is-copied': copiedSessionId }"
        data-testid="history-detail-session-copy"
        :title="sessionTooltip"
        :aria-label="`${sessionTooltip} — ${t('history.copySessionIdHint')}`"
        @click.stop="copySessionId"
      >
        <template v-if="renamedCurrentTitle">
          <span class="meta-session-main">{{ t("history.sessionMeta", { value: primarySessionTitle }) }}</span>
          <span class="meta-session-current">{{ t("history.sessionCurrentInline", { title: renamedCurrentTitle }) }}</span>
          <span class="meta-session-id"> · {{ shortAgentSessionId }}</span>
        </template>
        <template v-else>
          <span class="meta-session-main">{{ t("history.sessionMeta", { value: sessionLabel }) }}</span>
        </template>
        <svg v-if="copiedSessionId" class="meta-copy-icon is-done" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 6 9 17l-5-5" /></svg>
        <svg v-else class="meta-copy-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="9" y="9" width="13" height="13" rx="2" /><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" /></svg>
      </button>
      <span
        v-else-if="sessionLabel"
        class="meta-chip meta-session"
        :class="{ 'has-current': !!renamedCurrentTitle }"
        :title="sessionTooltip"
      >
        <template v-if="renamedCurrentTitle">
          <span class="meta-session-main">{{ t("history.sessionMeta", { value: primarySessionTitle }) }}</span>
          <span class="meta-session-current">{{ t("history.sessionCurrentInline", { title: renamedCurrentTitle }) }}</span>
          <span class="meta-session-id"> · {{ shortAgentSessionId }}</span>
        </template>
        <template v-else>
          {{ t("history.sessionMeta", { value: sessionLabel }) }}
        </template>
      </span>
      <span v-if="customSource" class="meta-chip" :class="{ 'meta-agent': !agentLabel }">
        <BrandBadge v-if="!agentLabel" id="askhuman" size="chip" />
        <span>{{ customSource }}</span>
      </span>
      <button
        v-if="workspaceName"
        type="button"
        class="meta-chip meta-workspace"
        :disabled="!!remote"
        :title="remote ? undefined : entry.project"
        @click.stop="openWorkspace"
      >
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 20h16a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13c0 1.1.9 2 2 2Z" /></svg>
        <span class="meta-ws-name">{{ workspaceName }}</span>
        <svg v-if="!remote" class="meta-arrow" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M7 17 17 7M8 7h9v9" /></svg>
      </button>
    </div>

    <!-- Shared message -->
    <template v-if="showMessage">
      <MarkdownContent
        v-if="entry.message.text && entry.isMarkdown"
        data-find-seg="message"
        :source="entry.message.text"
        :base-directory="baseDirectory"
        :remote="!!remote"
        :host-id="remote?.hostId ?? null"
      />
      <pre v-else-if="entry.message.text" class="plain-body" data-find-seg="message">{{ entry.message.text }}</pre>

      <HistoryAttachments v-if="attachments.length" data-find-seg="files" :files="attachments" :offset="0" :images="images" :thumbs="thumbs"
        :remote="!!remote" :remote-host-name="remote?.hostName" />
    </template>

    <!-- A note: what became of it. A reply keeps the way it reached the Agent; when handled elsewhere, this device has no copy of whether it was acknowledged or replied to. -->
    <div v-if="isNote && !replyIsElsewhere(entry)" class="q-block note-outcome" :class="{ 'with-divider': showMessage }" data-note-outcome data-find-seg="note">
      <template v-if="noteReply">
        <div class="q-header">
          <span class="q-label" data-find-skip>{{ t("history.reply") }}</span>
          <span class="note-route">{{ t(`history.noteRoute.${noteReply.delivery}`) }}</span>
        </div>
        <pre v-if="noteReply.text.trim()" class="reply-text">{{ noteReply.text }}</pre>
        <HistoryAttachments v-if="noteReply.attachments.length" :files="noteReply.attachments" :offset="attachments.length" :images="images" :thumbs="thumbs"
          :remote="!!remote" :remote-host-name="remote?.hostName" />
      </template>
      <p v-else class="note-received">
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5" /></svg>
        {{ t("history.noteReceived") }}
      </p>
    </div>

    <!-- Per-question + answer (read-only). Cancelled requests still show the original prompt. -->
    <div
      v-for="(q, i) in shownQuestions"
      :key="i"
      class="q-block"
      :class="{ 'with-divider': showMessage || isMulti || i > 0 }"
      :data-find-seg="`q-${i}`"
    >
      <div class="q-header">
        <span class="q-label" data-find-skip>{{
          isMulti
            ? t("history.questionIndexed", { i: i + 1, n: entry.questions.length })
            : t("history.question")
        }}</span>
      </div>

      <MarkdownContent
        v-if="entry.isMarkdown && q.message"
        :source="q.message"
        :base-directory="baseDirectory"
        :remote="!!remote"
        :host-id="remote?.hostId ?? null"
      />
      <pre v-else-if="q.message" class="plain-body">{{ q.message }}</pre>

      <!-- Options (selected highlighted, read-only) -->
      <div v-if="q.predefinedOptions.length" class="options">
        <div
          v-for="(opt, oi) in q.predefinedOptions"
          :key="oi"
          class="option"
          :class="{ selected: (answerOf(i)?.selectedOptions ?? []).includes(opt.text) }"
        >
          <span class="check" data-find-skip>{{ (answerOf(i)?.selectedOptions ?? []).includes(opt.text) ? "✓" : "" }}</span>
          <span class="label"><span v-if="opt.recommended" class="rec-badge" data-find-skip><span class="rec-badge-pill"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M14 9V5a3 3 0 0 0-3-3l-4 9v11h11.28a2 2 0 0 0 2-1.7l1.38-9a2 2 0 0 0-2-2.3z"></path><path d="M7 22H4a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2h3"></path></svg>{{ t("popup.recommended") }}</span></span>{{ opt.text }}</span>
        </div>
      </div>

      <!-- Unanswered -->
      <p v-if="isAnswerEmpty(answerOf(i))" class="unanswered">{{ unansweredText }}</p>

      <template v-else>
        <!-- Reply text -->
        <div v-if="(answerOf(i)?.userInput ?? '').trim()" class="reply-block">
          <div class="reply-caption" data-find-skip>{{ t("history.reply") }}</div>
          <pre class="reply-text">{{ answerOf(i)?.userInput }}</pre>
        </div>

        <!-- Reply images: open in the preview panel like the ones in the popup's composer -->
        <div v-if="(answerOf(i)?.images ?? []).length" class="thumbs">
          <div
            v-for="(img, ii) in answerOf(i)?.images ?? []"
            :key="ii"
            :ref="el => !remote && images.observe(el, img)"
            class="thumb previewable"
            :class="{
              selected: replyPreviewQuestion === i && selectedReplyImage === ii,
              missing: isReplyPathMissing(img),
            }"
            :draggable="!remote"
            :title="img"
            @pointerdown.left="!remote && onReplyPointerDown(img)"
            @dragstart="!remote && onReplyDragStart(img, $event)"
            @contextmenu="!remote && onReplyContextMenu('answer', 'image', i, ii, $event)"
          >
            <button
              class="thumb-preview"
              :disabled="!!remote"
              type="button"
              :data-question-index="i"
              :data-image-index="ii"
              :aria-label="`${t('popup.preview.title')}: ${fileName(img)}`"
              :aria-pressed="replyPreviewQuestion === i && selectedReplyImage === ii"
              @click="openReplyImageClick(i, ii, $event)"
            >
              <img v-if="thumbs[img]" :src="thumbs[img]" alt="" loading="lazy" decoding="async" draggable="false" @error="images.fail(img, $event)" />
              <div v-else class="thumb-missing" data-find-skip>{{ t("history.imageUnavailable") }}</div>
            </button>
          </div>
        </div>

        <!-- Reply files -->
        <div v-if="(answerOf(i)?.files ?? []).length" class="reply-files">
          <div
            v-for="(f, fi) in answerOf(i)?.files ?? []"
            :key="fi"
            role="button"
            tabindex="0"
            class="reply-file"
            :class="{ missing: isReplyPathMissing(f) }"
            :draggable="!remote"
            :title="f"
            @pointerdown.left="!remote && onReplyPointerDown(f)"
            @click="open(f, $event)"
            @keydown.enter.self.prevent="open(f)"
            @keydown.space.self.prevent="open(f)"
            @dragstart="!remote && onReplyDragStart(f, $event)"
            @contextmenu="!remote && onReplyContextMenu('answer', 'file', i, fi, $event)"
          >
            <span class="rf-icon" data-find-skip>📄</span>
            <span class="rf-name">{{ fileName(f) }}</span>
          </div>
        </div>
        <div v-if="refusedReplyDrag && answerOwnsPath(answerOf(i), refusedReplyDrag.path)" class="attachment-browser-error" role="alert" data-find-skip>
          <span>{{ refusedReplyDrag.name }} — {{ t("popup.preview.missing") }}</span>
        </div>
        <div v-if="replyBrowserError && answerOwnsPath(answerOf(i), replyBrowserError.path)" class="attachment-browser-error" role="alert" data-find-skip>
          <span>{{ replyBrowserError.name }} — {{ t(`popup.preview.${replyBrowserError.reason}`) }}</span>
          <button type="button" @click="open(replyBrowserError.path)">{{ t("popup.preview.openOriginal") }}</button>
          <button type="button" class="notice-dismiss" :aria-label="t('popup.preview.close')" @click="dismissReplyBrowserError()">×</button>
        </div>
      </template>

      <!-- The unsent content of a cancelled ask under its question: read-only, and not an answer -->
      <div v-if="draftAnswerOf(i)" class="draft-block" data-draft>
        <div class="draft-tag" data-find-skip>{{ t("history.draft") }}</div>
        <div v-if="draftAnswerOf(i)!.selectedOptions.length" class="draft-options">
          <span v-for="(option, oi) in draftAnswerOf(i)!.selectedOptions" :key="oi" class="draft-option">✓ {{ option }}</span>
        </div>
        <div v-if="(draftAnswerOf(i)!.userInput ?? '').trim()" class="reply-block">
          <pre class="reply-text">{{ draftAnswerOf(i)!.userInput }}</pre>
        </div>
        <div v-if="draftAnswerOf(i)!.images.length" class="thumbs">
          <div
            v-for="(img, ii) in draftAnswerOf(i)!.images"
            :key="ii"
            :ref="el => !remote && images.observe(el, img)"
            class="thumb previewable"
            :class="{
              selected: replyPreviewQuestion === i && selectedReplyImage === ii,
              missing: isReplyPathMissing(img),
            }"
            :draggable="!remote"
            :title="img"
            @pointerdown.left="!remote && onReplyPointerDown(img)"
            @dragstart="!remote && onReplyDragStart(img, $event)"
            @contextmenu="!remote && onReplyContextMenu('draft', 'image', i, ii, $event)"
          >
            <button
              class="thumb-preview"
              :disabled="!!remote"
              type="button"
              :data-question-index="i"
              :data-image-index="ii"
              :aria-label="`${t('popup.preview.title')}: ${fileName(img)}`"
              :aria-pressed="replyPreviewQuestion === i && selectedReplyImage === ii"
              @click="openReplyImageClick(i, ii, $event)"
            >
              <img v-if="thumbs[img]" :src="thumbs[img]" alt="" loading="lazy" decoding="async" draggable="false" @error="images.fail(img, $event)" />
              <div v-else class="thumb-missing" data-find-skip>{{ t("history.imageUnavailable") }}</div>
            </button>
          </div>
        </div>
        <div v-if="draftAnswerOf(i)!.files.length" class="reply-files">
          <div
            v-for="(f, fi) in draftAnswerOf(i)!.files"
            :key="fi"
            role="button"
            tabindex="0"
            class="reply-file"
            :class="{ missing: isReplyPathMissing(f) }"
            :draggable="!remote"
            :title="f"
            @pointerdown.left="!remote && onReplyPointerDown(f)"
            @click="open(f, $event)"
            @keydown.enter.self.prevent="open(f)"
            @keydown.space.self.prevent="open(f)"
            @dragstart="!remote && onReplyDragStart(f, $event)"
            @contextmenu="!remote && onReplyContextMenu('draft', 'file', i, fi, $event)"
          >
            <span class="rf-icon" data-find-skip>📄</span>
            <span class="rf-name">{{ fileName(f) }}</span>
          </div>
        </div>
        <div v-if="refusedReplyDrag && answerOwnsPath(draftAnswerOf(i), refusedReplyDrag.path)" class="attachment-browser-error" role="alert" data-find-skip>
          <span>{{ refusedReplyDrag.name }} — {{ t("popup.preview.missing") }}</span>
        </div>
        <div v-if="replyBrowserError && answerOwnsPath(draftAnswerOf(i), replyBrowserError.path)" class="attachment-browser-error" role="alert" data-find-skip>
          <span>{{ replyBrowserError.name }} — {{ t(`popup.preview.${replyBrowserError.reason}`) }}</span>
          <button type="button" @click="open(replyBrowserError.path)">{{ t("popup.preview.openOriginal") }}</button>
          <button type="button" class="notice-dismiss" :aria-label="t('popup.preview.close')" @click="dismissReplyBrowserError()">×</button>
        </div>
      </div>
    </div>

    <!-- Notes written on the Agent's text or attachments together with this reply (spec P4) -->
    <div v-if="shownAnnotations.length || shownAttachmentAnnotations.length" class="q-block with-divider annotations" data-find-seg="annotations">
      <div class="q-header"><span class="annotations-label" data-find-skip>{{ t("history.annotations") }}</span></div>
      <div v-for="(note, i) in shownAnnotations" :key="`m-${i}`" class="annotation">
        <span class="annotation-num" data-find-skip>{{ i + 1 }}</span>
        <div class="annotation-body">
          <div class="annotation-quote">{{ note.quote }}</div>
          <pre class="reply-text">{{ note.note }}</pre>
        </div>
      </div>
      <div v-for="(group, gi) in shownAttachmentAnnotations" :key="`att-${gi}`" class="att-annotation-group">
        <button type="button" class="att-annotation-head" @click="openAnnotatedTarget(group.target)">
          <span>{{ targetLabel(group.target) }}</span>
          <span class="att-annotation-open">↗</span>
        </button>
        <template v-if="group.kind === 'text'">
          <div v-for="(entry, ei) in group.entries" :key="ei" class="annotation">
            <span class="annotation-num" data-find-skip>{{ ei + 1 }}</span>
            <div class="annotation-body">
              <div v-if="formatTextLocation(entry)" class="annotation-loc">{{ formatTextLocation(entry) }}</div>
              <div class="annotation-quote">{{ entry.quote }}</div>
              <pre class="reply-text">{{ entry.note }}</pre>
            </div>
          </div>
        </template>
        <template v-else-if="group.kind === 'image'">
          <div v-for="mark in group.marks" :key="mark.number" class="annotation" @click="openAnnotatedTarget(group.target)">
            <span class="annotation-num annotation-num-img" data-find-skip>{{ mark.number }}</span>
            <div class="annotation-body">
              <div class="annotation-loc">{{ t(`popup.imageAnnotate.kind.${mark.geometry.kind}`) }}</div>
              <pre v-if="mark.note" class="reply-text">{{ mark.note }}</pre>
              <div v-else class="annotation-empty" data-find-skip>{{ t("popup.imageAnnotate.noNote") }}</div>
            </div>
          </div>
        </template>
        <template v-else>
          <div v-for="entry in group.entries" :key="entry.number" class="annotation" @click="openAnnotatedTarget(group.target)">
            <span class="annotation-num" data-find-skip>{{ entry.number }}</span>
            <div class="annotation-body">
              <div class="annotation-loc">{{ t(`popup.htmlAnnotate.kind.${entry.kind}`) }} · {{ summarizeHtmlEntry(entry).title }}</div>
              <pre v-if="entry.note" class="reply-text">{{ entry.note }}</pre>
              <div v-else class="annotation-empty" data-find-skip>{{ t("popup.htmlAnnotate.noNote") }}</div>
            </div>
          </div>
        </template>
      </div>
    </div>

    <!-- Notes of the draft: written on the Agent's text or attachments but never sent -->
    <div v-if="hasDraftNotes" class="q-block with-divider annotations" data-draft-annotations data-find-seg="draft-annotations">
      <div class="q-header"><span class="annotations-label" data-find-skip>{{ t("history.annotations") }}</span> <span class="draft-tag" data-find-skip>{{ t("history.draft") }}</span></div>
      <div v-for="(note, i) in draft?.annotations ?? []" :key="`dm-${i}`" class="annotation">
        <span class="annotation-num" data-find-skip>{{ i + 1 }}</span>
        <div class="annotation-body">
          <div class="annotation-quote">{{ note.quote }}</div>
          <pre class="reply-text">{{ note.note }}</pre>
        </div>
      </div>
      <div v-for="(group, gi) in draftAttachmentAnnotations" :key="`datt-${gi}`" class="att-annotation-group">
        <div class="att-annotation-head"><span>{{ targetLabel(group.target) }}</span></div>
        <template v-if="group.kind === 'text'">
          <div v-for="(entry, ei) in group.entries" :key="ei" class="annotation">
            <span class="annotation-num" data-find-skip>{{ ei + 1 }}</span>
            <div class="annotation-body">
              <div v-if="formatTextLocation(entry)" class="annotation-loc">{{ formatTextLocation(entry) }}</div>
              <div class="annotation-quote">{{ entry.quote }}</div>
              <pre class="reply-text">{{ entry.note }}</pre>
            </div>
          </div>
        </template>
        <template v-else-if="group.kind === 'image'">
          <div v-for="mark in group.marks" :key="mark.number" class="annotation">
            <span class="annotation-num annotation-num-img" data-find-skip>{{ mark.number }}</span>
            <div class="annotation-body">
              <div class="annotation-loc">{{ t(`popup.imageAnnotate.kind.${mark.geometry.kind}`) }}</div>
              <pre v-if="mark.note" class="reply-text">{{ mark.note }}</pre>
              <div v-else class="annotation-empty" data-find-skip>{{ t("popup.imageAnnotate.noNote") }}</div>
            </div>
          </div>
        </template>
        <template v-else>
          <div v-for="entry in group.entries" :key="entry.number" class="annotation">
            <span class="annotation-num" data-find-skip>{{ entry.number }}</span>
            <div class="annotation-body">
              <div class="annotation-loc">{{ t(`popup.htmlAnnotate.kind.${entry.kind}`) }} · {{ summarizeHtmlEntry(entry).title }}</div>
              <pre v-if="entry.note" class="reply-text">{{ entry.note }}</pre>
              <div v-else class="annotation-empty" data-find-skip>{{ t("popup.htmlAnnotate.noNote") }}</div>
            </div>
          </div>
        </template>
      </div>
    </div>
  </div>
</template>

<style scoped>
.detail {
  display: flex;
  flex-direction: column;
  gap: var(--space-3);
  padding: var(--space-4);
}
/* Status banner */
.status-banner {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 12px;
  border-radius: var(--radius-sm, 8px);
  background: color-mix(in srgb, var(--accent) 12%, transparent);
  color: var(--text-primary);
  font-size: 13px;
  font-weight: 600;
}
.status-banner.cancel {
  background: color-mix(in srgb, #ff453a 14%, transparent);
}
.status-banner.elsewhere {
  background: color-mix(in srgb, var(--text-primary) 8%, transparent);
}
.status-dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: #30d158;
  flex: 0 0 auto;
}
.att-annotation-group {
  margin-top: 8px;
  padding-top: 8px;
  border-top: var(--hairline, 1px) solid var(--border);
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.att-annotation-head {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  align-self: flex-start;
  padding: 2px 6px;
  border: 0;
  border-radius: 5px;
  background: transparent;
  color: var(--text-secondary);
  font-size: 12px;
  font-weight: 600;
  cursor: pointer;
}
.att-annotation-head:hover {
  background: color-mix(in srgb, var(--text-primary) 7%, transparent);
  color: var(--text-primary);
}
.att-annotation-open {
  font-size: 11px;
  opacity: 0.7;
}
.annotation-loc {
  font-size: 11px;
  font-weight: 600;
  color: var(--accent-annotation);
  font-family: var(--font-mono, ui-monospace, monospace);
}
.annotation-empty {
  font-size: 12px;
  color: var(--text-tertiary);
  font-style: italic;
}
.annotation-num-img {
  background: var(--accent-annotation) !important;
  color: #fff !important;
}
.status-banner.cancel .status-dot {
  background: #ff453a;
}
.status-banner.elsewhere .status-dot {
  background: var(--accent);
}
.status-text {
  flex: 1 1 auto;
}
.status-time {
  font-weight: 500;
  color: var(--text-secondary);
  font-variant-numeric: tabular-nums;
}
.copy-btn {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  height: 24px;
  padding: 0 9px;
  border: 1px solid transparent;
  border-radius: 999px;
  background: var(--bg-elevated);
  color: var(--text-primary);
  font-size: 11px;
  font-weight: 600;
  cursor: pointer;
}
.copy-btn:hover {
  background: color-mix(in srgb, var(--text-primary) 8%, var(--bg-elevated));
}
.copy-btn svg {
  width: 12px;
  height: 12px;
}
/* Source meta chips */
.meta-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  margin-top: -4px;
}
.meta-chip {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  max-width: 260px;
  /* 固定高度 + line-height:1：span（继承正文行高）与 button（UA 默认行高）混排时保持等高。 */
  height: 20px;
  padding: 0 9px;
  border: none;
  border-radius: 999px;
  background: color-mix(in srgb, var(--text-primary) 8%, transparent);
  color: var(--text-secondary);
  font-size: 11px;
  font-weight: 600;
  line-height: 1;
  white-space: nowrap;
}
.meta-chip svg {
  flex: 0 0 auto;
  width: 11px;
  height: 11px;
}
.meta-chip.meta-agent {
  height: 20px;
  gap: 5px;
  padding: 0 7px 0 3.5px;
  border-radius: 6px;
  color: var(--text-primary);
}
.meta-session {
  max-width: 320px;
  overflow: hidden;
  text-overflow: ellipsis;
}
.meta-session.has-current {
  gap: 0;
  max-width: min(520px, 100%);
}
.meta-session-main {
  flex: 0 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
.meta-session-current {
  flex: 0 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: pre;
  font-weight: 500;
  opacity: 0.72;
}
.meta-session-id {
  flex: 0 0 auto;
  white-space: pre;
}
.meta-session.is-copyable {
  cursor: pointer;
}
.meta-session.is-copyable:hover {
  background: color-mix(in srgb, var(--text-primary) 14%, transparent);
}
.meta-session.is-copyable .meta-copy-icon {
  opacity: 0.6;
}
.meta-session.has-current.is-copyable .meta-copy-icon {
  margin-left: 4px;
}
.meta-session.is-copyable:hover .meta-copy-icon {
  opacity: 0.95;
}
.meta-session.is-copyable .meta-copy-icon.is-done {
  color: var(--accent-green, #22a355);
  opacity: 1;
}
.meta-workspace {
  cursor: pointer;
}
.meta-workspace:hover {
  background: color-mix(in srgb, var(--text-primary) 14%, transparent);
}
/* The directory of a remote request is on the Mac that asked it: shown, not opened. */
.meta-workspace:disabled {
  cursor: default;
}
.meta-workspace:disabled:hover {
  background: color-mix(in srgb, var(--text-primary) 8%, transparent);
}
.meta-host-name {
  overflow: hidden;
  text-overflow: ellipsis;
}
.meta-ws-name {
  overflow: hidden;
  text-overflow: ellipsis;
}
.meta-arrow {
  opacity: 0.7;
}
/* Plain (non-markdown) message / question body */
.plain-body {
  margin: 0;
  font-family: inherit;
  font-size: 14px;
  color: var(--text-primary);
  white-space: pre-wrap;
  word-break: break-word;
}
/* Question block */
.q-block {
  display: flex;
  flex-direction: column;
  gap: var(--space-3);
}
.q-block.with-divider {
  margin-top: 4px;
  padding-top: 14px;
  border-top: var(--hairline) solid var(--border);
}
.q-header {
  font-size: 14px;
  font-weight: 600;
  color: var(--text-primary);
}
.q-label {
  color: var(--accent);
}
/* `.option` / `.check` / `.label` reuse the shared styles in controls.css
   (checkbox-style box: empty when unselected, accent square + white ✓ when selected),
   so the read-only detail matches the live popup exactly. */
.options {
  display: flex;
  flex-direction: column;
  gap: var(--space-2);
}
/* Reply text */
.reply-block {
  display: flex;
  flex-direction: column;
  gap: 5px;
}
.reply-caption,
.unanswered {
  font-size: 11px;
  font-weight: 600;
  letter-spacing: 0.3px;
  color: var(--text-secondary);
}
.unanswered {
  font-style: italic;
}
.reply-text {
  margin: 0;
  padding: 10px 12px;
  border-radius: var(--radius-sm, 8px);
  background: var(--bg-elevated);
  border: 1px solid transparent;
  font-family: inherit;
  font-size: 13px;
  color: var(--text-primary);
  white-space: pre-wrap;
  word-break: break-word;
}
/* The unsent content of a cancelled ask (docs/specs/popup-draft-on-cancel.md D8): a dashed box under its question, and a
   line under the status banner that says what it is. */
.draft-tag {
  display: inline-flex;
  align-items: center;
  padding: 1px 7px;
  border-radius: 999px;
  font-size: 10px;
  font-weight: 600;
  letter-spacing: 0.3px;
  background: color-mix(in srgb, var(--accent) 16%, transparent);
  color: var(--accent);
}
.draft-line {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 12px;
  border-radius: var(--radius-sm, 8px);
  background: color-mix(in srgb, var(--accent) 7%, transparent);
  font-size: 12px;
}
.draft-line-text {
  flex: 1 1 auto;
  min-width: 0;
  font-weight: 600;
  color: var(--text-primary);
}
.draft-line-state {
  flex: 0 0 auto;
  color: var(--text-secondary);
}
.draft-line-state.loaded {
  color: var(--accent);
}
.draft-block {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: var(--space-2);
  padding: 10px 12px;
  border: 1px dashed color-mix(in srgb, var(--accent) 45%, transparent);
  border-radius: var(--radius-sm, 8px);
  background: color-mix(in srgb, var(--accent) 4%, transparent);
}
.draft-block > .reply-block {
  align-self: stretch;
}
.draft-options {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.draft-option {
  display: inline-flex;
  align-items: center;
  padding: 2px 9px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--accent) 14%, transparent);
  color: var(--text-primary);
  font-size: 12px;
}
/* A note and what became of it: the teal of the note card, in the chip and on the route the reply took. */
.note-chip {
  color: var(--note-ink);
  background: color-mix(in srgb, var(--note) 14%, transparent);
}
.note-route {
  display: inline-flex;
  align-items: center;
  margin-left: 8px;
  padding: 1px 7px;
  border-radius: 999px;
  font-size: 10px;
  font-weight: 600;
  letter-spacing: 0.3px;
  color: var(--note-ink);
  background: color-mix(in srgb, var(--note) 14%, transparent);
}
.note-received {
  align-self: flex-start;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  margin: 0;
  padding: 3px 10px;
  border-radius: 999px;
  font-size: 12px;
  font-weight: 600;
  color: var(--note-ink);
  background: color-mix(in srgb, var(--note) 14%, transparent);
}
.note-received svg {
  width: 12px;
  height: 12px;
}
/* Notes written on the Agent's text */
.annotations-label {
  color: var(--accent-annotation);
}
.annotation {
  display: flex;
  align-items: flex-start;
  gap: 10px;
}
.annotation-num {
  flex: none;
  width: 18px;
  height: 18px;
  margin-top: 2px;
  border-radius: 50%;
  display: flex;
  align-items: center;
  justify-content: center;
  background: color-mix(in srgb, var(--accent-annotation) 16%, transparent);
  color: var(--accent-annotation);
  font-size: 11px;
  font-weight: 700;
}
.annotation-body {
  display: flex;
  flex-direction: column;
  gap: 5px;
  min-width: 0;
  flex: 1 1 auto;
}
.annotation-quote {
  padding: 1px 0 1px 8px;
  border-left: 2px solid var(--accent-annotation);
  font-size: 12px;
  line-height: 1.45;
  color: var(--text-secondary);
  overflow-wrap: anywhere;
}
/* Thumbs */
.thumbs {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
.thumb {
  width: 72px;
  height: 72px;
  border-radius: var(--radius-sm, 8px);
  overflow: hidden;
  border: var(--hairline) solid var(--border);
  background: var(--bg-elevated);
  cursor: default;
}
.thumb img {
  width: 100%;
  height: 100%;
  object-fit: cover;
}
.thumb-missing {
  width: 100%;
  height: 100%;
  display: flex;
  align-items: center;
  justify-content: center;
  text-align: center;
  font-size: 10px;
  color: var(--text-secondary);
  padding: 4px;
}
/* Reply files */
.reply-files {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.thumb.missing {
  opacity: 0.55;
}
.reply-file {
  -webkit-user-select: none;
  user-select: none;
  display: inline-flex;
  align-items: center;
  gap: 6px;
  max-width: 240px;
  padding: 4px 10px 4px 8px;
  border-radius: var(--radius-sm, 8px);
  border: 1px solid transparent;
  background: var(--bg-elevated);
  font-size: 12px;
  cursor: default;
}
.reply-file .rf-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text-primary);
}
.reply-file.missing .rf-icon {
  opacity: 0.5;
  filter: grayscale(1);
}
.reply-file.missing .rf-name {
  color: var(--text-tertiary);
  text-decoration: line-through;
}
</style>
