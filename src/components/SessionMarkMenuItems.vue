<script setup lang="ts">
// What a session's right-click menu offers for its mark (docs/specs/session-marks.md §6): a colour in one click, the
// marks already in use, the editor, and taking the mark off. It fills the slot of a menu (InboxRowMenu), which owns the
// placement, the keys and the dismissal.
// A session of another Mac (`hostId`) is changed by that Mac, which owns it: the menu then waits for its answer, so that a
// refusal (the Mac is offline, or its AskHuman is too old) is seen instead of lost. `blocked` says why nothing can be
// changed right now; the menu then shows the reason in place of the choices.
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import MarkGlyph from "./MarkGlyph.vue";
import { commonSessionMarks, isOtherMac, markOf, setSessionMark } from "../lib/sessionMarkStore";
import { DEFAULT_GLYPH, MARK_COLORS, MARK_COLOR_HEX, type MarkColor, type SessionMark } from "../lib/sessionMarks";
import type { AgentKind } from "../lib/types";
import "./sessionMarks.css";

const props = defineProps<{ agentKind: AgentKind; sessionId: string; hostId?: string | null; blocked?: string }>();
const emit = defineEmits<{ edit: []; done: [] }>();
const { t } = useI18n();

const current = computed(() => markOf(props.agentKind, props.sessionId, props.hostId));
const common = computed(() => commonSessionMarks(current.value, 4));

const busy = ref(false);
const failure = ref("");

async function apply(mark: SessionMark | null) {
  if (busy.value) return;
  if (!isOtherMac(props.hostId)) {
    emit("done");
    // The menu is gone by now; the lists show what the store holds, which a failed write leaves as it was.
    void setSessionMark(props.agentKind, props.sessionId, mark).catch(() => undefined);
    return;
  }
  busy.value = true;
  failure.value = "";
  try {
    await setSessionMark(props.agentKind, props.sessionId, mark, props.hostId);
    emit("done");
  } catch (cause) {
    failure.value = t("sessionMarks.editor.saveFailed", { reason: cause instanceof Error ? cause.message : String(cause) });
  } finally {
    busy.value = false;
  }
}
// A colour alone makes a mark of the plain dot; on a marked session it only changes the colour.
function pickColor(color: MarkColor) {
  void apply(current.value ? { ...current.value, color } : { glyph: DEFAULT_GLYPH, color, label: "" });
}
</script>

<template>
  <div v-if="blocked" class="smm-blocked" role="note" data-testid="mark-blocked">{{ blocked }}</div>
  <template v-else>
    <div class="smm-head" role="presentation">{{ t(current ? "sessionMarks.menu.recolor" : "sessionMarks.menu.color") }}</div>
    <div class="smm-swatches" role="group" :aria-label="t('sessionMarks.menu.color')">
      <button
        v-for="color in MARK_COLORS"
        :key="color"
        type="button"
        role="menuitemradio"
        class="smm-swatch"
        data-mark-item
        :disabled="busy"
        :aria-checked="current?.color === color"
        :style="{ '--mk': MARK_COLOR_HEX[color] }"
        :title="t(`sessionMarks.color.${color}`)"
        :aria-label="t(`sessionMarks.color.${color}`)"
        @click="pickColor(color)"
      />
    </div>
    <template v-if="common.length">
      <div class="smm-sep" role="separator" />
      <div class="smm-head" role="presentation">{{ t("sessionMarks.menu.common") }}</div>
      <button v-for="(mark, index) in common" :key="index" class="irm-item" type="button" role="menuitem" data-mark-item :disabled="busy" :style="{ '--mk': MARK_COLOR_HEX[mark.color] }" @click="apply(mark)">
        <span class="smm-mini"><MarkGlyph :glyph="mark.glyph" /></span>
        {{ mark.label || t(`sessionMarks.color.${mark.color}`) }}
        <span class="smm-sub">{{ t(`sessionMarks.color.${mark.color}`) }}</span>
      </button>
    </template>
    <div class="smm-sep" role="separator" />
    <button class="irm-item" type="button" role="menuitem" data-mark-item :disabled="busy" @click="emit('edit')">
      <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M13.5 3.5 16.5 6.5 7 16H4v-3l9.5-9.5ZM11.5 5.5l3 3" /></svg>
      {{ t("sessionMarks.menu.edit") }}
    </button>
    <button v-if="current" class="irm-item danger" type="button" role="menuitem" data-mark-item :disabled="busy" @click="apply(null)">
      <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M3.5 13 11 5.5a2 2 0 0 1 2.8 0l1.7 1.7a2 2 0 0 1 0 2.8L9 16.5H6L3.5 14a1 1 0 0 1 0-1ZM8 8l4.5 4.5M9 16.5h7" /></svg>
      {{ t("sessionMarks.menu.clear") }}
    </button>
    <div v-if="failure" class="smm-failure" role="alert" data-testid="mark-failure">{{ failure }}</div>
  </template>
</template>

<style scoped>
.smm-head { padding: 3px 10px 2px; font-size: 10.5px; color: var(--text-secondary); }
.smm-swatches { display: flex; justify-content: space-between; gap: 3px; padding: 7px 9px 8px; }
.smm-swatch { flex: none; width: 16px; height: 16px; padding: 0; border: 0; border-radius: 50%; background: var(--mk); cursor: default; outline: none; box-shadow: inset 0 0 0 .5px rgba(255, 255, 255, .28); }
.smm-swatch[aria-checked="true"], .smm-swatch:focus-visible { box-shadow: 0 0 0 1.5px var(--surface-overlay), 0 0 0 3px var(--mk); }
.smm-swatch:disabled, .irm-item:disabled { opacity: .5; }
.smm-sep { height: var(--hairline); margin: 5px 8px; background: var(--border); }
.smm-mini {
  --gs: 11px; display: grid; place-items: center; flex: none; width: 17px; height: 17px; margin-left: -3px; border-radius: 5px; background: var(--mk); color: #fff;
  font: 700 11px/1 var(--font-sans); text-transform: uppercase;
}
.smm-sub { margin-left: auto; padding-left: 10px; font-size: 11px; color: var(--text-secondary); }
.smm-blocked { max-width: 260px; padding: 6px 10px; font-size: 11.5px; line-height: 1.45; color: var(--text-secondary); }
.smm-failure { max-width: 260px; margin: 4px 5px 2px; padding: 5px 8px; border-radius: 6px; font-size: 11.5px; line-height: 1.4; color: var(--mk-danger); background: color-mix(in srgb, #ff453a 12%, transparent); }
</style>
