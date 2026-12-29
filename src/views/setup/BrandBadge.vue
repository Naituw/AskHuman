<script setup lang="ts">
// A small rounded tile with the mark of an Agent or channel on it (see brandBadges.ts).
import { computed } from "vue";
import SessionMarkChip from "../../components/SessionMarkChip.vue";
import { MARK_COLOR_HEX, type SessionMark } from "../../lib/sessionMarks";
import { BADGES, FALLBACK_TILE, svgUrl } from "./brandBadges";
import "./brandBadge.css";

const props = withDefaults(
  defineProps<{
    /** Agent or channel id; unknown ids fall back to the first letter of `label`. */
    id: string;
    label?: string;
    /** `compact` is a short tile, a quarter wider than high, for a dense list; the others are square. */
    size?: "md" | "sm" | "chip" | "mini" | "row" | "nav" | "list" | "compact" | "detail" | "arrival";
    title?: string;
    /** The mark of the session this badge stands for: a chip in the bottom right corner (docs/specs/session-marks.md). */
    mark?: SessionMark | null;
  }>(),
  { label: "", size: "md" },
);

const spec = computed(() => BADGES[props.id]);
const fallbackGlyph = computed(() => (props.label || props.id).trim().charAt(0).toUpperCase());
// A one-colour mark is a mask over a painted layer; a mark in its own colours is the image itself.
const ownColours = computed(() => spec.value !== undefined && spec.value.mark.paint === undefined);

const vars = computed<Record<string, string>>(() => {
  const badge = spec.value;
  const out: Record<string, string> = badge
    ? {
        "--badge-tile": badge.tile,
        "--badge-hairline": badge.hairline,
        "--mark-url": svgUrl(badge.mark.svg),
        "--mark-scale": String(badge.mark.scale),
      }
    : { "--badge-tile": FALLBACK_TILE };
  if (badge?.mark.paint !== undefined) out["--mark-paint"] = badge.mark.paint;
  if (props.mark) out["--mk"] = MARK_COLOR_HEX[props.mark.color];
  return out;
});
</script>

<template>
  <span
    class="brand-badge"
    :class="[size === 'md' || size === 'sm' ? size : `size-${size}`, { 'own-colours': ownColours }]"
    :style="vars"
    :data-badge="id"
    :data-shade="spec?.shade"
    :data-size="size"
    :data-marked="mark ? '' : undefined"
    :title="title || undefined"
    aria-hidden="true"
  >
    <span v-if="spec" class="brand-mark" />
    <span v-else class="brand-glyph">{{ fallbackGlyph }}</span>
    <SessionMarkChip v-if="mark" :mark="mark" />
  </span>
</template>
