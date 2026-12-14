<script setup lang="ts">
// The face of a session mark: one text character, or a built-in icon painted as a mask so that no font has to carry it.
// The icon is not an `<svg>` on purpose: the windows style the `svg` in their headers and toolbars for their own buttons.
import { computed } from "vue";
import { markIconUrl } from "../lib/sessionMarkIcons";
import { iconNameOf, isIconGlyph } from "../lib/sessionMarks";

const props = defineProps<{ glyph: string }>();

// A name this build has no icon for (a store written by another version) is drawn as the plain dot.
const icon = computed(() => (isIconGlyph(props.glyph) ? markIconUrl(iconNameOf(props.glyph)) : undefined));
// U+FE0E asks for the text form: a symbol some systems draw as a colour emoji by default must stay a one-colour glyph.
const text = computed(() => `${props.glyph}\uFE0E`);
</script>

<template>
  <i v-if="icon" class="mark-icon" :style="{ '--mark-icon': icon }" aria-hidden="true" />
  <i v-else class="mark-char" aria-hidden="true">{{ text }}</i>
</template>
