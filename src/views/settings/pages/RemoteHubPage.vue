<script setup lang="ts">
// Remote control: the way a question or a task finds the person away from the computer. The channels
// (the phone app, the IM bots), each with its state and its own page; the one switch that lets them
// start Agent tasks; and how a question is delivered across the IM channels.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import BrandBadge from "../../setup/BrandBadge.vue";
import { channelTone } from "../../setup/channelDefs";
import { useSettingsContext } from "../context";
import { IM_CHANNEL_IDS } from "../nav";
import { routeLabel } from "../navLabels";
import SGroup from "../shell/SGroup.vue";
import SPageHead from "../shell/SPageHead.vue";
import SPill from "../shell/SPill.vue";
import SRow from "../shell/SRow.vue";
import SSwitch from "../shell/SSwitch.vue";

const { t } = useI18n();
const ctx = useSettingsContext();
const { persist, navigate, channelCardState, supportsAgentTasks } = ctx;
// The window renders its pages once the config has loaded.
const config = computed(() => ctx.config.value!);

const imRows = computed(() =>
  IM_CHANNEL_IDS.map((id) => {
    const state = channelCardState(id);
    return { id, name: routeLabel({ page: "remote", child: id }, t), state, tone: state && channelTone(state) };
  }),
);
</script>

<template>
  <SPageHead :title="t('settings.ui.nav.remote')" />

  <SGroup id="remote-channels" :title="t('settings.ui.remote.channels')">
    <SRow
      link
      :title="t('settings.channels.ios.title')"
      data-testid="remote-row-ios"
      @click="navigate({ page: 'remote', child: 'ios' })"
    >
      <template #lead><BrandBadge id="ios" :label="t('settings.channels.ios.title')" size="row" /></template>
      <SPill :tone="config.channels.ios.enabled ? 'ok' : 'muted'" dot flat>{{
        config.channels.ios.enabled ? t("settings.ui.remote.on") : t("settings.ui.remote.off")
      }}</SPill>
    </SRow>
    <SRow
      v-for="row in imRows"
      :key="row.id"
      link
      :title="row.name"
      :data-testid="`remote-row-${row.id}`"
      @click="navigate({ page: 'remote', child: row.id })"
    >
      <template #lead><BrandBadge :id="row.id" :label="row.name" size="row" /></template>
      <SPill v-if="row.id === 'feishu'" tone="info" flat>{{ t("settings.channels.recommendedBadge") }}</SPill>
      <SPill v-if="row.tone" :tone="row.tone" dot flat :data-testid="`channel-state-${row.id}`">{{
        t(`settings.channels.state.${row.state}`)
      }}</SPill>
      <span v-else aria-busy="true">…</span>
    </SRow>
  </SGroup>

  <SGroup v-if="supportsAgentTasks" id="remote-tasks" :title="t('settings.ui.remote.tasks')">
    <SRow
      link
      :title="t('settings.agentTasks.title')"
      data-testid="remote-row-tasks"
      @click="navigate({ page: 'remote', child: 'tasks' })"
    >
      <SPill :tone="config.agentTasks.enabled ? 'ok' : 'muted'" dot flat>{{
        config.agentTasks.enabled ? t("settings.ui.remote.on") : t("settings.ui.remote.off")
      }}</SPill>
    </SRow>
  </SGroup>

  <SGroup id="remote-delivery" :title="t('settings.ui.remote.delivery')">
    <SRow
      id="auto-activation"
      :title="t('settings.channels.autoActivationTitle')"
      :tip="t('settings.channels.autoActivationDesc')"
    >
      <SSwitch
        v-model="config.channels.autoActivation"
        :label="t('settings.channels.autoActivationTitle')"
        testid="auto-activation"
        @change="persist"
      />
    </SRow>
    <SRow
      id="auto-end-watch"
      :title="t('settings.channels.autoEndWatchTitle')"
      :tip="t('settings.channels.autoEndWatchDesc')"
      :disabled="!config.channels.autoActivation"
    >
      <SSwitch
        v-model="config.channels.autoEndWatch"
        :label="t('settings.channels.autoEndWatchTitle')"
        testid="auto-end-watch"
        :disabled="!config.channels.autoActivation"
        @change="persist"
      />
    </SRow>
  </SGroup>
</template>
