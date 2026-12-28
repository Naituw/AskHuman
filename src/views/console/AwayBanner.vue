<script setup lang="ts">
// The console's global away-mode banner (docs/specs/special-replies.md D25): shown between the
// header and the two panes while away mode is on, on this Mac or on any other paired Mac, with the
// one-click way out (it ends every Mac that has it on) and a link to this Mac's record.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import type { AwayGlobalView } from "../../lib/types";
import { awayDuration, type AwayMac } from "./away";

const { t } = useI18n();

const props = withDefaults(
  defineProps<{
    /** This Mac's own global switch; `null` while only other Macs are away. */
    global: AwayGlobalView | null;
    /** The other paired Macs in away mode, as this Mac last heard of them (offline ones included). */
    macs?: AwayMac[];
    /** Escalated questions waiting for an answer. */
    waiting: number;
    /** Clock the duration is told against (the console's 1 s ticker). */
    nowMs: number;
    /** Optional mixed cross-Mac result note (applied / offline / failed hosts). */
    mixedNote?: string;
  }>(),
  { macs: () => [] },
);

const emit = defineEmits<{
  viewRecord: [];
  end: [];
  resume: [];
}>();

function duration(sinceMs: number): string {
  const d = awayDuration(sinceMs, props.nowMs);
  if (d.kind === "now") return t("console.away.durationNow");
  if (d.kind === "m") return t("console.away.durationM", { m: d.m });
  return t("console.away.durationHM", { h: d.h, m: d.m });
}

const paused = computed(() => props.global?.muteAll === true);
const localAway = computed(() => props.global !== null && !paused.value);
const title = computed(() =>
  paused.value ? t("console.away.muteBannerTitle") : props.global ? t("console.away.bannerTitle") : t("console.away.bannerTitleMacs"),
);

// Each other Mac with how long it has been away, or that it is unreachable and still away.
const macList = computed(() =>
  props.macs
    .map((mac) => {
      if (!mac.online) return `${mac.name} · ${t("console.away.macOffline")}`;
      return mac.sinceMs > 0
        ? `${mac.name} · ${t("console.away.bannerFor", { d: duration(mac.sinceMs) })}`
        : mac.name;
    })
    .join(" / "),
);

const description = computed(() => {
  const parts: string[] = [];
  if (props.global && paused.value) {
    parts.push(t("console.away.pausedHint"), t("console.away.bannerFor", { d: duration(props.global.sinceMs) }));
  } else if (props.global) {
    parts.push(
      t("console.away.bannerScopeAll"),
      t("console.away.bannerFor", { d: duration(props.global.sinceMs) }),
      t("console.away.bannerReplies", { n: props.global.replies }),
    );
  }
  if (props.waiting > 0) parts.push(t("console.away.bannerWaiting", { n: props.waiting }));
  if (props.macs.length > 0) {
    parts.push(paused.value ? t("console.away.otherAway", { list: macList.value })
      : props.global ? t("console.away.bannerAlso", { list: macList.value }) : macList.value);
  }
  return parts.join(" · ");
});

// The one click ends this Mac (when it is away) and every other Mac that can be reached; the label
// names them so it is never a surprise. An offline Mac keeps its switch and is only listed.
const endableMacs = computed(() => props.macs.filter((mac) => mac.online));
const canEnd = computed(() => localAway.value || endableMacs.value.length > 0);
const endLabel = computed(() => {
  if (endableMacs.value.length === 0) return t("console.away.end");
  const targets = [
    ...(localAway.value ? [t("console.macs.thisMac")] : []),
    ...endableMacs.value.map((mac) => mac.name),
  ];
  const scope =
    targets.length <= 3 ? targets.join(" + ") : t("console.away.endManyMacs", { n: targets.length });
  return t("console.away.endScoped", { scope });
});
</script>

<template>
  <div class="away-banner" :class="{ paused }" role="status" data-testid="away-banner">
    <svg class="away-banner-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><g v-if="paused"><circle cx="12" cy="12" r="9"/><path d="M9.5 9v6m5-6v6"/></g><path v-else d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z" /></svg>
    <span class="away-banner-title" data-testid="away-banner-title">{{ title }}</span>
    <span class="away-banner-desc" data-testid="away-banner-desc" :title="description">{{ description }}<template v-if="mixedNote"> · {{ mixedNote }}</template></span>
    <span class="away-banner-spacer" />
    <button v-if="paused" class="away-banner-btn strong" type="button" data-testid="away-banner-resume" @click="emit('resume')">
      {{ t("console.away.resume") }}
    </button>
    <button v-else-if="global" class="away-banner-btn" type="button" data-testid="away-banner-record" @click="emit('viewRecord')">
      {{ t("console.away.viewRecord") }}
    </button>
    <button v-if="canEnd" class="away-banner-btn strong" type="button" data-testid="away-banner-end" @click="emit('end')">
      {{ endLabel }}
    </button>
  </div>
</template>

<style scoped>
.away-banner {
  flex: 0 0 auto;
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 12px var(--ws-gutter) 0;
  padding: 6px 6px 6px 12px;
  border-radius: var(--ws-radius);
  font-size: 12.5px;
  background: color-mix(in srgb, var(--accent-orange, #ff9f0a) 13%, var(--ws-group));
  box-shadow: inset 0 0 0 var(--hairline) color-mix(in srgb, var(--accent-orange, #ff9f0a) 40%, transparent);
}
.away-banner.paused {
  --accent-orange: #728399;
}
.away-banner-icon {
  width: 14px;
  height: 14px;
  flex: none;
  color: var(--accent-orange, #ff9f0a);
}
.away-banner-title {
  font-weight: 600;
  white-space: nowrap;
}
.away-banner-desc {
  min-width: 0;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.away-banner-spacer {
  flex: 1;
}
.away-banner-btn {
  flex: none;
  appearance: none;
  border: none;
  background: transparent;
  height: 26px;
  padding: 0 9px;
  border-radius: 7px;
  font: inherit;
  color: var(--accent);
  cursor: pointer;
  white-space: nowrap;
}
.away-banner-btn:hover {
  background: color-mix(in srgb, var(--accent) 12%, transparent);
}
.away-banner-btn.strong {
  font-weight: 600;
}
</style>
