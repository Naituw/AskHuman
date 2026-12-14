<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import { useSettingsContext } from "./context";
import SRow from "./shell/SRow.vue";
import SSwitch from "./shell/SSwitch.vue";
import SSeg from "./shell/SSeg.vue";

interface NotificationStatusPayload {
  supported: boolean;
  status: string;
}

const { t } = useI18n();
const { config, persist } = useSettingsContext();
const options = computed(() => config.value!.experimental);
const styles = computed(() => [
  { value: "list" as const, label: t("settings.experimental.miniList") },
  { value: "card" as const, label: t("settings.experimental.miniCard") },
  { value: "line" as const, label: t("settings.experimental.miniLine") },
]);

const systemNotificationsEnabled = computed({
  get: () => options.value.inboxSystemNotifications ?? true,
  set: (value: boolean) => {
    options.value.inboxSystemNotifications = value;
  },
});

const notificationsSupported = ref(false);
const notificationStatus = ref<string>("unknown");
const requestingAuth = ref(false);
let unlistenStatus: UnlistenFn | null = null;
let disposed = false;

const notificationSub = computed(() => {
  if (!systemNotificationsEnabled.value) return undefined;
  if (notificationStatus.value === "denied") {
    return t("settings.experimental.systemNotificationsDenied");
  }
  if (notificationStatus.value === "notDetermined") {
    return t("settings.experimental.systemNotificationsNotDetermined");
  }
  return undefined;
});

async function refreshNotificationStatus() {
  try {
    const result = await invoke<NotificationStatusPayload>("inbox_notification_status");
    if (disposed || !result) return;
    notificationsSupported.value = !!result.supported;
    notificationStatus.value = result.status || "unknown";
  } catch {
    // Non-Tauri test environments or unsupported builds leave the row hidden.
  }
}

async function requestNotificationPermission() {
  if (requestingAuth.value) return;
  requestingAuth.value = true;
  try {
    const result = await invoke<NotificationStatusPayload>("inbox_notification_request_permission");
    if (!disposed && result) {
      notificationStatus.value = result.status || notificationStatus.value;
    }
  } catch {
    // Permission request failure is non-fatal; status refresh will reflect OS state.
  } finally {
    requestingAuth.value = false;
  }
}

async function onToggleSystemNotifications() {
  await persist();
  if (systemNotificationsEnabled.value && notificationStatus.value === "notDetermined") {
    await requestNotificationPermission();
  }
}

async function openNotificationSettings() {
  try {
    await invoke("inbox_notification_open_settings");
  } catch {
    // Best-effort System Settings deep link.
  }
}

onMounted(() => {
  void refreshNotificationStatus();
  window.addEventListener("focus", refreshNotificationStatus);
  void listen<string>("inbox-notification-status", (event) => {
    if (!disposed && typeof event.payload === "string") {
      notificationStatus.value = event.payload;
    }
  })
    .then((fn) => {
      if (disposed) fn();
      else unlistenStatus = fn;
    })
    .catch(() => {});
});

onBeforeUnmount(() => {
  disposed = true;
  window.removeEventListener("focus", refreshNotificationStatus);
  unlistenStatus?.();
  unlistenStatus = null;
});
</script>

<template>
  <SRow class="inbox-option" :title="t('settings.experimental.miniStyle')" :tip="t('settings.experimental.miniTip')">
    <SSeg v-model="options.inboxMiniStyle" :options="styles" :label="t('settings.experimental.miniStyle')" @change="persist" />
  </SRow>
  <SRow class="inbox-option" :title="t('settings.experimental.raiseOnAsk')" :tip="t('settings.experimental.raiseOnAskTip')">
    <SSwitch v-model="options.inboxRaiseOnAsk" :label="t('settings.experimental.raiseOnAsk')"
      testid="inbox-raise-on-ask" @change="persist" />
  </SRow>
  <SRow
    v-if="notificationsSupported"
    class="inbox-option"
    :title="t('settings.experimental.systemNotifications')"
    :tip="t('settings.experimental.systemNotificationsTip')"
    :sub="notificationSub"
  >
    <button
      v-if="systemNotificationsEnabled && notificationStatus === 'notDetermined'"
      type="button"
      class="btn"
      :disabled="requestingAuth"
      data-testid="inbox-system-notifications-request-auth"
      @click="requestNotificationPermission"
    >
      {{ t("settings.experimental.systemNotificationsRequestAuth") }}
    </button>
    <button
      v-if="systemNotificationsEnabled && notificationStatus === 'denied'"
      type="button"
      class="btn"
      data-testid="inbox-system-notifications-open-settings"
      @click="openNotificationSettings"
    >
      {{ t("settings.experimental.systemNotificationsOpenSettings") }}
    </button>
    <SSwitch
      v-model="systemNotificationsEnabled"
      :label="t('settings.experimental.systemNotifications')"
      testid="inbox-system-notifications"
      @change="onToggleSystemNotifications"
    />
  </SRow>
</template>

<style scoped>
.inbox-option { margin-inline-start: 16px; flex-wrap: wrap; }
.inbox-option :deep(.sx-row-ctl) { max-width: 100%; }
.inbox-option :deep(.segmented) { flex-wrap: wrap; }
</style>
