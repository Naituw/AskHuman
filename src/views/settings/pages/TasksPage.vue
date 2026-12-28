<script setup lang="ts">
// Agent tasks: letting the phone and the IM bots start an Agent session on this computer. The one
// switch they share, the terminal the sessions open in, how permission prompts are handled, which
// Agents are ready to start and what each still lacks, and the folders a task may start in. How a
// task of Cursor, Codex, Antigravity or DeepSeek Harness starts is on that Agent's own page, linked from here.
import { computed, ref, unref } from "vue";
import { useI18n } from "vue-i18n";
import { copyToClipboard } from "../../../lib/clipboard";
import BrandBadge from "../../setup/BrandBadge.vue";
import { useSettingsContext } from "../context";
import {
  readinessIssues,
  readinessState,
  startBlockers,
  startsOutsideTheCli,
  type ReadinessIssue,
  type ReadinessState,
} from "../readiness";
import SCallout from "../shell/SCallout.vue";
import SGroup from "../shell/SGroup.vue";
import SPageHead from "../shell/SPageHead.vue";
import SPill from "../shell/SPill.vue";
import SRow from "../shell/SRow.vue";
import SSeg from "../shell/SSeg.vue";
import SSwitch from "../shell/SSwitch.vue";
import { useAgentCollaboration } from "../useAgentCollaboration";

const { t } = useI18n();
const ctx = useSettingsContext();
const { settings: collabSettings, busy: collabBusy, error: collabError, save: saveCollab } = useAgentCollaboration();
const {
  isMac,
  limits,
  goTo,
  persist,
  toggleAgentTasks,
  rexAvailable,
  daemonService,
  changeAgentTaskTerminal,
  changeRexSessionMode,
  testAgentTaskTerminal,
  taskSettingsBusy,
  taskSettingsMessage,
  refreshAgentTaskSettings,
  taskReadiness,
  taskWorkspaces,
  openReadinessIssue,
  openWorkspacePanel,
} = ctx;
// The window renders its pages once the config has loaded.
const config = computed(() => ctx.config.value!);
const enabled = computed(() => config.value.agentTasks.enabled);
const selectedTerminal = computed(() => config.value.agentTasks.terminal ?? "system");
const rexSessionMode = computed(() => config.value.agentTasks.rexSessionMode ?? "by-workspace");
const showRexUnavailable = computed(
  () => unref(isMac) && selectedTerminal.value === "rex" && rexAvailable?.value === false,
);

const serviceLabels = {
  installed: "settings.agentTasks.serviceInstalled",
  enabled: "settings.agentTasks.serviceEnabled",
  supervised: "settings.agentTasks.serviceSupervised",
};
const lingerCommand = "loginctl enable-linger";
const copyLabel = ref("settings.about.copyCommand");

async function copyLingerCommand() {
  copyLabel.value = (await copyToClipboard(lingerCommand)) ? "common.copied" : "common.wideBlock.copyFailed";
}

const terminalOptions = computed<{ value: "system" | "rex"; label: string }[]>(() => [
  { value: "system", label: t("settings.agentTasks.terminalSystemMac") },
  { value: "rex", label: t("settings.agentTasks.terminalRex") },
]);

function selectTerminal(value: "system" | "rex") {
  if (changeAgentTaskTerminal) {
    void changeAgentTaskTerminal(value);
  } else {
    config.value.agentTasks.terminal = value;
    void persist();
  }
}

function onRexSessionModeChange(event: Event) {
  const mode = (event.target as HTMLSelectElement).value as "by-workspace" | "shared" | "per-task";
  if (changeRexSessionMode) {
    void changeRexSessionMode(mode);
  } else {
    config.value.agentTasks.rexSessionMode = mode;
    void persist();
  }
}

// What each Agent still lacks and the state of its row, worked out once per change rather than once
// per use in the template. The row's state is the backend's verdict (the one the phone acts on), so
// Codex's app and Cursor's Agents window count: `outside` marks an Agent that starts without its CLI,
// whose CLI columns are then not needed; `blockers` explain an Agent with two routes that has none.
const readinessRows = computed(() =>
  taskReadiness.value.map((item) => {
    const state = readinessState(item);
    return {
      item,
      state,
      issues: readinessIssues(item),
      outside: startsOutsideTheCli(item),
      blockers:
        state === "notReady" &&
        item.launch &&
        (item.kind === "codex" || item.kind === "cursor" || item.kind === "antigravity" || item.kind === "dsh")
          ? startBlockers(item, t)
          : [],
    };
  }),
);
const STATE_TEXT: Record<ReadinessState, string> = {
  ready: "settings.agentTasks.ready",
  notReady: "settings.agentTasks.notReady",
  unsupported: "settings.agentTasks.unsupported",
};
/** The tag of an Agent that starts outside its CLI says where, so a ready tag never hides the route. */
const OUTSIDE_TAG: Record<string, string> = {
  codex: "settings.agentTasks.readyCodexApp",
  antigravity: "settings.agentTasks.readyAntigravityApp",
  dsh: "settings.agentTasks.readyDshHost",
};
function tagText(row: { item: { kind: string }; state: ReadinessState; outside: boolean }): string {
  if (!row.outside) return t(STATE_TEXT[row.state]);
  return t(OUTSIDE_TAG[row.item.kind] ?? "settings.agentTasks.readyCursorWindow");
}
/** The CLI's own conditions: not needed by an Agent that starts in its app or window. */
const CLI_ONLY: ReadinessIssue[] = ["binary", "lifecycle"];
const STATE_TONE: Record<ReadinessState, string> = { ready: "ok", notReady: "warn", unsupported: "muted" };
const CONDITIONS: ReadinessIssue[] = ["binary", "lifecycle", "integration"];
const COLUMN_TEXT: Record<ReadinessIssue, string> = {
  binary: "settings.agentTasks.colBinary",
  lifecycle: "settings.agentTasks.colLifecycle",
  integration: "settings.agentTasks.colIntegration",
};
const ISSUE_TEXT: Record<ReadinessIssue, string> = {
  binary: "settings.agentTasks.issueBinary",
  lifecycle: "settings.agentTasks.issueLifecycle",
  integration: "settings.agentTasks.issueIntegration",
};

/** The Agents whose new-task options are on their own pages, as links from here. */
const launchAgents = computed(() => {
  if (limits.value.everydayIntegrationsReadOnly) return [];
  return [
    { id: "cursor", name: "Cursor" },
    { id: "claude", name: "Claude Code" },
    { id: "codex", name: "Codex" },
    { id: "grok", name: "Grok" },
    { id: "antigravity", name: "Antigravity" },
    { id: "pi", name: "Pi" },
    { id: "dsh", name: "DeepSeek Harness" },
  ];
});
</script>

<template>
  <SPageHead :title="t('settings.ui.nav.tasks')">
    <template #status>
      <SPill :tone="enabled ? 'ok' : 'muted'" dot flat data-testid="tasks-state">{{
        enabled ? t("settings.ui.tasks.allowed") : t("settings.ui.tasks.notAllowed")
      }}</SPill>
    </template>
  </SPageHead>

  <SGroup id="agent-tasks">
    <SRow :title="t('settings.agentTasks.title')" :tip="t('settings.agentTasks.description')">
      <SSwitch
        v-model="config.agentTasks.enabled"
        :label="t('settings.agentTasks.title')"
        testid="agent-tasks-switch"
        @change="toggleAgentTasks"
      />
    </SRow>
  </SGroup>

  <SGroup id="task-terminal" :title="t('settings.ui.tasks.runtime')">
    <SRow
      :title="t('settings.agentTasks.terminalLabel')"
      :tip="isMac ? t('settings.agentTasks.terminalHint') : undefined"
    >
      <SSeg
        v-if="isMac"
        data-testid="agent-task-terminal"
        :model-value="selectedTerminal"
        :options="terminalOptions"
        :label="t('settings.agentTasks.terminalLabel')"
        @change="selectTerminal"
      />
      <button class="btn" type="button" @click="testAgentTaskTerminal">
        {{ t("settings.agentTasks.testTerminal") }}
      </button>
      <button
        v-if="enabled"
        class="btn"
        type="button"
        :disabled="taskSettingsBusy"
        @click="refreshAgentTaskSettings(true)"
      >
        {{ t("settings.agentTasks.refresh") }}
      </button>
    </SRow>
    <SRow v-if="showRexUnavailable" data-testid="rex-unavailable">
      <template #desc
        ><span class="sx-sub-warn">{{ t("settings.agentTasks.rexUnavailable") }}</span></template
      >
    </SRow>
    <SRow
      v-if="isMac && selectedTerminal === 'rex'"
      :title="t('settings.agentTasks.rexSessionMode')"
      data-testid="rex-session-mode-row"
    >
      <select class="select" :value="rexSessionMode" @change="onRexSessionModeChange">
        <option value="by-workspace">{{ t("settings.agentTasks.rexSessionByWorkspace") }}</option>
        <option value="shared">{{ t("settings.agentTasks.rexSessionShared") }}</option>
        <option value="per-task">{{ t("settings.agentTasks.rexSessionPerTask") }}</option>
      </select>
    </SRow>
    <SRow
      v-if="collabSettings"
      id="task-worktree-trust"
      :title="t('settings.agentCollaboration.inheritWorktreeTrust')"
      :tip="t('settings.agentCollaboration.inheritWorktreeTrustTip')"
    >
      <SSwitch
        :model-value="collabSettings.inheritWorktreeTrust ?? true"
        :label="t('settings.agentCollaboration.inheritWorktreeTrust')"
        :disabled="collabBusy"
        testid="task-inherit-worktree-trust"
        @change="(inheritWorktreeTrust: boolean) => saveCollab({ inheritWorktreeTrust })"
      />
    </SRow>
  </SGroup>
  <SCallout v-if="collabError" tone="err" role="alert">{{ collabError }}</SCallout>

  <SCallout v-if="daemonService?.backend === 'unsupported'" id="task-service">
    {{ t("settings.agentTasks.serviceUnsupported") }}
  </SCallout>
  <SGroup v-else-if="daemonService" id="task-service">
    <template #title>
      {{ t("settings.ui.overview.tileDaemon") }} ·
      {{ t(daemonService.backend === "systemd" ? "settings.agentTasks.serviceSystemd" : "settings.agentTasks.serviceAutostart") }}
    </template>
    <SRow v-for="(label, key) in serviceLabels" :key="key" :title="t(label)">
      <SPill :tone="daemonService[key] ? 'ok' : 'muted'" dot flat>
        {{ t(daemonService[key] ? "settings.agentTasks.serviceYes" : "settings.agentTasks.serviceNo") }}
      </SPill>
    </SRow>
    <template v-if="daemonService.backend === 'systemd'">
      <SRow v-if="daemonService.linger === false" :desc="t('settings.agentTasks.lingerOff')">
        <template #title><code class="sx-code">{{ lingerCommand }}</code></template>
        <button class="btn" type="button" @click="copyLingerCommand">{{ t(copyLabel) }}</button>
      </SRow>
      <SRow v-else :desc="t(daemonService.linger ? 'settings.agentTasks.lingerOn' : 'settings.agentTasks.lingerUnknown')" />
    </template>
  </SGroup>

  <template v-if="enabled">
    <SGroup id="task-permission" :title="t('settings.ui.tasks.safety')">
      <SRow :title="t('settings.agentTasks.permission')">
        <select v-model="config.agentTasks.permissionPrompt" class="select" @change="persist">
          <option value="ask">{{ t("settings.agentTasks.permissionAsk") }}</option>
          <option value="agent-default">{{ t("settings.agentTasks.permissionDefault") }}</option>
          <option value="yolo">{{ t("settings.agentTasks.permissionYolo") }}</option>
        </select>
      </SRow>
      <SRow v-if="config.agentTasks.permissionPrompt === 'yolo'">
        <template #desc
          ><span class="sx-sub-err">{{ t("settings.agentTasks.yoloWarning") }}</span></template
        >
      </SRow>
    </SGroup>

    <SGroup id="task-readiness" :title="t('settings.agentTasks.readiness')">
      <div v-if="taskSettingsBusy && taskReadiness.length === 0" class="settings-section-loading">
        <span class="permission-state-spinner" aria-hidden="true"></span>
        <p>{{ t("common.loading") }}</p>
      </div>
      <!-- A matrix: one row per Agent (badge, name, overall tag), one fixed column per condition. A met
           condition is a check; an unmet one is an orange cross that goes to where it is fixed. An Agent
           that cannot start tasks at all has nothing to fix: a grey tag and dashes, no crosses. An Agent
           that starts in its app or window needs no CLI: its tag says where, its CLI columns are dashes. -->
      <div v-if="readinessRows.length > 0" class="readiness-matrix" data-testid="readiness-matrix">
        <div class="readiness-row readiness-head" aria-hidden="true">
          <span class="readiness-agent"></span>
          <span v-for="cond in CONDITIONS" :key="cond" class="readiness-cell">{{ t(COLUMN_TEXT[cond]) }}</span>
        </div>
        <div
          v-for="row in readinessRows"
          :key="row.item.kind"
          class="readiness-item"
          :data-testid="`readiness-${row.item.kind}`"
        >
          <div class="readiness-row">
            <div class="readiness-agent">
              <BrandBadge :id="row.item.kind" :label="row.item.label" />
              <span class="label">{{ row.item.label }}</span>
              <span
                class="status-tag"
                :class="STATE_TONE[row.state]"
                :data-testid="`readiness-tag-${row.item.kind}`"
                >{{ tagText(row) }}</span
              >
            </div>
            <span v-for="cond in CONDITIONS" :key="cond" class="readiness-cell">
              <span v-if="row.state === 'unsupported'" class="readiness-na" aria-hidden="true">–</span>
              <span
                v-else-if="row.outside && CLI_ONLY.includes(cond) && row.issues.includes(cond)"
                class="readiness-na"
                role="img"
                :aria-label="`${row.item.label}: ${t(COLUMN_TEXT[cond])} · ${t('settings.agentTasks.cliNotNeeded')}`"
                :title="t('settings.agentTasks.cliNotNeeded')"
                :data-testid="`readiness-skip-${row.item.kind}-${cond}`"
                >–</span
              >
              <button
                v-else-if="row.issues.includes(cond)"
                type="button"
                class="readiness-fix"
                :aria-label="`${row.item.label}: ${t(ISSUE_TEXT[cond])}`"
                :title="`${t(ISSUE_TEXT[cond])} · ${t('settings.agentTasks.goToSetting')}`"
                :data-testid="`readiness-issue-${row.item.kind}-${cond}`"
                @click="openReadinessIssue(row.item.kind, cond)"
              >
                <svg viewBox="0 0 16 16" aria-hidden="true">
                  <path d="M5 5l6 6M11 5l-6 6" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" />
                </svg>
              </button>
              <svg
                v-else
                class="readiness-ok"
                viewBox="0 0 16 16"
                role="img"
                :aria-label="`${row.item.label}: ${t(COLUMN_TEXT[cond])}`"
              >
                <path d="M3.5 8.5l3 3 6-7" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" />
              </svg>
            </span>
          </div>
          <!-- Why an Agent with two routes (CLI and app / window) has neither: the crosses only cover the CLI's side. -->
          <p
            v-if="row.blockers.length > 0"
            class="readiness-blockers"
            :data-testid="`readiness-blockers-${row.item.kind}`"
          >
            {{ row.blockers.join(t("desktop.reasonSeparator")) }}
          </p>
        </div>
      </div>
    </SGroup>

    <SGroup id="task-workspaces" :title="t('settings.ui.tasks.workspacesGroup')">
      <SRow
        :title="t('settings.agentTasks.workspaces')"
        :desc="
          taskSettingsBusy && taskWorkspaces.length === 0
            ? t('common.loading')
            : t('settings.agentTasks.workspaceCount', { n: taskWorkspaces.length })
        "
      >
        <button class="btn" type="button" @click="openWorkspacePanel">
          {{ t("settings.agentTasks.manageWorkspaces") }}
        </button>
      </SRow>
    </SGroup>

    <SGroup v-if="launchAgents.length > 0" id="task-launch" :title="t('settings.ui.tasks.perAgent')">
      <SRow
        v-for="agent in launchAgents"
        :key="agent.id"
        link
        :title="agent.name"
        :data-testid="`task-launch-${agent.id}`"
        @click="goTo(`agents/${agent.id}#${agent.id}-launch`)"
      >
        <template #lead><BrandBadge :id="agent.id" :label="agent.name" size="row" /></template>
      </SRow>
    </SGroup>
  </template>

  <SCallout v-if="taskSettingsMessage" tone="info" data-testid="task-settings-message">{{ taskSettingsMessage }}</SCallout>
</template>
