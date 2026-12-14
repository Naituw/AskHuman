<script setup lang="ts">
// The mark a new task's session will wear (docs/specs/session-marks.md §7): the same symbol, colour and label as the
// editor of a session, kept as a draft until the task starts. Closed it is one line; opened it is the editor's fields.
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import MarkGlyph from "../../components/MarkGlyph.vue";
import SessionMarkFields from "../../components/SessionMarkFields.vue";
import { commonSessionMarks, freeMarkColor, sessionMarks } from "../../lib/sessionMarkStore";
import { useSessionMarks } from "../../lib/useSessionMarks";
import { MARK_COLOR_HEX, draftOf, markOfDraft, type MarkColor, type MarkDraft } from "../../lib/sessionMarks";

const props = defineProps<{
  modelValue: MarkDraft;
  /** Why the draft cannot be saved as a mark, from the host. */
  error?: string;
  disabled?: boolean;
}>();
const emit = defineEmits<{ "update:modelValue": [draft: MarkDraft] }>();
const { t } = useI18n();
useSessionMarks();

const open = ref(false);
const problem = ref("");

// A colour nobody picked follows the store: the first one no session wears yet.
const effective = computed<MarkDraft>(() => (props.modelValue.colorTouched ? props.modelValue : { ...props.modelValue, color: freeMarkColor() }));
const mark = computed(() => markOfDraft(effective.value));
const usedColors = computed(() => new Set<MarkColor>(Object.values(sessionMarks.value).map((entry) => entry.color)) as ReadonlySet<MarkColor>);
const common = computed(() => commonSessionMarks(null, 6));

function update(draft: MarkDraft) {
  emit("update:modelValue", draft);
}
function clear() {
  problem.value = "";
  update(draftOf(null, freeMarkColor()));
}
function onProblem(message: string) {
  problem.value = message;
}
</script>

<template>
  <section class="nt-section nt-mark" data-testid="nt-mark" :inert="disabled">
    <div class="nt-mark-head">
      <span class="nt-label">{{ t("sessionMarks.newTask.label") }}</span>
      <button v-if="mark" type="button" class="nt-mark-clear" @click="clear">{{ t("sessionMarks.newTask.clear") }}</button>
    </div>
    <button type="button" class="nt-mark-toggle" :aria-expanded="open" @click="open = !open">
      <span v-if="mark" class="nt-mark-chip" :style="{ '--mk': MARK_COLOR_HEX[mark.color] }" aria-hidden="true"><MarkGlyph :glyph="mark.glyph" /></span>
      <span class="nt-mark-text" :class="{ empty: !mark }">{{ mark ? mark.label || t(`sessionMarks.color.${mark.color}`) : t("sessionMarks.newTask.add") }}</span>
      <svg class="nt-mark-chevron" :class="{ open }" viewBox="0 0 16 16" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
    </button>
    <div v-if="open" class="nt-mark-fields">
      <SessionMarkFields bare :model-value="effective" :used-colors="usedColors" :common="common" @update:model-value="update" @problem="onProblem" />
    </div>
    <p v-if="problem || error" class="nt-error" role="alert">{{ problem || error }}</p>
    <p class="nt-note">{{ t("sessionMarks.newTask.hint") }}</p>
  </section>
</template>

<style scoped>
/* The section itself takes the form's .nt-section; these are the form's label, note and error looks for what is inside it. */
.nt-mark { --smf-ring: var(--bg, var(--surface-overlay)); }
.nt-label { font-size: 12px; font-weight: 600; color: var(--text-secondary); }
.nt-note { margin: 0; font-size: 11px; color: var(--text-secondary); }
.nt-error { margin: 0; font-size: 11.5px; color: #ff453a; white-space: pre-wrap; word-break: break-word; }
.nt-mark-head { display: flex; align-items: center; justify-content: space-between; }
.nt-mark-clear { padding: 0; border: 0; background: none; color: var(--accent); font: inherit; font-size: 12px; cursor: pointer; }
.nt-mark-toggle {
  display: flex; align-items: center; gap: 8px; width: 100%; min-height: 30px; padding: 4px 9px; border: var(--hairline) solid var(--border); border-radius: 7px;
  background: var(--control-bg); color: var(--text-primary); font: inherit; font-size: 12px; text-align: left; cursor: pointer; box-shadow: var(--clickable-shadow);
}
.nt-mark-text { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.nt-mark-text.empty { color: var(--text-secondary); }
.nt-mark-chip {
  --gs: 12px; display: grid; place-items: center; flex: none; width: 20px; height: 20px; border-radius: 6px; background: var(--mk); color: #fff;
  font: 700 12px/1 var(--font-sans); text-transform: uppercase;
}
.nt-mark-chevron { flex: none; width: 14px; height: 14px; fill: none; stroke: var(--text-secondary); stroke-width: 1.6; stroke-linecap: round; stroke-linejoin: round; transition: transform .15s; }
.nt-mark-chevron.open { transform: rotate(180deg); }
.nt-mark-fields { padding: 2px 2px 4px; }
.nt-mark-fields :deep(.smf-field:first-child) { margin-top: 2px; }
</style>
