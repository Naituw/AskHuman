<script setup lang="ts">
// The frame a file drag draws around the note card it would land in, the same dashed frame and pill a question card wears
// (docs/plans/request-page.md, S18). A note card is a run of sibling elements in the page (its head, message, tools and
// reply), so no one element can wear the frame: it is measured from them and laid over the run.
//
// It lives in the window (`.popup-main`, the containing block the other drop overlays use), not in the scroller: making
// `.content` positioned would change what `offsetTop` measures for every card in it and move the scroll targets. A clip
// the size of the scroller keeps the frame inside it, and the frame follows the card as the scroller scrolls. The card is
// aimed at for as long as this is shown, and the run does not change in that time; only its size can (an image arrives),
// which the observer follows.
import { onBeforeUnmount, shallowRef } from "vue";

const props = defineProps<{ content: HTMLElement; member: string; label: string }>();

/** How far the frame stands off the card's elements. */
const MARGIN = 8;
const clip = shallowRef({ top: 0, left: 0, width: 0, height: 0 });
const box = shallowRef({ top: 0, left: 0, width: 0, height: 0 });

const id = CSS.escape(props.member);
const run = [...props.content.querySelectorAll<HTMLElement>(`:scope > [data-note-member="${id}"], :scope > [data-note-drop-member="${id}"]`)];
const main = props.content.closest<HTMLElement>(".popup-main")!;

function measure() {
  const shell = main.getBoundingClientRect();
  const view = props.content.getBoundingClientRect();
  clip.value = { top: view.top - shell.top, left: view.left - shell.left, width: props.content.clientWidth, height: props.content.clientHeight };
  const rects = run.map(element => element.getBoundingClientRect());
  const left = Math.min(...rects.map(rect => rect.left)) - view.left - MARGIN;
  const top = Math.min(...rects.map(rect => rect.top)) - view.top - MARGIN;
  const right = Math.max(...rects.map(rect => rect.right)) - view.left + MARGIN;
  const bottom = Math.max(...rects.map(rect => rect.bottom)) - view.top + MARGIN;
  box.value = { top, left, width: right - left, height: bottom - top };
}
measure();

props.content.addEventListener("scroll", measure, { passive: true });
const observer = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(measure);
for (const element of [props.content, ...run]) observer?.observe(element);
onBeforeUnmount(() => {
  props.content.removeEventListener("scroll", measure);
  observer?.disconnect();
});

const px = (rect: { top: number; left: number; width: number; height: number }) => ({
  top: `${rect.top}px`, left: `${rect.left}px`, width: `${rect.width}px`, height: `${rect.height}px`,
});
</script>

<template>
  <div class="ng-drop-clip" :style="px(clip)" aria-hidden="true">
    <div class="ng-drop" :data-drop-frame="member" :data-drop-label="label" :style="px(box)">
      <span class="ng-drop-wash"></span>
    </div>
  </div>
</template>
