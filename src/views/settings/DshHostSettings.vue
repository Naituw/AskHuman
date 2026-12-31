<script setup lang="ts">
// The DeepSeek Harness page's task-creation part (docs/specs/deepseek-harness-integration.md §6.8):
// which route a new task tries first, and the hosts (dsh web, the Desktop App, dsh headless) whose
// AskHuman plugin is connected right now, each with what it can do.
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useI18n } from "vue-i18n";
import { dshLaunchStatus, type DshHost, type DshLaunchStatus } from "../../lib/ipc";
import { dshLaunchDescription } from "../../lib/dshLaunch";
import { useSettingsContext } from "./context";
import SGroup from "./shell/SGroup.vue";
import SInfo from "./shell/SInfo.vue";
import SPill from "./shell/SPill.vue";
import SRow from "./shell/SRow.vue";
import SSeg from "./shell/SSeg.vue";

const { t } = useI18n();
const { config, acceptExternalValue, persist, modeBusy } = useSettingsContext();

const launchPreference = computed(() => config.value?.dshHost?.launchPreference ?? "desktop");

let disposed = false;
let unlisten: UnlistenFn | undefined;

// ===== Which route a new task tries first =====
const launchStatus = ref<DshLaunchStatus | null>(null);
const launchSaving = ref(false);
const launchChecking = ref(false);
const launchResolving = ref(false);
const launchError = ref("");
const launchMismatch = computed(() => !!launchStatus.value && launchStatus.value.target !== launchStatus.value.preference);
const launchOptions = computed<{ value: "desktop" | "terminal"; label: string }[]>(() => [
  { value: "desktop", label: t("dshHost.launch.preferHost") },
  { value: "terminal", label: t("dshHost.launch.preferCli") },
]);
// The line under the choice speaks only when there is something the choice itself does not say: the
// check that follows a change, the route in use when it is not the one chosen, or no route at all.
const launchNote = computed(() => {
  if (launchSaving.value || launchResolving.value) return t("desktop.checking");
  const current = launchStatus.value;
  if (!current) return "";
  return current.target === current.preference ? "" : dshLaunchDescription(current, t);
});
let launchGeneration = 0;

async function refreshLaunch() {
  if (disposed || launchSaving.value) return;
  const current = ++launchGeneration;
  launchChecking.value = true;
  try {
    const result = await dshLaunchStatus(true);
    if (disposed || current !== launchGeneration) return;
    launchStatus.value = result;
    // Reconcile only this preference; other settings may contain unsaved edits.
    if (config.value?.dshHost) acceptExternalValue("dshHost.launchPreference", result.preference);
    launchError.value = "";
  } catch (e) {
    if (!disposed && current === launchGeneration) {
      if (launchResolving.value) launchStatus.value = null;
      launchError.value = String(e);
    }
  } finally {
    if (!disposed && current === launchGeneration) {
      launchChecking.value = false;
      launchResolving.value = false;
    }
  }
}

async function chooseLaunch(value: "terminal" | "desktop") {
  if (!config.value || launchSaving.value || value === launchPreference.value) return;
  ++launchGeneration;
  launchChecking.value = false;
  const previous = launchPreference.value;
  launchSaving.value = true;
  launchResolving.value = true;
  launchError.value = "";
  config.value.dshHost ??= {};
  config.value.dshHost.launchPreference = value;
  try {
    await persist();
  } catch (e) {
    config.value.dshHost.launchPreference = previous;
    launchError.value = String(e);
    launchSaving.value = false;
    launchResolving.value = false;
    return;
  }
  launchSaving.value = false;
  await refreshLaunch();
}

// ===== The hosts =====
const hosts = computed<DshHost[]>(() => launchStatus.value?.hosts ?? []);

/** What a row says under its name: the process, and the version when the host reported one. */
function hostLine(host: DshHost): string {
  const parts = [t("dshHost.hosts.process", { pid: host.pid })];
  if (host.dshVersion) parts.push(t("dshHost.hosts.version", { version: host.dshVersion }));
  if (host.home) parts.push(host.home);
  return parts.join(" · ");
}

const refreshAll = () => {
  void refreshLaunch();
};
onMounted(async () => {
  window.addEventListener("focus", refreshAll);
  unlisten = await listen("settings-updated", refreshAll);
  if (disposed) {
    unlisten();
    return;
  }
  await refreshLaunch();
});
onBeforeUnmount(() => {
  disposed = true;
  ++launchGeneration;
  unlisten?.();
  window.removeEventListener("focus", refreshAll);
});
</script>

<template>
  <SGroup id="dsh-launch" :title="t('settings.ui.agent.tasks')">
    <SRow :title="t('dshHost.launch.preference')" :tip="t('dshHost.launch.hint')">
      <template v-if="launchNote" #desc>
        <span role="status" data-testid="dsh-launch-status">{{ launchNote }}</span>
      </template>
      <SSeg
        :model-value="launchPreference"
        :options="launchOptions"
        :label="t('dshHost.launch.preference')"
        :disabled="launchSaving || modeBusy.dsh"
        @change="chooseLaunch"
      />
      <button
        v-if="launchMismatch && !launchResolving"
        type="button"
        class="btn refresh-runtime"
        :disabled="launchChecking || launchSaving"
        @click="refreshLaunch"
      >
        {{ t(launchChecking ? "desktop.checking" : "desktop.refresh") }}
      </button>
    </SRow>
    <SRow v-if="launchError">
      <template #desc><span class="sx-sub-err" role="alert">{{ launchError }}</span></template>
    </SRow>
    <slot name="launch" />
  </SGroup>

  <SGroup id="dsh-hosts">
    <template #title>
      {{ t("dshHost.hosts.title", { n: hosts.length }) }}
      <SInfo :text="t('dshHost.hosts.hint')" />
    </template>
    <template #action>
      <button type="button" class="btn" :disabled="launchChecking" @click="refreshLaunch">{{ t("desktop.refresh") }}</button>
    </template>
    <SRow v-if="launchStatus && !hosts.length">
      <template #desc>
        <span data-testid="dsh-no-hosts">{{ t("dshHost.hosts.none") }}</span>
      </template>
    </SRow>
    <SRow v-for="host in hosts" :key="host.id" class="dsh-host" :data-testid="`dsh-host-${host.pid}`">
      <template #title>
        <span class="dsh-host-name">{{ host.profile ?? "dsh" }}</span>
        <SPill :tone="host.send ? 'ok' : 'muted'" flat>{{ t("dshHost.hosts.send") }}</SPill>
        <SPill :tone="host.steer ? 'ok' : 'muted'" flat>{{ t("dshHost.hosts.steer") }}</SPill>
        <SPill :tone="host.create ? 'ok' : 'muted'" flat>{{ t("dshHost.hosts.create") }}</SPill>
        <SPill :tone="host.catalog ? 'ok' : 'muted'" flat>{{ t("dshHost.hosts.catalog") }}</SPill>
        <SPill :tone="host.title ? 'ok' : 'muted'" flat>{{ t("dshHost.hosts.sessionTitle") }}</SPill>
      </template>
      <template #desc>
        <span class="sx-line sx-path" :title="host.home ?? ''">{{ hostLine(host) }}</span>
        <span v-for="what in host.missing" :key="what" class="sx-line sx-sub-warn">{{ t("dshHost.hosts.missing", { what }) }}</span>
      </template>
    </SRow>
  </SGroup>
</template>

<style scoped>
.dsh-host-name {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
</style>
