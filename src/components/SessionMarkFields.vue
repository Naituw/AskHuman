<script setup lang="ts">
// The fields of a mark (docs/specs/session-marks.md §6): the symbol, the label, the colour, the built-in icons and the
// marks in use. The editor of a session and the new-task form both draw them; each owns what the draft is saved as.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import MarkGlyph from "./MarkGlyph.vue";
import {
  MARK_COLORS,
  MARK_COLOR_HEX,
  MARK_ICON_NAMES,
  MAX_LABEL_CHARS,
  isIconGlyph,
  normalizeGlyph,
  type MarkColor,
  type MarkDraft,
  type SessionMark,
} from "../lib/sessionMarks";
import "./sessionMarks.css";

const props = defineProps<{
  modelValue: MarkDraft;
  disabled?: boolean;
  /** The colours other sessions wear: a dot on the swatch tells which are taken. */
  usedColors?: ReadonlySet<MarkColor>;
  /** The marks in use, offered for one click; none, no list. */
  common?: readonly SessionMark[];
  /** Leave out the caption of the first group, for a host that already says what the fields are. */
  bare?: boolean;
}>();
const emit = defineEmits<{
  "update:modelValue": [draft: MarkDraft];
  /** What is wrong with what was typed, or an empty string once it is right. */
  problem: [message: string];
  /** Enter in a field: the host decides what that means. */
  submit: [];
}>();
const { t } = useI18n();

const set = (patch: Partial<MarkDraft>) => emit("update:modelValue", { ...props.modelValue, ...patch });
const shownGlyph = computed(() => (isIconGlyph(props.modelValue.glyph) ? "" : props.modelValue.glyph));

// ---- the symbol field ----
let composing = false;
function readGlyph(input: HTMLInputElement) {
  const raw = input.value;
  if (raw === "") {
    set({ glyph: "" });
    emit("problem", "");
    return;
  }
  // A second character typed into the field replaces the first.
  const typed = Array.from(raw).pop() ?? "";
  const accepted = normalizeGlyph(typed);
  if (accepted === null) {
    emit("problem", t("sessionMarks.editor.glyphInvalid"));
    input.value = shownGlyph.value;
    return;
  }
  set({ glyph: accepted });
  emit("problem", "");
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
function onLabelInput(event: Event) {
  set({ label: (event.target as HTMLInputElement).value });
}
// The Enter that confirms an IME candidate must not also submit (Safari reports it after the composition ended, as key code 229).
function onEnter(event: KeyboardEvent) {
  if (event.isComposing || composing || event.keyCode === 229) return;
  event.preventDefault();
  emit("submit");
}

function pickIcon(name: string) {
  const next = `i:${name}`;
  set({ glyph: props.modelValue.glyph === next ? "" : next });
  emit("problem", "");
}
function pickColor(color: MarkColor) {
  set({ color, colorTouched: true });
}
function applyCommon(mark: SessionMark) {
  set({ glyph: mark.glyph, color: mark.color, label: mark.label, colorTouched: true });
  emit("problem", "");
}
</script>

<template>
  <div class="smf" :style="{ '--mk': MARK_COLOR_HEX[modelValue.color] }">
    <div class="smf-field">
      <div v-if="!bare" class="smf-lab">{{ t("sessionMarks.editor.mark") }} <em>{{ t("sessionMarks.editor.markHint") }}</em></div>
      <div class="smf-markrow">
        <div class="smf-gly">
          <input
            type="text"
            :value="shownGlyph"
            :placeholder="isIconGlyph(modelValue.glyph) ? '' : t('sessionMarks.editor.glyphPlaceholder')"
            :aria-label="t('sessionMarks.editor.glyph')"
            autocomplete="off"
            :disabled="disabled"
            @input="onGlyphInput"
            @compositionstart="onGlyphCompositionStart"
            @compositionend="onGlyphCompositionEnd"
            @keydown.enter="onEnter"
          />
          <span v-if="isIconGlyph(modelValue.glyph)" class="smf-gly-icon" aria-hidden="true"><MarkGlyph :glyph="modelValue.glyph" /></span>
        </div>
        <div class="smf-lbl">
          <input
            type="text"
            :value="modelValue.label"
            :placeholder="t('sessionMarks.editor.labelPlaceholder')"
            :aria-label="t('sessionMarks.editor.label', { n: MAX_LABEL_CHARS })"
            autocomplete="off"
            :disabled="disabled"
            @input="onLabelInput"
            @keydown.enter="onEnter"
          />
        </div>
      </div>
      <div class="smf-colors" role="group" :aria-label="t('sessionMarks.editor.colors')">
        <button
          v-for="name in MARK_COLORS"
          :key="name"
          type="button"
          class="smf-color"
          :class="{ used: usedColors?.has(name) }"
          :style="{ '--mk': MARK_COLOR_HEX[name] }"
          :aria-pressed="modelValue.color === name"
          :title="t(`sessionMarks.color.${name}`)"
          :aria-label="t(`sessionMarks.color.${name}`)"
          :disabled="disabled"
          @click="pickColor(name)"
        />
      </div>
      <div class="smf-icons" role="group" :aria-label="t('sessionMarks.editor.icons')">
        <button
          v-for="name in MARK_ICON_NAMES"
          :key="name"
          type="button"
          :aria-pressed="modelValue.glyph === `i:${name}`"
          :title="t(`sessionMarks.icon.${name}`)"
          :aria-label="t(`sessionMarks.icon.${name}`)"
          :disabled="disabled"
          @click="pickIcon(name)"
        >
          <MarkGlyph :glyph="`i:${name}`" />
        </button>
      </div>
    </div>

    <div v-if="common?.length && !disabled" class="smf-field">
      <div class="smf-lab">{{ t("sessionMarks.editor.common") }} <em>{{ t("sessionMarks.editor.commonHint") }}</em></div>
      <div class="smf-common">
        <button v-for="(mark, index) in common" :key="index" type="button" :style="{ '--mk': MARK_COLOR_HEX[mark.color] }" @click="applyCommon(mark)">
          <span class="smf-mini"><MarkGlyph :glyph="mark.glyph" /></span>{{ mark.label || t(`sessionMarks.color.${mark.color}`) }}
        </button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.smf-field { margin-top: 12px; }
.smf-lab { display: flex; align-items: center; justify-content: space-between; margin-bottom: 5px; font-size: 11px; font-weight: 600; color: var(--text-secondary); }
.smf-lab em { font-style: normal; font-weight: 400; color: var(--text-tertiary); }
.smf input[type="text"] {
  box-sizing: border-box; width: 100%; height: 30px; padding: 0 9px; border: var(--hairline) solid var(--control-border); border-radius: 7px;
  background: var(--control-bg); color: inherit; font: 13px var(--font-sans); outline: none; user-select: text; -webkit-user-select: text;
}
.smf input[type="text"]:focus { border-color: var(--accent); box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent) 30%, transparent); }
.smf input[type="text"]:disabled { opacity: .6; }
.smf-markrow { display: flex; gap: 8px; align-items: flex-end; }
.smf-gly { position: relative; flex: none; width: 34px; }
.smf .smf-gly input {
  width: 34px; height: 34px; padding: 0; text-align: center; font: 700 17px/1 var(--font-sans); text-transform: uppercase; color: #fff; border: 0; border-radius: 10px;
  background: linear-gradient(180deg, color-mix(in srgb, var(--mk) 86%, #fff), var(--mk)); box-shadow: inset 0 0 0 .5px rgba(255, 255, 255, .24); caret-color: #fff;
}
.smf .smf-gly input:focus { box-shadow: 0 0 0 3px color-mix(in srgb, var(--mk) 38%, transparent), inset 0 0 0 .5px rgba(255, 255, 255, .24); }
.smf .smf-gly input::placeholder { color: rgba(255, 255, 255, .6); }
.smf-gly-icon { position: absolute; inset: 0; display: grid; place-items: center; pointer-events: none; color: #fff; --gs: 19px; }
.smf-lbl { flex: 1; min-width: 0; }
.smf .smf-lbl input { height: 34px; }
.smf-colors { display: flex; justify-content: space-between; margin-top: 10px; }
.smf-color { width: 20px; height: 20px; padding: 0; border: 0; border-radius: 50%; background: var(--mk); cursor: pointer; box-shadow: inset 0 0 0 .5px rgba(255, 255, 255, .28); }
/* The ring of the picked colour is cut out of whatever the fields sit on: fall back to --surface-overlay unless the host overrides --smf-ring. */
.smf-color[aria-pressed="true"] { box-shadow: 0 0 0 2px var(--smf-ring, var(--surface-overlay)), 0 0 0 3.5px var(--mk); }
.smf-color.used::after { content: ""; display: block; width: 4px; height: 4px; margin: 0 auto; border-radius: 50%; background: rgba(255, 255, 255, .85); }
.smf-color:disabled, .smf-icons button:disabled { cursor: default; opacity: .6; }
.smf-icons { display: grid; grid-template-columns: repeat(12, 1fr); gap: 3px; margin-top: 10px; }
.smf-icons button {
  --gs: 14px; display: grid; place-items: center; width: 100%; aspect-ratio: 1; padding: 0; border: 0; border-radius: 6px;
  background: color-mix(in srgb, var(--text-primary) 7%, transparent); color: color-mix(in srgb, var(--text-primary) 82%, transparent); cursor: pointer;
}
.smf-icons button:hover:not(:disabled) { background: color-mix(in srgb, var(--text-primary) 14%, transparent); color: var(--text-primary); }
.smf-icons button[aria-pressed="true"] { background: var(--mk); color: #fff; }
.smf-common { display: flex; flex-wrap: wrap; gap: 5px; }
.smf-common button {
  display: inline-flex; align-items: center; gap: 5px; height: 24px; padding: 0 8px 0 4px; border: 0; border-radius: 7px;
  background: color-mix(in srgb, var(--text-primary) 7%, transparent); color: var(--text-primary); font-size: 11.5px; cursor: pointer;
}
.smf-common button:hover { background: color-mix(in srgb, var(--text-primary) 13%, transparent); }
.smf-mini {
  --gs: 10px; display: grid; place-items: center; flex: none; width: 16px; height: 16px; border-radius: 5px; background: var(--mk); color: #fff;
  font: 700 10px/1 var(--font-sans); text-transform: uppercase;
}
</style>
