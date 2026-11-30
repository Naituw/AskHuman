<script setup lang="ts">
// The body of a note group page (docs/specs/agent-note-groups.md H2): one card per note, oldest first. A card is only a slot
// here: the note's own `PopupView` keeps running (hidden) and puts its message and its reply field into the slot, so each
// card is that note's real page and nothing of it is copied.
import type { NoteGroupLink } from "./noteGroupLink";

const props = defineProps<{ group: NoteGroupLink }>();

// One function per card, kept for as long as the page lives: a ref function that changed on every render would hand the
// slot back and take it again each time, and the card's pieces would leave and return with it.
const refs = new Map<string, (el: unknown) => void>();
function slotRef(id: string) {
  let ref = refs.get(id);
  if (!ref) {
    let mine: HTMLElement | null = null;
    ref = el => {
      if (el instanceof HTMLElement) { mine = el; props.group.setSlot(id, el); }
      else { props.group.clearSlot(id, mine); mine = null; }
    };
    refs.set(id, ref);
  }
  return ref;
}
</script>

<template>
  <!-- A note that arrives while the page is open fades in at its end; the cards that are there when the page opens do not. -->
  <TransitionGroup name="ng-card">
    <section v-for="id in group.members.value" :key="id" class="note-group-card" :data-note-card="id" :data-sent="group.sent.value.has(id) ? '' : undefined">
      <div :ref="slotRef(id)" class="note-group-slot"></div>
    </section>
  </TransitionGroup>
</template>
