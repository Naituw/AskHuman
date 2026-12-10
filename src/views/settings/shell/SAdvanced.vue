<script setup lang="ts">
// The rows that most people never need, folded under one line at the foot of a card ("Advanced
// options"). What is folded stays in the page (hidden, not removed), so its state survives, and a jump
// to a row inside it (a deep link, a search hit) opens it first. Put it as the last child of a group.
import { nextTick, ref } from "vue";
import { useI18n } from "vue-i18n";
import { SETTINGS_REVEAL_EVENT } from "../targetAction";
import SIcon from "./SIcon.vue";

const props = defineProps<{
  /** The label of the toggle; "Advanced options" when absent. */
  title?: string;
}>();
const { t } = useI18n();
const open = ref(false);
// A jump opens the rows at once: the scroll that follows has to measure them as they will stay.
const instant = ref(false);

async function reveal() {
  if (open.value) return;
  instant.value = true;
  open.value = true;
  await nextTick();
  instant.value = false;
}

function toggle() {
  instant.value = false;
  open.value = !open.value;
}

// For a card that is nothing but this fold: a jump to the card itself has to open it too.
defineExpose({ reveal });
</script>

<template>
  <button
    type="button"
    class="sx-adv-toggle"
    :class="{ open }"
    :aria-expanded="open"
    data-testid="advanced-toggle"
    @click="toggle"
  >
    <SIcon name="chevron" />{{ props.title ?? t("settings.ui.advanced") }}
  </button>
  <div class="sx-adv-wrap" :class="{ open, instant }">
    <div class="sx-adv" :inert="!open || undefined" @[SETTINGS_REVEAL_EVENT]="reveal"><slot /></div>
  </div>
</template>
