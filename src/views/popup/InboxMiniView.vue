<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import { emit, listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import "./workspace.css";
import { DRAG } from "./inboxDrop";
import BrandBadge from "../setup/BrandBadge.vue";
import MarkLabelPill from "../../components/MarkLabelPill.vue";
import InboxMiniMessage from "./InboxMiniMessage.vue";
import { workspace, workspaceTitleDrag, type MiniSnapshot } from "./inboxWorkspace";

const { t } = useI18n();
const titleDrag = workspaceTitleDrag(() => void getCurrentWindow().startDragging());
const list = ref<MiniSnapshot>({ style: "card", pending: 0, notes: 0, rows: [], arrivals: [] });
const nav = ref<HTMLElement>();
const message = ref<InstanceType<typeof InboxMiniMessage>>();
const highlighted = ref(new Set<string>());
const outside = ref("");
const dropTarget = ref("");
const draggingFile = ref(false);
const hovering = ref(false);
const listeners: UnlistenFn[] = [];
const flashes = new Map<string, ReturnType<typeof setTimeout>>();
let dwell: ReturnType<typeof setTimeout>;
let refreshing = Promise.resolve();
function rowElement(id: string) {
  return nav.value?.querySelector<HTMLElement>(`[data-id="${CSS.escape(id)}"]`);
}
function landing(id: string) {
  if (list.value.style !== "list") {
    // The rolling packet is transformed. Measure the resting layout, not a frame of the flip.
    const icon = message.value?.$el.querySelector(".sig") as HTMLElement | undefined;
    if (!icon) return;
    let x = icon.offsetWidth / 2, y = icon.offsetHeight / 2;
    for (let el: HTMLElement | null = icon; el; el = el.offsetParent as HTMLElement | null) {
      x += el.offsetLeft;
      y += el.offsetTop;
    }
    return { x, y };
  }
  const icon = outside.value === id ? nav.value?.parentElement?.querySelector(".jump")
    : rowElement(id)?.querySelector(".compact-icon");
  const box = icon?.getBoundingClientRect();
  if (box) return { x: box.left + box.width / 2, y: box.top + box.height / 2 };
}
function highlight(id: string) {
  const row = list.value.rows.find(r => r.members.includes(id));
  if (!row || !nav.value) return;
  const el = rowElement(row.id);
  if (!el) return;
  const box = el.getBoundingClientRect(), frame = nav.value.getBoundingClientRect();
  if ((box.top < frame.top || box.bottom > frame.bottom) && (nav.value.matches(":hover,:focus-within") || dropTarget.value)) {
    outside.value = row.id;
    return;
  }
  el.scrollIntoView({ block: "nearest" });
  if (outside.value === row.id) outside.value = "";
  highlighted.value.add(row.id);
  clearTimeout(flashes.get(row.id));
  flashes.set(row.id, setTimeout(() => {
    highlighted.value.delete(row.id);
    flashes.delete(row.id);
  }, 5000));
}
async function refresh() {
  const next = await workspace({ kind: "read" });
  if (!next) return;
  // Preserve the row under an active pointer or keyboard focus when another project grows.
  const anchor = dropTarget.value ? rowElement(dropTarget.value)
    : nav.value?.querySelector<HTMLElement>("[data-id]:hover, [data-id]:focus-within");
  const top = anchor?.offsetTop;
  const fresh = next.arrivals.filter(id => !list.value.arrivals.includes(id));
  list.value = next;
  if (!next.rows.some(r => r.id === outside.value)) outside.value = "";
  await nextTick();
  if (anchor?.isConnected && top !== undefined && nav.value) nav.value.scrollTop += anchor.offsetTop - top;
  await workspace({ kind: "present" });
  if (!next.arrivals.length) return;
  if (nav.value) for (const id of fresh) highlight(id);
  if (window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) return;
  await nextTick();
  const targets = next.arrivals.flatMap(id => {
    const row = next.rows.find(r => r.members.includes(id));
    const target = row && landing(row.id);
    return target ? [{ id, ...target }] : [];
  });
  if (targets.length) await workspace({ kind: "fly", targets });
}
function update() {
  refreshing = refreshing.then(refresh, refresh);
}
function aim(id: string) {
  if (dropTarget.value === id) return;
  clearTimeout(dwell);
  dropTarget.value = id;
  if (id) dwell = setTimeout(() => void emit("popup-mini-hover", id), DRAG.expandMs);
}
function choose(id = "") { void workspace({ kind: "select", id }); }
onMounted(async () => {
  listeners.push(await listen("popup-mini-changed", update));
  listeners.push(await listen("popup-displays-changed", update));
  listeners.push(await listen<boolean>("popup-mini-pointer", ({ payload }) => { hovering.value = payload; }));
  listeners.push(await listen("popup-mini-hidden", () => {
    hovering.value = false;
    aim("");
    draggingFile.value = false;
    if (list.value.style !== "list") list.value.rows = [];
  }));
  listeners.push(await getCurrentWebview().onDragDropEvent(({ payload }) => {
    draggingFile.value = payload.type === "enter" || payload.type === "over";
    if (payload.type === "leave") { aim(""); void emit("popup-mini-hover", ""); return; }
    const { x,y } = payload.position;
    const id = document.elementFromPoint(x / devicePixelRatio, y / devicePixelRatio)?.closest<HTMLElement>("[data-id]")?.dataset.id || "";
    if (payload.type !== "drop") {
      aim(list.value.rows.find(row => row.id === id)?.droppable ? id : "");
      return;
    }
    aim("");
    if (id) void emit("popup-mini-drop", { id, paths: payload.paths });
  }));
  update();
});
onBeforeUnmount(() => {
  listeners.forEach(off => off());
  clearTimeout(dwell);
  flashes.forEach(timer => clearTimeout(timer));
});
</script>
<template>
  <InboxMiniMessage ref="message" v-if="list.style !== 'list' && list.rows.length" :key="list.style" :list="list"
    :hovering="hovering" @pointerenter="hovering = true" @pointerleave="hovering = false"
    :dragging-file="draggingFile" :target="!!dropTarget" @select="choose" @hide="workspace({ kind: 'hide' })" />
  <section v-else-if="list.style === 'list'" class="compact-inbox">
    <header data-tauri-drag-region @pointerdown="titleDrag">
      <strong data-tauri-drag-region>{{ t("popup.inbox.pending") }} {{ list.pending }}</strong>
      <span v-if="list.notes" class="notes" data-tauri-drag-region>{{ t("popup.inbox.notes") }} {{ list.notes }}</span>
      <button :aria-label="t('popup.workspace.enter')" :title="t('popup.workspace.enter')" @click="choose()">
        <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M8 4h8v8m0-8-9 9M4 7v9h9"/></svg>
      </button>
      <button :aria-label="t('popup.workspace.close')" :title="t('popup.workspace.close')" @click="workspace({kind:'hide'})">
        <svg viewBox="0 0 20 20" aria-hidden="true"><path d="m5 5 10 10M5 15 15 5"/></svg>
      </button>
    </header>
    <nav ref="nav">
      <button v-for="row in list.rows" :key="row.id" :data-id="row.id"
        :class="{ hot: highlighted.has(row.id), target: dropTarget === row.id }" @click="choose(row.id)">
        <span class="compact-icon" :class="{ unread: row.unread }" :aria-label="row.unread ? t('popup.inbox.unread') : undefined"><BrandBadge :id="row.badge" size="list" :mark="row.mark" /></span>
        <span class="compact-text">
          <strong><em v-if="row.kind !== 'ask'" :data-kind="row.kind">{{ t('popup.inbox.kind.' + row.kind) }}</em>{{ row.title || t('popup.inbox.untitled') }}</strong>
          <small :class="{ 'with-label': row.mark?.label }">
            <MarkLabelPill :mark="row.mark" />
            <span>{{ [row.host, row.session || row.project, row.draft ? t("popup.inbox.draft") : ""].filter(Boolean).join(" · ") }}</span>
          </small>
        </span>
      </button>
    </nav>
    <button v-if="outside" class="jump" @click="rowElement(outside)?.focus(); outside = ''">{{ t("popup.workspace.next") }}</button>
  </section>
</template>
<style scoped>
:global(html.macos.mini-window), :global(html.macos.mini-window body), :global(html.macos.mini-window #app) { background:transparent !important; }
.macos .compact-inbox { border-radius:13px; }
.compact-inbox { box-shadow:inset 0 0 0 var(--hairline) var(--ws-rule); position:relative; height:100vh; overflow:hidden; user-select:none; -webkit-user-select:none; background:var(--ws-paper); color:var(--text-primary); font-size:13px; }
header, nav button { display:flex; align-items:center; gap:10px; padding:0 12px; }
header { height:42px; cursor:grab; border-bottom:1px solid var(--border); }
button { border:0; background:none; color:inherit; cursor:pointer; }
header button { width:26px; height:26px; border-radius:8px; padding:4px; color:var(--text-secondary); }
header svg { display:block; width:18px; height:18px; stroke:currentColor; fill:none; stroke-linecap:round; stroke-linejoin:round; stroke-width:1.6; }
button:focus-visible { outline:2px solid var(--accent); outline-offset:-2px; }
button:active { transform:scale(.99); }
header button:first-of-type { margin-left:auto; }
nav { height:calc(100vh - 44px); overflow:auto; overflow-anchor:none; padding:0 5px; }
nav button { text-align:left; height:66px; width:100%; border-radius:8px; }
button:hover, .hot { background:color-mix(in srgb,var(--accent) 11%, transparent); }
.target { box-shadow:inset 0 0 0 2px var(--accent); }
.compact-icon { --cutout:var(--ws-paper); display:grid; width:24px; position:relative; flex-shrink:0; place-items:center; }
button:hover .compact-icon, .hot .compact-icon { --cutout:color-mix(in srgb,var(--accent) 11%,var(--ws-paper)); }
.unread::after { content:""; position:absolute; width:7px; height:7px; right:-1px; top:-2px; border-radius:50%; background:var(--accent); box-shadow:0 0 0 2px var(--bg); }
.compact-text { min-width:0; line-height:1.38; }
.compact-text strong { font-size:13px; font-weight:550; }
.compact-text > * { display:block; text-overflow:ellipsis; overflow:hidden; white-space:nowrap; }
small { font-size:12px; color:var(--text-secondary); margin-top:4px; }
/* The label of a session's mark leads the line; the rest of it gives way to the label. */
small.with-label { display:flex; align-items:center; gap:5px; }
small.with-label > span:last-child { min-width:0; overflow:hidden; text-overflow:ellipsis; }
em, .notes { color:var(--ws-note); font-style:normal; margin-right:5px; }
em[data-kind=report] { color:var(--ws-report); }
.jump { position:absolute; bottom:5px; right:12px; color:white; background:var(--accent); border-radius:12px; padding:4px 10px; }
</style>
