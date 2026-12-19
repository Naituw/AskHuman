<script setup lang="ts">
// The Cursor page's task-creation and Cursor-only settings: which route a new Cursor task tries first
// (the CLI in a terminal or Cursor's Agents window), what AskHuman does inside Cursor Desktop
// (the background-completion guard) and whether a report made while away ends the task.
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useI18n } from "vue-i18n";
import { cursorDesktopStatus, cursorLaunchStatus, type CursorDesktopStatus, type CursorLaunchStatus } from "../../lib/ipc";
import { cursorLaunchDescription } from "../../lib/cursorLaunch";
import { isMac } from "../../lib/platform";
import { useSettingsContext } from "./context";
import SGroup from "./shell/SGroup.vue";
import SRow from "./shell/SRow.vue";
import SSeg from "./shell/SSeg.vue";
import SSwitch from "./shell/SSwitch.vue";

const { t } = useI18n();
const { config, persist, modes, modeBusy } = useSettingsContext();
const status = ref<CursorDesktopStatus | null>(null);
const saving = ref(false);
const error = ref("");
const enabled = computed(() => config.value?.cursorDesktop?.suppressBackgroundCompletionFollowUp ?? false);
const endAwayReports = computed(() => config.value?.cursorDesktop?.endEscalationsWhileAway ?? false);
const reportSaving = ref(false);
const reportError = ref("");
const phase = computed(() => !isMac ? "unsupported" : status.value?.phase ?? (enabled.value ? "attaching" : "disabled"));
const detail = computed(() => error.value || status.value?.error
  || status.value?.windows.find(w => w.error)?.error
  || status.value?.windows.find(w => w.retention?.error)?.retention?.error
  || status.value?.windows.find(w => w.stall?.error)?.stall?.error
  || status.value?.windows.find(w => w.isolation?.error)?.isolation?.error || "");
// A partly active state can name the guards that did not attach.
const missing = computed(() => {
  const windows = status.value?.windows ?? [];
  const names: ("completion" | "retention" | "stall" | "isolation")[] = [];
  if (windows.some(w => w.phase === "error")) names.push("completion");
  if (windows.some(w => w.retention?.state === "unavailable")) names.push("retention");
  if (windows.some(({stall}) => stall?.state === "unavailable" ||
    (stall?.state === "active" && (stall.timeoutMs !== 300000 || (stall.retryWindowMs ?? 0) < 600000)))) names.push("stall");
  if (windows.some(w => w.isolation?.state === "unavailable")) names.push("isolation");
  return names;
});
const statusText = computed(() => {
  if (saving.value) return t("cursorDesktop.saving");
  if (phase.value === "partial") {
    // Without a named guard there is nothing truthful to say beyond "still checking".
    if (!missing.value.length) return t("cursorDesktop.attaching");
    const what = missing.value.map(name => t(`cursorDesktop.guards.${name}`)).join(t("cursorDesktop.guards.separator"));
    return t("cursorDesktop.partial", { what }, missing.value.length);
  }
  return detail.value ? t("cursorDesktop.error") : t(`cursorDesktop.${phase.value}`);
});
// Which route a new Cursor task tries first: the CLI in a terminal (default) or Cursor's Agents
// window. The other one is the fallback when the first cannot be used.
const launchStatus = ref<CursorLaunchStatus | null>(null);
const launchSaving = ref(false);
const launchChecking = ref(false);
const launchResolving = ref(false);
const launchError = ref("");
const launchPreference = computed(() => config.value?.cursorDesktop?.launchPreference ?? "terminal");
const launchMismatch = computed(() => !!launchStatus.value && launchStatus.value.target !== launchStatus.value.preference);
const launchOptions = computed<{ value: "terminal" | "desktop"; label: string; disabled?: boolean }[]>(() => [
  { value: "terminal", label: t("cursorDesktop.launch.preferCli") },
  { value: "desktop", label: t("cursorDesktop.launch.preferWindow"), disabled: !isMac },
]);
// The line under the choice speaks only when there is something the choice itself does not say: the
// check that follows a change, the route in use when it is not the one chosen, or no route at all.
const launchNote = computed(() => {
  if (launchSaving.value || launchResolving.value) return t("desktop.checking");
  const current = launchStatus.value;
  if (!current) return "";
  return current.target === current.preference ? "" : cursorLaunchDescription(current, t);
});
let launchGeneration = 0;
let generation = 0, disposed = false;
let refreshing: number | undefined;
let timer: ReturnType<typeof setInterval> | undefined;
let unlisten: UnlistenFn | undefined;

async function refresh() {
  if (disposed || saving.value || refreshing !== undefined) return;
  const current = ++generation;
  refreshing = current;
  try {
    const result = await cursorDesktopStatus();
    if (disposed || current !== generation) return;
    status.value = result;
    if (config.value) {
      config.value.cursorDesktop ??= { suppressBackgroundCompletionFollowUp: false };
      config.value.cursorDesktop.suppressBackgroundCompletionFollowUp = result.preferenceEnabled;
    }
    error.value = "";
  } catch (e) {
    if (!disposed && current === generation) {
      status.value = null;
      error.value = String(e);
    }
  } finally { if (refreshing === current) refreshing = undefined; }
}

async function choose(value: boolean) {
  if (!config.value || saving.value || !isMac) return;
  ++generation;
  refreshing = undefined;
  const previous = enabled.value;
  config.value.cursorDesktop ??= { suppressBackgroundCompletionFollowUp: false };
  config.value.cursorDesktop.suppressBackgroundCompletionFollowUp = value;
  status.value = null;
  error.value = "";
  saving.value = true;
  try { await persist(); }
  catch (e) {
    config.value.cursorDesktop.suppressBackgroundCompletionFollowUp = previous;
    error.value = String(e);
    saving.value = false;
    return;
  }
  saving.value = false;
  await refresh();
}

async function chooseEndAwayReports(value: boolean) {
  if (!config.value || reportSaving.value) return;
  const previous = endAwayReports.value;
  config.value.cursorDesktop ??= { suppressBackgroundCompletionFollowUp: false };
  config.value.cursorDesktop.endEscalationsWhileAway = value;
  reportSaving.value = true;
  reportError.value = "";
  try { await persist(); }
  catch (e) {
    config.value.cursorDesktop.endEscalationsWhileAway = previous;
    reportError.value = String(e);
  } finally { reportSaving.value = false; }
}

async function refreshLaunch() {
  if (disposed || launchSaving.value) return;
  const current = ++launchGeneration;
  launchChecking.value = true;
  try {
    const result = await cursorLaunchStatus(true);
    if (disposed || current !== launchGeneration) return;
    launchStatus.value = result;
    // Reconcile only this preference; other settings may contain unsaved edits.
    if (config.value?.cursorDesktop) config.value.cursorDesktop.launchPreference = result.preference;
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
  if (value === "desktop" && !isMac) return;
  ++launchGeneration;
  launchChecking.value = false;
  const previous = launchPreference.value;
  launchSaving.value = true;
  launchResolving.value = true;
  launchError.value = "";
  config.value.cursorDesktop ??= { suppressBackgroundCompletionFollowUp: false };
  config.value.cursorDesktop.launchPreference = value;
  try { await persist(); }
  catch (e) {
    config.value.cursorDesktop.launchPreference = previous;
    launchError.value = String(e);
    launchSaving.value = false;
    launchResolving.value = false;
    return;
  }
  launchSaving.value = false;
  await refreshLaunch();
}

const refreshAll = () => { void refresh(); void refreshLaunch(); };
watch(() => modes.value.cursor.mode, refreshAll);
onMounted(async () => {
  window.addEventListener("focus", refreshAll);
  timer = setInterval(() => {
    if (enabled.value || ["detaching", "error", "offline"].includes(phase.value)) void refresh();
  }, 3000);
  unlisten = await listen("settings-updated", refreshAll);
  if (disposed) { unlisten(); return; }
  await Promise.all([refresh(), refreshLaunch()]);
});
onBeforeUnmount(() => {
  disposed = true;
  ++generation;
  ++launchGeneration;
  if (timer) clearInterval(timer);
  unlisten?.();
  window.removeEventListener("focus", refreshAll);
});
</script>

<template>
  <SGroup id="cursor-launch" :title="t('settings.ui.agent.tasks')">
    <SRow :title="t('cursorDesktop.launch.preference')" :tip="t('cursorDesktop.launch.hint')">
      <template v-if="launchNote" #desc>
        <span role="status">{{ launchNote }}</span>
      </template>
      <SSeg
        :model-value="launchPreference"
        :options="launchOptions"
        :label="t('cursorDesktop.launch.preference')"
        :disabled="launchSaving || modeBusy.cursor"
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

  <SGroup id="cursor-desktop" :title="t('settings.ui.agent.only', { agent: 'Cursor' })">
    <SRow :title="t('cursorDesktop.title')" :tip="`${t('cursorDesktop.hint')}\n${t('cursorDesktop.experimental')}`">
      <template v-if="phase !== 'disabled' || detail" #desc>
        <span v-if="phase !== 'disabled'" class="sx-line" role="status">{{ statusText }}</span>
        <span v-if="detail" class="sx-line sx-sub-err" role="alert">{{ detail }}</span>
      </template>
      <SSwitch
        :model-value="enabled"
        :label="t('cursorDesktop.title')"
        :disabled="saving || modeBusy.cursor || !isMac"
        @change="choose"
      />
    </SRow>
    <SRow :title="t('cursorDesktop.awayReport.title')" :tip="t('cursorDesktop.awayReport.hint')">
      <SSwitch
        :model-value="endAwayReports"
        :label="t('cursorDesktop.awayReport.title')"
        :disabled="reportSaving || modeBusy.cursor"
        @change="chooseEndAwayReports"
      />
    </SRow>
    <SRow v-if="reportError">
      <template #desc><span class="sx-sub-err" role="alert">{{ reportError }}</span></template>
    </SRow>
  </SGroup>
</template>
