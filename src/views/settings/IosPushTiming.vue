<script setup lang="ts">
// Push timing (docs/specs/ios-alert-timing.md): the wait before an unseen question is pushed to
// the phone, and how long this Mac has been idle so far.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useSettingsContext } from "./context";
import SGroup from "./shell/SGroup.vue";
import SRow from "./shell/SRow.vue";
import { injectIosChannel } from "./iosChannelContext";
import {
  ALERT_AFTER_PRESETS,
  alertAfterChoices,
  idleDuration,
  splitDuration,
  type SplitDuration,
} from "./iosAlertTiming";

const { t } = useI18n();
const { persist, goTo } = useSettingsContext();
const { ios, state } = injectIosChannel();

function durationText(d: SplitDuration): string {
  return t(`settings.channels.ios.duration.${d.unit}`, { n: d.n });
}

const alertAfterOptions = computed(() =>
  alertAfterChoices(ios.value.alertAfterSecs).map((secs) => {
    if (secs === 0) return { secs, label: t("settings.channels.ios.alertAfterNow") };
    const text = durationText(splitDuration(secs));
    return {
      secs,
      label: ALERT_AFTER_PRESETS.includes(secs)
        ? text
        : t("settings.channels.ios.alertAfterCustom", { value: text }),
    };
  }),
);

const macIdleText = computed(() => {
  const secs = state.value?.macIdleSecs;
  if (secs === undefined || secs === null) return "";
  return t("settings.channels.ios.macIdle", { time: durationText(idleDuration(secs)) });
});
</script>

<template>
  <SGroup id="ios-timing" :title="t('settings.channels.ios.alertTimingTitle')">
    <SRow
      class="ios-alert-after"
      :title="t('settings.channels.ios.alertAfterLabel')"
      :desc="t('settings.ui.brief.iosAlertAfter')"
      :tip="t('settings.channels.ios.alertAfterHint')"
    >
      <select
        v-model.number="ios.alertAfterSecs"
        class="select"
        :aria-label="t('settings.channels.ios.alertAfterLabel')"
        @change="persist"
      >
        <option v-for="option in alertAfterOptions" :key="option.secs" :value="option.secs">
          {{ option.label }}
        </option>
      </select>
    </SRow>
    <SRow
      link
      :title="t('settings.ui.ios.awayPushLabel')"
      :desc="t('settings.ui.ios.awayPushSub')"
      data-testid="ios-away-push-link"
      @click="goTo('away#away-push-after')"
    />
    <template v-if="macIdleText" #footer>
      <span class="ios-idle">{{ macIdleText }}</span>
    </template>
  </SGroup>
</template>
