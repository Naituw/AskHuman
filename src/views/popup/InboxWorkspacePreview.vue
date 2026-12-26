<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import InboxFadeText from "./InboxFadeText.vue";
import MarkLabelPill from "../../components/MarkLabelPill.vue";
import type { SessionMark } from "../../lib/sessionMarks";
import { inboxKind, inboxSummary } from "./inboxQueue";
import type { PeekRow } from "./inboxWorkspace";
import type { PageRow } from "./requestPageProjection";

const props = defineProps<{ row: PageRow | PeekRow; mark?: SessionMark | null }>();
const { t } = useI18n();
const summary = computed(() => "face" in props.row ? inboxSummary(props.row.face)
  : { text: props.row.summary, clipped: props.row.summaryClipped });
const kind = computed(() => "face" in props.row ? inboxKind(props.row.face) : props.row.kind);
const notes = computed(() => props.row.noteCount - props.row.reportCount);
</script>

<template>
  <!-- The number of lines depends only on message type, never on draft or selection state. -->
  <InboxFadeText class="inbox-summary" :text="summary.text || t('popup.inbox.untitled')"
    :clipped="summary.clipped" :two-lines="kind === 'ask'" />
  <!-- The label of the session's mark joins the type tags; a question has no type tag, so a labelled one gets the line to itself. -->
  <span v-if="kind !== 'ask' || mark?.label" class="inbox-tags" :aria-hidden="'memberIds' in row && row.memberIds.length > 1 || undefined">
    <template v-if="kind !== 'ask'">
    <span v-if="row.reportCount" class="inbox-tag" data-kind="report">
      <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M13.8 9.5A6.2 6.2 0 0 1 6.4 2.1 6.1 6.1 0 1 0 13.8 9.5Z"/></svg>
      {{ t("popup.inbox.kind.report") }}<b v-if="row.reportCount > 1">{{ row.reportCount }}</b>
    </span>
    <span v-if="notes" class="inbox-tag" data-kind="note">
      <svg viewBox="0 0 16 16" aria-hidden="true"><rect x="1.3" y="3.1" width="13.4" height="9.8" rx="2.05"/><path d="m2 4.2 5.1 4a1.48 1.48 0 0 0 1.8 0l5.1-4"/></svg>
      {{ t("popup.inbox.kind.note") }}<b v-if="notes > 1">{{ notes }}</b>
    </span>
    <span v-if="kind === 'permission'" class="inbox-tag" data-kind="permission">
      <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M2.7 3.4 8 1.3l5.3 2.1v4.3q0 4.2-5.3 7-5.3-2.8-5.3-7z"/><path d="M5.7 8 7.4 9.6l3-3.1"/></svg>
      {{ t("popup.inbox.kind.permission") }}
    </span>
    <span v-if="kind === 'stop'" class="inbox-tag" data-kind="stop">
      <svg viewBox="0 0 16 16" aria-hidden="true"><circle cx="8" cy="8" r="6.3"/><path d="m5 8 2 2 4-4"/></svg>
      {{ t("popup.inbox.kind.stop") }}
    </span>
    </template>
    <MarkLabelPill :mark="mark" />
  </span>
</template>

<style scoped>
.inbox-summary { font-size:13px; font-weight:400; color:color-mix(in srgb,var(--text-primary) 71%,transparent); }
.inbox-tags { display:flex; align-items:center; gap:4px; margin-top:6px; }
.inbox-tags .mark-pill { --pill-h:17px; }
.inbox-tag {
  --chip:var(--ws-action-ink);
  display:inline-flex; align-items:center; gap:3px; height:17px; white-space:nowrap;
  padding:0 5px; border-radius:5px; font-size:10px; line-height:1; font-weight:500; font-variant-numeric:tabular-nums;
  color:var(--chip); background:color-mix(in srgb,var(--chip) 8%,transparent);
  box-shadow:inset 0 0 0 var(--hairline) color-mix(in srgb,var(--chip) 20%,transparent);
}
.inbox-tag[data-kind="note"] { --chip:var(--ws-note-ink); }
.inbox-tag[data-kind="report"] { --chip:var(--ws-report-ink); }
.inbox-tag svg { width:11px; height:11px; fill:none; stroke:currentColor; stroke-linecap:round; stroke-linejoin:round; stroke-width:1.45; }
.inbox-tag b { font-weight:590; }
@container (max-width:230px) {
  .inbox-tag { padding:0 4px; font-size:9.5px; gap:2px; }
  .inbox-tags .mark-pill { --pill-px:4px; --pill-fs:9.5px; }
  .inbox-tag:not(:only-child) svg { display:none; }
}
</style>
