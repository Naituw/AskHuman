<script setup lang="ts">
// The right-click menu of a folded row (docs/specs/agent-note-groups.md H3): the same two actions as the icons that appear
// on hover. It opens at the pointer, takes the focus, and goes away on a choice, Esc, a press elsewhere, a scroll or the
// window losing focus. The popup's other menus work the same way (SourcePopover): drawn in the body, so that no clipped or
// transformed ancestor in the list can move or cut it.
import { nextTick, onBeforeUnmount, onMounted, onUpdated, reactive, ref } from "vue";
import { useI18n } from "vue-i18n";

const props = withDefaults(defineProps<{
  /** Where the pointer was, in window coordinates. */
  x: number;
  y: number;
  /** The row is set aside, so its first action undoes that. */
  secondary?: boolean;
  /** The toolbar button that opened this menu, for dismissal and focus return. */
  anchor?: HTMLElement;
  /** The menu starts at `x` instead of ending there, for a button whose menu hangs from its left edge. */
  alignStart?: boolean;
  /** The press that dismisses the menu does nothing else: the click it ends in is not passed on to what is under it. */
  modal?: boolean;
  devices?: boolean;
  /** Another menu of the workspace look (`ws-menu` in `styles/workspace-shared.css`). */
  menuClass?: string;
  persistent?: boolean;
  /** Offered only while no note of the row holds content: one click would lose it. */
  canAcknowledge?: boolean;
  /** The row's own actions (later, all received) follow whatever the slot holds; off for a row that has only the slot's. */
  rowActions?: boolean;
  /** Focus an item on open (keyboard / radio menus); off lets pointer opens stay unhighlighted until hover or arrow keys. */
  autoFocusItem?: boolean;
}>(), { rowActions: true, autoFocusItem: true });
const emit = defineEmits<{ close: []; later: []; acknowledge: [] }>();
const { t } = useI18n();

const menu = ref<HTMLElement | null>(null);
const at = reactive({ left: props.x, top: props.y });
const MARGIN = 8;

// The menu opens at the pointer; near an edge of a small window it slides back inside.
function place() {
  const box = menu.value?.getBoundingClientRect();
  if (!box || box.width === 0) return;
  const x = props.anchor && !props.alignStart ? props.x - box.width : props.x;
  const left = props.devices && props.anchor ? props.anchor.parentElement!.getBoundingClientRect().left + MARGIN : MARGIN;
  at.left = Math.max(left, Math.min(x, window.innerWidth - box.width - MARGIN));
  at.top = Math.max(MARGIN, Math.min(props.y, window.innerHeight - box.height - MARGIN));
}
const items = () => [...(menu.value?.querySelectorAll<HTMLButtonElement>(
  ':scope [role="menuitem"]:not(:disabled), :scope [role="menuitemradio"]:not(:disabled)',
) ?? [])];
function close() { emit("close"); }
function onScroll(event: Event) {
  if (event.target !== menu.value) close();
}
// The keys belong to the menu while it is open: the page behind it must not also act on Esc.
function onKey(event: KeyboardEvent) {
  if (event.key === "Escape" || event.key === "Tab") {
    event.preventDefault(); event.stopImmediatePropagation(); close();
    props.anchor?.focus({ preventScroll: true });
    return;
  }
  if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
  event.preventDefault(); event.stopPropagation();
  const all = items();
  if (!all.length) return;
  const index = all.indexOf(document.activeElement as HTMLButtonElement);
  const next = index < 0
    ? (event.key === "ArrowDown" ? 0 : all.length - 1)
    : (index + (event.key === "ArrowDown" ? 1 : -1) + all.length) % all.length;
  all[next]?.focus();
}
function outside(event: PointerEvent) {
  if (menu.value?.contains(event.target as Node) || props.anchor?.contains(event.target as Node)) return;
  close();
  // Only a primary press can end in a click on what lies below; a secondary press opens a context menu instead.
  if (props.modal && !(event.button > 0)) holdBack();
}
// The press that dismisses a modal menu is the menu's: the click it ends in never reaches what lies under the pointer, which is
// the scrim of a drawer that would close with it. The click follows the release at once, so the guard goes with the next turn.
function holdBack() {
  const stop = (click: MouseEvent) => { click.stopPropagation(); click.preventDefault(); };
  const release = () => {
    window.removeEventListener("pointerup", release, true);
    window.removeEventListener("pointercancel", release, true);
    setTimeout(() => window.removeEventListener("click", stop, true), 0);
  };
  window.addEventListener("click", stop, { capture: true, once: true });
  window.addEventListener("pointerup", release, true);
  window.addEventListener("pointercancel", release, true);
}
onMounted(async () => {
  window.addEventListener("keydown", onKey, true);
  window.addEventListener("pointerdown", outside, true);
  window.addEventListener("scroll", onScroll, true);
  window.addEventListener("resize", close);
  window.addEventListener("blur", close);
  await nextTick();
  place();
  if (props.autoFocusItem) {
    const choices = items();
    (choices.find(item => item.getAttribute("aria-checked") === "true") ?? choices[0])?.focus();
  } else {
    menu.value?.focus({ preventScroll: true });
  }
});
onUpdated(() => {
  place();
  const active = document.activeElement;
  if (menu.value && (!active || active === document.body)) items()[0]?.focus();
});
onBeforeUnmount(() => {
  window.removeEventListener("keydown", onKey, true);
  window.removeEventListener("pointerdown", outside, true);
  window.removeEventListener("scroll", onScroll, true);
  window.removeEventListener("resize", close);
  window.removeEventListener("blur", close);
});
</script>

<template>
  <Teleport to="body">
    <div ref="menu" class="inbox-row-menu" :class="[{ 'device-menu': devices }, menuClass]" role="menu" tabindex="-1" :style="{ left: `${at.left}px`, top: `${at.top}px` }" @contextmenu.prevent>
      <slot />
      <div v-if="$slots.default && rowActions && (!persistent || canAcknowledge)" class="irm-separator" role="separator" />
      <button v-if="rowActions && !persistent" class="irm-item" type="button" role="menuitem" @click="emit('later')">
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <rect x="2" y="3" width="20" height="5" rx="1" /><path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8" />
          <path v-if="secondary" d="m9 15 3-3 3 3" /><path v-if="secondary" d="M12 12v9" /><path v-else d="M10 12h4" />
        </svg>
        {{ t(secondary ? "popup.inbox.undoLater" : "popup.inbox.later") }}
      </button>
      <button v-if="rowActions && canAcknowledge" class="irm-item" type="button" role="menuitem" @click="emit('acknowledge')">
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M18 6 7 17l-5-5" /><path d="m22 10-7.5 7.5L13 16" /></svg>
        {{ t("popup.inbox.ackAll") }}
      </button>
    </div>
  </Teleport>
</template>

<style>
.inbox-row-menu {
  position: fixed; z-index: 90; box-sizing: border-box; min-width: 150px; max-width: calc(100vw - 16px); padding: 5px;
  display: flex; flex-direction: column; text-align: left; font-size: 12.5px; color: var(--text-primary);
  background: var(--surface-overlay); border: 1px solid var(--border, rgba(127, 127, 127, .2)); border-radius: 10px;
  box-shadow: 0 8px 28px rgba(0, 0, 0, .28); outline: none;
}
.irm-item {
  display: flex; align-items: center; gap: 9px; width: 100%; box-sizing: border-box; padding: 6px 10px; border: 0; border-radius: 6px;
  background: transparent; color: inherit; font: inherit; line-height: 1.35; text-align: left; white-space: nowrap; cursor: default; outline: none;
}
.irm-separator { height: var(--hairline); margin: 5px 8px; background: var(--border, rgba(127, 127, 127, .2)); }
.irm-item.danger { color: var(--accent-red, #e2524d); }
.irm-item.danger svg:not(.device-icon) { stroke: currentColor; }
.irm-item:hover, .irm-item:focus-visible { background: color-mix(in srgb, var(--text-primary) 7%, transparent); }
.irm-item svg:not(.device-icon) { flex: none; width: 14px; height: 14px; fill: none; stroke: var(--text-secondary); stroke-width: 2; stroke-linecap: round; stroke-linejoin: round; }
</style>
