<script setup lang="ts" generic="T extends string | number | boolean">
// A segmented control for a small, fixed set of choices (theme, language, how a popup submits).
// More than four or five choices, or choices that need a sentence each, belong in a select.
interface Option {
  value: T;
  label: string;
  disabled?: boolean;
  testid?: string;
  /** A small tag after the label ("recommended"). */
  tag?: string;
}

const props = defineProps<{
  modelValue: T;
  options: Option[];
  label?: string;
  disabled?: boolean;
}>();
const emit = defineEmits<{
  "update:modelValue": [value: T];
  change: [value: T];
}>();

function pick(option: Option) {
  if (props.disabled || option.disabled || option.value === props.modelValue) return;
  emit("update:modelValue", option.value);
  emit("change", option.value);
}
</script>

<template>
  <div class="segmented" role="group" :aria-label="label">
    <button
      v-for="option in options"
      :key="String(option.value)"
      type="button"
      class="seg"
      :class="{ active: option.value === modelValue }"
      :disabled="disabled || option.disabled"
      :aria-pressed="option.value === modelValue"
      :data-testid="option.testid"
      @click="pick(option)"
    >
      {{ option.label }}<span v-if="option.tag" class="seg-rec">{{ option.tag }}</span>
    </button>
  </div>
</template>
