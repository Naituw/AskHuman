<script setup lang="ts">
// The Codex page's task-creation part: which route a new Codex task tries first (the Desktop App or the
// CLI in a terminal), and what the last check of that route found.
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useI18n } from "vue-i18n";
import { codexLaunchStatus, type CodexLaunchStatus } from "../../lib/ipc";
import { codexLaunchDescription } from "../../lib/codexLaunch";
import { useSettingsContext } from "./context";
import SGroup from "./shell/SGroup.vue";
import SRow from "./shell/SRow.vue";
import SSeg from "./shell/SSeg.vue";

const { t } = useI18n();
const { config, acceptExternalValue, persist, modes, modeBusy } = useSettingsContext();
const status = ref<CodexLaunchStatus | null>(null);
const saving = ref(false);
const checking = ref(false);
const resolvingPreference = ref(false);
const mismatch = computed(() => !!status.value && status.value.target !== status.value.preference);
const error = ref("");
const preference = computed(() => config.value?.codexDesktop?.launchPreference ?? "desktop");
const launchOptions = computed<{ value: "desktop" | "terminal"; label: string }[]>(() => [
  { value: "desktop", label: t("desktop.preferApp") },
  { value: "terminal", label: t("desktop.preferCli") },
]);
// The line under the choice speaks only when there is something the choice itself does not say: the
// check that follows a change, the route in use when it is not the one chosen, or no route at all.
const launchNote = computed(() => {
  if (saving.value || resolvingPreference.value) return t("desktop.checking");
  const current = status.value;
  if (!current) return "";
  return current.target === current.preference ? "" : codexLaunchDescription(current, t);
});
let generation = 0;
let disposed = false;
let unlisten: UnlistenFn | undefined;

async function refresh() {
  if (saving.value) return;
  const current = ++generation;
  checking.value = true;
  try {
    const result = await codexLaunchStatus(true);
    if (disposed || current !== generation) return;
    status.value = result;
    // Reconcile only this preference; other settings may contain unsaved edits.
    if (config.value?.codexDesktop) acceptExternalValue("codexDesktop.launchPreference", result.preference);
    error.value = "";
  } catch (e) {
    if (!disposed && current === generation) {
      if (resolvingPreference.value) status.value = null;
      error.value = String(e);
    }
  } finally {
    if (!disposed && current === generation) {
      checking.value = false;
      resolvingPreference.value = false;
    }
  }
}
async function choose(value: "desktop" | "terminal") {
  if (saving.value || !config.value?.codexDesktop || value === preference.value) return;
  ++generation;
  checking.value = false;
  const previous = preference.value;
  saving.value = true;
  resolvingPreference.value = true;
  error.value = "";
  config.value.codexDesktop.launchPreference = value;
  try {
    await persist();
  } catch (e) {
    config.value.codexDesktop.launchPreference = previous;
    error.value = String(e);
    saving.value = false;
    resolvingPreference.value = false;
    return;
  }
  saving.value = false;
  await refresh();
}
watch(() => modes.value.codex.mode, refresh);
onMounted(async () => {
  window.addEventListener("focus", refresh);
  unlisten = await listen("settings-updated", refresh);
  if (disposed) { unlisten(); return; }
  await refresh();
});
onBeforeUnmount(() => {
  disposed = true;
  ++generation;
  unlisten?.();
  window.removeEventListener("focus", refresh);
});
</script>

<template>
  <SGroup id="codex-launch" :title="t('settings.ui.agent.tasks')">
    <SRow :title="t('desktop.preference')">
      <template v-if="launchNote" #desc>
        <span role="status">{{ launchNote }}</span>
      </template>
      <SSeg
        :model-value="preference"
        :options="launchOptions"
        :label="t('desktop.preference')"
        :disabled="saving || modeBusy.codex"
        @change="choose"
      />
      <button
        v-if="mismatch && !resolvingPreference"
        type="button"
        class="btn refresh-runtime"
        :disabled="checking || saving"
        @click="refresh"
      >
        {{ t(checking ? "desktop.checking" : "desktop.refresh") }}
      </button>
    </SRow>
    <SRow v-if="error">
      <template #desc><span class="sx-sub-err" role="alert">{{ error }}</span></template>
    </SRow>
    <slot name="launch" />
  </SGroup>
</template>
