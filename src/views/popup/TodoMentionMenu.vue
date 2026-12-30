<script setup lang="ts">
// Unified `@` mention menu in Popup reply boxes (docs/specs/todo-collaboration.md D9,
// docs/specs/agent-refs.md §6.3). Hangs above the reply field when there is room and below it
// otherwise, never stealing focus. Groups Agent sessions (Child sessions -> Sessions) and project
// todos cleanly while keyboard navigation (`↑`/`↓`/`Enter`/`Tab`/`Esc`) skips group headers.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { agentKindLabel } from "../../lib/agentRefs";
import type { AgentKind, AgentMentionItem, TodoEntry } from "../../lib/types";
import BrandBadge from "../setup/BrandBadge.vue";
import {
  agentMentionDisplayTitle,
  agentMentionMeta,
  mentionRowText,
  normalizeMentionItem,
  type MentionGroupKey,
  type MentionItem,
} from "./todoMention";

const props = defineProps<{
  /** Id of the list: the field points its `aria-activedescendant` at a row of it. */
  listId: string;
  items: readonly (MentionItem | TodoEntry)[];
  /** The highlighted selectable row index (`0..items.length - 1`). */
  index: number;
  /** Entries that match but are not listed. */
  hidden: number;
  /** The reply field the menu hangs from. */
  field: HTMLElement | null;
}>();
const emit = defineEmits<{ hover: [index: number]; choose: [index: number] }>();
const { t } = useI18n();

const normalizedItems = computed<MentionItem[]>(() => props.items.map(normalizeMentionItem));
const hasAgentItems = computed(() => normalizedItems.value.some((item) => item.kind === "agent"));

type DisplayRow =
  | { rowType: "header"; key: string; group: MentionGroupKey }
  | { rowType: "item"; key: string; index: number; item: MentionItem };

const displayRows = computed<DisplayRow[]>(() => {
  const rows: DisplayRow[] = [];
  let lastGroup: MentionGroupKey | null = null;
  normalizedItems.value.forEach((item, index) => {
    if (hasAgentItems.value && item.group !== lastGroup) {
      rows.push({ rowType: "header", key: `hdr-${item.group}`, group: item.group });
      lastGroup = item.group;
    }
    rows.push({ rowType: "item", key: `${item.kind}-${item.id}`, index, item });
  });
  return rows;
});

function localizedAgentName(kind: AgentKind): string {
  const key = `agents.kind.${kind}`;
  const translated = t(key);
  return translated === key ? agentKindLabel(kind) : translated;
}

function agentTooltip(agent: AgentMentionItem): string {
  const name = localizedAgentName(agent.kind);
  const stateLabel = t(`common.agentRef.state.${agent.state}`);
  const title = agentMentionDisplayTitle(agent);
  return `${name} · ${stateLabel} · ${title}`;
}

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
watch(() => [props.items.length, props.hidden, hasAgentItems.value], () => void nextTick(place));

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
      :aria-label="t(hasAgentItems ? 'popup.todoMention.unifiedTitle' : 'popup.todoMention.title')"
      :style="style"
      data-testid="todo-mention"
      @mousedown.prevent
      @paste.stop
    >
      <div class="tm-head">
        <span>{{ t(hasAgentItems ? "popup.todoMention.unifiedTitle" : "popup.todoMention.title") }}</span>
        <span class="tm-head-hint">{{ t("popup.todoMention.hint") }}</span>
      </div>
      <template v-for="row in displayRows" :key="row.key">
        <div
          v-if="row.rowType === 'header'"
          class="tm-group-head"
          role="presentation"
          :data-mention-group="row.group"
        >
          {{ t(`popup.todoMention.groups.${row.group}`) }}
        </div>
        <div
          v-else-if="row.item.kind === 'agent'"
          :id="`${listId}-${row.index}`"
          class="tm-item tm-agent-item"
          :class="{ hover: row.index === index, 'is-ended': row.item.agent.state === 'ended' }"
          role="option"
          :aria-selected="row.index === index"
          :data-agent-session-id="row.item.agent.sessionId"
          :data-agent-kind="row.item.agent.kind"
          :data-agent-state="row.item.agent.state"
          @mousemove="row.index !== index && emit('hover', row.index)"
          @click="emit('choose', row.index)"
        >
          <BrandBadge :id="row.item.agent.kind" size="chip" />
          <span class="tm-agent-dot" :class="row.item.agent.state" aria-hidden="true" />
          <span class="tm-text" :title="agentTooltip(row.item.agent)">
            {{ agentMentionDisplayTitle(row.item.agent) }}
          </span>
          <span
            v-if="row.item.agent.state === 'waiting' || row.item.agent.state === 'ended'"
            class="tm-state-tag"
            :class="row.item.agent.state"
          >
            {{ t(`common.agentRef.state.${row.item.agent.state}`) }}
          </span>
          <span class="tm-meta">{{ agentMentionMeta(row.item.agent) }}</span>
        </div>
        <div
          v-else
          :id="`${listId}-${row.index}`"
          class="tm-item"
          :class="{ hover: row.index === index }"
          role="option"
          :aria-selected="row.index === index"
          :data-todo-id="row.item.todo.id"
          @mousemove="row.index !== index && emit('hover', row.index)"
          @click="emit('choose', row.index)"
        >
          <span class="tm-text" :title="row.item.todo.text">{{ mentionRowText(row.item.todo) }}</span>
          <span v-if="row.item.todo.attachments?.length" class="tm-files">
            {{ t("common.attachmentBadge", { n: row.item.todo.attachments.length }) }}
          </span>
        </div>
      </template>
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
.tm-group-head {
  padding: 5px 8px 3px;
  color: var(--text-tertiary);
  font-size: 10.5px;
  font-weight: 600;
  letter-spacing: 0.02em;
  user-select: none;
}
.tm-item + .tm-group-head {
  margin-top: 3px;
  border-top: var(--hairline, 1px) solid var(--border, rgba(127, 127, 127, 0.16));
  padding-top: 7px;
}
.tm-item {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 6px 8px;
  border-radius: 6px;
  line-height: 1.35;
  cursor: default;
}
.tm-item.hover {
  background: color-mix(in srgb, var(--accent) 14%, transparent);
}
.tm-item.is-ended .tm-text {
  color: var(--text-secondary);
}
.tm-agent-dot {
  flex: none;
  width: 6px;
  height: 6px;
  border-radius: 50%;
  box-sizing: border-box;
}
.tm-agent-dot.working {
  background: var(--accent-green, #34c759);
}
.tm-agent-dot.waiting {
  background: var(--accent-orange, #ff9500);
}
.tm-agent-dot.idle {
  background: #8e8e93;
}
.tm-agent-dot.ended {
  background: transparent;
  border: 1.5px solid var(--text-tertiary);
}
.tm-text {
  flex: 1 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.tm-state-tag {
  flex: none;
  font-size: 10.5px;
  white-space: nowrap;
  color: var(--text-tertiary);
}
.tm-state-tag.waiting {
  color: var(--accent-orange, #ff9500);
}
.tm-meta,
.tm-files {
  flex: none;
  color: var(--text-secondary);
  font-size: 11px;
  white-space: nowrap;
}
.tm-meta {
  max-width: 110px;
  overflow: hidden;
  text-overflow: ellipsis;
  color: var(--text-tertiary);
}
.tm-more {
  padding: 4px 8px 2px;
  color: var(--text-secondary);
  font-size: 11px;
}
</style>
