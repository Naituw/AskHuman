<script setup lang="ts">
import { computed } from "vue";
import { useInboxNotifications } from "../../lib/useInboxNotifications";
import { useI18n } from "vue-i18n";
import { useSettingsContext } from "./context";
import SRow from "./shell/SRow.vue";
import SSwitch from "./shell/SSwitch.vue";
import SSeg from "./shell/SSeg.vue";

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

const { notificationsSupported, notificationStatus, requestingAuth,
  requestNotificationPermission, openNotificationSettings } = useInboxNotifications();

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

async function onToggleSystemNotifications() {
  await persist();
  if (systemNotificationsEnabled.value) await requestNotificationPermission();
}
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
