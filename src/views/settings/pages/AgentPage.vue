<script setup lang="ts">
// One Agent's page: how it is integrated (CLI, MCP or not at all), what AskHuman installed for it and
// which capabilities are on, how a new task of it starts, what only this Agent has, and how it
// collaborates. Everything the Agent's folded card used to hold, laid out in groups.
import { computed, unref } from "vue";
import { useI18n } from "vue-i18n";
import type { AgentId, AgentMode, CollabPolicy } from "../../../lib/types";
import BrandBadge from "../../setup/BrandBadge.vue";
import { agentTags, hasDetails, type AgentCardInput } from "../agentCard";
import { nativeTitleNote } from "../sessionTitleNative";
import AgentArtifactRow from "../AgentArtifactRow.vue";
import AgentCapabilityRow from "../AgentCapabilityRow.vue";
import AgentLaunchCommandRow from "../AgentLaunchCommandRow.vue";
import AgentProfilesSection from "../AgentProfilesSection.vue";
import AntigravityDesktopSettings from "../AntigravityDesktopSettings.vue";
import CodexDesktopSettings from "../CodexDesktopSettings.vue";
import CollaborationStyleEditor from "../CollaborationStyleEditor.vue";
import { useSettingsContext } from "../context";
import CursorDesktopSettings from "../CursorDesktopSettings.vue";
import CursorMaxCard from "../CursorMaxCard.vue";
import DshHostSettings from "../DshHostSettings.vue";
import ManualPromptGroup from "../ManualPromptGroup.vue";
import PermissionRulesCard from "../PermissionRulesCard.vue";
import SAdvanced from "../shell/SAdvanced.vue";
import SCallout from "../shell/SCallout.vue";
import SGroup from "../shell/SGroup.vue";
import SPageHead from "../shell/SPageHead.vue";
import SPill from "../shell/SPill.vue";
import SRow from "../shell/SRow.vue";
import SSeg from "../shell/SSeg.vue";
import { useAgentCollaboration } from "../useAgentCollaboration";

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
  modeLoading,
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
  sessionTitle,
  sessionTitleBusy,
  saveSessionTitle,
  addProfile,
  toggleProfile,
  removeProfile,
  syncProfile,
  dismissDiscoveredProfile,
  revealProfile,
} = ctx;
// The window renders its pages once the config has loaded.
const config = computed(() => ctx.config.value!);
const {
  settings: collabSettings,
  busy: collabSettingsBusy,
  error: collabSettingsError,
  setTarget: setAgentCollabPolicy,
} = useAgentCollaboration();

const agentCollabOptions = computed<{ value: CollabPolicy | ""; label: string; testid: string }[]>(() => [
  { value: "", label: t("settings.agentCollaboration.useDefault"), testid: "agent-collab-default" },
  { value: "ask", label: t("settings.agentCollaboration.ask"), testid: "agent-collab-ask" },
  { value: "allow", label: t("settings.agentCollaboration.allow"), testid: "agent-collab-allow" },
  { value: "deny", label: t("settings.agentCollaboration.deny"), testid: "agent-collab-deny" },
]);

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
const onMac = computed(() => Boolean(unref(isMac)));
const tasksSupported = computed(() => Boolean(unref(supportsAgentTasks)));
const preferDesktopRoute = computed(() => {
  switch (id.value) {
    case "antigravity":
      return onMac.value && (config.value.antigravityDesktop?.launchPreference ?? "desktop") === "desktop";
    case "codex":
      return onMac.value && (config.value.codexDesktop?.launchPreference ?? "desktop") === "desktop";
    case "cursor":
      return onMac.value && (config.value.cursorDesktop?.launchPreference ?? "terminal") === "desktop";
    case "dsh":
      return (config.value.dshHost?.launchPreference ?? "desktop") === "desktop";
    default:
      return false;
  }
});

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
// A row is its name and its switch; what more there is to say sits behind the "i" after the name.
const instructionTip = computed(() => {
  switch (id.value) {
    case "cursor":
      return t("settings.integration.cursorRulesHint");
    case "grok":
      return t("settings.integration.grokSkillHint");
    case "codex":
      return t("settings.integration.codexProtocolHint");
    case "antigravity":
      return t("settings.integration.antigravityScope");
    case "dsh":
      return t("settings.integration.dshRulesHint");
    default:
      return undefined;
  }
});
const stopTip = computed(() => {
  if (id.value === "grok") return t("settings.integration.stopGrokHint");
  if (id.value === "antigravity") return t("settings.integration.stopAntigravityHint");
  return t("settings.integration.stopHint");
});
const permissionTip = computed(() => {
  const hint =
    id.value === "claude"
      ? "settings.integration.permissionClaudeHint"
      : id.value === "dsh"
        ? "settings.integration.permissionDshHint"
        : "settings.integration.permissionCodexHint";
  return `${t(hint)} ${t("settings.integration.permissionInflightHint")}`;
});
/** The label and the hint of the runtime file a CLI-mode integration installs besides its rules. */
const runtimeArtifact = computed(() => {
  switch (status.value.runtimeArtifactKind) {
    case "extension":
      return { title: t("settings.integration.extensionLabel"), tip: t("settings.integration.piExtensionHint") };
    case "plugin":
      return { title: t("settings.integration.pluginLabel"), tip: t("settings.integration.dshPluginHint") };
    default:
      return { title: t("settings.integration.hookLabel"), tip: t("settings.integration.hookShort") };
  }
});
/** The hint of the "take over the question tool" row: each Agent that has one names its own tool. */
const askQuestionTip = computed(() =>
  id.value === "dsh" ? t("settings.integration.askQuestionDshHint") : t("settings.integration.askQuestionHint"),
);
// Under the session title rule: with the master switch off the rule is in no Agent's instructions;
// otherwise what writing the title into the Agent's own interface does for this Agent.
const sessionTitleDesc = computed(() => {
  if (!sessionTitle.value.enabled) return t("settings.sessionTitle.agentMasterOff");
  const note = nativeTitleNote(id.value, status.value.titleNative, {
    syncNative: sessionTitle.value.syncNative,
    tracking: status.value.lifecycle.installed,
  });
  return note ? t(`settings.sessionTitle.native.${note}`) : undefined;
});
const permissionCoexistTip = computed(() => {
  if (id.value === "claude") return t("settings.integration.permissionClaudeCoexist");
  if (id.value === "dsh") return t("settings.integration.permissionDshCoexist");
  return t("settings.integration.permissionCodexCoexist");
});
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

  <SGroup v-if="modeLoading.has(id)">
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
    <SGroup v-show="integrated" :title="integrated ? t('settings.ui.agent.installed') : undefined">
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

        <!-- Whether this Agent's instructions tell it to name each conversation. The Agents page holds the
             master switch; with it off the rule is in no Agent's instructions, whatever this row says. -->
        <AgentCapabilityRow
          :id="`session-title-${meta.id}`"
          :title="t('settings.sessionTitle.agentTitle')"
          :tip="t('settings.sessionTitle.agentTip')"
          :desc="sessionTitleDesc"
          :enabled="sessionTitle.enabled && sessionTitle.perAgent[meta.id]"
          :outdated="sessionTitle.enabled && sessionTitle.perAgent[meta.id] && status.ruleNeedsUpdate"
          :busy="busy || sessionTitleBusy || !sessionTitle.enabled"
          @toggle="(value: boolean) => saveSessionTitle((draft) => (draft.perAgent[meta.id] = value))"
          @update="updateArtifact(meta.id, 'rule')"
        />

        <!-- Delegated (non-interactive) runs: a pure preference, off by default = silent. -->
        <AgentCapabilityRow
          v-if="status.delegated.supported"
          :id="`delegated-${meta.id}`"
          :title="t('settings.integration.delegatedTitle')"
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
              :title="runtimeArtifact.title"
              :installed="status.timeoutHookInstalled"
              :needs-update="status.hookNeedsUpdate && !status.lifecycle.needsUpdate"
              :tip="runtimeArtifact.tip"
            />
          </template>
          <SRow v-else-if="meta.id === 'codex'" :desc="t('settings.integration.codexCliHint')" />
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
          :tip="stopTip"
          :state="status.stop.installed ? 'configured' : 'notConfigured'"
          :enabled="status.stop.enabled"
          :outdated="status.stop.outdated"
          :busy="busy"
          @toggle="(value: boolean) => toggleStop(meta.id, value)"
          @update="updateArtifact(meta.id, 'hook')"
        >
          <template v-if="status.stop.otherHandlersDetected" #below>
            <p class="sx-sub-err">{{ t("settings.integration.stopCoexist") }}</p>
          </template>
        </AgentCapabilityRow>

        <!-- Taking over the built-in question tool (Claude Code's AskUserQuestion, DeepSeek Harness's user questions). -->
        <AgentCapabilityRow
          v-if="status.askQuestion.supported"
          :id="`ask-question-${meta.id}`"
          :title="t('settings.integration.askQuestionTitle')"
          :tip="askQuestionTip"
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
              {{ permissionCoexistTip }}
            </p>
          </template>
        </AgentCapabilityRow>
        <SRow v-else-if="meta.id === 'pi'" :desc="t('settings.integration.piPermissionUnsupported')" />

        <AgentCapabilityRow
          :id="`lifecycle-${meta.id}`"
          :title="t('settings.integration.lifecycleTitle')"
          :tip="t(meta.id === 'antigravity' ? 'settings.integration.antigravityLifecycleHint' : 'settings.integration.lifecycleHint')"
          :state="lifecycleState"
          :switchable="status.lifecycle.supported"
          :enabled="status.lifecycle.enabled"
          :outdated="status.lifecycle.needsUpdate"
          :busy="busy"
          @toggle="(value: boolean) => toggleLifecycle(meta.id, value)"
          @update="updateArtifact(meta.id, 'hook')"
        />

        <SRow
          v-if="collabSettings?.enabled"
          :id="`agent-collab-${meta.id}`"
          :title="t('settings.agentCollaboration.agentCallTitle')"
          :tip="t('settings.agentCollaboration.agentCallTip', { policy: t(`settings.agentCollaboration.${collabSettings.defaultPolicy}`) })"
        >
          <SSeg
            :model-value="collabSettings.targets[meta.id] ?? ''"
            :options="agentCollabOptions"
            :label="t('settings.agentCollaboration.agentCallTitle')"
            :disabled="collabSettingsBusy"
            @change="(value: CollabPolicy | '') => setAgentCollabPolicy(meta.id, value)"
          />
        </SRow>
        <SCallout v-if="collabSettings?.enabled && collabSettingsError" tone="err" role="alert">
          {{ collabSettingsError }}
        </SCallout>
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
      <CursorDesktopSettings v-if="integrated">
        <template v-if="tasksSupported" #launch>
          <AgentLaunchCommandRow agent="cursor" :prefer-desktop="preferDesktopRoute" />
        </template>
      </CursorDesktopSettings>
      <SGroup v-else-if="tasksSupported" id="cursor-launch" :title="t('settings.ui.agent.tasks')">
        <AgentLaunchCommandRow agent="cursor" />
      </SGroup>
      <CursorMaxCard v-if="tasksSupported" />
    </template>
    <template v-else-if="meta.id === 'codex'">
      <CodexDesktopSettings v-if="integrated && onMac">
        <template v-if="tasksSupported" #launch>
          <AgentLaunchCommandRow agent="codex" :prefer-desktop="preferDesktopRoute" />
        </template>
      </CodexDesktopSettings>
      <SGroup v-else-if="tasksSupported" id="codex-launch" :title="t('settings.ui.agent.tasks')">
        <AgentLaunchCommandRow agent="codex" />
      </SGroup>
      <PermissionRulesCard />
    </template>
    <template v-else-if="meta.id === 'antigravity'">
      <AntigravityDesktopSettings v-if="integrated">
        <template v-if="tasksSupported" #launch>
          <AgentLaunchCommandRow agent="antigravity" :prefer-desktop="preferDesktopRoute" />
        </template>
      </AntigravityDesktopSettings>
      <SGroup v-else-if="tasksSupported" id="antigravity-launch" :title="t('settings.ui.agent.tasks')">
        <AgentLaunchCommandRow agent="antigravity" />
      </SGroup>
    </template>
    <template v-else-if="meta.id === 'dsh'">
      <DshHostSettings v-if="integrated">
        <template v-if="tasksSupported" #launch>
          <AgentLaunchCommandRow agent="dsh" :prefer-desktop="preferDesktopRoute" />
        </template>
      </DshHostSettings>
      <SGroup v-else-if="tasksSupported" id="dsh-launch" :title="t('settings.ui.agent.tasks')">
        <AgentLaunchCommandRow agent="dsh" />
      </SGroup>
    </template>
    <SGroup
      v-else-if="tasksSupported"
      :id="`${meta.id}-launch`"
      :title="t('settings.ui.agent.tasks')"
    >
      <AgentLaunchCommandRow :agent="meta.id" />
    </SGroup>

    <ManualPromptGroup :agent="meta.id" />
  </template>
</template>
