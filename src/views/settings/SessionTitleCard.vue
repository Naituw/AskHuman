<script setup lang="ts">
// "Session titles" group on the Agents page: the master switch that lets Agents name their
// conversations, the two places a title is mirrored to (the terminal around the Agent, the Agent's own
// interface), and the title history. A change to the master switch rewrites the Agents' instructions,
// so the group says how that went and offers a retry for an Agent it could not reach.
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import { useSettingsContext } from "./context";
import SCallout from "./shell/SCallout.vue";
import SGroup from "./shell/SGroup.vue";
import SRow from "./shell/SRow.vue";
import SSwitch from "./shell/SSwitch.vue";

const { t } = useI18n();
const ctx = useSettingsContext();
const {
  AGENTS,
  sessionTitle,
  sessionTitleBusy,
  sessionTitleError,
  sessionTitleMessage,
  sessionTitleResults,
  saveSessionTitle,
  retrySessionTitle,
  clearSessionTitles,
} = ctx;

const failures = computed(() => sessionTitleResults.value.filter((result) => result.error));
const agentName = (id: string) => AGENTS.find((agent) => agent.id === id)?.title ?? id;

// Clearing is destructive, so it asks once on the row itself.
const confirmingClear = ref(false);
async function clear() {
  confirmingClear.value = false;
  await clearSessionTitles();
}
</script>

<template>
  <SGroup id="session-title" :title="t('settings.sessionTitle.title')">
    <SRow id="session-title-enabled" :title="t('settings.sessionTitle.enabledTitle')" :tip="t('settings.sessionTitle.enabledTip')">
      <SSwitch
        :model-value="sessionTitle.enabled"
        :disabled="sessionTitleBusy"
        :label="t('settings.sessionTitle.enabledTitle')"
        testid="session-title-enabled-switch"
        @change="(value: boolean) => saveSessionTitle((draft) => (draft.enabled = value))"
      />
    </SRow>
    <SRow
      id="session-title-terminal"
      :title="t('settings.sessionTitle.terminalTitle')"
      :tip="t('settings.sessionTitle.terminalTip')"
      :disabled="!sessionTitle.enabled"
    >
      <SSwitch
        :model-value="sessionTitle.syncTerminal"
        :disabled="sessionTitleBusy || !sessionTitle.enabled"
        :label="t('settings.sessionTitle.terminalTitle')"
        testid="session-title-terminal-switch"
        @change="(value: boolean) => saveSessionTitle((draft) => (draft.syncTerminal = value))"
      />
    </SRow>
    <SRow
      id="session-title-native"
      :title="t('settings.sessionTitle.nativeTitle')"
      :tip="t('settings.sessionTitle.nativeTip')"
      :disabled="!sessionTitle.enabled"
    >
      <SSwitch
        :model-value="sessionTitle.syncNative"
        :disabled="sessionTitleBusy || !sessionTitle.enabled"
        :label="t('settings.sessionTitle.nativeTitle')"
        testid="session-title-native-switch"
        @change="(value: boolean) => saveSessionTitle((draft) => (draft.syncNative = value))"
      />
    </SRow>
    <SRow id="session-title-history" :title="t('settings.sessionTitle.historyTitle')" :tip="t('settings.sessionTitle.historyTip')">
      <SSwitch
        :model-value="sessionTitle.recordHistory"
        :disabled="sessionTitleBusy"
        :label="t('settings.sessionTitle.historyTitle')"
        testid="session-title-history-switch"
        @change="(value: boolean) => saveSessionTitle((draft) => (draft.recordHistory = value))"
      />
    </SRow>
    <SRow id="session-title-clear" :title="t('settings.sessionTitle.clearTitle')" :desc="t('settings.sessionTitle.clearDesc')">
      <template v-if="confirmingClear">
        <button class="btn" type="button" data-testid="session-title-clear-cancel" @click="confirmingClear = false">
          {{ t("settings.sessionTitle.clearCancel") }}
        </button>
        <button class="btn btn-danger" type="button" data-testid="session-title-clear-confirm" @click="clear">
          {{ t("settings.sessionTitle.clearConfirm") }}
        </button>
      </template>
      <button v-else class="btn" type="button" data-testid="session-title-clear" @click="confirmingClear = true">
        {{ t("settings.sessionTitle.clear") }}
      </button>
    </SRow>
  </SGroup>
  <SCallout v-if="sessionTitleError" tone="err" data-testid="session-title-error">{{ sessionTitleError }}</SCallout>
  <SCallout
    v-for="failure in failures"
    :key="failure.agent"
    tone="warn"
    :data-testid="`session-title-failure-${failure.agent}`"
  >
    {{ t("settings.sessionTitle.applyFailed", { agent: agentName(failure.agent), error: failure.error }) }}
    <template #action>
      <button class="btn" type="button" :disabled="sessionTitleBusy" data-testid="session-title-retry" @click="retrySessionTitle">
        {{ t("settings.sessionTitle.retry") }}
      </button>
    </template>
  </SCallout>
  <SCallout v-if="sessionTitleMessage && !sessionTitleError && failures.length === 0" tone="ok" data-testid="session-title-message">
    {{ sessionTitleMessage }}
  </SCallout>
</template>
