<script setup lang="ts">
// The top of the Agent sidebar: three bare icons beside the traffic lights. The filter opens a menu that narrows the list by
// state and, once more than one Mac is paired, by Mac. The compose icon is the one way to a new task (the shape of the iOS
// app's compose button), and the last icon hides the sidebar.
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import DeviceIcon from "../../components/DeviceIcon.vue";
import InboxRowMenu from "../popup/InboxRowMenu.vue";
import type { ConsoleFilter } from "./model";
import type { MacOption } from "./sidebarTypes";

const { t } = useI18n();

const props = defineProps<{
  filter: ConsoleFilter;
  /** Sessions per state under the Mac filter. */
  counts: Record<ConsoleFilter, number>;
  hostFilter: string;
  /** The Macs to choose from; empty while this Mac is the only one. */
  macs: readonly MacOption[];
  newTaskSupported: boolean;
  /** The new task page is open. */
  newTaskActive: boolean;
  /** The scope of away and mute across Macs is reachable from the filter menu. */
  awayScope: boolean;
}>();

const emit = defineEmits<{
  "update:filter": [filter: ConsoleFilter];
  "update:hostFilter": [hostId: string];
  newTask: [];
  toggle: [];
  awayScope: [];
}>();

const FILTERS: ConsoleFilter[] = ["all", "working", "idle"];
const menu = ref<{ anchor: HTMLElement; x: number; y: number } | null>(null);

const activeMac = computed(() => (props.hostFilter === "all" ? null : props.macs.find((mac) => mac.id === props.hostFilter) ?? null));
/** The list is narrowed: the icon says so with a dot. */
const narrowed = computed(() => props.filter !== "all" || props.hostFilter !== "all");
const filterTitle = computed(() => {
  const parts = [t("console.sidebar.filter")];
  if (props.filter !== "all") parts.push(t(`console.filter.${props.filter}`));
  if (activeMac.value) parts.push(activeMac.value.label);
  return parts.join(" · ");
});

function toggleMenu(event: MouseEvent): void {
  if (menu.value) {
    menu.value = null;
    return;
  }
  const anchor = event.currentTarget as HTMLElement;
  const { right, bottom } = anchor.getBoundingClientRect();
  menu.value = { anchor, x: right, y: bottom + 4 };
}
function chooseState(filter: ConsoleFilter): void {
  menu.value = null;
  emit("update:filter", filter);
}
function chooseMac(id: string): void {
  menu.value = null;
  emit("update:hostFilter", id);
}
function chooseAwayScope(): void {
  menu.value = null;
  emit("awayScope");
}
function statusNote(mac: MacOption): string {
  if (mac.status === "paused") return t("console.macs.receivePaused");
  if (mac.status === "offline") return t("console.macs.offline");
  if (mac.status === "disconnected") return t("console.macs.brokerDisconnected");
  return "";
}
</script>

<template>
  <header class="ws-side-head" data-tauri-drag-region="deep">
    <div class="ws-chrome" data-tauri-drag-region="deep">
      <button
        class="ws-icon-btn ws-filter-btn"
        :class="{ narrowed }"
        type="button"
        :aria-label="filterTitle"
        :title="filterTitle"
        aria-haspopup="menu"
        :aria-expanded="!!menu"
        data-testid="console-filter"
        @click="toggleMenu"
      >
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3 6h18M7 12h10M10 18h4" /></svg>
      </button>
      <button
        v-if="newTaskSupported"
        class="ws-icon-btn ws-compose"
        :class="{ active: newTaskActive }"
        type="button"
        :aria-label="t('console.sidebar.newTask')"
        :title="t('console.sidebar.newTask')"
        :aria-pressed="newTaskActive"
        data-testid="new-task-button"
        @click="emit('newTask')"
      >
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7" />
          <path d="M18.4 2.6a1.9 1.9 0 0 1 3 3L12.4 14.6a2 2 0 0 1-.85.5l-2.87.84a.5.5 0 0 1-.62-.62l.84-2.87a2 2 0 0 1 .5-.85Z" />
        </svg>
      </button>
      <button class="ws-icon-btn" type="button" :aria-label="t('console.sidebar.toggle')" :title="t('console.sidebar.toggle')" data-testid="sidebar-toggle" @click="emit('toggle')">
        <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="3" /><path d="M10 4v16" /></svg>
      </button>
    </div>

    <InboxRowMenu v-if="menu" v-bind="menu" menu-class="ws-menu" persistent :row-actions="false" @close="menu = null">
      <div class="irm-title">{{ t("console.sidebar.filterByState") }}</div>
      <button
        v-for="f in FILTERS"
        :key="f"
        type="button"
        role="menuitemradio"
        class="irm-item"
        :data-filter="f"
        :aria-checked="filter === f"
        @click="chooseState(f)"
      >
        <svg viewBox="0 0 16 16" aria-hidden="true"><path v-if="filter === f" d="M2.5 8.5 6 12 13.5 4.5" /></svg>
        <span>{{ t(`console.filter.${f}`) }}</span>
        <small>{{ counts[f] }}</small>
      </button>
      <template v-if="macs.length">
        <div class="irm-separator" role="separator" />
        <div class="irm-title">{{ t("console.sidebar.filterByMac") }}</div>
        <button
          type="button"
          role="menuitemradio"
          class="irm-item"
          data-host-tab="all"
          :aria-checked="hostFilter === 'all'"
          @click="chooseMac('all')"
        >
          <svg viewBox="0 0 16 16" aria-hidden="true"><path v-if="hostFilter === 'all'" d="M2.5 8.5 6 12 13.5 4.5" /></svg>
          <span>{{ t("console.macs.all") }}</span>
          <small>{{ macs.reduce((sum, mac) => sum + mac.count, 0) }}</small>
        </button>
        <button
          v-for="mac in macs"
          :key="mac.id"
          type="button"
          role="menuitemradio"
          class="irm-item"
          :data-host-tab="mac.id"
          :data-host-status="mac.status"
          :title="statusNote(mac) || mac.label"
          :aria-checked="hostFilter === mac.id"
          @click="chooseMac(mac.id)"
        >
          <svg viewBox="0 0 16 16" aria-hidden="true"><path v-if="hostFilter === mac.id" d="M2.5 8.5 6 12 13.5 4.5" /></svg>
          <DeviceIcon :icon="mac.icon" fallback="imac" class="device-icon" />
          <span>{{ mac.label }}</span>
          <small v-if="mac.status !== 'online'">{{ statusNote(mac) }}</small>
          <small v-else>{{ mac.count }}</small>
        </button>
      </template>
      <template v-if="awayScope">
        <div class="irm-separator" role="separator" />
        <button class="irm-item" type="button" role="menuitem" data-testid="cross-away-trigger" @click="chooseAwayScope">
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z" /></svg>
          <span>{{ t("console.away.scopeLabel") }}</span>
        </button>
      </template>
    </InboxRowMenu>
  </header>
</template>

<style scoped>
/* A narrowed list shows a dot on the corner of the filter icon, as Rex does on its activity icon. */
.ws-filter-btn {
  position: relative;
}
.ws-filter-btn.narrowed {
  color: var(--text-primary);
}
.ws-filter-btn.narrowed::after {
  content: "";
  position: absolute;
  top: 5px;
  right: 5px;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--accent);
  box-shadow: 0 0 0 1.5px var(--ws-sidebar);
}
</style>
