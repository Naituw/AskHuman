// 弹窗「版本自更新」域：导航栏入口按钮 + 浮层（日志/一键更新）+ 待生效横条的状态。
import { ref, type ComputedRef } from "vue";
import { useI18n } from "vue-i18n";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  openSettings,
  popupUpdateState,
  updateApply,
  updateDismiss,
  updateGetNotes,
} from "../../lib/ipc";
import { renderMarkdown, markdownReady } from "../../lib/markdown";
import type { PushedUpdateState, UpdateApplyMode } from "../../lib/types";

export function useUpdateState(deps: {
  codeCopyLabels: ComputedRef<{ copyLabel: string; copiedLabel: string }>;
}) {
  const { t } = useI18n();
  const { codeCopyLabels } = deps;

  const updateAvailable = ref(false);
  const updatePending = ref(false);
  const updateLatest = ref("");
  // Fail closed until the backend snapshot arrives. An old/missing snapshot must never reveal the
  // automatic apply action in a newly bundled frontend.
  const updateApplyMode = ref<UpdateApplyMode>("manualDirect");
  const updatePopoverOpen = ref(false);
  const updating = ref(false);
  const updateStarted = ref(false);
  const updateError = ref("");
  const updateNotesHtml = ref("");

  async function toggleUpdatePopover() {
    updatePopoverOpen.value = !updatePopoverOpen.value;
    if (updatePopoverOpen.value && !updateNotesHtml.value) {
      try {
        const notes = await updateGetNotes(false);
        await markdownReady; // one-shot render below (not reactive) — wait for the real renderer
        updateNotesHtml.value = notes.trim()
          ? renderMarkdown(notes, codeCopyLabels.value)
          : "";
      } catch {
        updateNotesHtml.value = "";
      }
    }
  }

  async function applyUpdateFromPopup() {
    if (updateApplyMode.value !== "automatic") {
      try {
        await openSettings("about#manual-update");
        updatePopoverOpen.value = false;
      } catch (e) {
        updateError.value = `${t("popup.update.failed")}: ${String(e)}`;
      }
      return;
    }
    if (updating.value || updateStarted.value) return;
    updating.value = true;
    updateError.value = "";
    try {
      await updateApply();
      updateStarted.value = true;
    } catch (e) {
      const s = String(e);
      updateError.value = /rate-limited|\b403\b|\b429\b/i.test(s)
        ? t("popup.update.rateLimited")
        : `${t("popup.update.failed")}: ${s}`;
    } finally {
      updating.value = false;
    }
  }

  // 「忽略此版本」（spec D9）：落盘后 daemon 重载并向所有弹窗广播；这里先收起入口，
  // 广播到达时给出同一个结果。失败时保留浮层，让用户看到原因并可重试。
  async function dismissUpdateVersion() {
    const version = updateLatest.value;
    if (!version || updating.value || updateStarted.value) return;
    updateError.value = "";
    try {
      await updateDismiss(version);
      updatePopoverOpen.value = false;
      updateAvailable.value = false;
    } catch (e) {
      updateError.value = String(e);
    }
  }

  let unlistenUpdate: UnlistenFn | null = null;
  let disposed = false;

  // Register the live update listener before reading initial state so an event emitted during
  // startup cannot be missed.
  async function initUpdateState() {
    if (disposed) return;
    let eventSeen = false;
    const off = await listen<PushedUpdateState>("update-state", (e) => {
      eventSeen = true;
      updateAvailable.value = e.payload.available;
      if (!e.payload.available) updatePopoverOpen.value = false;
      updatePending.value = e.payload.pending;
      updateLatest.value = e.payload.latestVersion;
      updateApplyMode.value = e.payload.applyMode;
    });
    if (disposed) {
      off();
      return;
    }
    unlistenUpdate = off;
    const initial = await popupUpdateState().catch(() => null);
    if (disposed) return;
    if (initial && !eventSeen) {
      updateAvailable.value = initial.available;
      updatePending.value = initial.pending;
      updateLatest.value = initial.latestVersion;
      updateApplyMode.value = initial.applyMode;
    }
  }

  function disposeUpdateState() {
    disposed = true;
    unlistenUpdate?.();
  }

  return {
    updateAvailable,
    updatePending,
    updateLatest,
    updateApplyMode,
    updatePopoverOpen,
    updating,
    updateStarted,
    updateError,
    updateNotesHtml,
    toggleUpdatePopover,
    applyUpdateFromPopup,
    dismissUpdateVersion,
    initUpdateState,
    disposeUpdateState,
  };
}
