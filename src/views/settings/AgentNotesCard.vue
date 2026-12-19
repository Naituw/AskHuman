<script setup lang="ts">
// Agents → Behavior. Notes are on by default, with question-level alerts as a separate opt-in.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useSettingsContext } from "./context";
import SRow from "./shell/SRow.vue";
import SSwitch from "./shell/SSwitch.vue";

const { t } = useI18n();
const ctx = useSettingsContext();
const { persist } = ctx;
// The page renders this row only once the config has loaded.
const config = computed(() => ctx.config.value!);
</script>

<template>
  <SRow id="agent-notes" :title="t('settings.experimental.agentNotesTitle')" :tip="t('settings.experimental.agentNotesDesc')">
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
