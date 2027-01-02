<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import type { OptionItem } from "../../lib/types";
import { usePopupContext } from "./context";
import { useWorkspace } from "./inboxWorkspace";
import { optionDisplayText } from "./optionDisplay";
import { addRowPosition } from "./whatsNextTodos";
import TodoClaimBadge from "../todos/TodoClaimBadge.vue";
import TodoAddRow from "./TodoAddRow.vue";
import TodoCounts from "./TodoCounts.vue";
import TodoQueueFoldButton from "./TodoQueueFoldButton.vue";
import TodoRowActions from "./TodoRowActions.vue";

const props = defineProps<{ qIndex: number; options: OptionItem[] }>();
const { t } = useI18n();
const workspace = useWorkspace();
const {
  request,
  findPrefix,
  chosenByQ,
  single,
  verticalMode,
  cardOptionHotkey,
  optionHotkey,
  liveTodoOptions,
  todoClaims,
  todoDiscussions,
  liveTodoLayout,
  hasTodoList,
  isTodoCompleting,
  addedTodoId,
  toggle,
} = usePopupContext();

const handoffPreview = computed(() => {
  const handoff = request.value?.whatsNextHandoff;
  if (!handoff) return null;
  const cmd = handoff.cmd?.trim();
  if (cmd) return `${t("popup.whatsNextHandoff.cmdPrefix")}${cmd}`;
  const prompt = handoff.prompt?.trim().replace(/\s+/g, " ");
  if (!prompt) return null;
  const clipped = prompt.length > 96 ? `${prompt.slice(0, 95)}…` : prompt;
  return `${t("popup.whatsNextHandoff.promptPrefix")}${clipped}`;
});

const chosen = computed(() => chosenByQ.value[props.qIndex] ?? []);
const hotkey = (i: number) => verticalMode.value ? cardOptionHotkey(props.qIndex, i) : optionHotkey(i);

// Keep original indices for find and shortcuts. The fixed choices belong to the
// question even before the project's todo list is available.
const groups = computed(() => {
  const rows = props.options.map((opt, i) => ({
    opt, i, claimant: liveTodoOptions.value && opt.todoId ? todoClaims.value.get(opt.todoId) : undefined,
  }));
  if (!liveTodoOptions.value || props.qIndex !== 0) return [{ kind: "answers", rows }];
  const split = addRowPosition(props.options, liveTodoLayout.value);
  const fixed = { kind: "fixed", rows: rows.slice(split) };
  if (!split && !hasTodoList.value) return [fixed];
  return [{ kind: "tasks", rows: rows.slice(0, split) }, fixed];
});
</script>

<template>
  <div v-for="group in groups" :key="group.kind" class="options">
    <div
      v-for="{ opt, i, claimant } in group.rows"
      :key="opt.todoId ?? i"
      class="option"
      :class="{
        selected: chosen.includes(opt.text),
        single,
        'handoff-option': !!opt.handoff,
        'todo-completing': liveTodoOptions && isTodoCompleting(opt.todoId),
        'todo-added': liveTodoOptions && !!opt.todoId && addedTodoId === opt.todoId,
      }"
      :data-todo-id="liveTodoOptions && opt.todoId ? opt.todoId : undefined"
      @click="toggle(qIndex, opt.text)"
    >
      <span class="check" :class="{ radio: single }" data-find-skip>{{ liveTodoOptions && isTodoCompleting(opt.todoId) ? "✓" : single ? "" : (chosen.includes(opt.text) ? "✓" : "") }}</span>
      <span class="label">
        <TodoClaimBadge v-if="claimant" :agent="claimant" />
        <span v-else-if="liveTodoOptions && opt.todoId" class="todo-option-badge" data-find-skip>{{ t("popup.todos.badge") }}</span>
        <span v-if="opt.handoff" class="handoff-badge" data-find-skip>{{ t("popup.whatsNextHandoff.badge") }}</span>
        <span v-if="opt.recommended" class="rec-badge" data-find-skip><span class="rec-badge-pill"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M14 9V5a3 3 0 0 0-3-3l-4 9v11h11.28a2 2 0 0 0 2-1.7l1.38-9a2 2 0 0 0-2-2.3z"></path><path d="M7 22H4a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2h3"></path></svg>{{ t("popup.recommended") }}</span></span>
        <span class="option-copy">
          <span :data-find-seg="`${findPrefix}q-${qIndex}-opt-${i}`">{{ optionDisplayText(opt, liveTodoOptions, t("popup.todos.optionPrefix")) }}</span>
          <span v-if="opt.handoff && handoffPreview" class="handoff-preview" data-find-skip>{{ handoffPreview }}</span>
          <TodoCounts
            v-if="liveTodoOptions && opt.todoId"
            :attachments="opt.todoAttachments?.length"
            :discussion="todoDiscussions.get(opt.todoId)"
          />
        </span>
      </span>
      <TodoRowActions v-if="liveTodoOptions && opt.todoId" :todo-id="opt.todoId" />
      <kbd v-if="workspace && verticalMode && optionHotkey(i)" class="opt-sc" data-find-skip
        :class="{ 'reserved-key': !cardOptionHotkey(qIndex, i) }">{{ optionHotkey(i) }}</kbd>
      <kbd v-else-if="hotkey(i)" class="opt-sc" data-find-skip>{{ hotkey(i) }}</kbd>
    </div>
    <template v-if="group.kind === 'tasks' && hasTodoList">
      <TodoAddRow />
      <TodoQueueFoldButton />
    </template>
  </div>
</template>
