<script setup lang="ts">
// "Todo storage" group (Labs page): where the todos live (this Mac only / iCloud), what the
// sync is doing, the Macs taking part and the helper app that talks to iCloud.
// docs/specs/todo-sync.md §8 (`docs/assets/todo-sync-ui/settings.jpg`).
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import { describeSync, ageOf, type SyncLine } from "../todos/syncState";
import SGroup from "./shell/SGroup.vue";
import SRow from "./shell/SRow.vue";
import SSeg from "./shell/SSeg.vue";
import { useTodoSync } from "./useTodoSync";

const { t } = useI18n();
const {
  sync,
  status,
  now,
  busy,
  message,
  messageError,
  needsApproval,
  enabled,
  saveDeviceName,
  enable,
  disable,
  syncNow,
  clearCloud,
  resume,
  restartFromLocal,
  repair,
  openLoginItems,
} = useTodoSync();

const failed = (e: string) => t("settings.experimental.todoSync.failed", { e });
const confirmClear = ref(false);

function ageText(ms: number): string {
  if (!ms) return t("settings.experimental.todoSync.never");
  const age = ageOf(now.value - ms);
  switch (age.unit) {
    case "justNow":
      return t("todosWin.time.justNow");
    case "seconds":
      return t("todosWin.time.secondsAgo", { n: age.n });
    case "minutes":
      return t("todosWin.time.minutesAgo", { n: age.n });
    case "hours":
      return t("todosWin.time.hoursAgo", { n: age.n });
    default:
      return t("todosWin.time.daysAgo", { n: age.n });
  }
}

const line = computed<SyncLine | null>(() => describeSync(status.value, now.value));

/** The status row: the footer's wording, with the totals when all is well. */
const statusText = computed(() => {
  const s = status.value;
  const l = line.value;
  if (!s || !l) return "";
  switch (l.key) {
    case "synced":
      return t("settings.experimental.todoSync.statusSummary", {
        todos: s.todos,
        history: s.history,
        time: ageText(Math.max(s.lastPullOkMs, s.lastPushOkMs)),
      });
    case "syncing":
      return s.lastPullOkMs || s.lastPushOkMs
        ? t("settings.experimental.todoSync.syncing")
        : t("settings.experimental.todoSync.statusFirst");
    case "offline":
      return t("todosWin.sync.offline", { n: l.count ?? 0 });
    case "helperProblem":
      return `${t("todosWin.sync.helperProblem")}: ${l.detail ?? ""}`;
    case "error":
      return `${t("todosWin.sync.error")}${l.detail ? `: ${l.detail}` : ""}`;
    default:
      return t(`todosWin.sync.${l.key}`);
  }
});

const statusDot = computed(() => {
  switch (line.value?.tone) {
    case "ok":
      return "ok";
    case "busy":
      return "busy";
    case "warn":
      return "warn";
    case "error":
      return "error";
    default:
      return "off";
  }
});

const pausedText = computed(() => {
  switch (status.value?.paused) {
    case "accountChanged":
      return t("settings.experimental.todoSync.pausedAccountChanged");
    case "zoneMissing":
      return t("settings.experimental.todoSync.pausedZoneMissing");
    case "quota":
      return t("settings.experimental.todoSync.pausedQuota");
    case "notSignedIn":
      return t("settings.experimental.todoSync.pausedNotSignedIn");
    default:
      return "";
  }
});

const helperText = computed(() => {
  const h = status.value?.helper;
  if (!h) return "";
  if (h.installationError) return t("settings.experimental.todoSync.helperInstallFailed", { e: h.installationError });
  if (h.state === "running") {
    const base = t("settings.experimental.todoSync.helperRunning", { version: h.version ?? "?" });
    return h.problem
      ? `${base} · ${t("settings.experimental.todoSync.helperProblem", { problem: h.problem })}`
      : base;
  }
  if (h.state === "incompatible") return t("settings.experimental.todoSync.helperIncompatible");
  if (!h.installed && h.bundled === false) return t("settings.experimental.todoSync.helperUnavailable");
  return h.installed
    ? t("settings.experimental.todoSync.helperNotRunning")
    : t("settings.experimental.todoSync.helperNotInstalled");
});

const helperOk = computed(
  () => status.value?.helper.state === "running" && !status.value.helper.problem && !status.value.helper.installationError,
);
const canRepair = computed(() => !!(status.value?.helper.installed || status.value?.helper.bundled) && !helperOk.value);

async function chooseLocation(target: "local" | "icloud"): Promise<void> {
  if (target === "icloud" && !enabled.value) await enable(failed);
  if (target === "local" && enabled.value) await disable(failed);
}

async function onClear(): Promise<void> {
  confirmClear.value = false;
  await clearCloud(failed);
}
</script>

<template>
  <SGroup v-if="status" id="todo-sync-card" class="ts-card" :footer="t('settings.experimental.todoSync.desc')">
    <template #title>
      {{ t("settings.experimental.todoSync.title") }}
      <span class="sx-badge">{{ t("settings.ui.common.experimental") }}</span>
    </template>
    <SRow v-if="!status.supported" :desc="t('settings.experimental.todoSync.unsupported')" />

    <template v-else>
      <SRow :title="t('settings.experimental.todoSync.location')">
        <SSeg
          :model-value="enabled ? 'icloud' : 'local'"
          :label="t('settings.experimental.todoSync.location')"
          :disabled="!!busy"
          :options="[
            { value: 'local', label: t('settings.experimental.todoSync.localOnly') },
            {
              value: 'icloud',
              label: t(busy === 'enable' ? 'settings.experimental.todoSync.preparing' : 'settings.experimental.todoSync.icloud'),
            },
          ]"
          @change="chooseLocation"
        />
      </SRow>

      <template v-if="enabled">
        <SRow :title="t('settings.experimental.todoSync.statusLabel')">
          <span class="ts-status" :class="statusDot">
            <span class="ts-dot" :class="statusDot"></span>{{ statusText }}
          </span>
          <template v-if="pausedText || status.newerState" #desc>
            <span v-if="pausedText" class="sx-line sx-sub-warn ts-paused">{{ pausedText }}</span>
            <span v-if="status.newerState" class="sx-line sx-sub-warn ts-paused">
              {{ t("settings.experimental.todoSync.newerState") }}
            </span>
          </template>
        </SRow>

        <SRow :title="t('settings.experimental.todoSync.deviceName')">
          <input
            class="input ts-name"
            v-model="sync.deviceName"
            :aria-label="t('settings.experimental.todoSync.deviceName')"
            :placeholder="status.deviceName || t('settings.experimental.todoSync.deviceNamePlaceholder')"
            spellcheck="false"
            @change="saveDeviceName(failed)"
          />
        </SRow>
      </template>

      <SRow :title="t('settings.experimental.todoSync.helper')">
        <span class="ts-helper" :class="{ bad: !helperOk }">{{ helperText }}</span>
        <button v-if="canRepair" type="button" class="btn ts-inline-btn" :disabled="!!busy" @click="repair(failed)">
          {{ t("settings.experimental.todoSync.repair") }}
        </button>
      </SRow>
      <SRow
        v-if="needsApproval || status.helper.needsApproval"
        class="ts-approval"
        :desc="t('settings.experimental.todoSync.repairApproval')"
      >
        <button type="button" class="btn" @click="openLoginItems">
          {{ t("settings.experimental.todoSync.openLoginItems") }}
        </button>
      </SRow>

      <div v-if="enabled" class="sx-actions ts-actions">
        <button type="button" class="btn" :disabled="!!busy" @click="syncNow(failed)">
          {{ busy === "now" ? t("settings.experimental.todoSync.syncing") : t("settings.experimental.todoSync.syncNow") }}
        </button>
        <button type="button" class="btn" :disabled="!!busy" @click="disable(failed)">
          {{ t("settings.experimental.todoSync.stop") }}
        </button>
        <template v-if="status.paused === 'accountChanged' || status.paused === 'zoneMissing'">
          <button type="button" class="btn btn-primary" :disabled="!!busy" @click="restartFromLocal(failed)">
            {{ t("settings.experimental.todoSync.restartFromLocal") }}
          </button>
        </template>
        <button
          v-else-if="status.paused === 'quota'"
          type="button"
          class="btn btn-primary"
          :disabled="!!busy"
          @click="resume(failed)"
        >
          {{ t("settings.experimental.todoSync.resume") }}
        </button>
        <span class="spacer"></span>
        <button type="button" class="ts-danger-link" :disabled="!!busy" @click="confirmClear = true">
          {{ t("settings.experimental.todoSync.clearCloud") }}
        </button>
      </div>
      <p v-if="enabled" class="card-desc ts-hint">{{ t("settings.experimental.todoSync.stopHint") }}</p>
      <p v-if="message" class="result" :class="messageError ? 'err' : 'ok'">{{ message }}</p>
    </template>
  </SGroup>

  <SGroup v-if="status && status.supported && enabled && status.devices.length" :title="t('settings.experimental.todoSync.devices')">
    <SRow v-for="d in status.devices" :key="d.name + d.thisMac" class="ts-device">
      <template #title>
        {{ d.name }}
        <span v-if="d.thisMac" class="ts-me">{{ t("settings.experimental.todoSync.thisMac") }}</span>
      </template>
      <span class="ts-device-meta">
        {{ t("settings.experimental.todoSync.lastSync", { time: ageText(d.lastSyncMs) }) }}
      </span>
    </SRow>
  </SGroup>

  <div v-if="confirmClear" class="workspace-panel-backdrop">
    <section
      class="confirm-dialog"
      role="alertdialog"
      aria-modal="true"
      :aria-label="t('settings.experimental.todoSync.clearTitle')"
    >
      <h2>{{ t("settings.experimental.todoSync.clearTitle") }}</h2>
      <p class="confirm-note">{{ t("settings.experimental.todoSync.clearDesc") }}</p>
      <div class="confirm-actions">
        <button class="btn" type="button" @click="confirmClear = false">
          {{ t("settings.experimental.todoSync.cancel") }}
        </button>
        <button class="btn btn-primary" type="button" @click="onClear">
          {{ t("settings.experimental.todoSync.clearOk") }}
        </button>
      </div>
    </section>
  </div>
</template>

<style scoped>
.ts-status {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 12.5px;
  color: var(--text-secondary);
}
.ts-status.warn {
  color: var(--sx-warn);
}
.ts-status.error {
  color: var(--sx-err);
}
.ts-dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--text-tertiary, #8e8e93);
}
.ts-dot.ok {
  background: var(--sx-ok);
}
.ts-dot.busy {
  background: var(--accent);
}
.ts-dot.warn {
  background: var(--sx-orange);
}
.ts-dot.error {
  background: var(--sx-err);
}
.ts-name {
  width: 220px;
  text-align: right;
}
.ts-helper {
  font-size: 12.5px;
  color: var(--text-secondary);
}
.ts-helper.bad {
  color: var(--sx-err);
}
.ts-me {
  padding: 0 6px;
  border-radius: 999px;
  font-size: 10.5px;
  font-weight: 500;
  color: var(--text-secondary);
  background: var(--sx-ctl);
}
.ts-device-meta {
  font-size: 11.5px;
  color: var(--text-secondary);
}
.ts-danger-link {
  border: none;
  background: transparent;
  color: var(--sx-err);
  font-size: 12.5px;
  cursor: pointer;
}
.ts-danger-link:disabled {
  opacity: 0.5;
  cursor: default;
}
.ts-hint {
  margin-top: -2px;
}
</style>
