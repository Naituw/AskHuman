<script setup lang="ts">
// "Agent notes" row (Labs page): the switch for notes an Agent sends without waiting for an
// answer (`AskHuman --no-reply`). Off by default; with it off AskHuman behaves as it did before notes
// existed, so the Agents are not told about the option (docs/specs/agent-notes.md D24).
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useSettingsContext } from "./context";
import SInfo from "./shell/SInfo.vue";
import SRow from "./shell/SRow.vue";
import SSwitch from "./shell/SSwitch.vue";

const { t } = useI18n();
const ctx = useSettingsContext();
const { persist } = ctx;
// The page renders this row only once the config has loaded.
const config = computed(() => ctx.config.value!);
</script>

<template>
  <SRow id="agent-notes">
    <template #title>
      {{ t("settings.experimental.agentNotesTitle") }}
      <span class="sx-badge">{{ t("settings.ui.common.experimental") }}</span>
      <SInfo :text="t('settings.experimental.agentNotesDesc')" />
    </template>
    <SSwitch
      v-model="config.experimental.agentNotes"
      :label="t('settings.experimental.agentNotesTitle')"
      testid="agent-notes-switch"
      @change="persist"
    />
  </SRow>
  <SRow v-if="config.experimental.agentNotes" class="note-alert" :title="t('settings.experimental.noteAlert')"
    :tip="t('settings.experimental.noteAlertTip')">
    <SSwitch v-model="config.experimental.noteAlert" :label="t('settings.experimental.noteAlert')"
      testid="note-alert-switch" @change="persist" />
  </SRow>
</template>

<style scoped>
.note-alert { margin-inline-start: 16px; }
</style>
