<script setup lang="ts">
// What waits in the persistent window's Sidebar, as two counts (asks, notes). When requests come from more than one Mac, or the
// list is narrowed to one, the counts are also the button that opens the list of Macs to narrow it by (D45).
// The Sidebar's header decides where it stands: under the wordmark on a Mac, whose title bar the app draws, and at the start of
// the row of the window controls where the system already writes the window's name (docs/specs/persistent-popup-inbox.md D133).
import { ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import DeviceIcon from "../../components/DeviceIcon.vue";
import InboxRowMenu from "./InboxRowMenu.vue";
import type { MacFilterOption } from "./InboxSidebar.vue";

const props = defineProps<{
  /** The counts are the filter's button: there is more than one source to choose from, or the list is narrowed to one. */
  devices: boolean;
  /** The Mac the list is narrowed to. */
  scope?: MacFilterOption;
  pending: number;
  notes: number;
  macFilters?: readonly MacFilterOption[];
  macFilter?: string;
  /** The sources with an unread request that the filter hides. */
  filterDots?: Set<string>;
}>();
const emit = defineEmits<{ filterMac: [id: string] }>();
const { t } = useI18n();

const menu = ref<{ anchor: HTMLElement; x: number; y: number } | null>(null);
watch(() => props.devices, shown => { if (!shown) menu.value = null; });
function toggle(event: MouseEvent) {
  const anchor = event.currentTarget as HTMLElement;
  const { right, bottom } = anchor.getBoundingClientRect();
  menu.value = menu.value ? null : { anchor, x: right, y: bottom + 4 };
}
function choose(id: string) {
  menu.value = null;
  emit("filterMac", id);
}
</script>

<template>
  <component :is="devices ? 'button' : 'div'" class="workspace-counts" :class="{ unread: filterDots?.size }"
    :type="devices ? 'button' : undefined" :aria-haspopup="devices ? 'menu' : undefined"
    :aria-expanded="devices ? !!menu : undefined" :title="devices ? t('popup.inbox.filterByMac') : undefined"
    :data-tauri-drag-region="devices ? undefined : 'deep'" @click="devices && toggle($event)">
    <b v-if="scope" :title="scope.label">{{ scope.label }}</b>
    <span v-if="!scope || pending || !notes">{{ t("popup.workspace.asks") }} {{ pending }}</span>
    <span v-if="notes" class="note-total">{{ t("popup.inbox.notes") }} {{ notes }}</span>
    <svg v-if="devices" viewBox="0 0 12 12" aria-hidden="true"><path d="m2.5 4.5 3.5 3.4 3.5-3.4" /></svg>
  </component>
  <InboxRowMenu v-if="menu" v-bind="menu" devices persistent @close="menu = null">
    <button v-for="source in macFilters" :key="source.id" type="button" role="menuitemradio"
      class="irm-item" :data-mac-filter="source.id" :aria-checked="source.id === (macFilter ?? 'all')" @click="choose(source.id)">
      <svg viewBox="0 0 16 16" aria-hidden="true"><path v-if="source.id === (macFilter ?? 'all')" d="M2.5 8.5 6 12 13.5 4.5"/></svg>
      <DeviceIcon v-if="source.id !== 'all'" :icon="source.icon" fallback="imac" class="inbox-device-icon" />
      <span>{{ source.id === "all" ? t("popup.workspace.devices") : source.label }}</span>
      <i v-if="filterDots?.has(source.id)" :aria-label="t('popup.inbox.unread')" />
      <small>{{ source.count }}</small>
    </button>
  </InboxRowMenu>
</template>
