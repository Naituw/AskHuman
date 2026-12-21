<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import DeviceIcon from "../../components/DeviceIcon.vue";
import MarkLabelPill from "../../components/MarkLabelPill.vue";
import { replyIsElsewhere } from "../../lib/history";
import type { SessionMark } from "../../lib/sessionMarks";
import BrandBadge from "../setup/BrandBadge.vue";
import { hasAgentBadge, resolveAgentBadgeId } from "../setup/brandBadges";
import { highlightText, relativeTime, type HistoryRow } from "./historyRows";

const props = defineProps<{
  row: HistoryRow;
  active: boolean;
  agent: string;
  mark: SessionMark | null;
  badge: string;
  title: string;
  alias: boolean;
  pattern: RegExp | null;
  formatter: Intl.DateTimeFormat;
  timeRevision?: number;
}>();
const emit = defineEmits<{ select: [id: string]; menu: [event: MouseEvent, entry: HistoryRow["entry"]] }>();
const { t } = useI18n();
const e = computed(() => props.row.entry);
const time = computed(() => {
  void props.timeRevision;
  return relativeTime(e.value.timestampMs, props.formatter, t);
});
const summary = computed(() => highlightText(props.row.summary || t("history.noReply"), props.pattern));
const attachmentTitle = computed(() => {
  const { question, reply } = props.row.facts;
  const parts: string[] = [];
  if (question) parts.push(t("history.attach.badgeQuestion", { n: question }));
  if (reply) parts.push(t("history.attach.badgeReply", { n: reply }));
  return parts.join(" · ");
});
</script>

<template>
  <div
    class="entry"
    :class="{ active }"
    :aria-current="active || undefined"
    @click="emit('select', e.id)"
    @contextmenu="emit('menu', $event, e)"
  >
    <BrandBadge
      :id="resolveAgentBadgeId(row.kind)"
      size="list"
      class="entry-brand"
      :title="agent || e.source || undefined"
      :mark="mark"
    />
    <div class="entry-body">
      <div class="entry-top">
        <span class="badge" :class="replyIsElsewhere(e) ? 'elsewhere' : e.action">{{ badge }}</span>
        <span
          v-if="alias"
          class="alias-badge"
          :title="t('history.titleHistory.aliasHint')"
          data-testid="history-alias-badge"
        >{{ t("history.titleHistory.alias") }}</span>
        <span
          v-if="e.remote"
          class="host-badge"
          :title="t('history.remote.fromTitle', { host: e.remote.hostName })"
        >
          <DeviceIcon :icon="e.remote.hostIcon" fallback="imac" />
          <span class="host-name">{{ e.remote.hostName }}</span>
        </span>
        <span v-if="agent && !hasAgentBadge(row.kind)" class="agent-badge">{{ agent }}</span>
        <span v-if="e.async" class="note-badge" :data-away-report="e.awayReport || undefined">
          <svg v-if="e.awayReport" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.7"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" /></svg>
          {{ t(e.awayReport ? "popup.note.awayCardTag" : "history.note") }}
        </span>
        <span
          v-if="row.draft"
          class="draft-badge"
          :class="{ loaded: !!row.draft.claimedBy }"
          :title="`${t('history.draftNote')} · ${row.draft.claimedBy ? t('history.draftLoaded') : t('history.draftNotLoaded')}`"
        >{{ t("history.draft") }}</span>
        <span
          v-if="row.attachmentCount"
          class="entry-attach"
          :title="attachmentTitle"
          :aria-label="t('history.attach.badge', { n: row.attachmentCount })"
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48" /></svg>{{ row.attachmentCount }}
        </span>
        <span class="entry-time">{{ time }}</span>
      </div>
      <div class="entry-summary" v-html="summary"></div>
      <div
        v-if="row.workspace || title || mark?.label"
        class="entry-workspace"
        :title="[e.project, title].filter(Boolean).join(' · ')"
      >
        <template v-if="row.workspace">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 20h16a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13c0 1.1.9 2 2 2Z" /></svg>
          <span
            class="ws-name"
            :class="{ 'with-title': !!title }"
            v-html="highlightText(row.workspace, pattern)"
          ></span>
        </template>
        <span
          v-if="row.workspace && title"
          class="ws-sep"
          aria-hidden="true"
        >·</span>
        <span
          v-if="title"
          class="ws-title"
          v-html="highlightText(title, pattern)"
        ></span>
        <MarkLabelPill :mark="mark" />
      </div>
    </div>
  </div>
</template>
