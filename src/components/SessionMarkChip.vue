<script setup lang="ts">
// The corner chip of a marked session (docs/specs/session-marks.md D8): a rounded square in the bottom right corner of the
// avatar it is drawn in (BrandBadge, which sets the colour as `--mk` and the avatar size as `--size`).
import MarkGlyph from "./MarkGlyph.vue";
import type { SessionMark } from "../lib/sessionMarks";
import "./sessionMarks.css";

defineProps<{ mark: SessionMark }>();
</script>

<template>
  <span class="session-mark-chip" aria-hidden="true"><MarkGlyph :glyph="mark.glyph" /></span>
</template>
