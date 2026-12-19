<script setup lang="ts">
// The page of a new task in the Agent window (spec gui-agent-console C4). Opened from the sidebar's button it lets the
// project be chosen, the selected session's project being the default; opened from a project's plus it is for that
// project alone. The form is the shared `NewTaskForm`; a launch is reported to the parent, which shows the new session.
import type { ConsoleHost } from "../../lib/desktopV7";
import NewTaskForm from "../newtask/NewTaskForm.vue";

defineProps<{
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
}>();
</script>

<template>
  <NewTaskForm
    :key="`${hostId || 'local'}::${project}::${locked ? 'locked' : 'open'}`"
    :lock-project="locked ? project : null"
    :initial-project="locked || !project ? null : project"
    :initial-host="hostId"
    :hosts="hosts"
    @launched="(targetHost, agentKey, launchOpId) => emit('launched', targetHost, agentKey, launchOpId)"
  />
</template>
