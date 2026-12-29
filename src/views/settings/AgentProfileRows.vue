<script setup lang="ts">
// The rows of an Agent's extra directories: isolated homes found on this computer that wait for an
// explicit opt-in, the configured ones with their state and what can be done with them, and the form
// that adds one. They are rows of whatever card holds them: AgentProfilesSection puts them in a group
// of their own or among the advanced options of the Agent's page, and owns whether the form is open.
import { ref } from "vue";
import { useI18n } from "vue-i18n";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import type { AgentId, DiscoveredProfileInfo, ExtraProfileStatus } from "../../lib/types";
import SPill from "./shell/SPill.vue";
import SRow from "./shell/SRow.vue";
import SSwitch from "./shell/SSwitch.vue";

const props = defineProps<{
  agent: AgentId;
  profiles: ExtraProfileStatus[];
  discovered: DiscoveredProfileInfo[];
  busy: boolean;
  /** Whether the form that adds a directory is showing. */
  adding: boolean;
}>();

const emit = defineEmits<{
  (e: "add", root: string, label?: string, source?: "discovered" | "manual"): void;
  (e: "toggle", id: string, enabled: boolean, detach?: boolean): void;
  (e: "remove", id: string, detach?: boolean): void;
  (e: "sync", id: string): void;
  (e: "dismiss", root: string): void;
  (e: "reveal", id: string): void;
  /** A directory was submitted from the form, which can close now. */
  (e: "added"): void;
}>();

const { t } = useI18n();
const draftRoot = ref("");
const draftLabel = ref("");

async function pickDirectory() {
  try {
    const selected = await openDialog({ directory: true, multiple: false });
    if (typeof selected === "string" && selected.trim()) {
      draftRoot.value = selected.trim();
    }
  } catch {
    /* dialog unavailable in non-tauri test environments */
  }
}

function submitAdd() {
  const root = draftRoot.value.trim();
  if (!root || props.busy) return;
  const label = draftLabel.value.trim() || undefined;
  emit("add", root, label, "manual");
  draftRoot.value = "";
  draftLabel.value = "";
  emit("added");
}

function stateTone(state: ExtraProfileStatus["state"]): "ok" | "err" | "muted" {
  if (state === "synced") return "ok";
  if (state === "conflict" || state === "rootMissing") return "err";
  return "muted";
}

function stateLabel(state: ExtraProfileStatus["state"]): string {
  return t(`settings.integration.profiles.state.${state}`);
}
</script>

<template>
  <!-- Isolated Antigravity directories found on this Mac, waiting for an explicit opt-in. -->
  <SRow v-for="item in discovered" :key="item.root" :data-testid="`discovered-profile-${item.root}`">
    <template #title>
      {{ item.label }}
      <SPill tone="muted" flat>{{ t("settings.integration.profiles.discoveredBadge") }}</SPill>
    </template>
    <template #desc>
      <span class="sx-line sx-path agent-path" :title="item.root">{{ item.displayRoot || item.root }}</span>
    </template>
    <button type="button" class="btn btn-update" :disabled="busy" @click="emit('add', item.root, item.label, 'discovered')">
      {{ t("settings.integration.profiles.enableAction") }}
    </button>
    <button type="button" class="btn" :disabled="busy" @click="emit('dismiss', item.root)">
      {{ t("settings.integration.profiles.ignoreAction") }}
    </button>
  </SRow>

  <SRow v-for="profile in profiles" :key="profile.id" :data-testid="`extra-profile-${profile.id}`">
    <template #title>
      {{ profile.label }}
      <SPill :tone="stateTone(profile.state)" dot flat>{{ stateLabel(profile.state) }}</SPill>
    </template>
    <template #desc>
      <span class="sx-line sx-path agent-path" :title="profile.root">{{ profile.displayRoot || profile.root }}</span>
      <span v-if="profile.error" class="sx-line sx-sub-err">{{ profile.error }}</span>
      <span v-if="profile.hostPluginDisabled" class="sx-line sx-sub-err">{{
        t("settings.integration.antigravityPluginDisabled")
      }}</span>
      <span v-else-if="profile.enabled && profile.mcpGrant === false" class="sx-line">{{
        t("settings.integration.antigravityProfileGrantHint", {
          settingsPath: `${(profile.displayRoot || profile.root).replace(/[\\/]+$/, "")}/antigravity-cli/settings.json`,
        })
      }}</span>
    </template>
    <button
      v-if="profile.enabled && profile.needsUpdate"
      type="button"
      class="btn btn-update"
      :disabled="busy"
      @click="emit('sync', profile.id)"
    >
      <span class="dot-update"></span>{{ t("settings.integration.profiles.syncAction") }}
    </button>
    <button v-if="profile.state !== 'rootMissing'" type="button" class="btn" :disabled="busy" @click="emit('reveal', profile.id)">
      {{ t("settings.integration.profiles.revealAction") }}
    </button>
    <button v-if="profile.state === 'conflict'" type="button" class="btn" :disabled="busy" @click="emit('remove', profile.id, true)">
      {{ t("settings.integration.profiles.detachAction") }}
    </button>
    <button type="button" class="btn" :disabled="busy" @click="emit('remove', profile.id, false)">
      {{ t("settings.integration.profiles.removeAction") }}
    </button>
    <SSwitch
      :model-value="profile.enabled"
      :disabled="busy"
      :label="profile.label"
      @change="(enabled: boolean) => emit('toggle', profile.id, enabled, false)"
    />
  </SRow>

  <SRow v-if="adding" :data-testid="`profile-add-form-${agent}`">
    <template #below>
      <div class="profile-add">
        <div class="profile-add-row">
          <input
            v-model="draftRoot"
            type="text"
            class="input"
            :placeholder="t('settings.integration.profiles.pathPlaceholder')"
            @keydown.enter.prevent="submitAdd"
          />
          <button type="button" class="btn" :disabled="busy" @click="pickDirectory">
            {{ t("settings.integration.profiles.browseAction") }}
          </button>
        </div>
        <div class="profile-add-row">
          <input
            v-model="draftLabel"
            type="text"
            class="input"
            :placeholder="t('settings.integration.profiles.labelPlaceholder')"
            @keydown.enter.prevent="submitAdd"
          />
          <button type="button" class="btn btn-update" :disabled="busy || !draftRoot.trim()" @click="submitAdd">
            {{ t("settings.integration.profiles.confirmAddAction") }}
          </button>
        </div>
      </div>
    </template>
  </SRow>
</template>

<style scoped>
.profile-add {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.profile-add-row {
  display: flex;
  gap: 8px;
}
.profile-add-row .input {
  flex: 1;
  min-width: 0;
}
</style>
