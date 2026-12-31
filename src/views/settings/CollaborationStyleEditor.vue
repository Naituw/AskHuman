<script setup lang="ts">
// How an Agent collaborates with the person (ask first, or decide alone, or by their own text): the
// default every Agent without its own setting follows, or one Agent's own. Rows of a group; the page
// puts them in one (the Agents page for the default, an Agent's page for its own).
import { computed, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import type { AgentId, CollaborationStyle, CollaborationStyleApplyResult, GeneralConfig } from "../../lib/types";
import SRow from "./shell/SRow.vue";
import SSeg from "./shell/SSeg.vue";
import { useTargetHighlight } from "./shell/useTargetHighlight";

const props = defineProps<{
  general: GeneralConfig;
  agent?: AgentId;
  defaults: { aligned: string; autonomous: string };
  busy?: boolean;
  error?: string | null;
  message?: string;
  results?: CollaborationStyleApplyResult[];
}>();
const emit = defineEmits<{
  save: [style: CollaborationStyle | null, customText: string | null];
  retry: [agent: AgentId];
}>();
const { t } = useI18n();
const style = ref<CollaborationStyle | "inherit">("inherit");
const customText = ref<string | null>(null);
const saved = computed(() => props.agent
  ? props.general.agentCollaborationStyles?.[props.agent] ?? { style: null, customText: null }
  : { style: props.general.collaborationStyle, customText: props.general.collaborationStyleCustomText });

watch(() => JSON.stringify(saved.value), () => {
  style.value = saved.value.style ?? "inherit";
  customText.value = saved.value.customText ?? null;
}, { immediate: true });

const customTextChanged = computed(() => customText.value !== (saved.value.customText ?? null));
const dirty = computed(() => style.value !== (saved.value.style ?? "inherit") || customTextChanged.value);
const effectiveStyle = computed(() => style.value === "inherit" ? props.general.collaborationStyle : style.value);
const styles: CollaborationStyle[] = ["aligned", "autonomous", "custom"];
const label = (value: CollaborationStyle) => t(`settings.integration.collab${value[0].toUpperCase()}${value.slice(1)}`);
const styleOptions = computed<{ value: CollaborationStyle | "inherit"; label: string }[]>(() =>
  styles.map((value) => ({ value, label: label(value) })),
);
// One line says what the chosen style means; the full explanation is behind the "i".
const shownStyle = computed(() => (style.value === "inherit" ? effectiveStyle.value : style.value));
const summary = computed(() =>
  style.value === "inherit"
    ? t("settings.integration.collabEffective", { style: label(effectiveStyle.value) })
    : t(`settings.integration.brief.collab${style.value[0].toUpperCase()}${style.value.slice(1)}`),
);
const explanation = computed(() =>
  t(`settings.integration.collab${shownStyle.value[0].toUpperCase()}${shownStyle.value.slice(1)}Desc`),
);
const sectionId = computed(() => (props.agent ? `collaboration-${props.agent}` : "collaboration-default"));
const highlighted = useTargetHighlight(() => sectionId.value);
const failures = computed(() => (props.results ?? []).filter((result) => result.error));
const emptyCustom = computed(() => style.value === "custom" && !customText.value?.trim());

function save() {
  const text = customTextChanged.value || (style.value === "custom" && Boolean(customText.value?.trim()))
    ? customText.value
    : null;
  emit("save", style.value === "inherit" ? null : style.value, text);
}

function selectStyle(value: CollaborationStyle | "inherit") {
  if (value === "custom" && (customText.value === null || (!props.agent && !customText.value.trim()))) {
    const current = effectiveStyle.value;
    const text = style.value === "inherit" ? props.general.collaborationStyleCustomText : customText.value;
    if (!props.agent) customText.value = props.defaults.aligned;
    else if (current === "custom") customText.value = text?.trim() ? text : props.defaults.aligned;
    else customText.value = props.defaults[current];
  }
  style.value = value;
  if (!props.agent && dirty.value) save();
}
</script>

<template>
  <section :id="sectionId" class="collab-style-editor" :class="{ 'settings-target-highlight': highlighted }">
    <SRow
      :title="t(agent ? 'settings.integration.collabTitle' : 'settings.integration.collabDefaultTitle')"
      :desc="summary"
      :tip="explanation"
    >
      <select
        v-if="agent"
        :id="`collaboration-choice-${agent}`"
        class="select"
        :aria-label="t('settings.integration.collabTitle')"
        :value="style"
        :disabled="busy"
        @change="selectStyle(($event.target as HTMLSelectElement).value as CollaborationStyle | 'inherit')"
      >
        <option value="inherit">{{ t("settings.integration.collabInherit") }}</option>
        <option v-for="option in styles" :key="option" :value="option">{{ label(option) }}</option>
      </select>
      <SSeg
        v-else
        :model-value="style"
        :options="styleOptions"
        :label="t('settings.integration.collabDefaultTitle')"
        :disabled="busy"
        @change="selectStyle"
      />
      <button
        v-if="agent || style === 'custom'"
        type="button"
        class="btn"
        :disabled="busy || !dirty"
        @click="save"
      >
        {{ t("settings.integration.collabSave") }}
      </button>
      <template v-if="style === 'custom'" #below>
        <textarea
          :value="customText ?? ''"
          class="input collab-custom-input"
          rows="8"
          spellcheck="false"
          :aria-label="t('settings.integration.collabCustom')"
          :disabled="busy"
          @input="customText = ($event.target as HTMLTextAreaElement).value"
        />
        <p v-if="emptyCustom" class="sx-line">{{ t("settings.integration.collabEmptyHint") }}</p>
      </template>
    </SRow>
    <SRow v-if="error">
      <template #desc><span class="sx-sub-err">{{ error }}</span></template>
    </SRow>
    <SRow v-if="message">
      <template #desc><span class="sx-sub-ok">{{ message }}</span></template>
    </SRow>
    <SRow v-for="result in failures" :key="result.agent">
      <template #desc>
        <span class="sx-sub-err">{{
          t("settings.integration.collabApplyFailed", { agent: result.agent, error: result.error })
        }}</span>
      </template>
      <button type="button" class="btn" :disabled="busy" @click="emit('retry', result.agent)">
        {{ t("settings.integration.update") }}
      </button>
    </SRow>
  </section>
</template>

<style scoped>
.collab-custom-input {
  width: 100%;
  box-sizing: border-box;
  resize: vertical;
  font-family: var(--font-mono, monospace);
}
</style>
