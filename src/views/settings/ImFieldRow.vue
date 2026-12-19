<script setup lang="ts">
// A labelled text field of a channel's form, as a row: the label on the left, the field filling the
// rest, and what belongs with it after the field (clear a saved secret, detect an ID). What does not
// fit in the label goes in `tip`, behind the "i" after it.
import { useSettingsContext } from "./context";
import SRow from "./shell/SRow.vue";

const { secretsReady } = useSettingsContext();

defineProps<{
  label: string;
  modelValue: string;
  type?: "text" | "password";
  placeholder?: string;
  tip?: string;
  testid?: string;
}>();
const emit = defineEmits<{
  "update:modelValue": [value: string];
  change: [];
}>();
</script>

<template>
  <SRow class="sx-field-row" :title="label" :tip="tip">
    <input
      class="input"
      :type="type ?? 'text'"
      :value="modelValue"
      :disabled="type === 'password' && !secretsReady"
      :placeholder="type === 'password' && !secretsReady ? '…' : placeholder"
      :aria-label="label"
      :data-testid="testid"
      @input="emit('update:modelValue', ($event.target as HTMLInputElement).value)"
      @change="emit('change')"
    />
    <slot />
  </SRow>
</template>
