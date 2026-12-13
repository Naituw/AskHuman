<script setup lang="ts">
import { computed, ref, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { effectiveColorScheme } from "../../lib/theme";
import BrandBadge from "../setup/BrandBadge.vue";
import { compareInboxPosition } from "./inboxQueue";
import { workspaceTitleDrag, type MiniSnapshot } from "./inboxWorkspace";
import { miniFace } from "./inboxMiniFaces";

const props = defineProps<{ list: MiniSnapshot; hovering: boolean; draggingFile: boolean; target: boolean }>();
const emit = defineEmits<{ select: [id: string]; hide: [] }>();
const { t } = useI18n();
const card = computed(() => props.list.style === "card");

const rows = computed(() => [...props.list.rows].sort((a, b) => compareInboxPosition(b.sequence, b.id, a.sequence, a.id)));
const total = computed(() => props.list.pending + props.list.notes);
const counts = computed(() => [
  props.list.pending && t("popup.workspace.asks") + " " + props.list.pending,
  props.list.notes && t("popup.inbox.notes") + " " + props.list.notes,
].filter(Boolean).join(" · "));
const back = computed(() => counts.value + " · " + t("popup.workspace.enter"));

function since(ms: number) {
  const minutes = Math.floor((Date.now() - ms) / 60000);
  if (minutes < 1) return t("popup.time.justNow");
  if (minutes < 60) return t("popup.time.minutesAgo", { n: minutes });
  if (minutes < 1440) return t("popup.time.hoursAgo", { n: Math.floor(minutes / 60) });
  return new Date(ms).toLocaleDateString();
}

const step = ref(0);
const newest = computed(() => rows.value[0]);
const cycle = computed(() => JSON.stringify([newest.value?.id, newest.value?.sequence, rows.value.length]));
watch(cycle, () => { step.value = 0; }, { flush: "sync" });
const next = computed(() => {
  const single = rows.value.length === 1;
  const row = rows.value[step.value % rows.value.length];
  const side = single ? step.value % 2 : 0;
  const face = single ? miniFace(row, card.value, side,
    n => t("popup.workspace.optionCount", { n }, n), since(row.arrived)) : null;
  return { row, face, latest: newest.value.sequence, key: JSON.stringify([row.id, row.sequence, side]) };
});

// Pin both the displayed text and its action while the pointer, keyboard or file is targeting it.
const focused = ref(false);
const pressed = ref(false);
const drag = workspaceTitleDrag(() => {
  pressed.value = false;
  void getCurrentWindow().startDragging();
});
const paused = computed(() => props.hovering || focused.value || pressed.value || props.draggingFile);
const locked = shallowRef<typeof next.value>();
watch(paused, hold => { locked.value = hold ? next.value : undefined; }, { flush: "sync" });
watch(rows, entries => {
  // A remote reply can retire the target. Do not redirect an ongoing press or drop.
  if (!locked.value || pressed.value || props.draggingFile || !entries.length) return;
  const id = locked.value.row.id;
  if (!entries.some(entry => entry.id === id)) locked.value = next.value;
});
const current = computed(() => locked.value ?? next.value);
const row = computed(() => current.value.row);
const face = computed(() => current.value.face);
const kind = computed(() => row.value.kind === "ask" ? "" : t("popup.inbox.kind." + row.value.kind));
const more = computed(() => !!locked.value && locked.value.latest !== newest.value.sequence);
const label = computed(() => [...new Set([
  row.value.host, row.value.session || row.value.project, kind.value, face.value?.top, face.value?.title, row.value.title,
  row.value.draft && t("popup.inbox.draft"), row.value.unread && t("popup.inbox.unread"),
])].filter(Boolean).join(" · "));
function turn() {
  if (!paused.value) step.value = (step.value + 1) % Math.max(2, rows.value.length);
}
function press(event: PointerEvent) {
  if (event.button !== 0) return;
  pressed.value = (event.target as Element).closest("button") !== null;
  drag(event);
}
</script>

<template>
  <section class="mini-message" :class="['mini-' + list.style, { paused, target, dark: effectiveColorScheme === 'dark' }]" data-tauri-drag-region
    @pointerdown="press" @lostpointercapture="pressed = false" @pointerup="pressed = false" @pointercancel="pressed = false"
    @focusin="focused = ($event.target as Element).matches(':focus-visible')" @focusout="focused = false">
    <span :key="cycle" class="shine" aria-hidden="true" @animationiteration.self="turn"></span>
    <button class="hero" :title="label" :aria-label="label" :data-id="row.id" @click="emit('select', row.id)">
      <Transition name="roll">
        <span :key="current.key" class="packet" :class="{ choices: face?.choice }">
          <span class="sig" :class="{ unread: row.unread }"><BrandBadge :id="row.badge" size="list" /></span>
          <span v-if="card" class="source">{{ face?.top || row.session || row.project || row.agent }}</span>
          <span class="headline">
            <em v-if="face?.choice && !card">{{ t("popup.workspace.options") }}</em>
            <em v-else-if="!face?.meta && kind" :class="{ note: row.kind === 'note' || row.kind === 'report' }">{{ kind }}</em>
            {{ face?.title || row.title || t("popup.inbox.untitled") }}<small v-if="row.draft && card">{{ t("popup.inbox.draft") }}</small>
          </span>
          <span v-if="card" class="device">{{ row.host || row.project || row.agent }}</span>
        </span>
      </Transition>
    </button>
    <button v-if="card || total > 1" class="summary" :class="{ more }" :title="back" :aria-label="back" @click="emit('select', '')">
      <span>{{ card ? counts : total > 99 ? "99+" : total }}</span>
    </button>
    <button class="hide" :aria-label="t('popup.workspace.close')" :title="t('popup.workspace.close')" @click="emit('hide')">
      <svg viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="m4 4 8 8m0-8-8 8" stroke="currentColor" stroke-width="1.55" stroke-linecap="round"/></svg>
    </button>
  </section>
</template>

<style scoped>
.mini-message {
  --face:#ededef; --lit:black; --tint:#1269cb; --sub:#686973; --x:#8b8c92; --blue:#087ef3;
  --line:#20222b15; --chip:#2620370e; --over:#15264b0b;
  position:relative; display:flex; align-items:center; height:100vh; overflow:hidden;
  background:var(--face); color:var(--text-primary); border-radius:40px;
  box-shadow:inset 0 0 0 .5px var(--line); isolation:isolate; font-variant-numeric:tabular-nums;
  user-select:none; -webkit-user-select:none; cursor:grab;
}
.mini-message.dark {
  --face:#24252a; --lit:white; --tint:#8abfff; --sub:#b2b3bb; --x:#a1a1aa; --blue:#409dff;
  --line:#ffffff23; --chip:#ffffff12; --over:#ffffff0c;
}
.mini-message.target { box-shadow:inset 0 0 0 2px var(--accent); }
button {
  cursor:pointer; border:none; font:inherit; display:flex; position:relative; align-items:center;
  justify-content:center; color:inherit; min-width:0; background:none; white-space:nowrap;
  padding:0; text-align:left; letter-spacing:0; line-height:1.2; transition:background-color .12s ease;
}
button:focus-visible { box-shadow:inset 0 0 0 2px var(--accent); outline:none; }
.hero { flex:1; height:100%; display:block; overflow:hidden; border-radius:23px 4px 4px 23px; }
.hero:hover { background:var(--over); }
.hero:active,.hide:hover,.summary:hover { background:var(--chip); }
.hide { height:26px; width:26px; flex-shrink:0; border-radius:50%; color:var(--x); margin-right:8px; }
.hide svg { width:15px; height:15px; display:block; }
.hide:hover { color:var(--text-primary); }
.hide:active { background:var(--line); }
.packet { position:absolute; inset:0; display:flex; align-items:center; gap:8px; padding:0 6px 0 12px; pointer-events:none; }
.headline,.source,.device { overflow:hidden; white-space:nowrap; text-overflow:ellipsis; line-height:1.45; }
.headline { font-size:13px; font-weight:550; }
.headline em,.headline small { font-size:11px; color:var(--tint); font-style:normal; margin-right:5px; font-weight:550; }
.headline .note { color:var(--ws-note); }
.headline small { margin:0 0 0 5px; color:var(--sub); }
.sig { position:relative; display:flex; flex:none; }
.sig :deep(.brand-badge) { --size:24px; border-radius:7px; }
.unread::after,.more::after {
  content:""; position:absolute; border-radius:50%; background:var(--blue);
  height:7px; width:7px; box-shadow:0 0 0 1.5px var(--face); right:-2px; top:-2px;
}
.summary { flex-shrink:0; height:30px; padding:0 2px; border-radius:10px; }
.summary span { min-width:23px; font-size:12px; font-weight:600; line-height:21px; padding:0 6px; color:var(--sub); background:var(--chip); border-radius:24px; text-align:center; }
.summary.more span { color:var(--tint); }
.summary.more::after { top:1px; right:1px; }
.mini-card { border-radius:18px; }
.mini-card .hero { border-radius:inherit; }
.mini-card .packet {
  display:grid; grid-template-columns:32px minmax(0,1fr); grid-template-rows:18px minmax(0,1fr) 16px;
  gap:2px 11px; padding:11px 13px 11px 14px;
}
.mini-card .sig { grid-row:1/3; align-self:start; margin-top:2px; }
.mini-card .sig :deep(.brand-badge) { --size:32px; border-radius:9px; }
.mini-card .source { font-size:12px; font-weight:520; padding-right:24px; color:var(--sub); }
.mini-card .headline { grid-column:2; font-size:14px; font-weight:600; letter-spacing:-.1px; }
.mini-card .device { grid-column:2; font-size:11.5px; color:var(--sub); padding-right:108px; }
.mini-card .summary { position:absolute; bottom:4px; right:9px; padding:0 5px; }
.mini-card .summary span { font-size:11.5px; font-weight:500; background:transparent; padding:0; }
.mini-card .hide { position:absolute; top:6px; right:0; }
.mini-card .choices .source { font-size:13px; font-weight:600; color:var(--text-primary); }
.mini-card .choices .headline { font-size:13px; font-weight:500; letter-spacing:0; }
.roll-enter-active { transition:opacity .27s ease-out .07s, transform .42s cubic-bezier(.19,.82,.23,1) .03s; }
.roll-leave-active { transition:opacity .2s ease-in, transform .34s cubic-bezier(.5,0,.3,1); }
.roll-enter-from { opacity:0; transform:perspective(390px) translate3d(0,82%,0) rotateX(-26deg) scale(.975); }
.roll-leave-to { opacity:0; transform:perspective(390px) translate3d(0,-82%,0) rotateX(26deg) scale(.975); }
.shine { position:absolute; inset:0; opacity:.32; pointer-events:none; animation:pass 5s cubic-bezier(.35,.09,.4,.95) infinite; }
.shine::before,.shine::after {
  content:""; position:absolute; top:-44%; height:188%; width:28.3px; left:calc(50% - 14.15px);
  transform:skewX(-20deg); background:var(--lit); opacity:.266; filter:blur(4.875px);
}
.shine::after { width:9.056px; left:calc(50% + 19.52px); opacity:.40964; filter:blur(3.17px); }
@keyframes pass {
  0%,12.8% { transform:translate3d(-80%,0,0); }
  72%,100% { transform:translate3d(80%,0,0); }
}
.paused .shine { display:none; }
@media (prefers-reduced-motion:reduce) {
  .shine { display:none; }
  .roll-enter-active,.roll-leave-active { transition:none; }
}
</style>
