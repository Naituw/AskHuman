<script setup lang="ts">
// One Agent's page: how it is integrated (CLI, MCP or not at all), what AskHuman installed for it and
// which capabilities are on, how a new task of it starts, what only this Agent has, and how it
// collaborates. Everything the Agent's folded card used to hold, laid out in groups.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import type { AgentId, AgentMode } from "../../../lib/types";
import BrandBadge from "../../setup/BrandBadge.vue";
import { agentTags, hasDetails, type AgentCardInput } from "../agentCard";
import AgentArtifactRow from "../AgentArtifactRow.vue";
import AgentCapabilityRow from "../AgentCapabilityRow.vue";
import AgentProfilesSection from "../AgentProfilesSection.vue";
import AntigravityDesktopSettings from "../AntigravityDesktopSettings.vue";
import CodexDesktopSettings from "../CodexDesktopSettings.vue";
import CollaborationStyleEditor from "../CollaborationStyleEditor.vue";
import { useSettingsContext } from "../context";
import CursorDesktopSettings from "../CursorDesktopSettings.vue";
import CursorMaxCard from "../CursorMaxCard.vue";
import ManualPromptGroup from "../ManualPromptGroup.vue";
import PermissionRulesCard from "../PermissionRulesCard.vue";
import SAdvanced from "../shell/SAdvanced.vue";
import SCallout from "../shell/SCallout.vue";
import SGroup from "../shell/SGroup.vue";
import SPageHead from "../shell/SPageHead.vue";
import SPill from "../shell/SPill.vue";
import SRow from "../shell/SRow.vue";
import SSeg from "../shell/SSeg.vue";

const { t } = useI18n();
const ctx = useSettingsContext();
const {
  isMac,
  supportsAgentTasks,
  route,
  AGENTS,
  modes,
  modeReadError,
  piVersionLoading,
  integrationLoading,
  modeBusy,
  modeMessage,
  modeError,
  refreshMode,
  setMode,
  toggleDelegated,
  toggleStop,
  toggleAskQuestion,
  togglePermission,
  toggleLifecycle,
  permissionBlockedText,
  updateArtifact,
  openMenuKey,
  closeOpenMenu,
  collabBusy,
  collabError,
  collabDefaults,
  collabMessage,
  collabResults,
  saveAgentCollaborationStyle,
  retryCollaborationStyle,
  addProfile,
  toggleProfile,
  removeProfile,
  syncProfile,
  dismissDiscoveredProfile,
  revealProfile,
} = ctx;
// The window renders its pages once the config has loaded.
const config = computed(() => ctx.config.value!);

const id = computed(() => route.value.child as AgentId);
const meta = computed(() => AGENTS.find((agent) => agent.id === id.value)!);
const status = computed(() => modes.value[id.value]);
const readError = computed(() => modeReadError.value[id.value] === true);
const busy = computed(() => modeBusy.value[id.value]);

const cardInput = computed<AgentCardInput>(() => ({
  id: id.value,
  status: status.value,
  readError: readError.value,
  versionLoading: id.value === "pi" && piVersionLoading.value,
}));
const tags = computed(() => agentTags(cardInput.value));
/** An integrated Agent has the rows AskHuman installed; one that is not has only its mode switch. */
const integrated = computed(() => hasDetails(cardInput.value));

const modeOptions = computed(() => {
  const agent = meta.value;
  const recommended = t("settings.integration.recommendedTag");
  const options: { value: AgentMode; label: string; tag?: string }[] = [];
  if (agent.hasCli) {
    options.push({
      value: "cli",
      label: t("settings.integration.modeCli"),
      tag: agent.recommended === "cli" ? recommended : undefined,
    });
  }
  if (agent.hasMcp) {
    options.push({
      value: "mcp",
      label: t("settings.integration.modeMcp"),
      tag: agent.recommended === "mcp" ? recommended : undefined,
    });
  }
  options.push({ value: "none", label: t("settings.integration.modeNone") });
  return options;
});

const instructionTitle = computed(() => {
  switch (meta.value.instructionKind) {
    case "skill":
      return t("settings.integration.skillLabel");
    case "hook":
      return t("settings.integration.protocolLabel");
    default:
      return t("settings.integration.rulesLabel");
  }
});
// What a row says in one line sits under its name; the longer print is behind the "i" after the name.
const instructionTip = computed(() => {
  switch (id.value) {
    case "cursor":
      return t("settings.integration.cursorRulesHint");
    case "grok":
      return t("settings.integration.grokSkillHint");
    case "codex":
      return t("settings.integration.codexProtocolHint");
    default:
      return undefined;
  }
});
const stopBrief = computed(() => {
  if (id.value === "grok") return t("settings.integration.brief.stopGrok");
  if (id.value === "antigravity") return t("settings.integration.brief.stopAntigravity");
  return t("settings.integration.brief.stop");
});
const stopTip = computed(() => {
  if (id.value === "grok") return t("settings.integration.stopGrokHint");
  if (id.value === "antigravity") return t("settings.integration.stopAntigravityHint");
  return t("settings.integration.stopHint");
});
const permissionTip = computed(
  () =>
    `${t(id.value === "claude" ? "settings.integration.permissionClaudeHint" : "settings.integration.permissionCodexHint")} ${t("settings.integration.permissionInflightHint")}`,
);
const lifecycleState = computed(() => {
  const lifecycle = status.value.lifecycle;
  if (!lifecycle.supported) return "unsupported" as const;
  return lifecycle.installed ? ("configured" as const) : ("notConfigured" as const);
});
const piVersionMessage = computed(() =>
  status.value.agentVersion
    ? t("settings.integration.piVersionUnsupported", {
        version: status.value.agentVersion,
        minimum: status.value.minimumVersion,
      })
    : t("settings.integration.piVersionMissing", { minimum: status.value.minimumVersion }),
);
</script>

<template>
  <div v-if="openMenuKey" class="menu-backdrop" @click="closeOpenMenu"></div>

  <SPageHead :title="meta.title">
    <template #lead><BrandBadge :id="meta.id" :label="meta.title" size="detail" /></template>
    <template #status>
      <SPill
        v-for="tag in tags"
        :key="tag.key"
        :tone="tag.tone"
        dot
        flat
        :data-testid="`agent-tag-${meta.id}-${tag.key}`"
      >
        {{ t(`settings.integration.tag.${tag.key}`) }}
      </SPill>
    </template>
  </SPageHead>

  <SCallout v-if="modeMessage[meta.id]" :tone="modeError[meta.id] ? 'err' : 'ok'" data-testid="agent-result">
    {{ modeMessage[meta.id] }}
  </SCallout>
  <SCallout
    v-if="meta.id === 'antigravity' && !readError && status.hostPluginDisabled"
    tone="err"
    data-testid="antigravity-plugin-disabled"
  >
    {{ t("settings.integration.antigravityPluginDisabled") }}
  </SCallout>
  <SCallout
    v-else-if="meta.id === 'antigravity' && !readError && status.mcpGrant === false"
    tone="info"
    data-testid="antigravity-grant-hint"
  >
    {{ t("settings.integration.antigravityGrantHint") }}
  </SCallout>
  <SCallout v-if="meta.id === 'pi' && integrated && !piVersionLoading && !status.versionSupported" tone="err">
    {{ piVersionMessage }}
  </SCallout>
  <SCallout v-if="meta.id === 'codex' && integrated && !status.versionSupported" tone="err">
    {{
      t("settings.integration.codexVersionUnsupported", {
        version: status.agentVersion ?? "",
        minimum: status.minimumVersion ?? "",
      })
    }}
  </SCallout>
  <SCallout
    v-if="!readError && status.mode === 'none' && status.lifecycle.cleanupRequired"
    :id="`lifecycle-${meta.id}`"
    tone="warn"
  >
    {{ t("settings.integration.lifecycleCleanupHint") }}
    <template #action>
      <button class="btn btn-update" type="button" :disabled="busy" @click="updateArtifact(meta.id, 'hook')">
        {{ t("settings.integration.update") }}
      </button>
    </template>
  </SCallout>

  <SGroup v-if="integrationLoading">
    <div class="settings-section-loading">
      <span class="permission-state-spinner" aria-hidden="true"></span>
      <p>{{ t("common.loading") }}</p>
    </div>
  </SGroup>

  <template v-else>
    <SGroup :id="`integration-${meta.id}`" :title="t('settings.ui.agent.integration')">
      <SRow :title="t('settings.ui.agent.mode')">
        <button v-if="readError" type="button" class="btn" @click="refreshMode(meta.id)">
          {{ t("settings.integration.retryStatus") }}
        </button>
        <SSeg
          v-else
          :model-value="status.mode"
          :options="modeOptions"
          :label="t('settings.ui.agent.mode')"
          :disabled="busy"
          @change="(mode: AgentMode) => setMode(meta.id, mode)"
        />
      </SRow>
    </SGroup>

    <!-- What AskHuman installed, with the options most people never touch folded at the end of the same
         card. The card is shown only while the Agent is integrated, as a style or a directory has nothing
         to apply to otherwise; it stays mounted when hidden, so a draft survives switching the
         integration off and on again. -->
    <SGroup
      v-show="integrated"
      :title="integrated ? t('settings.ui.agent.installed') : undefined"
      :footer="integrated && meta.id === 'antigravity' ? t('settings.integration.antigravityScope') : undefined"
    >
      <template v-if="integrated">
        <SRow v-if="meta.id === 'pi' && piVersionLoading">
          <template #desc>
            <span class="settings-inline-loading">
              <span class="permission-state-spinner" aria-hidden="true"></span>{{ t("common.loading") }}
            </span>
          </template>
        </SRow>

        <!-- The Agent's instructions: rules, skill, or (Codex) the protocol its SessionStart hook injects. -->
        <AgentArtifactRow
          :agent="meta.id"
          kind="rule"
          :title="instructionTitle"
          :installed="status.ruleInstalled"
          :needs-update="status.ruleNeedsUpdate"
          :path="status.rulePath"
          :tip="instructionTip"
        />

        <!-- Delegated (non-interactive) runs: a pure preference, off by default = silent. -->
        <AgentCapabilityRow
          v-if="status.delegated.supported"
          :id="`delegated-${meta.id}`"
          :title="t('settings.integration.delegatedTitle')"
          :desc="t('settings.integration.brief.delegated')"
          :tip="t('settings.integration.delegatedHint')"
          :enabled="status.delegated.enabled"
          :busy="busy"
          @toggle="(value: boolean) => toggleDelegated(meta.id, value)"
        />

        <!-- CLI mode: the timeout hook (Codex has none; its protocol row above already is a hook). -->
        <template v-if="status.mode === 'cli'">
          <template v-if="meta.hasTimeoutHook">
            <AgentArtifactRow
              :agent="meta.id"
              kind="hook"
              :title="
                status.runtimeArtifactKind === 'extension'
                  ? t('settings.integration.extensionLabel')
                  : t('settings.integration.hookLabel')
              "
              :installed="status.timeoutHookInstalled"
              :needs-update="status.hookNeedsUpdate && !status.lifecycle.needsUpdate"
              :hints="[
                status.runtimeArtifactKind === 'extension'
                  ? t('settings.integration.brief.piExtension')
                  : t('settings.integration.brief.hook'),
              ]"
              :tip="
                status.runtimeArtifactKind === 'extension'
                  ? t('settings.integration.piExtensionHint')
                  : t('settings.integration.hookShort')
              "
            />
            <SRow v-if="!status.timeoutHookSupported">
              <template #desc><span class="sx-sub-err">{{ t("settings.integration.hookUnsupported") }}</span></template>
            </SRow>
          </template>
          <AgentCapabilityRow
            v-else-if="meta.id === 'antigravity'"
            :title="t('settings.integration.contextRecoveryHookLabel')"
            :desc="t('settings.integration.antigravityRecoveryUnsupported')"
            state="unsupported"
            :switchable="false"
          />
          <SRow v-else :desc="t('settings.integration.codexCliHint')" />
        </template>

        <!-- MCP mode: the MCP server entry in the Agent's config. -->
        <AgentArtifactRow
          v-if="status.mode === 'mcp' && status.mcpSupported"
          :agent="meta.id"
          kind="mcp"
          :title="t('settings.integration.mcpConfigLabel')"
          :installed="status.mcpConfigInstalled"
          :needs-update="status.mcpNeedsUpdate"
          :path="status.mcpConfigPath"
          :tip="t('settings.integration.mcpModeHint')"
        />

        <AgentCapabilityRow
          v-if="status.stop.supported"
          :id="`stop-${meta.id}`"
          :title="t('settings.integration.stopTitle')"
          :desc="stopBrief"
          :tip="stopTip"
          :state="status.stop.installed ? 'configured' : 'notConfigured'"
          :enabled="status.stop.enabled"
          :outdated="status.stop.outdated"
          :busy="busy"
          @toggle="(value: boolean) => toggleStop(meta.id, value)"
          @update="toggleStop(meta.id, true)"
        >
          <template v-if="status.stop.otherHandlersDetected" #below>
            <p class="sx-sub-err">{{ t("settings.integration.stopCoexist") }}</p>
          </template>
        </AgentCapabilityRow>
        <SRow v-else :desc="t('settings.integration.stopUnsupported')" />

        <!-- Taking over Claude's built-in AskUserQuestion (only Claude Code has that tool). -->
        <AgentCapabilityRow
          v-if="status.askQuestion.supported"
          :id="`ask-question-${meta.id}`"
          :title="t('settings.integration.askQuestionTitle')"
          :desc="t('settings.integration.brief.askQuestion')"
          :tip="t('settings.integration.askQuestionHint')"
          :state="status.askQuestion.installed ? 'configured' : 'notConfigured'"
          :enabled="status.askQuestion.enabled"
          :outdated="status.askQuestion.outdated"
          :busy="busy"
          @toggle="(value: boolean) => toggleAskQuestion(meta.id, value)"
          @update="toggleAskQuestion(meta.id, true)"
        />

        <AgentCapabilityRow
          v-if="status.permission.supported"
          :id="`permission-${meta.id}`"
          :title="t('settings.integration.permissionTitle')"
          :desc="t('settings.integration.brief.permission')"
          :tip="permissionTip"
          :state="status.permission.configured ? 'configured' : 'notConfigured'"
          :enabled="status.permission.enabled"
          :outdated="status.permissionNeedsUpdate"
          :busy="busy"
          @toggle="(value: boolean) => togglePermission(meta.id, value)"
          @update="updateArtifact(meta.id, 'hook')"
        >
          <template v-if="status.permission.knownBlockedReason || status.permission.otherHandlersDetected" #below>
            <p v-if="status.permission.knownBlockedReason" class="sx-sub-err">
              {{ permissionBlockedText(status.permission.knownBlockedReason) }}
            </p>
            <p v-if="status.permission.otherHandlersDetected" class="sx-sub-err">
              {{
                t(
                  meta.id === "claude"
                    ? "settings.integration.permissionClaudeCoexist"
                    : "settings.integration.permissionCodexCoexist",
                )
              }}
            </p>
          </template>
        </AgentCapabilityRow>
        <SRow
          v-else
          :desc="t(meta.id === 'pi' ? 'settings.integration.piPermissionUnsupported' : 'settings.integration.permissionUnsupported')"
        />

        <AgentCapabilityRow
          :id="`lifecycle-${meta.id}`"
          :title="t('settings.integration.lifecycleTitle')"
          :desc="t(meta.id === 'antigravity' ? 'settings.integration.brief.lifecycleAntigravity' : 'settings.integration.brief.lifecycle')"
          :tip="t(meta.id === 'antigravity' ? 'settings.integration.antigravityLifecycleHint' : 'settings.integration.lifecycleHint')"
          :state="lifecycleState"
          :switchable="status.lifecycle.supported"
          :enabled="status.lifecycle.enabled"
          :outdated="status.lifecycle.needsUpdate"
          :busy="busy"
          @toggle="(value: boolean) => toggleLifecycle(meta.id, value)"
          @update="updateArtifact(meta.id, 'hook')"
        />
      </template>

      <SAdvanced>
        <CollaborationStyleEditor
          :general="config.general"
          :agent="meta.id"
          :defaults="collabDefaults"
          :busy="collabBusy[meta.id]"
          :error="collabError[meta.id]"
          :message="collabMessage[meta.id]"
          :results="collabResults[meta.id]"
          @save="(style, text) => saveAgentCollaborationStyle(meta.id, style, text)"
          @retry="retryCollaborationStyle"
        />
        <AgentProfilesSection
          v-if="integrated"
          bare
          :agent="meta.id"
          :profiles="status.profiles ?? []"
          :discovered="status.discoveredProfiles ?? []"
          :busy="busy"
          @add="(root, label, source) => addProfile(meta.id, root, label, source)"
          @toggle="(profileId, enabled, detach) => toggleProfile(meta.id, profileId, enabled, detach)"
          @remove="(profileId, detach) => removeProfile(meta.id, profileId, detach)"
          @sync="(profileId) => syncProfile(meta.id, profileId)"
          @dismiss="(root) => dismissDiscoveredProfile(meta.id, root)"
          @reveal="(profileId) => revealProfile(meta.id, profileId)"
        />
      </SAdvanced>
    </SGroup>

    <!-- How a new task of this Agent starts, and what only this Agent has. -->
    <template v-if="meta.id === 'cursor'">
      <CursorDesktopSettings v-if="integrated" />
      <CursorMaxCard v-if="supportsAgentTasks" />
    </template>
    <CodexDesktopSettings v-if="meta.id === 'codex' && integrated && isMac" />
    <PermissionRulesCard v-if="meta.id === 'codex'" />
    <AntigravityDesktopSettings v-if="meta.id === 'antigravity' && integrated" />

    <ManualPromptGroup :agent="meta.id" />
  </template>
</template>
