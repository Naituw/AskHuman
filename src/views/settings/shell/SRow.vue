<script setup lang="ts">
// One row of a group: a title (and a line of explanation) on the left, the control on the right.
// What does not fit in one line goes in `tip`: a small "i" after the title that shows it on hover.
// A `link` row takes the person to another page; it is a whole-row button with a chevron. The
// `below` slot is for what needs the full width under the text (a field, a list, a code block).
import SIcon from "./SIcon.vue";
import SInfo from "./SInfo.vue";
import { useTargetHighlight } from "./useTargetHighlight";

const props = defineProps<{
  title?: string;
  desc?: string;
  /** The long print of the row, shown by the "i" after the title. */
  tip?: string;
  /** The address of the row: a deep link or a search hit scrolls to it and lights it up. */
  id?: string;
  link?: boolean;
  disabled?: boolean;
}>();
const emit = defineEmits<{ click: [event: Event] }>();
const highlighted = useTargetHighlight(() => props.id);

function activate(event: Event) {
  if (props.link && !props.disabled) emit("click", event);
}
</script>

<template>
  <div
    class="sx-row"
    :id="id"
    :class="{
      'is-link': link,
      disabled,
      stack: $slots.below,
      'settings-target-highlight': highlighted,
    }"
    :role="link ? 'button' : undefined"
    :tabindex="link && !disabled ? 0 : undefined"
    :aria-disabled="link && disabled ? true : undefined"
    @click="activate"
    @keydown.enter.self.prevent="activate"
    @keydown.space.self.prevent="activate"
  >
    <div v-if="$slots.lead" class="sx-row-lead"><slot name="lead" /></div>
    <div class="sx-row-main">
      <div v-if="title || $slots.title" class="sx-row-label">
        <slot name="title">{{ title }}</slot>
        <SInfo v-if="tip" :text="tip" />
      </div>
      <p v-if="desc || $slots.desc" class="sx-row-sub"><slot name="desc">{{ desc }}</slot></p>
    </div>
    <div v-if="$slots.default" class="sx-row-ctl"><slot /></div>
    <SIcon v-if="link" class="sx-chev" name="chevron" />
    <div v-if="$slots.below" class="sx-row-below"><slot name="below" /></div>
  </div>
</template>
