<script setup lang="ts">
// The face of a session mark: one text character, or a built-in icon drawn as an inline SVG so that no font has to carry it.
import { computed } from "vue";
import { MARK_ICON_SHAPES } from "../lib/sessionMarkIcons";
import { iconNameOf, isIconGlyph } from "../lib/sessionMarks";

const props = defineProps<{ glyph: string }>();

// A name this build has no icon for (a store written by another version) is drawn as the plain dot.
const shape = computed(() => (isIconGlyph(props.glyph) ? MARK_ICON_SHAPES[iconNameOf(props.glyph)] ?? MARK_ICON_SHAPES.circle : undefined));
// U+FE0E asks for the text form: a symbol some systems draw as a colour emoji by default must stay a one-colour glyph.
const text = computed(() => `${props.glyph}\uFE0E`);
</script>

<template>
  <svg v-if="shape" class="mark-icon" :viewBox="shape.viewBox" aria-hidden="true"><path :d="shape.d" fill="currentColor" /></svg>
  <i v-else class="mark-char" aria-hidden="true">{{ text }}</i>
</template>
