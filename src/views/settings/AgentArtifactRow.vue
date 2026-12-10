<script setup lang="ts">
// One file AskHuman writes for an Agent (its rules, its timeout hook, its MCP config) as a row: the
// name, whether it is installed, where it is, and what can be done with it (bring it up to date, open
// it). Used by the Agent page for each such file.
import { useI18n } from "vue-i18n";
import type { AgentId } from "../../lib/types";
import { useSettingsContext } from "./context";
import SPill from "./shell/SPill.vue";
import SRow from "./shell/SRow.vue";

type ArtifactKind = "rule" | "hook" | "mcp";

const props = defineProps<{
  agent: AgentId;
  kind: ArtifactKind;
  title: string;
  installed: boolean;
  needsUpdate?: boolean;
  /** Where the file is; shown under the name. */
  path?: string;
  /** Lines of explanation under the name. */
  hints?: string[];
  /** The long print of the file, shown by the "i" after the name. */
  tip?: string;
  id?: string;
}>();

const { t } = useI18n();
const { modeBusy, updateArtifact, openMenuKey, toggleOpenMenu, revealFile, openFile, revealLabel } =
  useSettingsContext();
</script>

<template>
  <SRow :id="id" class="agent-row" :title="title" :tip="tip">
    <template v-if="(hints && hints.length > 0) || path" #desc>
      <span v-for="hint in hints" :key="hint" class="sx-line">{{ hint }}</span>
      <span v-if="path" class="sx-line sx-path">{{ path }}</span>
    </template>
    <SPill :tone="installed ? 'ok' : 'muted'" dot flat>{{
      installed ? t("settings.integration.installed") : t("settings.integration.notInstalled")
    }}</SPill>
    <button
      v-if="needsUpdate"
      class="btn btn-update"
      type="button"
      :disabled="modeBusy[agent]"
      @click="updateArtifact(agent, kind)"
    >
      <span class="dot-update"></span>{{ t("settings.integration.update") }}
    </button>
    <div v-if="installed" class="menu-wrap">
      <button class="btn" type="button" @click.stop="toggleOpenMenu(`${props.agent}:${props.kind}`)">
        {{ t("settings.integration.openFile") }}
      </button>
      <div v-if="openMenuKey === `${props.agent}:${props.kind}`" class="menu-pop">
        <button class="menu-item" type="button" @click="revealFile(agent, kind)">{{ revealLabel }}</button>
        <button class="menu-item" type="button" @click="openFile(agent, kind)">
          {{ t("settings.integration.openFileAction") }}
        </button>
      </div>
    </div>
  </SRow>
</template>
