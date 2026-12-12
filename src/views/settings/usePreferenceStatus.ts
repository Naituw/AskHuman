import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { preferenceSync } from "../../lib/ipc";
import type { SyncView } from "../../lib/preferenceSync";

export function usePreferenceStatus() {
  const { locale } = useI18n();
  const status = ref<SyncView>({ connected: false });
  const loadError = ref("");
  const waiting = computed(() => status.value.pending?.length ?? 0);
  const issue = computed(() => !!loadError.value || !!Object.keys(status.value.issues ?? {}).length);
  const tone = computed(() => {
    if (issue.value || waiting.value) return "warn";
    return status.value.connected && !status.value.paused ? "ok" : "muted";
  });
  const stateLabel = computed(() => {
    const zh = locale.value.startsWith("zh");
    if (issue.value) return zh ? "需要检查" : "Needs attention";
    if (!status.value.connected) return zh ? "未连接" : "Not connected";
    if (status.value.paused) return zh ? "已暂停" : "Paused";
    if (waiting.value) return waiting.value + (zh ? " 项待处理" : " pending");
    return zh ? "已连接" : "Connected";
  });
  async function refresh() {
    try {
      status.value = await preferenceSync({ op: "status" });
      loadError.value = "";
    } catch (error) {
      loadError.value = String(error);
    }
  }
  let stop: Promise<UnlistenFn> | undefined;
  onMounted(() => {
    void refresh();
    stop = listen("preferences-updated", refresh);
  });
  onBeforeUnmount(() => {
    void stop?.then((unlisten) => unlisten());
  });
  return { status, waiting, stateLabel, tone, loadError };
}
