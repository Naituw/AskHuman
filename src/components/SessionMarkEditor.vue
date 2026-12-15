<script setup lang="ts">
// The editor of one session's mark and title (docs/specs/session-marks.md §6): symbol, colour and label of the mark, and
// the title the person gives the session. A title is carried to AskHuman's lists, the terminal and the Agent, and the window
// shows how far each of them got. It is drawn in the body so that no clipped ancestor can cut it, and it stays until it is
// closed: edits are not thrown away by a press elsewhere.
// A session of another Mac (`hostId`) is changed by that Mac, which owns it, and the report says how far each layer got
// there. Whether that Mac pinned the title is not known here, so the hints about pinning are left out until it is.
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import BrandBadge from "../views/setup/BrandBadge.vue";
import { resolveAgentBadgeId } from "../views/setup/brandBadges";
import SessionMarkFields from "./SessionMarkFields.vue";
import { sessionEditTitle, sessionTitlePinned, type SessionTitleLayer, type SessionTitleReport } from "../lib/ipc";
import { colorsInUse, commonSessionMarks, freeMarkColor, isOtherMac, markOf, setSessionMark } from "../lib/sessionMarkStore";
import {
  MAX_LABEL_CHARS,
  draftOf,
  markOfDraft,
  normalizeLabel,
  type MarkColor,
  type MarkDraft,
  type SessionMark,
} from "../lib/sessionMarks";
import type { AgentKind } from "../lib/types";
import "./sessionMarks.css";

const props = defineProps<{
  agentKind: AgentKind;
  sessionId: string;
  /** The paired Mac the session belongs to, when it is not this one; and how the person calls it. */
  hostId?: string | null;
  hostName?: string | null;
  /** The title the session shows now; empty when it has none. */
  title: string;
  /** Where the window opens: the pointer, or the corner of what opened it. */
  x: number;
  y: number;
}>();
const emit = defineEmits<{ close: [] }>();
const { t } = useI18n();

const MARGIN = 8;
const MAX_TITLE_CHARS = 200;

const onOtherMac = isOtherMac(props.hostId);
const stored = markOf(props.agentKind, props.sessionId, props.hostId);
const draft = ref<MarkDraft>(draftOf(stored, freeMarkColor()));
const titleDraft = ref(props.title);

const pinned = ref(false);
const error = ref("");
const phase = ref<"edit" | "saving" | "done">("edit");
const report = ref<SessionTitleReport | null>(null);

const root = ref<HTMLElement | null>(null);
const titleInput = ref<HTMLInputElement | null>(null);
const at = ref({ left: props.x, top: props.y });

const agentLabel = computed(() => {
  const key = `agents.kind.${props.agentKind}`;
  const text = t(key);
  return text === key ? props.agentKind : text;
});

const trimmedTitle = computed(() => titleDraft.value.trim());
// A blank title is no change: the session keeps the one it has.
const titleChanged = computed(() => trimmedTitle.value !== "" && trimmedTitle.value !== props.title.trim());
const draftMark = computed<SessionMark | null>(() => markOfDraft(draft.value));
const hasMark = computed(() => draftMark.value !== null);

// The colours other sessions wear, on any of the person's Macs: a dot on the swatch tells which are taken.
const usedColors = computed<ReadonlySet<MarkColor>>(() =>
  colorsInUse({ agentKind: props.agentKind, sessionId: props.sessionId, hostId: props.hostId }),
);
const common = computed(() => commonSessionMarks(stored, 6));

// Another Mac's pinning is not known here: say something about it only once the person changes the title.
const pinHint = computed(() =>
  titleChanged.value
    ? t("sessionMarks.editor.willPin")
    : onOtherMac && !pinned.value
      ? ""
      : pinned.value
        ? t("sessionMarks.editor.pinned")
        : t("sessionMarks.editor.follow"),
);
const titleIsManual = computed(() => pinned.value || titleChanged.value);
const titleKindKnown = computed(() => !onOtherMac || titleIsManual.value);
const finished = computed(() => phase.value === "done");
const saveText = computed(() =>
  t(finished.value ? "sessionMarks.editor.done" : titleChanged.value ? "sessionMarks.editor.saveAndSync" : "sessionMarks.editor.save"),
);

const sameMark = (a: SessionMark | null, b: SessionMark | null) =>
  a === b || (a !== null && b !== null && a.glyph === b.glyph && a.color === b.color && a.label === b.label);

function onProblem(message: string) {
  error.value = message;
}
function revertTitle() {
  titleDraft.value = props.title;
}

// ---- saving ----
const reasonOf = (cause: unknown) => (cause instanceof Error ? cause.message : String(cause));

async function save() {
  if (phase.value === "saving") return;
  if (finished.value) {
    emit("close");
    return;
  }
  error.value = "";
  if (normalizeLabel(draft.value.label) === null) {
    error.value = t("sessionMarks.editor.labelInvalid", { n: MAX_LABEL_CHARS });
    return;
  }
  phase.value = "saving";
  const next = draftMark.value;
  try {
    if (!sameMark(next, stored)) await setSessionMark(props.agentKind, props.sessionId, next, props.hostId);
  } catch (cause) {
    phase.value = "edit";
    error.value = t("sessionMarks.editor.saveFailed", { reason: reasonOf(cause) });
    return;
  }
  if (!titleChanged.value) {
    emit("close");
    return;
  }
  try {
    report.value = await sessionEditTitle(props.agentKind, props.sessionId, trimmedTitle.value, props.hostId);
    pinned.value = true;
    phase.value = "done";
  } catch (cause) {
    phase.value = "edit";
    error.value = t("sessionMarks.editor.saveFailed", { reason: reasonOf(cause) });
  }
}

async function clearMark() {
  error.value = "";
  try {
    await setSessionMark(props.agentKind, props.sessionId, null, props.hostId);
    if (!titleChanged.value) {
      emit("close");
      return;
    }
    draft.value = draftOf(null, draft.value.color);
  } catch (cause) {
    error.value = t("sessionMarks.editor.saveFailed", { reason: reasonOf(cause) });
  }
}

function onEnter(event: KeyboardEvent) {
  // The Enter that confirms an IME candidate must not also save (Safari reports it after the composition ended, as key code 229).
  if (event.isComposing || event.keyCode === 229) return;
  event.preventDefault();
  void save();
}

// ---- how each layer of a title change came out ----
const layerName = (layer: SessionTitleLayer) =>
  layer.id === "native" ? agentLabel.value : t(layer.id === "terminal" ? "sessionMarks.sync.terminal" : "sessionMarks.sync.askhuman");
const layerTone = (layer: SessionTitleLayer) =>
  layer.state === "done" ? "ok" : layer.state === "queued" ? "later" : layer.state === "failed" ? "fail" : "none";
const layerMark = (layer: SessionTitleLayer) => ({ ok: "✓", later: "…", fail: "✕", none: "–" })[layerTone(layer)];
const layerText = (layer: SessionTitleLayer) =>
  t(`sessionMarks.sync.state.${layer.state === "skipped" && layer.level === "none" ? "none" : layer.state}`);

// ---- placement and keys ----
function place() {
  const box = root.value?.getBoundingClientRect();
  if (!box || box.width === 0) return;
  at.value = {
    left: Math.max(MARGIN, Math.min(props.x, window.innerWidth - box.width - MARGIN)),
    top: Math.max(MARGIN, Math.min(props.y, window.innerHeight - box.height - MARGIN)),
  };
}
// The keys belong to the editor while it is open: the page behind it must not also act on Esc.
function onKey(event: KeyboardEvent) {
  if (event.key !== "Escape") return;
  event.preventDefault();
  event.stopImmediatePropagation();
  emit("close");
}
onMounted(async () => {
  window.addEventListener("keydown", onKey, true);
  window.addEventListener("resize", place);
  await nextTick();
  place();
  titleInput.value?.focus({ preventScroll: true });
  if (onOtherMac) return;
  try {
    pinned.value = await sessionTitlePinned(props.agentKind, props.sessionId);
  } catch {
    // Without the answer the hint reads as for a session that follows its Agent; saving still pins.
  }
});
onBeforeUnmount(() => {
  window.removeEventListener("keydown", onKey, true);
  window.removeEventListener("resize", place);
});
</script>

<template>
  <Teleport to="body">
    <div
      ref="root"
      class="sme"
      role="dialog"
      :aria-label="t('sessionMarks.editor.dialog')"
      :style="{ left: `${at.left}px`, top: `${at.top}px` }"
      data-testid="session-mark-editor"
      @contextmenu.prevent
    >
      <div class="sme-head">
        <BrandBadge :id="resolveAgentBadgeId(agentKind)" size="md" :mark="draftMark" />
        <div class="sme-who">
          <b>{{ t("sessionMarks.editor.heading") }}</b>
          <span>{{ agentLabel }}<template v-if="title"> · {{ title }}</template><template v-if="onOtherMac && hostName"> · {{ hostName }}</template></span>
        </div>
        <button type="button" class="sme-x" :aria-label="t('sessionMarks.editor.close')" @click="emit('close')">
          <svg viewBox="0 0 20 20" aria-hidden="true"><path d="m5 5 10 10M15 5 5 15" /></svg>
        </button>
      </div>

      <div class="sme-field">
        <label for="sme-title">{{ t("sessionMarks.editor.title") }} <em v-if="titleKindKnown">{{ t(titleIsManual ? "sessionMarks.editor.titleManual" : "sessionMarks.editor.titleAuto") }}</em></label>
        <input
          id="sme-title"
          ref="titleInput"
          v-model="titleDraft"
          type="text"
          :maxlength="MAX_TITLE_CHARS"
          autocomplete="off"
          :disabled="phase !== 'edit'"
          @keydown.enter="onEnter"
        />
        <div v-if="pinHint" class="sme-pin">
          <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M12.5 3 17 7.5l-2.6.9-3.2 3.2.2 3.6-1.4 1.4-3.1-3.1-4 4M7.7 7.2l-1 .3 6.1 6.1" /></svg>
          {{ pinHint }}
          <button v-if="titleChanged && phase === 'edit'" type="button" class="sme-link" @click="revertTitle">{{ t("sessionMarks.editor.revert") }}</button>
        </div>
      </div>

      <SessionMarkFields
        v-model="draft"
        :disabled="phase !== 'edit'"
        :used-colors="usedColors"
        :common="common"
        @problem="onProblem"
        @submit="save"
      />

      <div v-if="error" class="sme-error" role="alert">{{ error }}</div>

      <div v-if="phase !== 'edit'" class="sme-sync" aria-live="polite">
        <div class="sme-sync-head">
          <span>{{ t(phase === "saving" ? "sessionMarks.sync.running" : "sessionMarks.sync.done") }}</span>
          <span v-if="report">{{ t("sessionMarks.sync.places", { n: report.layers.length }) }}</span>
        </div>
        <ul v-if="report">
          <li v-for="layer in report.layers" :key="layer.id" :title="layer.detail">
            <span class="sme-ic" :class="layerTone(layer)" aria-hidden="true">{{ layerMark(layer) }}</span>{{ layerName(layer) }}<small>{{ layerText(layer) }}</small>
          </li>
        </ul>
      </div>

      <div class="sme-foot">
        <button v-if="(stored || hasMark) && phase === 'edit'" type="button" class="sme-btn warn" @click="clearMark">{{ t("sessionMarks.editor.clear") }}</button>
        <span class="sme-spacer" />
        <button v-if="!finished" type="button" class="sme-btn" :disabled="phase === 'saving'" @click="emit('close')">{{ t("sessionMarks.editor.cancel") }}</button>
        <button type="button" class="sme-btn primary" :disabled="phase === 'saving'" @click="save">{{ saveText }}</button>
      </div>
    </div>
  </Teleport>
</template>

<style scoped>
.sme {
  --cutout: var(--surface-overlay);
  position: fixed; z-index: 260; box-sizing: border-box; width: 340px; max-width: calc(100vw - 16px); max-height: calc(100vh - 16px); overflow: auto;
  padding: 16px; border: var(--hairline) solid var(--border); border-radius: 14px; background: var(--surface-overlay); color: var(--text-primary);
  font: 12px/1.5 var(--font-sans); box-shadow: 0 18px 50px #0004, 0 3px 10px #0002; user-select: none; -webkit-user-select: none;
}
.sme input { user-select: text; -webkit-user-select: text; }
.sme-head { display: flex; align-items: center; gap: 12px; margin-bottom: 14px; }
.sme-who { min-width: 0; flex: 1; }
.sme-who b { display: block; font-size: 13px; font-weight: 620; }
.sme-who span { display: block; color: var(--text-secondary); font-size: 11px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.sme-x {
  align-self: flex-start; display: inline-flex; align-items: center; justify-content: center; flex: 0 0 auto; width: 25px; height: 25px; margin: -6px -8px 0 0; padding: 4px;
  border: 0; border-radius: 6px; background: transparent; color: var(--text-secondary); cursor: pointer;
}
.sme-x:hover { background: var(--bg-elevated); color: var(--text-primary); }
.sme-x svg { width: 16px; height: 16px; fill: none; stroke: currentColor; stroke-width: 1.5; stroke-linecap: round; stroke-linejoin: round; }
.sme-field { margin-top: 12px; }
.sme-field > label, .sme-lab { display: flex; align-items: center; justify-content: space-between; margin-bottom: 5px; font-size: 11px; font-weight: 600; color: var(--text-secondary); }
.sme-field > label em, .sme-lab em { font-style: normal; font-weight: 400; color: var(--text-tertiary); }
.sme input[type="text"] {
  box-sizing: border-box; width: 100%; height: 30px; padding: 0 9px; border: var(--hairline) solid var(--control-border); border-radius: 7px;
  background: var(--control-bg); color: inherit; font: 13px var(--font-sans); outline: none;
}
.sme input[type="text"]:focus { border-color: var(--accent); box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent) 30%, transparent); }
.sme input[type="text"]:disabled { opacity: .6; }
.sme-pin { display: flex; align-items: center; gap: 6px; min-height: 20px; margin-top: 6px; font-size: 11px; color: var(--text-secondary); }
.sme-pin svg { flex: none; width: 12px; height: 12px; fill: none; stroke: currentColor; stroke-width: 1.6; stroke-linecap: round; stroke-linejoin: round; }
.sme-link { margin-left: auto; padding: 0; border: 0; background: none; color: var(--accent); font-size: 11px; cursor: pointer; }
.sme-error { margin-top: 8px; padding: 6px 9px; border-radius: 7px; font-size: 11.5px; color: var(--mk-danger); background: color-mix(in srgb, #ff453a 12%, transparent); }
.sme-foot { display: flex; align-items: center; gap: 8px; margin-top: 16px; padding-top: 12px; border-top: var(--hairline) solid var(--border); }
.sme-spacer { flex: 1; }
.sme-btn {
  height: 28px; padding: 0 13px; border: 0; border-radius: 7px; background: color-mix(in srgb, var(--text-primary) 8%, transparent); color: var(--text-primary); font: inherit; font-size: 12px; cursor: pointer;
}
.sme-btn:hover:not(:disabled) { background: color-mix(in srgb, var(--text-primary) 14%, transparent); }
.sme-btn.primary { background: var(--accent); color: #fff; font-weight: 600; }
.sme-btn.primary:hover:not(:disabled) { background: color-mix(in srgb, var(--accent) 88%, #000); }
.sme-btn.warn { padding: 0 6px; background: transparent; color: var(--mk-danger); }
.sme-btn:disabled { opacity: .4; cursor: default; }
.sme-sync { margin-top: 12px; padding: 9px 10px; border-radius: 9px; background: color-mix(in srgb, var(--text-primary) 5%, transparent); }
.sme-sync-head { display: flex; justify-content: space-between; margin-bottom: 6px; font-size: 11px; font-weight: 600; color: var(--text-secondary); }
.sme-sync ul { display: grid; gap: 4px; margin: 0; padding: 0; list-style: none; }
.sme-sync li { display: flex; align-items: center; gap: 7px; font-size: 11.5px; }
.sme-sync small { margin-left: auto; color: var(--text-secondary); font-size: 11px; text-align: right; }
.sme-ic { display: grid; place-items: center; flex: none; width: 15px; height: 15px; border-radius: 50%; color: #fff; font-size: 9px; font-weight: 800; }
.sme-ic.ok { background: #2fa35b; }
.sme-ic.later { background: #d98a1f; }
.sme-ic.none { background: #8e8e93; }
.sme-ic.fail { background: #d9342b; }
</style>
