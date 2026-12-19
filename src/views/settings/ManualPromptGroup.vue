<script setup lang="ts">
// Manual integration: the reference prompt to paste into an Agent that is not set up automatically
// (CLI or MCP variant, for one Agent or for any), and the MCP configuration examples. On an Agent's
// page the prompt is that Agent's own (it carries the collaboration style chosen for it).
import { computed, onMounted } from "vue";
import { useI18n } from "vue-i18n";
import type { AgentId } from "../../lib/types";
import { useSettingsContext } from "./context";
import SGroup from "./shell/SGroup.vue";
import SInfo from "./shell/SInfo.vue";
import SRow from "./shell/SRow.vue";
import SSeg from "./shell/SSeg.vue";

const props = defineProps<{ agent?: AgentId }>();
const { t } = useI18n();
const {
  prompt,
  promptCopied,
  promptVariant,
  promptSupportsCli,
  promptSupportsMcp,
  setPromptAgent,
  setPromptVariant,
  copyPrompt,
  mcpExampleJson,
  mcpExampleToml,
  mcpJsonCopied,
  mcpTomlCopied,
  copyMcpExample,
} = useSettingsContext();

onMounted(() => setPromptAgent(props.agent ?? ""));

const variants = computed<{ value: "cli" | "mcp"; label: string; disabled: boolean }[]>(() => [
  { value: "cli", label: t("settings.integration.modeCli"), disabled: promptSupportsCli.value === false },
  { value: "mcp", label: t("settings.integration.modeMcp"), disabled: promptSupportsMcp.value === false },
]);
</script>

<template>
  <SGroup id="manual-integration">
    <template #title>
      {{ t("settings.integration.manualTitle") }}
      <SInfo :text="t('settings.integration.manualLifecycleHint')" />
    </template>
    <SRow id="manual-prompt" :title="t('settings.integration.promptTitle')" :tip="t('settings.integration.brief.promptTip')">
      <SSeg
        :model-value="promptVariant"
        :options="variants"
        :label="t('settings.integration.promptTitle')"
        @change="setPromptVariant"
      />
      <button class="btn" type="button" :disabled="!prompt" @click="copyPrompt">
        {{ promptCopied ? t("settings.integration.copied") : t("settings.integration.copy") }}
      </button>
      <template #below>
        <pre class="code-area">{{ prompt }}</pre>
      </template>
    </SRow>
    <template v-if="promptVariant === 'mcp'">
      <SRow :title="t('settings.integration.mcpExampleJson')" :tip="t('settings.integration.mcpExampleHint')">
        <button class="btn" type="button" @click="copyMcpExample('json')">
          {{ mcpJsonCopied ? t("settings.integration.copied") : t("settings.integration.copy") }}
        </button>
        <template #below>
          <pre class="code-area">{{ mcpExampleJson }}</pre>
          <p class="sx-row-sub">{{ t("settings.integration.mcpTimeoutNote") }}</p>
        </template>
      </SRow>
      <SRow :title="t('settings.integration.mcpExampleToml')">
        <button class="btn" type="button" @click="copyMcpExample('toml')">
          {{ mcpTomlCopied ? t("settings.integration.copied") : t("settings.integration.copy") }}
        </button>
        <template #below>
          <pre class="code-area">{{ mcpExampleToml }}</pre>
        </template>
      </SRow>
    </template>
  </SGroup>
</template>
