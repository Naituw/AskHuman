<script setup lang="ts">
// The editor of one session's mark and title (docs/specs/session-marks.md §6): symbol, colour and label of the mark, and
// the title the person gives the session. A title is carried to AskHuman's lists, the terminal and the Agent, and the window
// shows how far each of them got. It is drawn in the body so that no clipped ancestor can cut it, and it stays until it is
// closed: edits are not thrown away by a press elsewhere.
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import BrandBadge from "../views/setup/BrandBadge.vue";
import { resolveAgentBadgeId } from "../views/setup/brandBadges";
import MarkGlyph from "./MarkGlyph.vue";
import { sessionEditTitle, sessionTitlePinned, type SessionTitleLayer, type SessionTitleReport } from "../lib/ipc";
import { commonSessionMarks, freeMarkColor, markOf, sessionMarks, setSessionMark } from "../lib/sessionMarkStore";
import {
  MARK_COLORS,
  MARK_COLOR_HEX,
  MARK_ICON_NAMES,
  MAX_LABEL_CHARS,
  draftGlyph,
  isIconGlyph,
  markKey,
  normalizeGlyph,
  normalizeLabel,
  type MarkColor,
  type SessionMark,
} from "../lib/sessionMarks";
import type { AgentKind } from "../lib/types";
import "./sessionMarks.css";

const props = defineProps<{
  agentKind: AgentKind;
  sessionId: string;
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

const stored = markOf(props.agentKind, props.sessionId);
const glyph = ref(stored?.glyph ?? "");
const color = ref<MarkColor>(stored?.color ?? freeMarkColor());
// A colour the person has not picked is only a suggestion: with nothing else typed there is no mark to save.
const colorTouched = ref(stored !== null);
const label = ref(stored?.label ?? "");
const titleDraft = ref(props.title);

const pinned = ref(false);
const error = ref("");
const phase = ref<"edit" | "saving" | "done">("edit");
const report = ref<SessionTitleReport | null>(null);

const root = ref<HTMLElement | null>(null);
const titleInput = ref<HTMLInputElement | null>(null);
const glyphInput = ref<HTMLInputElement | null>(null);
const at = ref({ left: props.x, top: props.y });

const agentLabel = computed(() => {
  const key = `agents.kind.${props.agentKind}`;
  const text = t(key);
  return text === key ? props.agentKind : text;
});

const trimmedTitle = computed(() => titleDraft.value.trim());
// A blank title is no change: the session keeps the one it has.
const titleChanged = computed(() => trimmedTitle.value !== "" && trimmedTitle.value !== props.title.trim());
const hasMark = computed(() => glyph.value !== "" || label.value.trim() !== "" || colorTouched.value);
const draftMark = computed<SessionMark | null>(() =>
  hasMark.value
    ? { glyph: draftGlyph(glyph.value, label.value), color: color.value, label: normalizeLabel(label.value) ?? label.value.trim() }
    : null,
);
const shownGlyph = computed(() => (isIconGlyph(glyph.value) ? "" : glyph.value));

// The colours other sessions wear: a dot on the swatch tells which are taken.
const usedColors = computed(() => {
  const own = markKey(props.agentKind, props.sessionId);
  const used = new Set<MarkColor>();
  for (const [key, mark] of Object.entries(sessionMarks.value)) if (key !== own) used.add(mark.color);
  return used;
});
const common = computed(() => commonSessionMarks(stored, 6));

const pinHint = computed(() =>
  titleChanged.value ? t("sessionMarks.editor.willPin") : pinned.value ? t("sessionMarks.editor.pinned") : t("sessionMarks.editor.follow"),
);
const titleIsManual = computed(() => pinned.value || titleChanged.value);
const finished = computed(() => phase.value === "done");
const saveText = computed(() =>
  t(finished.value ? "sessionMarks.editor.done" : titleChanged.value ? "sessionMarks.editor.saveAndSync" : "sessionMarks.editor.save"),
);

const sameMark = (a: SessionMark | null, b: SessionMark | null) =>
  a === b || (a !== null && b !== null && a.glyph === b.glyph && a.color === b.color && a.label === b.label);

// ---- the symbol field ----
let composing = false;
function readGlyph(input: HTMLInputElement) {
  const raw = input.value;
  if (raw === "") {
    glyph.value = "";
    error.value = "";
    return;
  }
  // A second character typed into the field replaces the first.
  const typed = Array.from(raw).pop() ?? "";
  const accepted = normalizeGlyph(typed);
  if (accepted === null) {
    error.value = t("sessionMarks.editor.glyphInvalid");
    input.value = shownGlyph.value;
    return;
  }
  glyph.value = accepted;
  error.value = "";
  input.value = accepted;
}
function onGlyphInput(event: Event) {
  if (composing) return;
  readGlyph(event.target as HTMLInputElement);
}
function onGlyphCompositionStart() {
  composing = true;
}
function onGlyphCompositionEnd(event: CompositionEvent) {
  composing = false;
  readGlyph(event.target as HTMLInputElement);
}
function pickIcon(name: string) {
  const next = `i:${name}`;
  glyph.value = glyph.value === next ? "" : next;
  error.value = "";
  if (glyphInput.value) glyphInput.value.value = "";
}
function pickColor(next: MarkColor) {
  color.value = next;
  colorTouched.value = true;
}
function applyCommon(mark: SessionMark) {
  glyph.value = mark.glyph;
  color.value = mark.color;
  label.value = mark.label;
  colorTouched.value = true;
  error.value = "";
  if (glyphInput.value) glyphInput.value.value = shownGlyph.value;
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
  if (normalizeLabel(label.value) === null) {
    error.value = t("sessionMarks.editor.labelInvalid", { n: MAX_LABEL_CHARS });
    return;
  }
  phase.value = "saving";
  const next = draftMark.value;
  try {
    if (!sameMark(next, stored)) await setSessionMark(props.agentKind, props.sessionId, next);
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
    report.value = await sessionEditTitle(props.agentKind, props.sessionId, trimmedTitle.value);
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
    await setSessionMark(props.agentKind, props.sessionId, null);
    if (!titleChanged.value) {
      emit("close");
      return;
    }
    glyph.value = "";
    label.value = "";
    colorTouched.value = false;
    if (glyphInput.value) glyphInput.value.value = "";
  } catch (cause) {
    error.value = t("sessionMarks.editor.saveFailed", { reason: reasonOf(cause) });
  }
}

function onEnter(event: KeyboardEvent) {
  // The Enter that confirms an IME candidate must not also save (Safari reports it after the composition ended, as key code 229).
  if (event.isComposing || composing || event.keyCode === 229) return;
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
      :style="{ left: `${at.left}px`, top: `${at.top}px`, '--mk': MARK_COLOR_HEX[color] }"
      data-testid="session-mark-editor"
      @contextmenu.prevent
    >
      <div class="sme-head">
        <BrandBadge :id="resolveAgentBadgeId(agentKind)" size="md" :mark="draftMark" />
        <div class="sme-who">
          <b>{{ t("sessionMarks.editor.heading") }}</b>
          <span>{{ agentLabel }}<template v-if="title"> · {{ title }}</template></span>
        </div>
        <button type="button" class="sme-x" :aria-label="t('sessionMarks.editor.close')" @click="emit('close')">
          <svg viewBox="0 0 20 20" aria-hidden="true"><path d="m5 5 10 10M15 5 5 15" /></svg>
        </button>
      </div>

      <div class="sme-field">
        <label for="sme-title">{{ t("sessionMarks.editor.title") }} <em>{{ t(titleIsManual ? "sessionMarks.editor.titleManual" : "sessionMarks.editor.titleAuto") }}</em></label>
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
        <div class="sme-pin">
          <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M12.5 3 17 7.5l-2.6.9-3.2 3.2.2 3.6-1.4 1.4-3.1-3.1-4 4M7.7 7.2l-1 .3 6.1 6.1" /></svg>
          {{ pinHint }}
          <button v-if="titleChanged && phase === 'edit'" type="button" class="sme-link" @click="revertTitle">{{ t("sessionMarks.editor.revert") }}</button>
        </div>
      </div>

      <div class="sme-field">
        <div class="sme-lab">{{ t("sessionMarks.editor.mark") }} <em>{{ t("sessionMarks.editor.markHint") }}</em></div>
        <div class="sme-markrow">
          <div class="sme-gly">
            <input
              ref="glyphInput"
              type="text"
              :value="shownGlyph"
              :placeholder="isIconGlyph(glyph) ? '' : t('sessionMarks.editor.glyphPlaceholder')"
              :aria-label="t('sessionMarks.editor.glyph')"
              autocomplete="off"
              :disabled="phase !== 'edit'"
              @input="onGlyphInput"
              @compositionstart="onGlyphCompositionStart"
              @compositionend="onGlyphCompositionEnd"
              @keydown.enter="onEnter"
            />
            <span v-if="isIconGlyph(glyph)" class="sme-gly-icon" aria-hidden="true"><MarkGlyph :glyph="glyph" /></span>
          </div>
          <div class="sme-lbl">
            <input
              v-model="label"
              type="text"
              :placeholder="t('sessionMarks.editor.labelPlaceholder')"
              :aria-label="t('sessionMarks.editor.label', { n: MAX_LABEL_CHARS })"
              autocomplete="off"
              :disabled="phase !== 'edit'"
              @keydown.enter="onEnter"
            />
          </div>
        </div>
        <div class="sme-colors" role="group" :aria-label="t('sessionMarks.editor.colors')">
          <button
            v-for="name in MARK_COLORS"
            :key="name"
            type="button"
            class="sme-color"
            :class="{ used: usedColors.has(name) }"
            :style="{ '--mk': MARK_COLOR_HEX[name] }"
            :aria-pressed="color === name"
            :title="t(`sessionMarks.color.${name}`)"
            :aria-label="t(`sessionMarks.color.${name}`)"
            :disabled="phase !== 'edit'"
            @click="pickColor(name)"
          />
        </div>
        <div class="sme-icons" role="group" :aria-label="t('sessionMarks.editor.icons')">
          <button
            v-for="name in MARK_ICON_NAMES"
            :key="name"
            type="button"
            :aria-pressed="glyph === `i:${name}`"
            :title="t(`sessionMarks.icon.${name}`)"
            :aria-label="t(`sessionMarks.icon.${name}`)"
            :disabled="phase !== 'edit'"
            @click="pickIcon(name)"
          >
            <MarkGlyph :glyph="`i:${name}`" />
          </button>
        </div>
      </div>

      <div v-if="common.length && phase === 'edit'" class="sme-field">
        <div class="sme-lab">{{ t("sessionMarks.editor.common") }} <em>{{ t("sessionMarks.editor.commonHint") }}</em></div>
        <div class="sme-common">
          <button v-for="(mark, index) in common" :key="index" type="button" :style="{ '--mk': MARK_COLOR_HEX[mark.color] }" @click="applyCommon(mark)">
            <span class="sme-mini"><MarkGlyph :glyph="mark.glyph" /></span>{{ mark.label || t(`sessionMarks.color.${mark.color}`) }}
          </button>
        </div>
      </div>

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
.sme-markrow { display: flex; gap: 8px; align-items: flex-end; }
.sme-gly { position: relative; flex: none; width: 34px; }
.sme .sme-gly input {
  width: 34px; height: 34px; padding: 0; text-align: center; font: 700 17px/1 var(--font-sans); text-transform: uppercase; color: #fff; border: 0; border-radius: 10px;
  background: linear-gradient(180deg, color-mix(in srgb, var(--mk) 86%, #fff), var(--mk)); box-shadow: inset 0 0 0 .5px rgba(255, 255, 255, .24); caret-color: #fff;
}
.sme .sme-gly input:focus { box-shadow: 0 0 0 3px color-mix(in srgb, var(--mk) 38%, transparent), inset 0 0 0 .5px rgba(255, 255, 255, .24); }
.sme .sme-gly input::placeholder { color: rgba(255, 255, 255, .6); }
.sme-gly-icon { position: absolute; inset: 0; display: grid; place-items: center; pointer-events: none; color: #fff; --gs: 19px; }
.sme-lbl { flex: 1; min-width: 0; }
.sme .sme-lbl input { height: 34px; }
.sme-colors { display: flex; justify-content: space-between; margin-top: 10px; }
.sme-color { width: 20px; height: 20px; padding: 0; border: 0; border-radius: 50%; background: var(--mk); cursor: pointer; box-shadow: inset 0 0 0 .5px rgba(255, 255, 255, .28); }
.sme-color[aria-pressed="true"] { box-shadow: 0 0 0 2px var(--surface-overlay), 0 0 0 3.5px var(--mk); }
.sme-color.used::after { content: ""; display: block; width: 4px; height: 4px; margin: 0 auto; border-radius: 50%; background: rgba(255, 255, 255, .85); }
.sme-color:disabled, .sme-icons button:disabled { cursor: default; opacity: .6; }
.sme-icons { display: grid; grid-template-columns: repeat(12, 1fr); gap: 3px; margin-top: 10px; }
.sme-icons button {
  --gs: 14px; display: grid; place-items: center; width: 100%; aspect-ratio: 1; padding: 0; border: 0; border-radius: 6px;
  background: color-mix(in srgb, var(--text-primary) 7%, transparent); color: color-mix(in srgb, var(--text-primary) 82%, transparent); cursor: pointer;
}
.sme-icons button:hover:not(:disabled) { background: color-mix(in srgb, var(--text-primary) 14%, transparent); color: var(--text-primary); }
.sme-icons button[aria-pressed="true"] { background: var(--mk); color: #fff; }
.sme-common { display: flex; flex-wrap: wrap; gap: 5px; }
.sme-common button {
  display: inline-flex; align-items: center; gap: 5px; height: 24px; padding: 0 8px 0 4px; border: 0; border-radius: 7px;
  background: color-mix(in srgb, var(--text-primary) 7%, transparent); color: var(--text-primary); font-size: 11.5px; cursor: pointer;
}
.sme-common button:hover { background: color-mix(in srgb, var(--text-primary) 13%, transparent); }
.sme-mini {
  --gs: 10px; display: grid; place-items: center; flex: none; width: 16px; height: 16px; border-radius: 5px; background: var(--mk); color: #fff;
  font: 700 10px/1 var(--font-sans); text-transform: uppercase;
}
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
