<script setup lang="ts">
// The short label of a mark, as a pill in the colour of the mark (docs/specs/session-marks.md D10). Nothing without a label.
import { computed } from "vue";
import { MARK_COLOR_HEX, type SessionMark } from "../lib/sessionMarks";
import "./sessionMarks.css";

const props = defineProps<{ mark: SessionMark | null | undefined }>();
const label = computed(() => props.mark?.label ?? "");
const style = computed(() => (props.mark ? { "--mk": MARK_COLOR_HEX[props.mark.color] } : undefined));
</script>

<template>
  <span v-if="label" class="mark-pill" :style="style" :title="label"><span>{{ label }}</span></span>
</template>
