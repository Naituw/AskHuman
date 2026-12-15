import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { onBeforeUnmount, onMounted, ref, watch } from "vue";

interface NotificationStatus {
  supported: boolean;
  status: string;
}

// The empty inbox and its embedded settings share the same native prompt.
const requestingAuth = ref(false);

export function useInboxNotifications(active?: () => boolean) {
  const notificationsSupported = ref(false);
  const notificationStatus = ref("unknown");
  let unlisten: UnlistenFn | undefined;
  let revision = 0;

  function update(status: string) {
    revision++;
    notificationStatus.value = status;
  }

  async function refreshNotificationStatus() {
    if (active && !active()) return;
    const current = ++revision;
    try {
      const result = await invoke<NotificationStatus>("inbox_notification_status");
      if (current !== revision || !result) return;
      notificationsSupported.value = result.supported;
      update(result.status);
    } catch {
      // Leave the hint hidden if the native helper is unavailable.
      if (current === revision) notificationsSupported.value = false;
    }
  }

  async function requestNotificationPermission() {
    if (requestingAuth.value || notificationStatus.value !== "notDetermined") return;
    requestingAuth.value = true;
    try {
      const result = await invoke<NotificationStatus>("inbox_notification_request_permission");
      update(result.status);
    } catch {
      // A timeout is not a denial. Read the user's current choice.
      await refreshNotificationStatus();
    } finally {
      requestingAuth.value = false;
    }
  }

  async function openNotificationSettings() {
    try {
      await invoke("inbox_notification_open_settings");
    } catch {
      // Keep the settings link available if macOS could not open it.
    }
  }

  onMounted(() => {
    void refreshNotificationStatus();
    if (!active) window.addEventListener("focus", refreshNotificationStatus);
    void listen<string>("inbox-notification-status", event => update(event.payload))
      .then(off => {
        if (disposed) off();
        else unlisten = off;
      })
      .catch(() => {});
  });
  if (active) watch(active, refreshNotificationStatus);
  let disposed = false;
  onBeforeUnmount(() => {
    disposed = true;
    window.removeEventListener("focus", refreshNotificationStatus);
    unlisten?.();
  });

  return { notificationsSupported, notificationStatus, requestingAuth,
    requestNotificationPermission, refreshNotificationStatus, openNotificationSettings };
}
