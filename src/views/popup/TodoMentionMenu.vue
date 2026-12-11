<script setup lang="ts">
// The todos an `@` offers in a reply (docs/specs/todo-collaboration.md D9). It hangs from the reply field, above it
// when there is room and below it when there is not, and never takes the focus: the person goes on typing and the
// list narrows. The keys that choose a row belong to useTodoMention; this draws the rows and reports a click.
// Like the popup's other menus (InboxRowMenu, SourcePopover) it is drawn in the body, so that no clipped or
// transformed ancestor of the field can move or cut it.
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import type { TodoEntry } from "../../lib/types";
import { mentionRowText } from "./todoMention";

const props = defineProps<{
  /** Id of the list: the field points its `aria-activedescendant` at a row of it. */
  listId: string;
  items: readonly TodoEntry[];
  /** The highlighted row. */
  index: number;
  /** Todos that match but are not listed. */
  hidden: number;
  /** The reply field the menu hangs from. */
  field: HTMLElement | null;
}>();
const emit = defineEmits<{ hover: [index: number]; choose: [index: number] }>();
const { t } = useI18n();

const MARGIN = 8;
const GAP = 6;
const MAX_HEIGHT = 232;
const MIN_HEIGHT = 72;
const MIN_WIDTH = 260;
const MAX_WIDTH = 520;

const menu = ref<HTMLElement | null>(null);
const style = ref<Record<string, string>>({ visibility: "hidden" });

/** Puts the menu against the field: above when it fits there (or there is more room), else below. */
function place(): void {
  const anchor = props.field;
  const el = menu.value;
  if (!anchor || !el) return;
  const box = anchor.getBoundingClientRect();
  const wanted = Math.min(el.scrollHeight, MAX_HEIGHT);
  const above = box.top - MARGIN - GAP;
  const below = window.innerHeight - box.bottom - MARGIN - GAP;
  const upward = above >= wanted || above >= below;
  const room = Math.max(0, upward ? above : below);
  const width = Math.max(120, Math.min(Math.max(box.width, MIN_WIDTH), MAX_WIDTH, window.innerWidth - 2 * MARGIN));
  const left = Math.max(MARGIN, Math.min(box.left, window.innerWidth - width - MARGIN));
  style.value = {
    left: `${left}px`,
    width: `${width}px`,
    // Room for the heading and a row at least, even in a window too short for more.
    maxHeight: `${Math.max(MIN_HEIGHT, Math.min(MAX_HEIGHT, room))}px`,
    ...(upward
      ? { bottom: `${window.innerHeight - box.top + GAP}px` }
      : { top: `${box.bottom + GAP}px` }),
  };
}

let observer: ResizeObserver | null = null;
function watchField(): void {
  observer?.disconnect();
  observer = null;
  if (props.field && typeof ResizeObserver !== "undefined") {
    // The field grows as the reply gets longer, and the menu follows its edge.
    observer = new ResizeObserver(() => place());
    observer.observe(props.field);
  }
}

onMounted(async () => {
  window.addEventListener("resize", place);
  // Any scroller above the field moves it; the textarea scrolling inside itself does too, and costs one measurement.
  window.addEventListener("scroll", place, true);
  watchField();
  await nextTick();
  place();
});
onBeforeUnmount(() => {
  window.removeEventListener("resize", place);
  window.removeEventListener("scroll", place, true);
  observer?.disconnect();
  observer = null;
});
watch(() => props.field, () => {
  watchField();
  void nextTick(place);
});
watch(() => [props.items.length, props.hidden], () => void nextTick(place));

// The highlighted row stays in view as the arrows move through a long list.
watch(
  () => props.index,
  async (index) => {
    await nextTick();
    menu.value?.querySelectorAll<HTMLElement>('[role="option"]')[index]?.scrollIntoView?.({ block: "nearest" });
  },
);
</script>

<template>
  <Teleport to="body">
    <!-- A press on the list must not take the focus away from the field the person is typing in. -->
    <div
      :id="listId"
      ref="menu"
      class="todo-mention"
      role="listbox"
      :aria-label="t('popup.todoMention.title')"
      :style="style"
      data-testid="todo-mention"
      @mousedown.prevent
      @paste.stop
    >
      <div class="tm-head">
        <span>{{ t("popup.todoMention.title") }}</span>
        <span class="tm-head-hint">{{ t("popup.todoMention.hint") }}</span>
      </div>
      <div
        v-for="(todo, i) in items"
        :id="`${listId}-${i}`"
        :key="todo.id"
        class="tm-item"
        :class="{ hover: i === index }"
        role="option"
        :aria-selected="i === index"
        :data-todo-id="todo.id"
        @mousemove="i !== index && emit('hover', i)"
        @click="emit('choose', i)"
      >
        <span class="tm-text" :title="todo.text">{{ mentionRowText(todo) }}</span>
        <span v-if="todo.attachments?.length" class="tm-files">
          {{ t("common.attachmentBadge", { n: todo.attachments.length }) }}
        </span>
      </div>
      <div v-if="hidden > 0" class="tm-more">{{ t("popup.todoMention.more", { n: hidden }) }}</div>
    </div>
  </Teleport>
</template>

<style>
.todo-mention {
  position: fixed;
  z-index: 95;
  box-sizing: border-box;
  display: flex;
  flex-direction: column;
  overflow-y: auto;
  padding: 5px;
  border: var(--hairline, 1px) solid var(--border, rgba(127, 127, 127, 0.2));
  border-radius: 10px;
  background: var(--surface-overlay);
  color: var(--text-primary);
  box-shadow: 0 8px 28px rgba(0, 0, 0, 0.28);
  font-size: 12.5px;
  text-align: left;
}
.tm-head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 12px;
  padding: 3px 8px 5px;
  color: var(--text-secondary);
  font-size: 11px;
  white-space: nowrap;
}
.tm-head-hint {
  overflow: hidden;
  text-overflow: ellipsis;
}
.tm-item {
  display: flex;
  align-items: baseline;
  gap: 8px;
  padding: 6px 8px;
  border-radius: 6px;
  line-height: 1.35;
  cursor: default;
}
.tm-item.hover {
  background: color-mix(in srgb, var(--accent) 14%, transparent);
}
.tm-text {
  flex: 1 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.tm-files {
  flex: none;
  color: var(--text-secondary);
  font-size: 11px;
  white-space: nowrap;
}
.tm-more {
  padding: 4px 8px 2px;
  color: var(--text-secondary);
  font-size: 11px;
}
</style>
