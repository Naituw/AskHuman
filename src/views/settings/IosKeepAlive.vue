<script setup lang="ts">
// "Keep this Mac reachable": the global daemon lifecycle (`general.daemonLifecycle`) as one switch
// where the phone is set up, so the phone does not find this Mac offline. It is the General page's
// setting, not an iOS one, and "Allow creating Agent tasks" pins it on (docs/specs/ios-setup-experience.md §8).
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useSettingsContext } from "./context";
import SRow from "./shell/SRow.vue";
import SSwitch from "./shell/SSwitch.vue";

const { t } = useI18n();
const ctx = useSettingsContext();
const config = computed(() => ctx.config.value!);

const locked = computed(() => config.value.agentTasks.enabled);
const on = computed(() => locked.value || config.value.general.daemonLifecycle === "keepalive");

function toggle(checked: boolean) {
  void ctx.changeDaemonLifecycle(checked ? "keepalive" : "activity");
}
</script>

<template>
  <SRow
    id="ios-keepalive"
    :title="t('settings.channels.ios.keep.title')"
    :desc="locked ? t('settings.channels.ios.keep.locked') : undefined"
    :tip="locked ? undefined : t('settings.channels.ios.keep.desc')"
    data-testid="ios-keep-row"
  >
    <SSwitch
      :model-value="on"
      :disabled="locked"
      :label="t('settings.channels.ios.keep.title')"
      testid="ios-keep-switch"
      @change="toggle"
    />
  </SRow>
</template>
