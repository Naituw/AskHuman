<script setup lang="ts">
// Agents: the one place that sees all of them. What is out of date across every Agent (with an
// "Update all"), the collaboration style that Agents without their own use, whether Agents name their
// conversations, the list of Agents (each opens its own page), and the prompt to paste into an Agent
// that is set up by hand.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import type { AgentId } from "../../../lib/types";
import BrandBadge from "../../setup/BrandBadge.vue";
import { agentTags } from "../agentCard";
import CollaborationStyleEditor from "../CollaborationStyleEditor.vue";
import { useSettingsContext } from "../context";
import ManualPromptGroup from "../ManualPromptGroup.vue";
import SessionTitleCard from "../SessionTitleCard.vue";
import SCallout from "../shell/SCallout.vue";
import SGroup from "../shell/SGroup.vue";
import SPageHead from "../shell/SPageHead.vue";
import SPill from "../shell/SPill.vue";
import SRow from "../shell/SRow.vue";

const { t } = useI18n();
const ctx = useSettingsContext();
const {
  AGENTS,
  modes,
  modeReadError,
  piVersionLoading,
  integrationLoading,
  updateSummary,
  updateAllBusy,
  updateAll,
  navigate,
  collabBusy,
  collabError,
  collabDefaults,
  collabMessage,
  collabResults,
  collaborationSummary,
  saveAgentCollaborationStyle,
  retryCollaborationStyle,
} = ctx;
// The window renders its pages once the config has loaded.
const config = computed(() => ctx.config.value!);

function tagsOf(id: AgentId) {
  return agentTags({
    id,
    status: modes.value[id],
    readError: modeReadError.value[id] === true,
    versionLoading: id === "pi" && piVersionLoading.value,
  });
}

/** An Agent that follows the default style says nothing; one that has its own style says which. */
function ownStyleLine(id: AgentId): string | undefined {
  if (modes.value[id].mode === "none" || modeReadError.value[id]) return undefined;
  if (!config.value.general.agentCollaborationStyles?.[id]?.style) return undefined;
  return t("settings.integration.collabSummary", { style: collaborationSummary(id) });
}

/** "Rules ×2 · Hook ×1": what the updates are made of. */
const updateParts = computed(() => {
  const s = updateSummary.value;
  const parts: string[] = [];
  if (s.rule > 0) parts.push(`${t("settings.integration.rulesLabel")} ×${s.rule}`);
  if (s.hook > 0) parts.push(`${t("settings.integration.hookLabel")} ×${s.hook}`);
  if (s.mcp > 0) parts.push(`${t("settings.integration.mcpConfigLabel")} ×${s.mcp}`);
  if (s.profiles > 0) parts.push(`${t("settings.integration.profiles.title")} ×${s.profiles}`);
  return parts.join(" · ");
});
</script>

<template>
  <SPageHead :title="t('settings.ui.nav.agents')" />

  <SCallout v-if="!integrationLoading && updateSummary.total > 0" tone="warn" data-testid="update-overview">
    <strong>{{ t("settings.integration.updatesAvailable") }}</strong>
    {{ updateParts }}
    <template #action>
      <button class="btn btn-update" type="button" :disabled="updateAllBusy" data-testid="update-all" @click="updateAll">
        {{ t("settings.integration.updateAll") }}
      </button>
    </template>
  </SCallout>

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

  <SessionTitleCard />

  <SGroup id="agents-list" title="Agents">
    <div v-if="integrationLoading" class="settings-section-loading">
      <span class="permission-state-spinner" aria-hidden="true"></span>
      <p>{{ t("common.loading") }}</p>
    </div>
    <template v-else>
      <SRow
        v-for="agent in AGENTS"
        :key="agent.id"
        link
        :title="agent.title"
        :desc="ownStyleLine(agent.id)"
        :data-testid="`agent-row-${agent.id}`"
        @click="navigate({ page: 'agents', child: agent.id })"
      >
        <template #lead><BrandBadge :id="agent.id" :label="agent.title" size="row" /></template>
        <SPill v-if="modes[agent.id].mode !== 'none' && !modeReadError[agent.id]" tone="muted" flat>{{
          modes[agent.id].mode === "mcp" ? t("settings.integration.modeMcp") : t("settings.integration.modeCli")
        }}</SPill>
        <SPill v-if="tagsOf(agent.id).length === 0" tone="muted" dot flat>{{
          t("settings.integration.modeNone")
        }}</SPill>
        <SPill
          v-for="tag in tagsOf(agent.id)"
          :key="tag.key"
          :tone="tag.tone"
          dot
          flat
          :data-testid="`agent-tag-${agent.id}-${tag.key}`"
        >
          {{ t(`settings.integration.tag.${tag.key}`) }}
        </SPill>
      </SRow>
    </template>
  </SGroup>

  <ManualPromptGroup />
</template>
