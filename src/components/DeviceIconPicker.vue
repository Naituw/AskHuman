<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import { DEFAULT_COMPUTER_ICON, DEVICE_ICONS, normalizeDeviceIcon, type DeviceIconId } from "../lib/deviceIcons";
import DeviceIcon from "./DeviceIcon.vue";

const props = withDefaults(
  defineProps<{
    /** Current manual override (`""` or `null` = follow default/detected icon). */
    modelValue?: string | null;
    /** Auto-detected or peer-reported default icon. */
    defaultIcon?: string | null;
    /** Label badge shown beside `defaultIcon` ("detected" for local machine, "reported" for remote peers). */
    defaultKind?: "detected" | "reported";
    /** Fallback icon when neither override nor default is known. */
    fallback?: DeviceIconId;
    /** Horizontal alignment of the dropdown menu relative to the trigger button. */
    align?: "start" | "end";
    /** Render a compact icon-only trigger button (for device list rows) instead of icon + label. */
    compact?: boolean;
    disabled?: boolean;
    testid?: string;
  }>(),
  {
    modelValue: "",
    defaultIcon: null,
    defaultKind: "detected",
    fallback: DEFAULT_COMPUTER_ICON,
    align: "start",
    compact: false,
    disabled: false,
    testid: "device-icon-picker",
  },
);

const emit = defineEmits<{
  /** Emits the chosen canonical icon, or `""` when resetting back to the default/detected icon. */
  "update:modelValue": [value: string];
  select: [value: string];
}>();

const { t } = useI18n();
const open = ref(false);
const rootRef = ref<HTMLElement | null>(null);

const normalizedDefault = computed<DeviceIconId | null>(() => normalizeDeviceIcon(props.defaultIcon));
const effective = computed<DeviceIconId>(
  () => normalizeDeviceIcon(props.modelValue) ?? normalizedDefault.value ?? props.fallback,
);

function iconLabel(id: DeviceIconId): string {
  return t(`deviceIcons.${id}`);
}

function toggle() {
  if (props.disabled) return;
  open.value = !open.value;
}

function choose(id: DeviceIconId) {
  const next = normalizedDefault.value && id === normalizedDefault.value ? "" : id;
  emit("update:modelValue", next);
  emit("select", next);
  open.value = false;
}

function onDocumentPointerDown(event: PointerEvent) {
  if (!open.value) return;
  const target = event.target as Node | null;
  if (rootRef.value && target && !rootRef.value.contains(target)) {
    open.value = false;
  }
}

function onKeyDown(event: KeyboardEvent) {
  if (event.key === "Escape" && open.value) {
    open.value = false;
  }
}

onMounted(() => {
  document.addEventListener("pointerdown", onDocumentPointerDown);
  document.addEventListener("keydown", onKeyDown);
});

onBeforeUnmount(() => {
  document.removeEventListener("pointerdown", onDocumentPointerDown);
  document.removeEventListener("keydown", onKeyDown);
});
</script>

<template>
  <div ref="rootRef" class="dip-root" :class="{ compact, open }">
    <button
      type="button"
      class="dip-trigger"
      :class="{ compact }"
      :disabled="disabled"
      :aria-expanded="open"
      aria-haspopup="menu"
      :title="`${t('deviceIcons.choose')}: ${iconLabel(effective)}`"
      :aria-label="`${t('deviceIcons.choose')}: ${iconLabel(effective)}`"
      :data-testid="testid"
      @click="toggle"
    >
      <DeviceIcon :icon="effective" class="dip-trigger-icon" />
      <span v-if="!compact" class="dip-trigger-label">{{ iconLabel(effective) }}</span>
      <svg
        v-if="!compact"
        class="dip-chevron"
        viewBox="0 0 12 12"
        fill="none"
        stroke="currentColor"
        stroke-width="1.6"
        stroke-linecap="round"
        stroke-linejoin="round"
        aria-hidden="true"
      >
        <path d="m2.5 4.5 3.5 3.4 3.5-3.4" />
      </svg>
    </button>

    <div v-if="open" class="dip-menu" :class="`align-${align}`" role="menu" :data-testid="`${testid}-menu`">
      <button
        v-for="id in DEVICE_ICONS"
        :key="id"
        type="button"
        role="menuitemradio"
        class="dip-item"
        :class="{ active: effective === id }"
        :aria-checked="effective === id"
        :data-device-icon-option="id"
        @click="choose(id)"
      >
        <DeviceIcon :icon="id" class="dip-item-icon" />
        <span class="dip-item-label">{{ iconLabel(id) }}</span>
        <span v-if="normalizedDefault === id" class="dip-item-tag">
          {{ t(defaultKind === "reported" ? "deviceIcons.reported" : "deviceIcons.detected") }}
        </span>
        <svg
          v-if="effective === id"
          class="dip-check"
          viewBox="0 0 16 16"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="M3 8.5 6.5 12 13 4.5" />
        </svg>
      </button>
    </div>
  </div>
</template>

<style scoped>
.dip-root {
  position: relative;
  display: inline-flex;
  align-items: center;
}

.dip-trigger {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 28px;
  padding: 0 9px;
  border-radius: 7px;
  border: 1px solid var(--control-border, rgba(128, 128, 128, 0.28));
  background: var(--control-bg, transparent);
  color: var(--text-primary, inherit);
  font-size: 12.5px;
  line-height: 1;
  cursor: pointer;
  transition: background-color 0.14s ease, border-color 0.14s ease;
}

.dip-trigger.compact {
  width: 28px;
  height: 28px;
  padding: 0;
  justify-content: center;
}

.dip-trigger:hover:not(:disabled) {
  background: var(--control-hover-bg, rgba(128, 128, 128, 0.12));
  border-color: var(--control-border, rgba(128, 128, 128, 0.42));
}

.dip-trigger:disabled {
  opacity: 0.5;
  cursor: default;
}

.dip-trigger-icon {
  width: 15px;
  height: 15px;
}

.dip-trigger-label {
  white-space: nowrap;
}

.dip-chevron {
  width: 11px;
  height: 11px;
  opacity: 0.65;
}

.dip-menu {
  position: absolute;
  top: calc(100% + 5px);
  left: 0;
  z-index: 120;
  min-width: 222px;
  max-height: min(360px, 50vh);
  overflow-y: auto;
  padding: 5px;
  border-radius: 10px;
  border: 1px solid var(--control-border, rgba(128, 128, 128, 0.28));
  background: var(--surface-overlay, var(--bg, #1e1e1e));
  box-shadow: 0 10px 28px rgba(0, 0, 0, 0.34), 0 1px 4px rgba(0, 0, 0, 0.16);
  display: flex;
  flex-direction: column;
  gap: 1px;
}

.dip-menu.align-end {
  left: auto;
  right: 0;
}

.dip-item {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  padding: 6px 8px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-primary, inherit);
  font-size: 12.5px;
  text-align: left;
  cursor: pointer;
}

.dip-item:hover {
  background: var(--control-hover-bg, rgba(128, 128, 128, 0.14));
}

.dip-item.active {
  background: color-mix(in srgb, var(--accent, #0a84ff) 16%, transparent);
}

.dip-item-icon {
  width: 15px;
  height: 15px;
  opacity: 0.9;
}

.dip-item-label {
  flex: 1;
  min-width: 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.dip-item-tag {
  font-size: 10.5px;
  padding: 1px 5px;
  border-radius: 4px;
  background: var(--bg-elevated, rgba(128, 128, 128, 0.14));
  color: var(--text-secondary, inherit);
  flex-shrink: 0;
}

.dip-check {
  width: 13px;
  height: 13px;
  color: var(--accent, #3b82f6);
  flex-shrink: 0;
}
</style>
