<script setup lang="ts">
// Machine-local custom CLI launch command for one Agent, inside its "New tasks" group.
// Follows the Settings window rule: no Save button; Enter or blur validates and saves, flashing
// the bar's quiet "Saved" indicator. The caption under the field speaks only when there is
// something the field itself does not say (resolved path, error, or missing default CLI).
import { computed, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import {
  agentLaunchCommandInspect,
  agentLaunchCommandTest,
  openPath,
} from "../../lib/ipc";
import type { AgentKind, LaunchCommandInspectResult } from "../../lib/types";
import { useSettingsContext } from "./context";
import SRow from "./shell/SRow.vue";
import { AGENT_INSTALL_DOCS } from "./useAgentTasks";

const AGENT_DEFAULT_CLI_COMMANDS: Record<AgentKind, string> = {
  claude: "claude",
  codex: "codex",
  cursor: "cursor-agent",
  grok: "grok",
  pi: "pi",
  antigravity: "agy",
  dsh: "dsh",
};

const props = defineProps<{
  agent: AgentKind;
  /** Whether a dual-route Agent currently prefers its Desktop App / window / host route. */
  preferDesktop?: boolean;
}>();

const { t, te } = useI18n();
const ctx = useSettingsContext();
const config = computed(() => ctx.config.value);

const defaultCommand = computed(() => AGENT_DEFAULT_CLI_COMMANDS[props.agent]);
const savedCommand = computed(
  () => (config.value?.agentTasks?.launchCommands?.[props.agent] ?? "").trim(),
);

const draft = ref("");
const inspecting = ref(false);
const saving = ref(false);
const testing = ref(false);
const inspectResult = ref<LaunchCommandInspectResult | null>(null);
const errorMessage = ref("");
const testNotice = ref<{ err: boolean; text: string } | null>(null);

let inspectGeneration = 0;
let testGeneration = 0;
let writingLocal = false;
let lastInspected: { agent: AgentKind; command: string } | null = null;

const readinessItem = computed(() =>
  ctx.agentReadiness
    ? ctx.agentReadiness(props.agent)
    : (ctx.taskReadiness?.value?.find((item) => item.kind === props.agent) ?? null),
);

const hasCustom = computed(
  () => savedCommand.value.length > 0 || draft.value.trim().length > 0,
);

const busy = computed(() => inspecting.value || saving.value || testing.value);

function formatInspectError(result: LaunchCommandInspectResult): string {
  const code = result.errorCode;
  if (code) {
    const key = `settings.agentTasks.launchCommand.errors.${code}`;
    if (te(key)) {
      const detail = result.errorDetail?.trim() || result.error?.trim() || draft.value.trim();
      return t(key, { detail });
    }
  }
  return result.error || t("settings.agentTasks.launchCommand.errors.shellSyntax");
}

function hasCachedInspect(agent: AgentKind, trimmed: string): boolean {
  return (
    lastInspected !== null &&
    lastInspected.agent === agent &&
    lastInspected.command === trimmed &&
    inspectResult.value !== null
  );
}

async function refreshInspect(command: string) {
  const trimmed = command.trim();
  if (!trimmed) {
    inspectGeneration++;
    inspecting.value = false;
    lastInspected = null;
    inspectResult.value = null;
    errorMessage.value = "";
    return;
  }
  if (hasCachedInspect(props.agent, trimmed)) {
    errorMessage.value = inspectResult.value!.valid ? "" : formatInspectError(inspectResult.value!);
    return;
  }
  const current = ++inspectGeneration;
  const agent = props.agent;
  inspecting.value = true;
  try {
    const result = await agentLaunchCommandInspect(agent, trimmed);
    if (current !== inspectGeneration) return;
    lastInspected = { agent, command: trimmed };
    inspectResult.value = result;
    errorMessage.value = result.valid ? "" : formatInspectError(result);
  } catch (e) {
    if (current !== inspectGeneration) return;
    lastInspected = null;
    inspectResult.value = null;
    errorMessage.value = String(e);
  } finally {
    if (current === inspectGeneration) inspecting.value = false;
  }
}

watch(
  [() => props.agent, savedCommand],
  ([agent, saved], prev) => {
    const [prevAgent, prevSaved] = prev ?? [undefined, undefined];
    const agentChanged = agent !== prevAgent;
    if (agentChanged) {
      inspectGeneration++;
      testGeneration++;
      inspecting.value = false;
      testing.value = false;
      lastInspected = null;
      inspectResult.value = null;
      draft.value = saved;
      testNotice.value = null;
      errorMessage.value = "";
      void refreshInspect(saved);
      return;
    }
    if (writingLocal) return;
    // Preserve uncommitted user typing if an external config refresh updates the saved value.
    const isDirty = draft.value.trim() !== (prevSaved ?? "");
    if (!isDirty) {
      testGeneration++;
      testing.value = false;
      draft.value = saved;
      testNotice.value = null;
      errorMessage.value = "";
      void refreshInspect(saved);
    }
  },
  { immediate: true, flush: "sync" },
);

async function writeLaunchCommand(agent: AgentKind, value: string | null) {
  const cfg = config.value;
  if (!cfg) return;
  const { agentTasks } = cfg;
  const previous = agentTasks.launchCommands?.[agent];
  function updateCommand(command: string | null | undefined) {
    writingLocal = true;
    if (command != null) {
      agentTasks.launchCommands ??= {};
      agentTasks.launchCommands[agent] = command;
    } else if (agentTasks.launchCommands) {
      delete agentTasks.launchCommands[agent];
      if (!Object.keys(agentTasks.launchCommands).length) agentTasks.launchCommands = undefined;
    }
    writingLocal = false;
  }
  updateCommand(value);
  saving.value = true;
  try {
    await ctx.persist();
  } catch (e) {
    // Only roll back if a newer edit has not already superseded this agent's entry.
    const current = agentTasks.launchCommands?.[agent];
    if (current === (value ?? undefined)) updateCommand(previous);
    throw e;
  } finally {
    saving.value = false;
  }
  ctx.invalidateAgentReadiness?.(agent);
  if (!value) {
    void ctx.ensureAgentReadiness?.(agent);
  }
}

/** Validate and save on Enter or blur. Returns true if the current draft is valid and settled. */
async function commit(): Promise<boolean> {
  const trimmed = draft.value.trim();
  const agent = props.agent;
  draft.value = trimmed;
  testNotice.value = null;

  if (!trimmed) {
    const current = ++inspectGeneration;
    inspecting.value = false;
    lastInspected = null;
    inspectResult.value = null;
    errorMessage.value = "";
    if (savedCommand.value) {
      try {
        await writeLaunchCommand(agent, null);
      } catch (e) {
        if (current === inspectGeneration) {
          errorMessage.value = String(e);
        }
        return false;
      }
    }
    return current === inspectGeneration;
  }

  const current = ++inspectGeneration;
  inspecting.value = true;
  let result: LaunchCommandInspectResult;
  try {
    result = await agentLaunchCommandInspect(agent, trimmed);
  } catch (e) {
    if (current === inspectGeneration) {
      lastInspected = null;
      errorMessage.value = String(e);
      inspecting.value = false;
    }
    return false;
  }
  if (current !== inspectGeneration) return false;
  inspecting.value = false;
  lastInspected = { agent, command: trimmed };
  inspectResult.value = result;
  if (!result.valid) {
    errorMessage.value = formatInspectError(result);
    return false;
  }
  errorMessage.value = "";
  if (trimmed !== savedCommand.value) {
    try {
      await writeLaunchCommand(agent, trimmed);
    } catch (e) {
      if (current === inspectGeneration) {
        errorMessage.value = String(e);
      }
      return false;
    }
  }
  return current === inspectGeneration;
}

function onInput(event: Event) {
  inspectGeneration++;
  testGeneration++;
  inspecting.value = false;
  testing.value = false;
  draft.value = (event.target as HTMLInputElement).value;
  testNotice.value = null;
  if (errorMessage.value) errorMessage.value = "";
}

let suppressBlurCommit = false;

function onKeydown(event: KeyboardEvent) {
  const el = event.target as HTMLInputElement;
  if (event.key === "Enter") {
    event.preventDefault();
    suppressBlurCommit = true;
    void commit();
    el.blur();
  } else if (event.key === "Escape") {
    event.preventDefault();
    suppressBlurCommit = true;
    inspectGeneration++;
    testGeneration++;
    inspecting.value = false;
    testing.value = false;
    draft.value = savedCommand.value;
    el.value = savedCommand.value;
    testNotice.value = null;
    errorMessage.value = "";
    void refreshInspect(savedCommand.value);
    el.blur();
  }
}

function onChange() {
  if (suppressBlurCommit) {
    suppressBlurCommit = false;
    return;
  }
  void commit();
}

function onBlur() {
  if (suppressBlurCommit) {
    suppressBlurCommit = false;
  }
}

async function resetToDefault() {
  if (saving.value) return;
  const agent = props.agent;
  inspectGeneration++;
  testGeneration++;
  inspecting.value = false;
  testing.value = false;
  lastInspected = null;
  draft.value = "";
  inspectResult.value = null;
  errorMessage.value = "";
  testNotice.value = null;
  if (savedCommand.value) {
    try {
      await writeLaunchCommand(agent, null);
    } catch (e) {
      errorMessage.value = String(e);
    }
  }
}

async function runTest() {
  if (busy.value) return;
  const trimmed = draft.value.trim();
  const agent = props.agent;
  if (trimmed !== savedCommand.value) {
    const ok = await commit();
    if (!ok) return;
  } else if (errorMessage.value) {
    return;
  }
  const currentTest = ++testGeneration;
  testing.value = true;
  testNotice.value = null;
  try {
    // Always pass the explicit command string (including "" for default) so a test right after
    // clearing/resetting never falls back to a stale on-disk config.
    const result = await agentLaunchCommandTest(agent, trimmed);
    if (currentTest !== testGeneration) return;
    testNotice.value = {
      err: false,
      text: t("settings.agentTasks.launchCommand.testOpened", {
        command: result.executable,
      }),
    };
  } catch (e) {
    if (currentTest !== testGeneration) return;
    testNotice.value = { err: true, text: String(e) };
  } finally {
    if (currentTest === testGeneration) testing.value = false;
  }
}

const resolvedSummary = computed(() => {
  const res = inspectResult.value;
  if (!res || res.empty || !res.valid || !res.executable) return "";
  const parts = [res.executable];
  if (res.viaPowershell) parts.push(t("settings.agentTasks.launchCommand.viaPowershell"));
  if (res.envKeys.length > 0) {
    parts.push(
      t("settings.agentTasks.launchCommand.envKeys", { keys: res.envKeys.join(", ") }),
    );
  }
  if (props.preferDesktop) {
    parts.push(t("settings.agentTasks.launchCommand.terminalOnly"));
  }
  return parts.join(" · ");
});

const missingDefaultCli = computed(
  () =>
    !savedCommand.value &&
    !draft.value.trim() &&
    readinessItem.value !== null &&
    !readinessItem.value.binaryReady &&
    !readinessItem.value.executable,
);

const hasCaption = computed(
  () =>
    testNotice.value !== null ||
    errorMessage.value.length > 0 ||
    missingDefaultCli.value ||
    resolvedSummary.value.length > 0,
);
</script>

<template>
  <SRow
    :id="`cli-command-${agent}`"
    class="sx-field-row launch-cmd-row"
    :title="t('settings.agentTasks.launchCommand.title')"
    :tip="t('settings.agentTasks.launchCommand.tip')"
    :data-testid="`launch-command-row-${agent}`"
  >
    <input
      class="input launch-cmd-input"
      :class="{ 'is-error': !!errorMessage }"
      type="text"
      spellcheck="false"
      autocomplete="off"
      :value="draft"
      :placeholder="defaultCommand"
      :aria-label="t('settings.agentTasks.launchCommand.title')"
      :data-testid="`launch-command-input-${agent}`"
      @input="onInput"
      @change="onChange"
      @blur="onBlur"
      @keydown="onKeydown"
    />
    <button
      type="button"
      class="btn"
      :disabled="busy || !!errorMessage"
      :data-testid="`launch-command-test-${agent}`"
      @mousedown.prevent
      @click="void runTest()"
    >
      {{ t(testing ? "settings.agentTasks.launchCommand.testing" : "settings.agentTasks.launchCommand.test") }}
    </button>
    <button
      v-if="hasCustom"
      type="button"
      class="btn"
      :disabled="busy"
      :data-testid="`launch-command-reset-${agent}`"
      @mousedown.prevent
      @click="void resetToDefault()"
    >
      {{ t("settings.agentTasks.launchCommand.reset") }}
    </button>

    <template v-if="hasCaption" #below>
      <p
        v-if="testNotice"
        class="launch-cmd-note"
        :class="{ 'is-err': testNotice.err }"
        role="status"
        :data-testid="`launch-command-notice-${agent}`"
      >
        {{ testNotice.text }}
      </p>
      <p
        v-else-if="errorMessage"
        class="launch-cmd-note is-err"
        role="alert"
        :data-testid="`launch-command-error-${agent}`"
      >
        {{ errorMessage }}
      </p>
      <p
        v-else-if="missingDefaultCli"
        class="launch-cmd-note is-warn"
        :data-testid="`launch-command-missing-${agent}`"
      >
        {{ t("settings.agentTasks.launchCommand.notDetected", { command: defaultCommand }) }}
        ·
        <a
          class="link"
          href="#"
          :data-testid="`launch-command-install-${agent}`"
          @click.prevent="void openPath(AGENT_INSTALL_DOCS[agent])"
        >{{ t("settings.agentTasks.launchCommand.installGuide") }} ↗</a>
      </p>
      <p
        v-else-if="resolvedSummary"
        class="launch-cmd-note is-path"
        :data-testid="`launch-command-summary-${agent}`"
      >
        {{ resolvedSummary }}
      </p>
    </template>
  </SRow>
</template>

<style scoped>
.launch-cmd-row :deep(.sx-row-main) {
  flex: 0 0 116px;
}
.launch-cmd-row :deep(.sx-row-ctl) {
  flex: 1 1 auto;
  max-width: none;
  min-width: 0;
}
.launch-cmd-input {
  flex: 1 1 auto;
  min-width: 0;
  width: 100%;
  font-family: var(--font-mono);
  font-size: 12px;
}
.launch-cmd-input.is-error {
  box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--sx-err) 65%, transparent);
}
.launch-cmd-input.is-error:focus {
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--sx-err) 25%, transparent);
}
.launch-cmd-note {
  margin: -5px 0 0 128px;
  font-size: 12px;
  line-height: 1.45;
  color: var(--text-secondary);
  word-break: break-word;
}
.launch-cmd-note.is-path {
  font-family: var(--font-mono);
  font-size: 11px;
  color: var(--text-tertiary);
}
.launch-cmd-note.is-err {
  color: var(--sx-err);
}
.launch-cmd-note.is-warn {
  color: var(--sx-warn);
}
@media (max-width: 680px) {
  .launch-cmd-note {
    margin-left: 0;
  }
}
</style>
