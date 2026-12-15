<script setup lang="ts">
// The page of a new task in the Agent window (spec gui-agent-console C4). Opened from the sidebar's button it lets the
// project be chosen, the selected session's project being the default; opened from a project's plus it is for that
// project alone. The form is the shared `NewTaskForm`; a launch is reported to the parent, which shows the new session.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import type { ConsoleHost } from "../../lib/desktopV7";
import NewTaskForm from "../newtask/NewTaskForm.vue";
import { displayProjectPath } from "../../lib/projectPath";
import { basename } from "./model";

const { t } = useI18n();

const props = defineProps<{
  /** The project the task starts in: the only one when `locked`, else the one chosen first. */
  project: string;
  /** The page is for `project` alone. */
  locked?: boolean;
  /** Target Mac host ID (`"local"` or paired remote host ID). */
  hostId?: string;
  /** Available hosts for the target Mac switcher. */
  hosts?: readonly ConsoleHost[];
}>();

const emit = defineEmits<{
  launched: [targetHost?: string, agentKey?: string | null, launchOpId?: string | null];
  close: [];
}>();

const hostLabel = computed(() => {
  if (!props.hostId || props.hostId === "local") return "";
  return props.hosts?.find((h) => h.hostId === props.hostId)?.hostName || props.hostId;
});
</script>

<template>
  <div class="ntp">
    <header class="ws-head" data-tauri-drag-region="deep">
      <h1 class="ws-head-title">{{ t("newTask.title") }}</h1>
      <span v-if="locked" class="ws-head-meta">
        <span class="ws-meta-where ntp-proj" :title="displayProjectPath(project)">{{ basename(project) }}</span>
        <span v-if="hostLabel" class="ws-meta-mac ntp-host">{{ hostLabel }}</span>
      </span>
      <div class="ws-head-actions">
        <button class="ws-icon-btn" type="button" :title="t('agents.confirmCancel')" :aria-label="t('agents.confirmCancel')" data-testid="new-task-close" @click="emit('close')">
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m6 6 12 12M18 6 6 18" /></svg>
        </button>
      </div>
    </header>
    <NewTaskForm
      :key="`${hostId || 'local'}::${project}::${locked ? 'locked' : 'open'}`"
      :lock-project="locked ? project : null"
      :initial-project="locked || !project ? null : project"
      :initial-host="hostId"
      :hosts="hosts"
      @launched="(targetHost, agentKey, launchOpId) => emit('launched', targetHost, agentKey, launchOpId)"
    />
  </div>
</template>

<style scoped>
.ntp {
  flex: 1 1 auto;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
</style>
