<script setup lang="ts">
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import { useInboxNotifications } from "../../lib/useInboxNotifications";

const props = defineProps<{ active: boolean }>();
const { t } = useI18n();
const dismissedKey = "askhuman.inbox.notificationHintDismissed";
const dismissed = ref(localStorage.getItem(dismissedKey) === "1");
const missed = ref(false);
const { notificationsSupported, notificationStatus, requestingAuth,
  requestNotificationPermission, refreshNotificationStatus, openNotificationSettings } =
  useInboxNotifications(() => props.active && !dismissed.value);

const step = computed(() => {
  if (dismissed.value || !notificationsSupported.value) return null;
  if (notificationStatus.value === "denied") return "denied";
  if (notificationStatus.value !== "notDetermined") return null;
  if (missed.value) return "unavailable";
  return requestingAuth.value ? "waiting" : "initial";
});
const labels = { initial: "enable", waiting: "missed", unavailable: "retry", denied: "openSettings" };
const text = (key: string) => t(`popup.workspace.notifications.${key}`);

async function act() {
  if (step.value === "denied") return openNotificationSettings();
  if (step.value === "waiting") {
    await refreshNotificationStatus();
    missed.value = true;
    return;
  }
  missed.value = false;
  await requestNotificationPermission();
  missed.value = notificationStatus.value === "notDetermined";
}

function dismiss() {
  dismissed.value = true;
  localStorage.setItem(dismissedKey, "1");
}
</script>

<template>
  <div class="notification-hint">
    <p aria-live="polite">{{ step && step !== "initial" ? text(step) : t("popup.workspace.detail") }}</p>
    <div v-if="step" class="notification-actions" data-tauri-drag-region="false">
      <button v-if="step !== 'unavailable' || !requestingAuth" type="button"
        :title="step === 'initial' ? text('hint') : undefined" @click="act">
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9 6a3 3 0 0 1 6 0m-9.5 5a6.5 6.5 0 0 1 13 0c0 4 1.9 4.4 1.9 6.1 0 .6-.4 1-1 1H4.6c-.6 0-1-.4-1-1C3.6 15.4 5.5 15 5.5 11ZM10 20.5a2.5 2.5 0 0 0 4 0"/></svg>
        {{ text(labels[step]) }}
      </button>
      <button v-if="step === 'unavailable'" type="button" @click="openNotificationSettings">{{ text("settings") }}</button>
      <button type="button" class="dismiss" :aria-label="text('dismiss')" :title="text('dismiss')" @click="dismiss">
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M4 4l8 8m0-8-8 8"/></svg>
      </button>
    </div>
  </div>
</template>

<style scoped>
/* Keep the original empty-state text centered even when the actions change or disappear. */
.notification-hint { width: 100%; position: relative; display: flex; flex-direction: column; align-items: center; }
.notification-hint p { text-align: center; text-wrap: balance; line-height: 20px; }
.notification-actions {
  position: absolute; top: calc(100% + 19px); display: inline-flex; align-items: stretch;
  width: max-content; max-width: calc(100% + 28px);
  border-radius: 40px; background: var(--ws-soft); box-shadow: inset 0 0 0 var(--hairline) var(--ws-rule);
}
.notification-actions button {
  color: color-mix(in srgb, var(--text-primary) 76%, var(--ws-paper));
  position: relative; display: inline-flex; align-items: center; justify-content: center; gap: 6px;
  min-height: 30px; padding: 3px 11px; background: none; border: 0; border-radius: 0;
  font: inherit; font-size: 12px; font-weight: 500; line-height: 16px;
}
.notification-actions button + button::before {
  content: ""; position: absolute; left: 0; width: var(--hairline); height: 12px; background: var(--ws-separator);
}
.notification-actions button:first-child { border-radius: 40px 0 0 40px; padding-left: 13px; }
.notification-actions svg { flex: none; width: 14px; height: 14px; fill: none; stroke: currentColor; stroke-width: 1.65; stroke-linecap: round; stroke-linejoin: round; }
/* WebKit uses content width instead of flex-basis when sizing an inline-flex container; keep an explicit width
   so the dismiss slot does not shrink the primary button onto two lines. */
.notification-actions .dismiss { color: var(--text-secondary); flex: none; width: 30px; padding: 0 2px 0 0; border-radius: 0 40px 40px 0; }
.dismiss svg { width: 12px; height: 12px; }
.notification-actions button:hover { background: var(--ws-hover); color: var(--text-primary); }
.notification-actions button:first-child:hover { color: var(--ws-action-ink); }
</style>
