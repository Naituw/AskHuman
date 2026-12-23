<script setup lang="ts">
// Embedded New Task page inside the Agents Console window (spec gui-agent-console C4).
// Forwards preselected project/todo/host and ProjectPalette state to `NewTaskForm`.
import type { ConsoleHost } from "../../lib/desktopV7";
import type { AgentKind } from "../../lib/types";
import NewTaskForm from "../newtask/NewTaskForm.vue";

defineProps<{
  /** The project the task starts in: locked when `locked`, preselected when non-empty. */
  project: string;
  /** Optional preselected todo ID (e.g. opened from a todo row in TodosView). */
  todo?: string | null;
  /** The page is for `project` alone (opened from a project's plus icon). */
  locked?: boolean;
  /** Open the floating project picker immediately without silently auto-selecting a project. */
  requireProjectPick?: boolean;
  /** Target Mac host ID (`"local"` or paired remote host ID). */
  hostId?: string;
  /** Available hosts for the target Mac switcher. */
  hosts?: readonly ConsoleHost[];
  /** Pending todo counts per local project path, for badges inside the project picker. */
  todoCounts?: Readonly<Record<string, number>>;
  /** Incremented by the host when an explicit retarget should reset the embedded form. */
  openNonce?: number;
  /** Render inside the centered full-window Sheet modal. */
  sheetMode?: boolean;
  /** Host watches agents-updated/consoleState and supplies `launchMatchedKey` for Step 3 progress. */
  trackSessionMatch?: boolean;
  /** Matched session selection key reported by AgentsView. */
  launchMatchedKey?: string | null;
}>();

const emit = defineEmits<{
  launched: [targetHost?: string, agentKey?: string | null, launchOpId?: string | null, projectPath?: string];
  launchStart: [preserveBaseline?: boolean];
  launchTracking: [
    info: {
      hostId: string;
      projectPath: string;
      agentKind: AgentKind;
      agentKey: string | null;
      opId: string | null;
      sinceSecs: number;
    },
  ];
  targetMeta: [meta: { label: string; path: string }];
  initialPaletteChange: [active: boolean];
  draftGuardChange: [guarded: boolean];
  cancel: [];
}>();
</script>

<template>
  <NewTaskForm
    :key="`${openNonce ?? 0}::${hostId || 'local'}::${project}::${todo || ''}::${locked ? 'locked' : requireProjectPick ? 'pick' : 'open'}`"
    :lock-project="locked ? project : null"
    :initial-project="locked || !project ? null : project"
    :initial-todo="todo ?? null"
    :require-project-pick="requireProjectPick"
    :initial-host="hostId"
    :hosts="hosts"
    :todo-counts="todoCounts"
    :sheet-mode="sheetMode"
    :track-session-match="trackSessionMatch"
    :launch-matched-key="launchMatchedKey"
    @launched="(targetHost, agentKey, launchOpId, projectPath) => emit('launched', targetHost, agentKey, launchOpId, projectPath)"
    @launch-start="(preserveBaseline) => emit('launchStart', preserveBaseline)"
    @launch-tracking="(info) => emit('launchTracking', info)"
    @target-meta="(meta) => emit('targetMeta', meta)"
    @initial-palette-change="(active) => emit('initialPaletteChange', active)"
    @draft-guard-change="(guarded) => emit('draftGuardChange', guarded)"
    @cancel="emit('cancel')"
  />
</template>
