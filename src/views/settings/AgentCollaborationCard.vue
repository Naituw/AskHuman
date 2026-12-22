<script setup lang="ts">
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import { saveAgentCollaborationSettings } from "../../lib/ipc";
import type { AgentCollaborationConfig, AgentId, CollabPolicy, RexPlacementMode } from "../../lib/types";
import { useSettingsContext } from "./context";
import { AGENT_IDS } from "./nav";
import { AGENT_TITLES } from "./navLabels";
import SCallout from "./shell/SCallout.vue";
import SGroup from "./shell/SGroup.vue";
import SRow from "./shell/SRow.vue";
import SSwitch from "./shell/SSwitch.vue";

const { t } = useI18n();
const { config } = useSettingsContext();
const pending = ref<AgentCollaborationConfig>();
const settings = computed(() => pending.value ?? config.value?.agentCollaboration);
const error = ref("");
const policies = ["ask", "allow", "deny"] as const;
const placements = ["auto", "split", "float", "tab"] as const;
const limits = { maxDepth: 16, maxChildrenPerParent: 64 } as const;
const from = ref<AgentId>("claude");
const to = ref<AgentId>("codex");
const policy = ref<CollabPolicy>("ask");
const pair = computed(() => `${from.value}->${to.value}`);
const label = (key: string) => t(`settings.agentCollaboration.${key}`);

async function save(change: Partial<AgentCollaborationConfig>) {
  if (!config.value || !settings.value || pending.value) return;
  error.value = "";
  const previous = settings.value;
  pending.value = { ...previous, ...change };
  try {
    const saved = await saveAgentCollaborationSettings(pending.value, previous);
    config.value.agentCollaboration = saved;
  } catch (reason) {
    error.value = String(reason);
  } finally {
    pending.value = undefined;
  }
}

function targetChanged(id: AgentId, value: CollabPolicy | "") {
  const targets = { ...settings.value!.targets };
  if (value) targets[id] = value;
  else delete targets[id];
  save({ targets });
}

function removePair(key: string) {
  const pairs = { ...settings.value!.pairs };
  delete pairs[key];
  save({ pairs });
}

function pairTitle(key: string) {
  const [source, target] = key.split("->") as AgentId[];
  return t("settings.agentCollaboration.pairTitle", { from: AGENT_TITLES[source], to: AGENT_TITLES[target] });
}

function changeLimit(key: keyof typeof limits, input: HTMLInputElement) {
  const value = input.valueAsNumber;
  if (!Number.isInteger(value) || value < 1 || value > limits[key]) {
    input.value = String(settings.value![key]);
    return;
  }
  save({ [key]: value });
}
</script>

<template>
  <SGroup v-if="settings" id="agent-collaboration">
    <template #title>
      {{ label("title") }}
      <span class="sx-badge">{{ t("settings.ui.common.experimental") }}</span>
    </template>
    <SRow :title="label('enabled')" :desc="label('enabledDesc')">
      <SSwitch :model-value="settings.enabled" :label="label('enabled')" :disabled="!!pending"
        testid="collaboration-enabled" @change="enabled => save({ enabled })" />
    </SRow>
    <template v-if="settings.enabled">
      <SRow v-for="key in (['defaultPolicy', 'adoptPolicy'] as const)" :key="key"
        :title="label(key)" :desc="label(key + 'Desc')">
        <select class="select" :aria-label="label(key)" :data-testid="key" :disabled="!!pending"
          :value="settings[key]" @change="save({ [key]: ($event.target as HTMLSelectElement).value })">
          <option v-for="p in policies" :key="p" :value="p">{{ label(p) }}</option>
        </select>
      </SRow>
      <SRow :title="label('targets')" :desc="label('targetsDesc')" />
      <SRow v-for="id in AGENT_IDS" :key="id" :title="AGENT_TITLES[id]">
        <select class="select" :aria-label="AGENT_TITLES[id]" :data-testid="`target-${id}`"
          :disabled="!!pending" :value="settings.targets[id] ?? ''"
          @change="targetChanged(id, ($event.target as HTMLSelectElement).value as CollabPolicy | '')">
          <option value="">{{ t("settings.agentCollaboration.inherit", { policy: label(settings.defaultPolicy) }) }}</option>
          <option v-for="p in policies" :key="p" :value="p">{{ label(p) }}</option>
        </select>
      </SRow>
      <SRow :title="label('pairs')" :desc="label('pairsDesc')">
        <template #below>
          <div class="pair-controls">
            <select v-model="from" class="select" :aria-label="label('from')" data-testid="pair-from">
              <option v-for="id in AGENT_IDS" :key="id" :value="id">{{ AGENT_TITLES[id] }}</option>
            </select>
            <span>{{ label("to") }}</span>
            <select v-model="to" class="select" :aria-label="label('target')" data-testid="pair-to">
              <option v-for="id in AGENT_IDS" :key="id" :value="id">{{ AGENT_TITLES[id] }}</option>
            </select>
            <select v-model="policy" class="select" :aria-label="label('pairPolicy')" data-testid="pair-policy">
              <option v-for="p in policies" :key="p" :value="p">{{ label(p) }}</option>
            </select>
            <button class="btn" type="button" data-testid="pair-add" :disabled="!!pending || !!settings.pairs[pair]"
              @click="save({ pairs: { ...settings.pairs, [pair]: policy } })">{{ label("add") }}</button>
          </div>
        </template>
      </SRow>
      <SRow v-for="(value, key) in settings.pairs" :key="key" :title="pairTitle(key)">
        <span>{{ label(value) }}</span>
        <button class="btn" type="button" :disabled="!!pending" data-testid="pair-remove"
          @click="removePair(key)">{{ label("remove") }}</button>
      </SRow>
      <SRow v-for="(max, key) in limits" :key="key" :title="label(key)">
        <input class="input num" type="number" min="1" :max="max" :value="settings[key]"
          :aria-label="label(key)" :data-testid="key" :disabled="!!pending"
          @change="changeLimit(key, $event.target as HTMLInputElement)" />
      </SRow>
      <SRow :title="label('allowYoloSpawn')" :desc="label('yoloDesc')">
        <SSwitch :model-value="settings.allowYoloSpawn" :label="label('allowYoloSpawn')" :disabled="!!pending"
          testid="allowYoloSpawn" @change="allowYoloSpawn => save({ allowYoloSpawn })" />
      </SRow>
      <SRow :title="label('rexPlacement')">
        <select class="select" :aria-label="label('rexPlacement')" data-testid="rexPlacement"
          :disabled="!!pending" :value="settings.rexPlacement"
          @change="save({ rexPlacement: ($event.target as HTMLSelectElement).value as RexPlacementMode })">
          <option v-for="mode in placements" :key="mode" :value="mode">{{ label(mode) }}</option>
        </select>
      </SRow>
    </template>
  </SGroup>
  <SCallout v-if="error" tone="err" role="alert">{{ error }}</SCallout>
</template>

<style scoped>
.pair-controls {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
}
</style>
