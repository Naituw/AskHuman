<script setup lang="ts">
// The Antigravity page's task-creation part (docs/specs/antigravity-deep-integration.md §12.10):
// which route a new task tries first, the one-time allowance for AskHuman to manage sidecars, and
// the sidecars AskHuman keeps for the App (remove them, edit what a project's sidecar may do).
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useI18n } from "vue-i18n";
import {
  antigravityDesktop,
  antigravityLaunchStatus,
  type AntigravityLaunchStatus,
  type AntigravityRefusal,
  type AntigravitySidecar,
  type AntigravitySidecarList,
} from "../../lib/ipc";
import { antigravityLaunchDescription } from "../../lib/antigravityLaunch";
import { isMac } from "../../lib/platform";
import { useSettingsContext } from "./context";
import SGroup from "./shell/SGroup.vue";
import SInfo from "./shell/SInfo.vue";
import SPill from "./shell/SPill.vue";
import SRow from "./shell/SRow.vue";
import SSeg from "./shell/SSeg.vue";
import SSwitch from "./shell/SSwitch.vue";

const { t } = useI18n();
const { config, acceptExternalValue, persist, modeBusy } = useSettingsContext();

const managing = computed(() => config.value?.antigravityDesktop?.manageSidecars ?? false);
const launchPreference = computed(
  () => config.value?.antigravityDesktop?.launchPreference ?? (isMac ? "desktop" : "terminal"),
);

let disposed = false;
let unlisten: UnlistenFn | undefined;

// ===== The allowance =====
const manageSaving = ref(false);
const manageError = ref("");

async function chooseManaging(value: boolean) {
  if (!config.value || manageSaving.value || !isMac) return;
  const previous = managing.value;
  config.value.antigravityDesktop ??= {};
  config.value.antigravityDesktop.manageSidecars = value;
  manageSaving.value = true;
  manageError.value = "";
  try {
    await persist();
  } catch (e) {
    config.value.antigravityDesktop.manageSidecars = previous;
    manageError.value = String(e);
    manageSaving.value = false;
    return;
  }
  manageSaving.value = false;
  await Promise.all([refreshLaunch(), refreshList()]);
}

// ===== Which route a new task tries first =====
const launchStatus = ref<AntigravityLaunchStatus | null>(null);
const launchSaving = ref(false);
const launchChecking = ref(false);
const launchResolving = ref(false);
const launchError = ref("");
const launchMismatch = computed(() => !!launchStatus.value && launchStatus.value.target !== launchStatus.value.preference);
const launchOptions = computed<{ value: "desktop" | "terminal"; label: string; disabled?: boolean }[]>(() => [
  { value: "desktop", label: t("antigravityDesktop.launch.preferApp"), disabled: !isMac },
  { value: "terminal", label: t("antigravityDesktop.launch.preferCli") },
]);
// The line under the choice speaks only when there is something the choice itself does not say: the
// check that follows a change, the route in use when it is not the one chosen, or no route at all.
const launchNote = computed(() => {
  if (launchSaving.value || launchResolving.value) return t("desktop.checking");
  const current = launchStatus.value;
  if (!current) return "";
  return current.target === current.preference ? "" : antigravityLaunchDescription(current, t);
});
let launchGeneration = 0;

async function refreshLaunch() {
  if (disposed || launchSaving.value) return;
  const current = ++launchGeneration;
  launchChecking.value = true;
  try {
    const result = await antigravityLaunchStatus(true);
    if (disposed || current !== launchGeneration) return;
    launchStatus.value = result;
    // Reconcile only this preference; other settings may contain unsaved edits.
    if (config.value?.antigravityDesktop) acceptExternalValue("antigravityDesktop.launchPreference", result.preference);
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
  config.value.antigravityDesktop ??= {};
  config.value.antigravityDesktop.launchPreference = value;
  try {
    await persist();
  } catch (e) {
    config.value.antigravityDesktop.launchPreference = previous;
    launchError.value = String(e);
    launchSaving.value = false;
    launchResolving.value = false;
    return;
  }
  launchSaving.value = false;
  await refreshLaunch();
}

// ===== The sidecars =====
const list = ref<AntigravitySidecarList | null>(null);
const listLoading = ref(false);
const listError = ref("");
let listGeneration = 0;

async function refreshList() {
  if (disposed || !isMac) return;
  const current = ++listGeneration;
  listLoading.value = true;
  try {
    const answer = await antigravityDesktop<AntigravitySidecarList>({ op: "sidecars" });
    if (disposed || current !== listGeneration) return;
    list.value = answer;
    listError.value = "";
  } catch (e) {
    if (!disposed && current === listGeneration) listError.value = String(e);
  } finally {
    if (!disposed && current === listGeneration) listLoading.value = false;
  }
}

const sidecars = computed<AntigravitySidecar[]>(() => list.value?.sidecars ?? []);
const actionError = ref("");
const busyId = ref<string | null>(null);

/** A refusal on purpose arrives as an answer; say its reason instead of a failure. */
function refusalOf(answer: unknown): string | null {
  const refusal = answer as Partial<AntigravityRefusal> | null;
  return refusal?.status === "refused" ? refusal.message ?? refusal.reason ?? "refused" : null;
}

async function remove(id: string) {
  if (busyId.value) return;
  busyId.value = id;
  actionError.value = "";
  try {
    const answer = await antigravityDesktop({ op: "remove", id });
    actionError.value = refusalOf(answer) ?? "";
    if (editingId.value === id) editingId.value = null;
  } catch (e) {
    actionError.value = String(e);
  } finally {
    busyId.value = null;
  }
  await refreshList();
}

const confirmingRemoveAll = ref(false);
async function removeAll() {
  if (busyId.value) return;
  busyId.value = "*";
  actionError.value = "";
  confirmingRemoveAll.value = false;
  try {
    const answer = await antigravityDesktop<{ failed?: { id: string; message: string }[] }>({ op: "removeAll" });
    const failed = answer.failed ?? [];
    if (failed.length) actionError.value = failed.map((item) => `${item.id}: ${item.message}`).join("\n");
    editingId.value = null;
  } catch (e) {
    actionError.value = String(e);
  } finally {
    busyId.value = null;
  }
  await refreshList();
}

// ===== Per-folder rules =====
/** The sidecar whose rules are being edited, and the text of the edit (one rule per line). */
const editingId = ref<string | null>(null);
const rulesDraft = ref("");
const rulesSaving = ref(false);
const rulesError = ref("");

function toggleRules(item: AntigravitySidecar) {
  if (editingId.value === item.id) {
    editingId.value = null;
    return;
  }
  editingId.value = item.id;
  rulesDraft.value = item.rules.join("\n");
  rulesError.value = "";
}

async function saveRules() {
  const id = editingId.value;
  if (!id || rulesSaving.value) return;
  const rules = rulesDraft.value.split("\n").map((line) => line.trim()).filter(Boolean);
  rulesSaving.value = true;
  rulesError.value = "";
  try {
    const answer = await antigravityDesktop({ op: "setRules", id, rules });
    const refusal = refusalOf(answer);
    if (refusal) {
      rulesError.value = refusal;
      return;
    }
    editingId.value = null;
  } catch (e) {
    rulesError.value = String(e);
    return;
  } finally {
    rulesSaving.value = false;
  }
  await refreshList();
}

// ===== What a row says =====
function folderName(item: AntigravitySidecar): string {
  if (item.kind === "control") return t("antigravityDesktop.sidecars.controlName");
  const parts = item.directory.replace(/\/+$/, "").split("/");
  return parts[parts.length - 1] || item.directory;
}
function lastUsed(item: AntigravitySidecar): string {
  return item.lastUsedAt
    ? t("antigravityDesktop.sidecars.lastUsed", { time: new Date(item.lastUsedAt).toLocaleString() })
    : t("antigravityDesktop.sidecars.neverUsed");
}
/** The problems a row shows besides its state, each in plain words. */
function problems(item: AntigravitySidecar): string[] {
  const found: string[] = [];
  if (item.kind !== "control" && !item.directoryExists) found.push(t("antigravityDesktop.sidecars.folderMissing"));
  if (item.files === "missing") found.push(t("antigravityDesktop.sidecars.filesMissing"));
  if (item.files === "conflict") found.push(t("antigravityDesktop.sidecars.filesForeign"));
  if (item.files === "present" && !item.enabled) found.push(t("antigravityDesktop.sidecars.notEnabled"));
  return found;
}

const hasWide = computed(() => sidecars.value.some((item) => item.kind === "yolo"));

const refreshAll = () => {
  void refreshLaunch();
  void refreshList();
};
onMounted(async () => {
  window.addEventListener("focus", refreshAll);
  unlisten = await listen("settings-updated", refreshAll);
  if (disposed) {
    unlisten();
    return;
  }
  await Promise.all([refreshLaunch(), refreshList()]);
});
onBeforeUnmount(() => {
  disposed = true;
  ++launchGeneration;
  ++listGeneration;
  unlisten?.();
  window.removeEventListener("focus", refreshAll);
});
</script>

<template>
  <SGroup id="antigravity-launch" :title="t('settings.ui.agent.tasks')">
    <SRow :title="t('antigravityDesktop.launch.preference')" :tip="t('antigravityDesktop.launch.hint')">
      <template v-if="launchNote" #desc>
        <span role="status" data-testid="antigravity-launch-status">{{ launchNote }}</span>
      </template>
      <SSeg
        :model-value="launchPreference"
        :options="launchOptions"
        :label="t('antigravityDesktop.launch.preference')"
        :disabled="launchSaving || modeBusy.antigravity"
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

  <SGroup id="antigravity-desktop" :title="t('settings.ui.agent.only', { agent: 'Antigravity' })">
    <SRow :title="t('antigravityDesktop.manage.title')" :tip="t('antigravityDesktop.manage.hint')">
      <template v-if="!isMac || manageError" #desc>
        <span v-if="!isMac" class="sx-line">{{ t("antigravityDesktop.manage.macOnly") }}</span>
        <span v-if="manageError" class="sx-line sx-sub-err" role="alert">{{ manageError }}</span>
      </template>
      <SSwitch
        :model-value="managing"
        :label="t('antigravityDesktop.manage.title')"
        testid="antigravity-manage"
        :disabled="manageSaving || modeBusy.antigravity || !isMac"
        @change="chooseManaging"
      />
    </SRow>
  </SGroup>

  <SGroup
    v-if="isMac"
    id="antigravity-sidecars"
  >
    <template #title>
      {{ t("antigravityDesktop.sidecars.title", { n: sidecars.length, limit: list?.limit ?? 20 }) }}
      <SInfo :text="t('antigravityDesktop.sidecars.hint')" />
    </template>
    <template #action>
      <button type="button" class="btn" :disabled="listLoading" @click="refreshList">{{ t("desktop.refresh") }}</button>
      <template v-if="sidecars.length">
        <button
          v-if="!confirmingRemoveAll"
          type="button"
          class="btn"
          data-testid="antigravity-remove-all"
          :disabled="!!busyId"
          @click="confirmingRemoveAll = true"
        >
          {{ t("antigravityDesktop.sidecars.removeAll") }}
        </button>
        <template v-else>
          <button
            type="button"
            class="btn btn-danger"
            data-testid="antigravity-remove-all-confirm"
            :disabled="!!busyId"
            @click="removeAll"
          >
            {{ t("antigravityDesktop.sidecars.removeAllConfirm", { n: sidecars.length }) }}
          </button>
          <button type="button" class="btn" @click="confirmingRemoveAll = false">
            {{ t("antigravityDesktop.sidecars.cancel") }}
          </button>
        </template>
      </template>
    </template>
    <SRow v-if="hasWide">
      <template #desc>
        <span class="sx-sub-warn" data-testid="antigravity-wide-note">{{ t("antigravityDesktop.sidecars.wideNote") }}</span>
      </template>
    </SRow>
    <SRow v-if="listError">
      <template #desc><span class="sx-sub-err" role="alert">{{ listError }}</span></template>
    </SRow>
    <SRow v-else-if="list && !sidecars.length">
      <template #desc>
        <span data-testid="antigravity-no-sidecars">{{ t("antigravityDesktop.sidecars.none") }}</span>
      </template>
    </SRow>
    <SRow
      v-for="item in sidecars"
      :key="item.id"
      class="sidecar-item"
      :data-testid="`antigravity-sidecar-${item.id}`"
    >
      <template #title>
        <span class="sidecar-name" :title="item.directory">{{ folderName(item) }}</span>
        <SPill :tone="item.kind === 'yolo' ? 'warn' : 'muted'" flat>{{
          t(`antigravityDesktop.sidecars.kinds.${item.kind}`)
        }}</SPill>
        <SPill :tone="item.online ? 'ok' : 'muted'" dot flat>{{
          t(item.online ? "antigravityDesktop.sidecars.online" : "antigravityDesktop.sidecars.offline")
        }}</SPill>
      </template>
      <template #desc>
        <span v-if="item.kind !== 'control'" class="sx-line sx-path" :title="item.directory">{{ item.directory }}</span>
        <span class="sx-line"
          >{{ lastUsed(item)
          }}<template v-for="problem in problems(item)" :key="problem">
            · <span class="sx-sub-warn">{{ problem }}</span></template
          ></span
        >
      </template>
      <button
        v-if="item.kind === 'workspace'"
        type="button"
        class="btn"
        :disabled="!managing || !!busyId"
        :title="managing ? '' : t('antigravityDesktop.sidecars.rulesNeedAllowance')"
        @click="toggleRules(item)"
      >
        {{ t("antigravityDesktop.sidecars.rules", { n: item.rules.length }) }}
      </button>
      <button type="button" class="btn" :disabled="!!busyId" @click="remove(item.id)">
        {{ t("antigravityDesktop.sidecars.remove") }}
      </button>
      <template v-if="editingId === item.id" #below>
        <div class="sidecar-rules">
          <p class="sx-line">{{ t("antigravityDesktop.sidecars.rulesHint") }}</p>
          <textarea
            v-model="rulesDraft"
            class="input sidecar-rules-input"
            rows="4"
            spellcheck="false"
            :aria-label="t('antigravityDesktop.sidecars.rulesLabel')"
            placeholder="read_file(~/notes/**)"
          ></textarea>
          <p v-if="rulesError" class="sx-line sx-sub-err" role="alert">{{ rulesError }}</p>
          <div class="sidecar-rules-actions">
            <button type="button" class="btn" :disabled="rulesSaving" @click="editingId = null">
              {{ t("antigravityDesktop.sidecars.cancel") }}
            </button>
            <button type="button" class="btn btn-primary" :disabled="rulesSaving" @click="saveRules">
              {{ t("antigravityDesktop.sidecars.saveRules") }}
            </button>
          </div>
        </div>
      </template>
    </SRow>
    <SRow v-if="actionError">
      <template #desc><span class="sx-sub-err" role="alert">{{ actionError }}</span></template>
    </SRow>
  </SGroup>
</template>

<style scoped>
.sidecar-name {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.sidecar-rules {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding-top: 6px;
}
.sidecar-rules-input {
  width: 100%;
  box-sizing: border-box;
  font-family: var(--font-mono, ui-monospace, monospace);
  font-size: 12px;
  resize: vertical;
}
.sidecar-rules-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
</style>
