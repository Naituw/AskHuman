<script setup lang="ts">
// The Agents hub offers updates, links to shared behavior and each Agent, and the manual setup prompt.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import type { AgentId } from "../../../lib/types";
import BrandBadge from "../../setup/BrandBadge.vue";
import { agentTags } from "../agentCard";
import { useSettingsContext } from "../context";
import ManualPromptGroup from "../ManualPromptGroup.vue";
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
  modeLoading,
  updateSummary,
  updateAllBusy,
  updateAll,
  navigate,
  collaborationSummary,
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

  <SCallout v-if="modeLoading.size === 0 && updateSummary.total > 0" tone="warn" data-testid="update-overview">
    <strong>{{ t("settings.integration.updatesAvailable") }}</strong>
    {{ updateParts }}
    <template #action>
      <button class="btn btn-update" type="button" :disabled="updateAllBusy" data-testid="update-all" @click="updateAll">
        {{ t("settings.integration.updateAll") }}
      </button>
    </template>
  </SCallout>

  <SGroup>
    <SRow
      link
      :title="t('settings.ui.nav.behavior')"
      :desc="t('settings.ui.agents.behaviorDesc')"
      data-testid="agents-behavior-row"
      @click="navigate({ page: 'agents', child: 'behavior' })"
    >
      <template #lead><BrandBadge id="behavior" :label="t('settings.ui.nav.behavior')" size="row" /></template>
    </SRow>
  </SGroup>

  <SGroup id="agents-list" title="Agents">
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
      <span v-if="modeLoading.has(agent.id)" aria-busy="true">{{ t("common.loading") }}</span>
      <template v-else>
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
      </template>
    </SRow>
  </SGroup>

  <ManualPromptGroup />
</template>
