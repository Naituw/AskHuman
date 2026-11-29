<script setup lang="ts">
// "Agent notes" card (experimental tab): the switch for notes an Agent sends without waiting for an
// answer (`AskHuman --async`). Off by default; with it off AskHuman behaves as it did before notes
// existed, so the Agents are not told about the option (docs/specs/agent-notes.md D24).
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useSettingsContext } from "./context";

const { t } = useI18n();
const ctx = useSettingsContext();
const { persist } = ctx;
// The parent renders this tab only once the config has loaded.
const config = computed(() => ctx.config.value!);
</script>

<template>
  <div class="card">
    <div class="row">
      <p class="card-title">{{ t("settings.experimental.agentNotesTitle") }}</p>
      <span class="spacer"></span>
      <label class="switch">
        <input
          type="checkbox"
          data-testid="agent-notes-switch"
          v-model="config.experimental.agentNotes"
          @change="persist"
        />
        <span class="track"></span>
      </label>
    </div>
    <p class="card-desc">{{ t("settings.experimental.agentNotesDesc") }}</p>
  </div>
</template>
