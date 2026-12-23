<script setup lang="ts">
// Multi-stage launch progress inside the New Task sheet (mirrors iOS TaskProgressScreen).
import { ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import BrandBadge from "../setup/BrandBadge.vue";
import { resolveAgentBadgeId } from "../setup/brandBadges";
import type { AgentKind } from "../../lib/types";

export type LaunchStepState = "waiting" | "running" | "done" | "failed";

export interface LaunchProgressStep {
  id: string;
  label: string;
  state: LaunchStepState;
  elapsedText?: string;
}

export type LaunchProgressOutcome = "running" | "ok" | "err" | "unknown" | "unmatched";

const props = defineProps<{
  agentKind: AgentKind;
  agentLabel: string;
  projectName: string;
  hostLabel: string;
  modelSummary: string;
  prompt: string;
  steps: readonly LaunchProgressStep[];
  outcome: LaunchProgressOutcome;
  errorMessage?: string;
  canRetry?: boolean;
  canEdit?: boolean;
}>();

const emit = defineEmits<{
  retry: [];
  edit: [];
}>();

const { t } = useI18n();

// Animate only icons that newly transition into `done` or `failed`, keeping earlier checkmarks steady.
const poppedIds = ref<ReadonlySet<string>>(new Set());
const previousStates = new Map<string, LaunchStepState>();

watch(
  () => props.steps.map((step) => `${step.id}:${step.state}`).join("|"),
  () => {
    const nextPopped = new Set<string>();
    for (const step of props.steps) {
      const prev = previousStates.get(step.id);
      if (prev && prev !== step.state && (step.state === "done" || step.state === "failed")) {
        nextPopped.add(step.id);
      }
      previousStates.set(step.id, step.state);
    }
    poppedIds.value = nextPopped;
  },
  { immediate: true },
);
</script>

<template>
  <div class="ntc-prog-stage" data-testid="nt-launch-progress">
    <div class="ntc-prog-summary">
      <div class="ntc-prog-summary-head">
        <BrandBadge
          :id="resolveAgentBadgeId(agentKind)"
          size="chip"
          :label="agentLabel"
          :title="agentLabel"
        />
        <span class="ntc-prog-summary-title">{{ agentLabel }} · {{ projectName }}</span>
        <span class="ntc-prog-summary-meta">
          {{ hostLabel }}<template v-if="modelSummary"> · {{ modelSummary }}</template>
        </span>
      </div>
      <p v-if="prompt" class="ntc-prog-summary-prompt">{{ prompt }}</p>
    </div>

    <div class="ntc-prog-steps" role="status" aria-live="polite">
      <div
        v-for="step in steps"
        :key="step.id"
        class="ntc-prog-step"
        :class="step.state"
        :data-step-id="step.id"
        :data-step-state="step.state"
      >
        <span class="ntc-prog-ico" aria-hidden="true">
          <span v-if="step.state === 'done'" class="ntc-prog-check" :class="{ pop: poppedIds.has(step.id) }">
            <svg viewBox="0 0 24 24"><path d="m5 13 4 4L19 7" /></svg>
          </span>
          <span v-else-if="step.state === 'running'" class="ntc-prog-spinner" />
          <span v-else-if="step.state === 'failed'" class="ntc-prog-fail-ico" :class="{ pop: poppedIds.has(step.id) }">
            <svg viewBox="0 0 24 24"><path d="m7 7 10 10M17 7 7 17" /></svg>
          </span>
          <span v-else class="ntc-prog-wait" />
        </span>
        <span class="ntc-prog-label">{{ step.label }}</span>
        <span v-if="step.elapsedText" class="ntc-prog-time">{{ step.elapsedText }}</span>
      </div>
    </div>

    <div v-if="outcome === 'ok'" class="ntc-prog-outcome ok" data-testid="nt-progress-ok">
      <div class="ntc-prog-outcome-head">
        <span class="ntc-prog-check ntc-prog-check--sm" aria-hidden="true">
          <svg viewBox="0 0 24 24"><path d="m5 13 4 4L19 7" /></svg>
        </span>
        <span>{{ t("newTask.progress.running") }}</span>
      </div>
    </div>

    <div v-else-if="outcome === 'unmatched'" class="ntc-prog-outcome warn" data-testid="nt-progress-unmatched">
      <div class="ntc-prog-outcome-head">
        <span class="ntc-prog-warn-ico" aria-hidden="true">!</span>
        <span>{{ t("newTask.progress.unmatchedTitle") }}</span>
      </div>
      <p class="ntc-prog-outcome-msg">{{ errorMessage || t("newTask.progress.unmatchedBody") }}</p>
    </div>

    <div v-else-if="outcome === 'err' || outcome === 'unknown'" class="ntc-prog-outcome" :class="outcome === 'unknown' ? 'warn' : 'err'" role="alert" data-testid="nt-progress-err">
      <div class="ntc-prog-outcome-head">
        <span v-if="outcome === 'unknown'" class="ntc-prog-warn-ico" aria-hidden="true">!</span>
        <span v-else class="ntc-prog-fail-ico ntc-prog-fail-ico--sm" aria-hidden="true">
          <svg viewBox="0 0 24 24"><path d="m7 7 10 10M17 7 7 17" /></svg>
        </span>
        <span>{{ t(outcome === "unknown" ? "newTask.progress.unknownTitle" : "newTask.progress.failedTitle") }}</span>
      </div>
      <p v-if="errorMessage" class="ntc-prog-outcome-msg">{{ errorMessage }}</p>
      <div class="ntc-prog-actions">
        <button
          v-if="canRetry"
          type="button"
          class="ntc-prog-btn primary"
          data-testid="nt-progress-retry"
          @click="emit('retry')"
        >
          {{ t("newTask.progress.retry") }}
        </button>
        <button
          v-if="canEdit"
          type="button"
          class="ntc-prog-btn secondary"
          data-testid="nt-progress-edit"
          @click="emit('edit')"
        >
          {{ t("newTask.progress.backToEdit") }}
        </button>
      </div>
    </div>
  </div>
</template>
