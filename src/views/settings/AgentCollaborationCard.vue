<script setup lang="ts">
import { computed, ref, unref, watch } from "vue";
import { useI18n } from "vue-i18n";
import type { AgentId, CollabPolicy } from "../../lib/types";
import { useSettingsContext } from "./context";
import { AGENT_TITLES } from "./navLabels";
import SAdvanced from "./shell/SAdvanced.vue";
import SCallout from "./shell/SCallout.vue";
import SGroup from "./shell/SGroup.vue";
import SInfo from "./shell/SInfo.vue";
import SRow from "./shell/SRow.vue";
import SSeg from "./shell/SSeg.vue";
import SSwitch from "./shell/SSwitch.vue";
import { useAgentCollaboration } from "./useAgentCollaboration";

const { t } = useI18n();
const ctx = useSettingsContext();
const onMac = computed(() => unref(ctx.isMac) !== false);
const { settings, busy, error, save, removePair, clearPairs } = useAgentCollaboration();

const label = (key: string) => t(`settings.agentCollaboration.${key}`);
const policyChoices = ["ask", "allow", "deny"] as const;
const defaultOptions = computed(() =>
  policyChoices.map((value) => ({ value, label: label(value), testid: `defaultPolicy-${value}` })),
);
const adoptOptions = computed(() =>
  policyChoices.map((value) => ({ value, label: label(value), testid: `adoptPolicy-${value}` })),
);
const spawnPermissionOptions = computed(() => [
  { value: "inherit" as const, label: label("inheritYolo") },
  { value: "agent-default" as const, label: label("agentDefault") },
]);
const autoCloseOptions = computed(() => {
  const options = [
    { value: 0, label: label("autoCloseOff") },
    { value: 60, label: label("autoClose1m") },
    { value: 300, label: label("autoClose5m") },
    { value: 600, label: label("autoClose10m") },
  ];
  const secs = settings.value?.autoCloseGraceSecs;
  if (secs !== undefined && !options.some(option => option.value === secs)) {
    options.push({ value: secs, label: t("settings.agentCollaboration.autoCloseCustom", { secs }) });
  }
  return options;
});

const pairEntries = computed(() =>
  Object.entries(settings.value?.pairs ?? {}) as [string, CollabPolicy][],
);
const pairsOpen = ref(false);
watch(
  () => pairEntries.value.length,
  (count) => {
    if (count === 0) pairsOpen.value = false;
  },
);

function pairTitle(key: string): string {
  const [source, target] = key.split("->") as AgentId[];
  return t("settings.agentCollaboration.pairTitle", {
    from: AGENT_TITLES[source] ?? source,
    to: AGENT_TITLES[target] ?? target,
  });
}

function toggleRexOptimize(optimize: boolean) {
  void save({ rexPlacement: optimize ? "auto" : "tab" });
}
</script>

<template>
  <SGroup v-if="settings" id="agent-collaboration">
    <template #title>
      {{ label("title") }}
      <span class="sx-badge">{{ t("settings.ui.common.experimental") }}</span>
      <SInfo :text="label('desc')" />
    </template>

    <SRow id="agent-collaboration-enabled" :title="label('enabled')" :tip="label('enabledDesc')">
      <SSwitch
        :model-value="settings.enabled"
        :label="label('enabled')"
        :disabled="busy"
        testid="collaboration-enabled"
        @change="(enabled: boolean) => save({ enabled })"
      />
    </SRow>

    <template v-if="settings.enabled">
      <SRow id="agent-collaboration-default" :title="label('defaultPolicy')" :tip="label('defaultPolicyDesc')">
        <SSeg
          :model-value="settings.defaultPolicy"
          :options="defaultOptions"
          :label="label('defaultPolicy')"
          :disabled="busy"
          @change="(defaultPolicy: CollabPolicy) => save({ defaultPolicy })"
        />
      </SRow>

      <SRow
        v-if="pairEntries.length > 0"
        id="agent-collaboration-pairs"
        :title="label('pairs')"
        :tip="label('pairsDesc')"
      >
        <button
          class="btn"
          type="button"
          data-testid="pairs-manage"
          :disabled="busy"
          @click="pairsOpen = true"
        >
          {{ t("settings.agentCollaboration.managePairs", { n: pairEntries.length }) }}
        </button>
      </SRow>

      <SAdvanced>
        <SRow id="agent-collaboration-adopt" :title="label('adoptPolicy')" :tip="label('adoptPolicyDesc')">
          <SSeg
            :model-value="settings.adoptPolicy"
            :options="adoptOptions"
            :label="label('adoptPolicy')"
            :disabled="busy"
            @change="(adoptPolicy: CollabPolicy) => save({ adoptPolicy })"
          />
        </SRow>

        <SRow id="agent-collaboration-yolo" :title="label('allowYoloSpawn')" :tip="label('yoloDesc')">
          <SSwitch
            :model-value="settings.allowYoloSpawn"
            :label="label('allowYoloSpawn')"
            :disabled="busy"
            testid="allowYoloSpawn"
            @change="(allowYoloSpawn: boolean) => save({ allowYoloSpawn })"
          />
        </SRow>

        <SRow
          v-if="settings.allowYoloSpawn"
          id="agent-collaboration-spawn-permission"
          :title="label('defaultSpawnPermission')"
          :tip="label('spawnPermissionDesc')"
        >
          <SSeg
            :model-value="settings.defaultSpawnPermission"
            :options="spawnPermissionOptions"
            :label="label('defaultSpawnPermission')"
            :disabled="busy"
            @change="(defaultSpawnPermission) => save({ defaultSpawnPermission })"
          />
        </SRow>

        <SRow
          id="agent-collaboration-worktree-trust"
          :title="label('inheritWorktreeTrust')"
          :tip="label('inheritWorktreeTrustTip')"
        >
          <SSwitch
            :model-value="settings.inheritWorktreeTrust ?? true"
            :label="label('inheritWorktreeTrust')"
            :disabled="busy"
            testid="inherit-worktree-trust"
            @change="(inheritWorktreeTrust: boolean) => save({ inheritWorktreeTrust })"
          />
        </SRow>

        <SRow id="agent-collaboration-autoclose" :title="label('autoCloseTitle')" :tip="label('autoCloseTip')">
          <SSeg
            :model-value="settings.autoCloseGraceSecs"
            :options="autoCloseOptions"
            :label="label('autoCloseTitle')"
            :disabled="busy"
            @change="(autoCloseGraceSecs: number) => save({ autoCloseGraceSecs })"
          />
        </SRow>

        <SRow
          v-if="onMac"
          id="agent-collaboration-rex"
          :title="label('rexOptimizeTitle')"
          :tip="label('rexOptimizeTip')"
        >
          <SSwitch
            :model-value="settings.rexPlacement !== 'tab'"
            :label="label('rexOptimizeTitle')"
            :disabled="busy"
            testid="rex-optimize"
            @change="toggleRexOptimize"
          />
        </SRow>
      </SAdvanced>
    </template>
  </SGroup>
  <SCallout v-if="error" tone="err" role="alert">{{ error }}</SCallout>

  <div v-if="pairsOpen && pairEntries.length > 0" class="workspace-panel-backdrop" @click.self="pairsOpen = false">
    <section
      class="workspace-panel collab-pairs-panel"
      role="dialog"
      aria-modal="true"
      :aria-label="label('pairs')"
    >
      <header class="workspace-panel-toolbar">
        <button class="workspace-toolbar-done" type="button" data-testid="pairs-done" @click="pairsOpen = false">
          {{ label("done") }}
        </button>
        <h2>{{ label("pairs") }}</h2>
        <button
          v-if="pairEntries.length > 1"
          class="btn"
          type="button"
          data-testid="pairs-clear"
          :disabled="busy"
          @click="clearPairs"
        >
          {{ label("clearAll") }}
        </button>
        <span v-else class="collab-toolbar-spacer" aria-hidden="true" />
      </header>

      <div class="collab-pairs-list">
        <div v-for="[key, value] in pairEntries" :key="key" class="collab-pair-row">
          <span class="collab-pair-title">{{ pairTitle(key) }}</span>
          <span class="collab-pair-policy">{{ label(value) }}</span>
          <button
            class="btn"
            type="button"
            data-testid="pair-remove"
            :disabled="busy"
            @click="removePair(key)"
          >
            {{ label("remove") }}
          </button>
        </div>
      </div>
    </section>
  </div>
</template>

<style scoped>
.collab-pairs-panel {
  max-width: 460px;
}
.collab-toolbar-spacer {
  width: 48px;
}
.collab-pairs-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 12px 16px 16px;
  overflow-y: auto;
}
.collab-pair-row {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 8px 10px;
  border-radius: 8px;
  background: var(--sx-surface-soft, rgba(127, 127, 127, 0.08));
}
.collab-pair-title {
  flex: 1;
  min-width: 0;
  font-size: 13px;
}
.collab-pair-policy {
  font-size: 12px;
  color: var(--text-secondary);
}
</style>
