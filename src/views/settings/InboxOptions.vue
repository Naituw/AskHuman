<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useSettingsContext } from "./context";
import SRow from "./shell/SRow.vue";
import SSwitch from "./shell/SSwitch.vue";
import SSeg from "./shell/SSeg.vue";

const { t } = useI18n();
const { config, persist } = useSettingsContext();
const options = computed(() => config.value!.experimental);
const styles = computed(() => [
  { value: "list" as const, label: t("settings.experimental.miniList") },
  { value: "card" as const, label: t("settings.experimental.miniCard") },
  { value: "line" as const, label: t("settings.experimental.miniLine") },
]);
</script>

<template>
  <SRow class="inbox-option" :title="t('settings.experimental.miniStyle')" :tip="t('settings.experimental.miniTip')">
    <SSeg v-model="options.inboxMiniStyle" :options="styles" :label="t('settings.experimental.miniStyle')" @change="persist" />
  </SRow>
  <SRow class="inbox-option" :title="t('settings.experimental.raiseOnAsk')" :tip="t('settings.experimental.raiseOnAskTip')">
    <SSwitch v-model="options.inboxRaiseOnAsk" :label="t('settings.experimental.raiseOnAsk')"
      testid="inbox-raise-on-ask" @change="persist" />
  </SRow>
</template>

<style scoped>
.inbox-option { margin-inline-start: 16px; flex-wrap: wrap; }
.inbox-option :deep(.sx-row-ctl) { max-width: 100%; }
.inbox-option :deep(.segmented) { flex-wrap: wrap; }
</style>
