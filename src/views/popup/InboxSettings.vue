<script setup lang="ts">
import { defineAsyncComponent, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";

const SettingsView = defineAsyncComponent(() => import("../SettingsView.vue"));
const props = defineProps<{ target: { address: string }; arrivals: number }>();
const emit = defineEmits<{ close: []; view: []; restart: [] }>();
const { t } = useI18n();
const dialog = ref<HTMLDialogElement>();
const form = ref<InstanceType<typeof SettingsView>>();
const detail = ref(!!props.target.address);
const loadError = ref("");
const busy = ref(false);
const done = ref<HTMLButtonElement>();

function dismissChild() {
  const layers = dialog.value?.querySelectorAll<HTMLElement>(".workspace-panel-backdrop, dialog[open]");
  const layer = layers?.[layers.length - 1];
  if (!layer) return false;
  if (layer instanceof HTMLDialogElement) layer.dispatchEvent(new Event("cancel", { cancelable: true }));
  else {
    const dismiss = layer.querySelector<HTMLElement>(".workspace-menu-backdrop")
      ?? layer.querySelector<HTMLElement>(".workspace-toolbar-done, .confirm-actions > button");
    dismiss?.click();
  }
  return true;
}
function cancel() {
  if (dismissChild()) return;
  if (form.value?.searchActive) form.value.closeSearch();
  else emit("close");
}
async function prepareClose() {
  if (busy.value || dismissChild()) return false;
  if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
  busy.value = true;
  await nextTick();
  const ok = !form.value || await form.value.flushSettings();
  busy.value = false;
  if (!ok) { await nextTick(); done.value?.focus(); }
  return ok;
}
async function retry() {
  if (loadError.value) {
    loadError.value = "";
    return;
  }
  busy.value = true;
  try { await form.value?.retry(); } catch { /* The form keeps the error and the edits. */ }
  finally { busy.value = false; }
}
defineExpose({ prepareClose });
watch(() => props.target, () => { detail.value = true; });
onMounted(() => dialog.value!.showModal());
onBeforeUnmount(() => dialog.value?.close());
</script>

<template>
  <dialog ref="dialog" class="inbox-settings" aria-labelledby="inbox-settings-title" @cancel.prevent="cancel">
    <div class="settings-drag" data-tauri-drag-region aria-hidden="true"></div>
    <div class="settings-frame">
      <div class="settings-panel">
        <header class="settings-title" data-tauri-drag-region>
          <button v-if="detail" class="settings-back" type="button" :aria-label="t('popup.settingsPanel.back')" @click="detail = false">
            <svg width="16" height="16" viewBox="0 0 16 16" fill="none" aria-hidden="true">
              <path d="m10 3-5 5 5 5" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" />
            </svg>
          </button>
          <h2 id="inbox-settings-title" tabindex="-1" autofocus data-tauri-drag-region>{{ t("popup.workspace.settings") }}</h2>
          <div class="settings-arrivals" role="status" data-tauri-drag-region>
            <template v-if="arrivals">
              <span>{{ t("popup.settingsPanel.arrivals", { n: arrivals }, arrivals) }}</span>
              <button type="button" @click="emit('view')">{{ t("popup.settingsPanel.view") }}</button>
            </template>
            <span v-else-if="form?.savedShown && !form?.saveError" class="settings-saved">{{ t("settings.ui.saved") }}</span>
          </div>
          <button ref="done" type="button" class="settings-done" :disabled="busy" @click="emit('close')">
            {{ t(busy ? "popup.settingsPanel.saving" : "popup.settingsPanel.done") }}
          </button>
        </header>
        <div v-if="loadError || form?.saveError" class="settings-failure" role="alert">
          <span>{{ t(loadError ? "popup.settingsPanel.loadError" : "popup.settingsPanel.failed") }} · {{ loadError || form?.saveError }}</span>
          <button type="button" :disabled="busy" @click="retry">{{ t("popup.settingsPanel.retry") }}</button>
        </div>
        <SettingsView v-if="!loadError" ref="form" v-model:detail="detail" :embedded="target"
          @load-failed="loadError = $event" @restart="emit('restart')" @leave="emit('close')" />
      </div>
    </div>
  </dialog>
</template>

<style>
dialog.inbox-settings {
  position: fixed;
  /* On macOS the live WebView also contains the offscreen sidebar canvas. */
  inset: 0 auto auto var(--inbox-visible-left, 0px);
  width: var(--inbox-visible-width, 100%);
  height: 100%;
  max-width: none;
  max-height: none;
  padding: 0;
  margin: 0;
  border: 0;
  color: var(--text-primary);
  background: transparent;
  overflow: hidden;
}
.inbox-settings[open] { display: grid; grid-template-rows: 50px minmax(0, 1fr); }
.inbox-settings::backdrop {
  background: rgba(12, 17, 28, .23);
  -webkit-backdrop-filter: blur(5px);
  backdrop-filter: blur(5px);
}
.settings-frame {
  display: grid;
  place-items: center;
  padding: 0 clamp(8px, 2.4%, 28px) clamp(8px, 3vh, 28px);
  min-width: 0;
  min-height: 0;
  grid-template: minmax(0, 1fr) / minmax(0, 1fr);
}
.settings-panel {
  container: settings / inline-size;
  isolation: isolate;
  display: flex;
  flex-direction: column;
  width: min(920px, 100%);
  height: min(746px, 100%);
  overflow: hidden;
  border-radius: 16px;
  background: var(--bg);
  box-shadow: 0 18px 50px rgb(0 0 0 / .19), 0 2px 9px rgb(0 0 0 / .09), 0 0 0 var(--hairline) rgb(0 0 0 / .13);
}
.settings-title, .settings-failure {
  flex: none;
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 0 16px 0 20px;
  height: 48px;
  border-bottom: var(--hairline) solid var(--border);
  user-select: none;
}
.settings-title h2 { outline: none; box-shadow: none; font-size: 15px; font-weight: 600; margin: 0; }
.settings-title button, .settings-failure button {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex: none;
  border: 0;
  background: transparent;
  color: var(--accent);
  font: inherit;
  font-size: 13px;
  font-weight: 500;
  padding: 4px;
  border-radius: 7px;
}
.settings-title .settings-done { min-width: 60px; padding: 5px 14px; color: white; background: var(--accent); }
.settings-title button:hover, .settings-failure button:hover { filter: brightness(.91); }
.settings-title .settings-back { display: none; }
@container settings (width < 680px) {
  .inbox-settings .settings-title .settings-back { display: inline-flex; }
}
.settings-arrivals {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: flex-end;
  color: var(--text-secondary);
  gap: 3px;
  font-size: 12px;
  min-width: 0;
}
.settings-arrivals span, .settings-failure span { overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
.settings-saved { color: var(--ws-good); }
.settings-failure { height: 36px; color: #d83735; font-size: 12px; justify-content: space-between; }
</style>
