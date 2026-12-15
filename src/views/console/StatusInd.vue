<script setup lang="ts">
// The sign of a session's state at the end of its row. A working session shows three dots with a highlight that sweeps
// across them, a session that waits for an answer a bell; a quiet or an ended session has none (its row shows the time
// of its last word instead).
import { sweepPhase } from "./model";

defineProps<{
  state: "working" | "waiting" | "idle" | "ended" | string;
}>();

// Every sweep that appears joins the same beat, so that the working rows of a list move together.
const phase = sweepPhase();
</script>

<template>
  <span class="ind" :class="state">
    <svg v-if="state === 'waiting'" class="bell" viewBox="0 0 24 24" aria-hidden="true">
      <path d="M12 3a6 6 0 0 0-6 6c0 5-2 6-2 7h16c0-1-2-2-2-7a6 6 0 0 0-6-6ZM10 19a2 2 0 0 0 4 0" />
    </svg>
    <span v-else-if="state === 'working'" class="sweep" :style="{ '--phase': phase }" aria-hidden="true">
      <i style="--i: 0" />
      <i style="--i: 1" />
      <i style="--i: 2" />
    </span>
  </span>
</template>

<style scoped>
.ind {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 17px;
  line-height: 1;
}
.ind.waiting {
  color: var(--accent-orange, #ff9f0a);
  animation: bell-bounce 1.3s ease-in-out infinite;
}
.bell {
  width: 15px;
  height: 15px;
  fill: none;
  stroke: currentColor;
  stroke-width: 2;
  stroke-linecap: round;
  stroke-linejoin: round;
}
/* One sweep takes 1.2 s: each dot swells for 0.3 s and fades for 0.3 s, a dot after the other 0.2 s apart, so the highlight
   runs over the three dots in about 1 s and the dots rest for the last 0.2 s. The levels are those of the rows of Rex,
   measured on its sidebar: a resting dot is a third of the text colour and the highlight is nearly all of it. */
.sweep {
  display: inline-flex;
  align-items: center;
  gap: 1.5px;
  color: var(--text-primary);
}
.sweep i {
  width: 4px;
  height: 4px;
  border-radius: 50%;
  background: currentColor;
  opacity: 0.3;
  animation: dot-sweep 1.2s ease-in-out infinite;
  animation-delay: calc(var(--phase) + var(--i) * 0.2s);
}
@keyframes dot-sweep {
  0% {
    opacity: 0.3;
  }
  25% {
    opacity: 0.85;
  }
  50%,
  100% {
    opacity: 0.3;
  }
}
@keyframes bell-bounce {
  0%,
  100% {
    transform: translateY(0);
  }
  50% {
    transform: translateY(-1.5px);
  }
}
@media (prefers-reduced-motion: reduce) {
  .ind.waiting {
    animation: none;
  }
  .sweep i {
    animation: none;
    opacity: 0.3;
  }
}
</style>
