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
  { value: "list" as const, label: t("settings.popupBehavior.miniList") },
  { value: "card" as const, label: t("settings.popupBehavior.miniCard") },
  { value: "line" as const, label: t("settings.popupBehavior.miniLine") },
]);

const { notificationsSupported, notificationStatus, requestingAuth,
  requestNotificationPermission, openNotificationSettings } = useInboxNotifications();

const notificationSub = computed(() => {
  if (!options.value.inboxSystemNotifications) return undefined;
  if (notificationStatus.value === "denied") {
    return t("settings.popupBehavior.systemNotificationsDenied");
  }
  if (notificationStatus.value === "notDetermined") {
    return t("settings.popupBehavior.systemNotificationsNotDetermined");
  }
  return undefined;
});

async function onToggleSystemNotifications() {
  await persist();
  if (options.value.inboxSystemNotifications) await requestNotificationPermission();
}
</script>

<template>
  <SRow class="inbox-option" :title="t('settings.popupBehavior.miniStyle')" :tip="t('settings.popupBehavior.miniTip')">
    <SSeg v-model="options.inboxMiniStyle" :options="styles" :label="t('settings.popupBehavior.miniStyle')" @change="persist" />
  </SRow>
  <SRow class="inbox-option" :title="t('settings.popupBehavior.raiseOnAsk')" :tip="t('settings.popupBehavior.raiseOnAskTip')">
    <SSwitch v-model="options.inboxRaiseOnAsk" :label="t('settings.popupBehavior.raiseOnAsk')"
      testid="inbox-raise-on-ask" @change="persist" />
  </SRow>
  <SRow
    v-if="notificationsSupported"
    class="inbox-option"
    :title="t('settings.popupBehavior.systemNotifications')"
    :tip="t('settings.popupBehavior.systemNotificationsTip')"
    :desc="notificationSub"
  >
    <button
      v-if="options.inboxSystemNotifications && notificationStatus === 'notDetermined'"
      type="button"
      class="btn"
      :disabled="requestingAuth"
      data-testid="inbox-system-notifications-request-auth"
      @click="requestNotificationPermission"
    >
      {{ t("settings.popupBehavior.systemNotificationsRequestAuth") }}
    </button>
    <button
      v-if="options.inboxSystemNotifications && notificationStatus === 'denied'"
      type="button"
      class="btn"
      data-testid="inbox-system-notifications-open-settings"
      @click="openNotificationSettings"
    >
      {{ t("settings.popupBehavior.systemNotificationsOpenSettings") }}
    </button>
    <SSwitch
      v-model="options.inboxSystemNotifications"
      :label="t('settings.popupBehavior.systemNotifications')"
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
