<script setup lang="ts">
// The titles one session has had, newest first (docs/specs/session-title-sync.md §7.1). The strip button's menu in the
// popup, the Agent chip's card and the Agents Console share it. A row says when its title began, who gave it and how
// many requests the session sent under it; hovering a row offers to copy the title and to look up those requests in
// History. Only the newest rows show until the list is expanded.
import { computed, onBeforeUnmount, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { openHistorySession } from "../lib/ipc";
import { formatStamp, sourceLabelKey } from "../lib/titleHistory";
import type { SessionTitlePeriod } from "../lib/types";

const props = withDefaults(
  defineProps<{
    /** The session's title periods, oldest first. */
    periods: SessionTitlePeriod[];
    agentKind: string;
    sessionId: string;
    /** How many of the newest rows show before the list is expanded. */
    limit?: number;
    /** Whether the list carries its own "Title history · N" heading. */
    heading?: boolean;
  }>(),
  { limit: 6, heading: true },
);
const emit = defineEmits<{ opened: [] }>();
const { t } = useI18n();

const expanded = ref(false);
const copiedKey = ref("");
const error = ref("");
let copiedTimer: ReturnType<typeof setTimeout> | undefined;

/** One fact of a row's second line: "now", when the title began, who gave it, how many requests it saw. */
interface MetaItem {
  kind: "now" | "time" | "source" | "requests";
  text: string;
}

interface Row {
  key: string;
  period: SessionTitlePeriod;
  now: boolean;
  iso: string;
  meta: MetaItem[];
  canOpen: boolean;
}

const rows = computed<Row[]>(() =>
  props.periods
    .map((period, index): Row => {
      const now = index === props.periods.length - 1;
      const sourceKey = sourceLabelKey(period.src);
      const count = period.requests ?? 0;
      const meta: MetaItem[] = [];
      if (now) meta.push({ kind: "now", text: t("titleHistory.now") });
      meta.push({ kind: "time", text: formatStamp(period.fromMs) });
      if (sourceKey) meta.push({ kind: "source", text: t(sourceKey) });
      if (count > 0) meta.push({ kind: "requests", text: t("titleHistory.requests", { n: count }, count) });
      return {
        key: `${period.fromMs}:${period.title}`,
        period,
        now,
        iso: new Date(period.fromMs).toISOString(),
        meta,
        // A stretch that is known to hold no request has nothing to look up.
        canOpen: period.requests === undefined || period.requests > 0,
      };
    })
    .reverse(),
);
const shown = computed(() => (expanded.value ? rows.value : rows.value.slice(0, props.limit)));
const hidden = computed(() => Math.max(0, rows.value.length - props.limit));

// A different session starts folded again.
watch(
  () => `${props.agentKind}\n${props.sessionId}`,
  () => {
    expanded.value = false;
    error.value = "";
  },
);

async function copy(row: Row) {
  try {
    await navigator.clipboard.writeText(row.period.title);
    copiedKey.value = row.key;
    clearTimeout(copiedTimer);
    copiedTimer = setTimeout(() => {
      copiedKey.value = "";
    }, 1600);
  } catch {
    // Copying is a convenience; the title stays selectable.
  }
}

async function open(from?: number, to?: number | null) {
  error.value = "";
  try {
    await openHistorySession(props.agentKind, props.sessionId, from, to);
    emit("opened");
  } catch {
    error.value = t("titleHistory.openFailed");
  }
}

onBeforeUnmount(() => clearTimeout(copiedTimer));
</script>

<template>
  <div class="stl" data-testid="session-title-timeline">
    <div v-if="heading" class="stl-heading">{{ t("titleHistory.heading", { n: periods.length }) }}</div>
    <ul class="stl-list" :class="{ scroll: expanded && rows.length > limit }">
      <li v-for="row in shown" :key="row.key" class="stl-row" :class="{ now: row.now }" data-testid="session-title-row">
        <span class="stl-dot" aria-hidden="true"></span>
        <div class="stl-main">
          <div class="stl-title">{{ row.period.title }}</div>
          <div class="stl-meta">
            <template v-for="(item, index) in row.meta" :key="item.kind">
              <span v-if="index" class="stl-sep" aria-hidden="true">·</span>
              <time v-if="item.kind === 'time'" :datetime="row.iso">{{ item.text }}</time>
              <span
                v-else
                :class="item.kind === 'now' ? 'stl-now' : item.kind === 'source' ? ['stl-src', row.period.src] : undefined"
              >{{ item.text }}</span>
            </template>
          </div>
        </div>
        <span class="stl-acts">
          <button
            type="button"
            class="stl-act"
            :title="copiedKey === row.key ? t('titleHistory.copied') : t('titleHistory.copy')"
            :aria-label="t('titleHistory.copy')"
            @click="copy(row)"
          >
            <svg viewBox="0 0 16 16" aria-hidden="true">
              <path v-if="copiedKey === row.key" d="m3.5 8.4 3 3 6-6.8" />
              <template v-else>
                <rect x="5.6" y="5.6" width="8" height="8" rx="1.8" />
                <path d="M10.4 5.6V4.1a1.8 1.8 0 0 0-1.8-1.8H4A1.8 1.8 0 0 0 2.2 4.1v4.6A1.8 1.8 0 0 0 4 10.5h1.6" />
              </template>
            </svg>
          </button>
          <button
            v-if="row.canOpen"
            type="button"
            class="stl-act"
            :title="t('titleHistory.openPeriod')"
            :aria-label="t('titleHistory.openPeriod')"
            @click="open(row.period.fromMs, row.period.toMs)"
          >
            <svg viewBox="0 0 16 16" aria-hidden="true">
              <path d="M9.2 2.6h4.2v4.2" />
              <path d="M13.4 2.6 7.6 8.4" />
              <path d="M12 9.6v2.6a1.3 1.3 0 0 1-1.3 1.3H3.8a1.3 1.3 0 0 1-1.3-1.3V5.3A1.3 1.3 0 0 1 3.8 4h2.6" />
            </svg>
          </button>
        </span>
      </li>
    </ul>
    <div class="stl-foot">
      <button v-if="hidden" type="button" class="stl-link" data-testid="session-title-expand" @click="expanded = !expanded">
        {{ expanded ? t("titleHistory.showLess") : t("titleHistory.showAll", { n: rows.length }) }}
      </button>
      <button type="button" class="stl-link" data-testid="session-title-open-session" @click="open()">
        {{ t("titleHistory.openSession") }}
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m6.5 4.5 3.5 3.5-3.5 3.5" /></svg>
      </button>
    </div>
    <p v-if="error" class="stl-error" role="alert">{{ error }}</p>
  </div>
</template>

<style scoped>
.stl {
  min-width: 0;
  font-family: var(--font-sans);
  font-size: 12px;
  line-height: 1.45;
  color: var(--text-primary);
}
.stl-heading {
  padding: 0 8px 4px;
  color: var(--text-tertiary);
  font-size: 11px;
  letter-spacing: 0.2px;
}
.stl-list {
  list-style: none;
  margin: 0;
  padding: 0;
}
.stl-list.scroll {
  max-height: min(46vh, 300px);
  overflow-y: auto;
  overscroll-behavior: contain;
}
.stl-row {
  position: relative;
  display: grid;
  grid-template-columns: 14px minmax(0, 1fr) auto;
  gap: 8px;
  align-items: start;
  padding: 6px 8px;
  border-radius: 7px;
}
/* The thread that joins one title to the next one. */
.stl-row:not(:last-child)::before {
  content: "";
  position: absolute;
  left: 11.5px;
  top: 19px;
  bottom: -8px;
  width: 1px;
  background: var(--border);
}
.stl-row:hover,
.stl-row:focus-within {
  background: var(--bg-elevated);
}
.stl-row.now {
  background: color-mix(in srgb, var(--accent) 11%, transparent);
}
.stl-dot {
  position: relative;
  z-index: 1;
  width: 8px;
  height: 8px;
  margin-top: 5px;
  box-sizing: border-box;
  border: 1.5px solid var(--text-tertiary);
  border-radius: 50%;
  background: var(--surface-overlay, var(--bg-elevated));
}
.stl-row.now .stl-dot {
  border-color: var(--accent);
  background: var(--accent);
}
.stl-main {
  min-width: 0;
}
.stl-title {
  overflow-wrap: anywhere;
  font-size: 12.5px;
}
.stl-meta {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  margin-top: 1px;
  color: var(--text-tertiary);
  font-size: 11px;
}
.stl-sep {
  margin: 0 5px;
}
.stl-now {
  color: var(--accent);
  font-weight: 600;
}
.stl-src {
  padding: 0 5px;
  border-radius: 4px;
  background: color-mix(in srgb, var(--text-primary) 8%, transparent);
  color: var(--text-secondary);
  font-size: 10px;
  line-height: 15px;
}
.stl-src.manual {
  background: color-mix(in srgb, var(--accent-orange, #ff9f0a) 18%, transparent);
  color: var(--accent-orange, #c77700);
}
.stl-acts {
  display: flex;
  gap: 1px;
  opacity: 0;
  transition: opacity 120ms ease;
}
.stl-row:hover .stl-acts,
.stl-row:focus-within .stl-acts {
  opacity: 1;
}
.stl-act {
  display: inline-grid;
  place-items: center;
  width: 22px;
  height: 22px;
  padding: 0;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
}
.stl-act:hover {
  background: color-mix(in srgb, var(--text-primary) 10%, transparent);
  color: var(--text-primary);
}
.stl-act:focus-visible,
.stl-link:focus-visible {
  outline: none;
  box-shadow: var(--focus-ring);
}
.stl-act svg,
.stl-link svg {
  width: 14px;
  height: 14px;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.4;
  stroke-linecap: round;
  stroke-linejoin: round;
}
.stl-foot {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 2px 12px;
  margin-top: 6px;
  padding: 6px 8px 0;
  border-top: var(--hairline) solid var(--border);
}
.stl-link {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 1px 0;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--accent);
  font: inherit;
  cursor: pointer;
}
.stl-link:hover {
  text-decoration: underline;
}
.stl-link svg {
  width: 12px;
  height: 12px;
}
.stl-error {
  margin: 6px 8px 0;
  color: var(--accent-orange);
}
@media (prefers-reduced-motion: reduce) {
  .stl-acts {
    transition: none;
  }
}
</style>
