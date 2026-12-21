<script setup lang="ts">
import { computed, ref, watchEffect } from "vue";
import { useI18n } from "vue-i18n";
import { relativeTimeLabel } from "../../lib/relativeTime";
import type { ActivityTimelineItem } from "../../lib/types";

const props = withDefaults(defineProps<{
  entries: ActivityTimelineItem[];
  defaultExpanded?: boolean;
}>(), { defaultExpanded: undefined });

const { t, locale } = useI18n();
const recent = computed(() => props.entries.slice(-20));
const active = computed(() => recent.value.slice().reverse().find((entry) => entry.status === "running"));
const manual = ref<boolean>();
const expanded = computed(() => manual.value ?? props.defaultExpanded ?? (!!active.value || recent.value.length <= 5));
const showAll = ref(false);
const visible = computed(() => showAll.value ? recent.value : recent.value.slice(-5));

const now = ref(Date.now());
watchEffect((onCleanup) => {
  if (!expanded.value || !visible.value.some((entry) => entry.durationMs == null)) return;
  now.value = Date.now();
  const timer = window.setInterval(() => { now.value = Date.now(); }, 1000);
  onCleanup(() => window.clearInterval(timer));
});

function hasTarget(entry: ActivityTimelineItem): boolean {
  return !!entry.target && (!entry.brief || entry.brief === entry.name);
}

function timing(entry: ActivityTimelineItem): string {
  const ms = entry.durationMs;
  if (ms == null) return relativeTimeLabel(entry.at, t, locale.value, now.value);
  return ms < 1000 ? `${ms}ms` : `${Math.round(ms / 100) / 10}s`;
}
</script>

<template>
  <div class="activity-rail">
    <button type="button" class="rail-head" :aria-expanded="expanded" @click="manual = !expanded">
      <svg class="chevron" viewBox="0 0 12 12" aria-hidden="true"><path d="M4 2.5 8 6 4 9.5" /></svg>
      <span class="truncate">{{ t("console.activityRail.steps", recent.length) }}</span>
      <template v-if="active && (!expanded || !visible.includes(active))">
        <span class="spinner" aria-hidden="true" />
        <span class="truncate current">{{ hasTarget(active) ? [active.name, active.target].join(" ") : active.brief || active.name }}</span>
      </template>
    </button>
    <div v-if="expanded" class="rail-body">
      <ol>
        <li v-for="entry in visible" :key="entry.seq" :class="entry.status">
          <span class="indicator" role="img" :aria-label="t('console.activityRail.' + entry.status)">
            <svg v-if="entry.kind === 'message'" class="swap" viewBox="0 0 16 16">
              <path d="M2 5h12l-3-3M14 11H2l3 3" />
            </svg>
            <span v-else-if="entry.status === 'running'" class="spinner" />
            <svg v-else-if="entry.status === 'error'" viewBox="0 0 16 16"><path d="m4 4 8 8m0-8-8 8" /></svg>
            <svg v-else viewBox="0 0 16 16"><path d="m2.5 8 3.5 3.5 7.5-8" /></svg>
          </span>
          <span class="truncate" :title="entry.brief || entry.name">{{ entry.brief || entry.name }}</span>
          <code v-if="hasTarget(entry)" class="truncate" :title="entry.target ?? undefined">{{ entry.target }}</code>
          <span v-if="entry.count && entry.count > 1" class="repeat">×{{ entry.count }}</span>
          <span class="duration">{{ timing(entry) }}</span>
        </li>
      </ol>
      <button v-if="recent.length > 5" type="button" class="more" :aria-expanded="showAll" @click="showAll = !showAll">
        {{ showAll ? t("console.activityRail.showLess") : t("console.activityRail.showAll", { n: recent.length }) }}
      </button>
    </div>
  </div>
</template>

<style scoped>
.activity-rail {
  background: var(--ws-hover);
  border-radius: var(--ws-radius);
  margin-bottom: 16px;
  font-size: 12.5px;
  color: var(--text-secondary);
}
button {
  background: transparent;
  border: 0;
  border-radius: var(--ws-radius);
  cursor: pointer;
  color: inherit;
  font: inherit;
}
button:hover { background: var(--ws-hover); color: var(--text-primary); }
.rail-head, li {
  display: flex;
  align-items: center;
  gap: 7px;
}
.rail-head {
  width: 100%;
  padding: 9px 12px;
  font-weight: 560;
  color: var(--text-primary);
}
svg {
  flex: none;
  width: 14px;
  height: 14px;
  stroke: currentColor;
  stroke-width: 1.75;
  fill: none;
  stroke-linecap: round;
  stroke-linejoin: round;
}
.chevron { width: 11px; height: 11px; color: var(--text-tertiary); }
[aria-expanded="true"] .chevron { transform: rotate(90deg); }
.current { color: var(--text-secondary); font-weight: 400; }
.rail-body { padding: 1px 12px 10px; }
ol { list-style: none; margin: 0; padding: 0; }
li { line-height: 18px; }
li + li { margin-top: 5px; }
.indicator { display: grid; place-items: center; flex: none; width: 14px; }
.running { color: var(--text-primary); }
.error .indicator { color: #ff453a; }
.spinner {
  flex: none;
  width: 11px;
  height: 11px;
  box-sizing: border-box;
  border-radius: 50%;
  border: 1.75px solid color-mix(in srgb, var(--text-primary) 18%, transparent);
  border-top-color: var(--text-secondary);
  animation: spin 0.7s linear infinite;
}
@keyframes spin { to { transform: rotate(360deg); } }
@media (prefers-reduced-motion: reduce) { .spinner { animation: none; } }
.truncate { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
code, .duration { font-size: 11.5px; color: var(--text-tertiary); }
code { font-family: var(--font-mono); }
.repeat, .duration { flex: none; font-variant-numeric: tabular-nums; }
.repeat { border-radius: 8px; padding: 0 5px; background: var(--ws-hover); font-size: 11px; line-height: 16px; }
.duration { margin-left: auto; }
.more { margin: 5px 0 -4px 14px; padding: 4px 7px; font-size: 11.5px; }
</style>
