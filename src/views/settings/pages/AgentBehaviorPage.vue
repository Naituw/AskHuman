<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import AgentCollaborationCard from "../AgentCollaborationCard.vue";
import AgentNotesCard from "../AgentNotesCard.vue";
import CollaborationStyleEditor from "../CollaborationStyleEditor.vue";
import { useSettingsContext } from "../context";
import SessionTitleCard from "../SessionTitleCard.vue";
import SGroup from "../shell/SGroup.vue";
import SPageHead from "../shell/SPageHead.vue";

const { t } = useI18n();
const ctx = useSettingsContext();
const {
  collabBusy,
  collabError,
  collabDefaults,
  collabMessage,
  collabResults,
  saveAgentCollaborationStyle,
  retryCollaborationStyle,
} = ctx;
const config = computed(() => ctx.config.value!);
</script>

<template>
  <SPageHead :title="t('settings.ui.nav.behavior')" />

  <SGroup>
    <CollaborationStyleEditor
      :general="config.general"
      :defaults="collabDefaults"
      :busy="collabBusy.default"
      :error="collabError.default"
      :message="collabMessage.default"
      :results="collabResults.default"
      @save="(style, text) => saveAgentCollaborationStyle(null, style, text)"
      @retry="retryCollaborationStyle"
    />
  </SGroup>

  <SGroup id="agent-notes-group">
    <AgentNotesCard />
  </SGroup>

  <SessionTitleCard />

  <AgentCollaborationCard />
</template>
