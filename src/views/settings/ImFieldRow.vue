<script setup lang="ts">
// A labelled text field of a channel's form, as a row: the label on the left, the field filling the
// rest, and what belongs with it after the field (clear a saved secret, detect an ID).
import SRow from "./shell/SRow.vue";

defineProps<{
  label: string;
  modelValue: string;
  type?: "text" | "password";
  placeholder?: string;
  testid?: string;
}>();
const emit = defineEmits<{
  "update:modelValue": [value: string];
  change: [];
}>();
</script>

<template>
  <SRow class="sx-field-row" :title="label">
    <input
      class="input"
      :type="type ?? 'text'"
      :value="modelValue"
      :placeholder="placeholder"
      :aria-label="label"
      :data-testid="testid"
      @input="emit('update:modelValue', ($event.target as HTMLInputElement).value)"
      @change="emit('change')"
    />
    <slot />
  </SRow>
</template>
