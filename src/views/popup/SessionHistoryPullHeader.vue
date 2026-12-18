<script setup lang="ts">
// Overlay pull-at-top indicator mounted inside `.popup-main` (never alters `.content` scrollHeight):
// renders a unified 20px history clock whose own outer circle draws CCW in accent blue with the
// leading arrowhead closing into the complete AskHuman history icon at 100%, paired with a
// fixed-width stacked grid label slot so switching text at 100% causes 0px horizontal shift.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import type { PullDevice } from "./useSessionHistoryPull";

const ARC_CIRCUMFERENCE = 53.41;

const props = defineProps<{
  visible: boolean;
  armed: boolean;
  progress: number;
  opacity: number;
  visualY: number;
  device: PullDevice;
  older: boolean;
  stageTopPx: number;
}>();

const { t } = useI18n();

const idleText = computed(() => {
  if (props.device === "mouse") {
    return props.older ? t("popup.sessionHistory.wheelOlderIdle") : t("popup.sessionHistory.wheelIdle");
  }
  return props.older ? t("popup.sessionHistory.pullOlderIdle") : t("popup.sessionHistory.pullIdle");
});

const armedText = computed(() => {
  if (props.device === "mouse") {
    return props.older ? t("popup.sessionHistory.wheelOlderArmed") : t("popup.sessionHistory.wheelArmed");
  }
  return props.older ? t("popup.sessionHistory.pullOlderArmed") : t("popup.sessionHistory.pullArmed");
});

const indicatorStyle = computed(() => ({
  "--sh-pull-opacity": props.opacity.toFixed(2),
  "--sh-pull-offset": `${(props.visualY / 2 - 7).toFixed(1)}px`,
  "--sh-pull-hr-dash": (ARC_CIRCUMFERENCE * (1 - props.progress)).toFixed(2),
  "--sh-pull-turn": `${(-360 * props.progress).toFixed(1)}deg`,
  "--sh-pull-lead-opacity": Math.min(1, props.progress * 6).toFixed(2),
}));
</script>

<template>
  <div
    class="sh-pull-stage"
    :style="{ top: `${stageTopPx}px` }"
    aria-hidden="true"
    data-find-skip
  >
    <div
      class="sh-pull-indicator"
      :class="{ 'is-visible': visible, 'is-armed': armed }"
      :style="indicatorStyle"
    >
      <span class="sh-pull-icon">
        <svg class="sh-pull-hr-svg" viewBox="0 0 24 24">
          <circle class="sh-pull-hr-track" cx="12" cy="12" r="8.5" />
          <path class="sh-pull-hr-arc" d="M 12 3.5 A 8.5 8.5 0 1 0 12.01 3.5" />
          <path class="sh-pull-hr-lead" d="M 14.3 1.6 L 11.4 3.5 L 14.3 5.4" />
          <path class="sh-pull-hr-hands" d="M 12 8.1 L 12 12 L 14.6 13.6" />
        </svg>
      </span>
      <span class="sh-pull-label-slot">
        <span class="sh-pull-label-idle">{{ idleText }}</span>
        <span class="sh-pull-label-armed">{{ armedText }}</span>
      </span>
    </div>
  </div>
</template>
