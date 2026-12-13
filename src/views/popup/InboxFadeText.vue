<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from "vue";

const props = defineProps<{ text: string; twoLines?: boolean; clipped?: boolean }>();
const frame = ref<HTMLElement>();
const flow = ref<HTMLElement>();
const fadeEnd = ref<string>();
let resize: ResizeObserver | undefined;

function measure() {
  const box = frame.value!;
  const content = flow.value!;
  const overflow = props.twoLines ? content.offsetHeight > box.clientHeight : content.offsetWidth > box.clientWidth;
  if (!overflow && !props.clipped) {
    fadeEnd.value = undefined;
    return;
  }
  if (!props.twoLines) {
    fadeEnd.value = overflow ? "100%" : content.offsetWidth + "px";
    return;
  }
  // A wrapped line can end well before the right edge, especially before a long word.
  const bounds = box.getBoundingClientRect();
  const range = document.createRange();
  range.selectNodeContents(content);
  let end = 0;
  for (const rect of range.getClientRects()) {
    const middle = rect.top + rect.height / 2;
    if (middle > bounds.top + bounds.height / 2 && middle < bounds.bottom) {
      end = Math.max(end, rect.right - bounds.left);
    }
  }
  fadeEnd.value = (end || bounds.width) + "px";
}

onMounted(() => {
  if (typeof ResizeObserver === "undefined") return;
  resize = new ResizeObserver(measure);
  resize.observe(frame.value!);
  resize.observe(flow.value!);
});
watch(() => [props.text, props.twoLines, props.clipped], measure, { flush: "post" });
onBeforeUnmount(() => resize?.disconnect());
</script>

<template>
  <span ref="frame" class="inbox-fade" :class="{ 'two-lines': twoLines, clipped: fadeEnd }"
    :style="fadeEnd ? { '--end': fadeEnd } : undefined"><span ref="flow">{{ text }}</span></span>
</template>

<style scoped>
.inbox-fade { display:block; min-width:0; overflow:hidden; line-height:19px; }
.inbox-fade > span { display:block; white-space:nowrap; width:max-content; }
.two-lines { max-height:38px; }
.two-lines > span { width:auto; white-space:normal; overflow-wrap:anywhere; }
.clipped {
  --fade:linear-gradient(to right, black calc(var(--end) - 15px), transparent var(--end));
  -webkit-mask-image:var(--fade); mask-image:var(--fade);
}
.two-lines.clipped {
  --first-line:linear-gradient(black 19px, transparent 19px);
  -webkit-mask-image:var(--first-line),var(--fade); mask-image:var(--first-line),var(--fade);
}
</style>
