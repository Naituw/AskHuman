<script setup lang="ts">
// General: the look of the app, how it lives in the menu bar and in the background, and how much
// history it keeps. What concerns the question window is on its own page; what concerns being away
// is on its own too.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import type { DaemonLifecycleMode, MenuBarIconMode, ThemeMode, UiLanguage } from "../../../lib/types";
import { useSettingsContext } from "../context";
import LoginItemRow from "../LoginItemRow.vue";
import SPill from "../shell/SPill.vue";
import { usePreferenceStatus } from "../usePreferenceStatus";
import SGroup from "../shell/SGroup.vue";
import SPageHead from "../shell/SPageHead.vue";
import SRow from "../shell/SRow.vue";
import SSeg from "../shell/SSeg.vue";

const { t } = useI18n();
const ctx = useSettingsContext();
const { stateLabel, tone } = usePreferenceStatus();
const {
  changeTheme,
  changeLanguage,
  changeMenuBarIcon,
  changeDaemonLifecycle,
  changeHistoryLimit,
  changeTodoHistoryLimit,
  overLimit,
  cleanHistoryNow,
} = ctx;
// The window renders its pages once the config has loaded.
const config = computed(() => ctx.config.value!);
const showTodoSync = computed(() => Boolean(ctx.limits?.value.supportsTodoSync));

const themes = computed<{ value: ThemeMode; label: string }[]>(() => [
  { value: "system", label: t("settings.appearance.themeSystem") },
  { value: "light", label: t("settings.appearance.themeLight") },
  { value: "dark", label: t("settings.appearance.themeDark") },
]);
const menuBarModes = computed<{ value: MenuBarIconMode; label: string }[]>(() => [
  { value: "off", label: t("settings.menuBar.off") },
  { value: "active", label: t("settings.menuBar.active") },
  { value: "always", label: t("settings.menuBar.always") },
]);
// "Agent tasks" need the background process to stay up, so the choice is locked while they are on;
// the row says why instead of letting a click silently do nothing.
const lifecycleModes = computed<{ value: DaemonLifecycleMode; label: string; disabled: boolean }[]>(() => [
  {
    value: "activity",
    label: t("settings.experimental.daemonLifecycleActivity"),
    disabled: config.value.agentTasks.enabled,
  },
  {
    value: "keepalive",
    label: t("settings.experimental.daemonLifecycleKeepalive"),
    disabled: config.value.agentTasks.enabled,
  },
]);
</script>

<template>
  <SPageHead :title="t('settings.ui.nav.general')" />

  <SGroup id="appearance" :title="t('settings.appearance.title')">
    <SRow id="theme" :title="t('settings.appearance.theme')">
      <SSeg
        :model-value="config.general.theme"
        :options="themes"
        :label="t('settings.appearance.theme')"
        @change="changeTheme"
      />
    </SRow>
    <SRow id="language" :title="t('settings.appearance.language')">
      <select
        class="select"
        :value="config.general.language"
        :aria-label="t('settings.appearance.language')"
        @change="changeLanguage(($event.target as HTMLSelectElement).value as UiLanguage)"
      >
        <option value="auto">{{ t("settings.appearance.languageSystem") }}</option>
        <option value="en">English</option>
        <option value="zh">简体中文</option>
      </select>
    </SRow>
  </SGroup>

  <SGroup id="background" :title="t('settings.ui.general.background')">
    <SRow id="menu-bar-icon" :title="t('settings.menuBar.icon')" :tip="t('settings.menuBar.hint')">
      <SSeg
        :model-value="config.general.menuBarIcon"
        :options="menuBarModes"
        :label="t('settings.menuBar.icon')"
        @change="changeMenuBarIcon"
      />
    </SRow>
    <LoginItemRow />
    <SRow
      id="daemon-lifecycle"
      :title="t('settings.experimental.daemonLifecycleTitle')"
      :desc="config.agentTasks.enabled ? t('settings.ui.brief.daemonLocked') : undefined"
      :tip="t('settings.experimental.daemonLifecycleHint')"
    >
      <SSeg
        :model-value="config.general.daemonLifecycle"
        :options="lifecycleModes"
        :label="t('settings.experimental.daemonLifecycleLabel')"
        @change="changeDaemonLifecycle"
      />
    </SRow>
  </SGroup>

  <SGroup id="history" :title="t('settings.history.title')">
    <SRow id="history-limit" :title="t('settings.history.limit')" :tip="t('settings.history.limitHint')">
      <input
        class="input num"
        type="number"
        min="0"
        step="1"
        :value="config.general.historyLimit"
        :aria-label="t('settings.history.limit')"
        @change="changeHistoryLimit(Number(($event.target as HTMLInputElement).value))"
      />
    </SRow>
    <SRow v-if="overLimit" :title="t('settings.history.overLimit')">
      <button class="btn" type="button" @click="cleanHistoryNow">{{ t("settings.history.cleanNow") }}</button>
    </SRow>
    <SRow id="todo-history-limit" :title="t('settings.history.todoLimit')" :tip="t('settings.history.todoLimitHint')">
      <input
        class="input num"
        type="number"
        min="0"
        step="1"
        :value="config.general.todoHistoryLimit"
        :aria-label="t('settings.history.todoLimit')"
        @change="changeTodoHistoryLimit(Number(($event.target as HTMLInputElement).value))"
      />
    </SRow>
  </SGroup>

  <SGroup id="preference-sync">
    <SRow link :title="t('settings.preferenceSync')" @click="ctx.navigate({page: 'general', child: 'preference-sync'})">
      <SPill :tone="tone" dot flat>{{ stateLabel }}</SPill>
    </SRow>
    <SRow
      v-if="showTodoSync"
      id="todo-sync"
      link
      :title="t('settings.experimental.todoSync.title')"
      @click="ctx.navigate({ page: 'general', child: 'todo-sync' })"
    />
  </SGroup>
</template>
