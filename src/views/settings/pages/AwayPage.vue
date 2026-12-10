<script setup lang="ts">
// Away mode: what this Mac shows while you are away (the desktop capsule and the welcome-back
// reminder exist on macOS only), when a question reaches the phone (every platform, now that the
// iOS channel is no longer experimental, docs/specs/ios-setup-experience.md §10.1), and how away
// mode is started and ended. Docs: docs/specs/special-replies.md D26.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useSettingsContext } from "../context";
import { AWAY_PUSH_PRESETS, alertAfterChoices, splitDuration } from "../iosAlertTiming";
import SGroup from "../shell/SGroup.vue";
import SPageHead from "../shell/SPageHead.vue";
import SRow from "../shell/SRow.vue";
import SSwitch from "../shell/SSwitch.vue";

const { t } = useI18n();
const ctx = useSettingsContext();
const { isMac, persist, goTo } = ctx;
// The window renders its pages once the config has loaded.
const config = computed(() => ctx.config.value!);
const away = computed(() => config.value.general.away);

const pushOptions = computed(() =>
  alertAfterChoices(away.value.pushAfterSecs, AWAY_PUSH_PRESETS).map((secs) => {
    if (secs === 0) return { secs, label: t("settings.away.pushNow") };
    const d = splitDuration(secs);
    const text = t("settings.away.pushIdle", {
      time: t(`settings.channels.ios.duration.${d.unit}`, { n: d.n }),
    });
    return {
      secs,
      label: AWAY_PUSH_PRESETS.includes(secs) ? text : t("settings.away.pushCustom", { value: text }),
    };
  }),
);
</script>

<template>
  <SPageHead :title="t('settings.ui.nav.away')" :sub="t('settings.ui.away.sub')" />

  <SGroup v-if="isMac" id="away-desktop" :title="t('settings.ui.away.desktop')" data-testid="away-card">
    <SRow
      id="away-capsule"
      :title="t('settings.away.capsule')"
      :desc="t('settings.ui.brief.capsule')"
      :tip="t('settings.away.capsuleHint')"
    >
      <SSwitch v-model="away.capsule" :label="t('settings.away.capsule')" testid="away-capsule" @change="persist" />
    </SRow>
    <SRow
      id="away-welcome-back"
      :title="t('settings.away.welcomeBack')"
      :desc="t('settings.ui.brief.welcomeBack')"
      :tip="t('settings.away.welcomeBackHint')"
    >
      <SSwitch
        v-model="away.welcomeBack"
        :label="t('settings.away.welcomeBack')"
        testid="away-welcome-back"
        @change="persist"
      />
    </SRow>
  </SGroup>

  <SGroup id="away-phone" :title="t('settings.ui.away.phone')">
    <SRow
      id="away-push-after"
      :title="t('settings.away.pushAfter')"
      :desc="t('settings.ui.brief.pushWait')"
      :tip="t('settings.away.pushHint')"
    >
      <select
        v-model.number="away.pushAfterSecs"
        class="select"
        data-testid="away-push-after"
        :aria-label="t('settings.away.pushAfter')"
        @change="persist"
      >
        <option v-for="option in pushOptions" :key="option.secs" :value="option.secs">{{ option.label }}</option>
      </select>
    </SRow>
    <SRow
      link
      :title="t('settings.ui.away.pushTimingLink')"
      :desc="t('settings.ui.away.pushTimingLinkSub')"
      data-testid="away-push-timing-link"
      @click="goTo('remote/ios#ios-timing')"
    />
  </SGroup>

  <SGroup id="away-howto" :title="t('settings.ui.away.howto')">
    <SRow :title="t('settings.ui.away.howStart')" :desc="t('settings.ui.away.howStartSub')" />
    <SRow :title="t('settings.ui.away.howEnd')" :desc="t('settings.ui.away.howEndSub')" />
  </SGroup>
</template>
