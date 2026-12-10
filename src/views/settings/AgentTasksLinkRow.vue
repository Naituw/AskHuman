<script setup lang="ts">
// The way from a remote channel's page (the phone, an IM bot) to the one switch that lets them start
// Agent tasks on this computer, as a row. The switch itself is on the Agent tasks page, so there is one
// place to turn it on and read what it needs; here is only its state and the link. The row says more
// when the readiness list is already loaded and nothing can start.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useSettingsContext } from "./context";
import { isStartable } from "./readiness";
import SPill from "./shell/SPill.vue";
import SRow from "./shell/SRow.vue";

const { t } = useI18n();
const ctx = useSettingsContext();
const { supportsAgentTasks, taskReadiness, navigate } = ctx;
// The window renders its pages once the config has loaded.
const enabled = computed(() => ctx.config.value!.agentTasks.enabled);

/** On, yet nothing can start: only known once the readiness list was loaded (never probed here). */
const stuck = computed(
  () =>
    enabled.value &&
    taskReadiness.value.length > 0 &&
    !taskReadiness.value.some((item) => isStartable(item)),
);
</script>

<template>
  <SRow
    v-if="supportsAgentTasks"
    link
    :title="t('settings.agentTasks.title')"
    data-testid="agent-tasks-row"
    @click="navigate({ page: 'remote', child: 'tasks' })"
  >
    <template #desc>
      <span class="sx-line">{{
        enabled ? t("settings.agentTasks.channelOn") : t("settings.agentTasks.channelOff")
      }}</span>
      <span v-if="stuck" class="sx-line sx-sub-warn" data-testid="agent-tasks-stuck">{{
        t("settings.agentTasks.channelStuck")
      }}</span>
    </template>
    <SPill :tone="enabled ? 'ok' : 'muted'" dot flat>{{
      enabled ? t("settings.ui.remote.on") : t("settings.ui.remote.off")
    }}</SPill>
  </SRow>
</template>
