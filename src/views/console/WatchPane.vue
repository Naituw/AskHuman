<script setup lang="ts">
// 焦点会话的 Watch 帧视图（spec gui-agent-console C2）：最后一段助手文字（Markdown）+
// 足迹时间线 + TODO 面板。帧由 daemon 按签名推送（`agent-detail` 事件，父级转发）。
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import ActivityRail from "./ActivityRail.vue";
import LatestAgentText from "./LatestAgentText.vue";
import type { AgentDetailFrame, DetailStep } from "../../lib/types";

const { t } = useI18n();

const props = defineProps<{
  /** 当前帧（尚未收到首帧时为 null → 加载占位）。 */
  frame: AgentDetailFrame | null;
  remote?: boolean;
  hostId?: string | null;
}>();

const todosOpen = ref(true);

function stepLabel(s: DetailStep): string {
  if (s.kind === "other") return s.name || "?";
  return t(`console.step.${s.kind}`);
}

const todoSummary = computed(() => {
  const f = props.frame;
  if (!f || f.todos.length === 0) return "";
  const done = f.todos.filter((td) => td.state === "completed").length;
  const cur = f.todos.find((td) => td.state === "inProgress");
  const head = t("console.todoSummary", { done, total: f.todos.length });
  return cur ? head + t("console.todoCurrent", { text: cur.content }) : head;
});
</script>

<template>
  <div v-if="!frame" class="loading">
    <span class="spinner" />
  </div>
  <template v-else>
    <ActivityRail v-if="frame.activityTimeline?.length" :key="'rail-' + frame.sessionId" :entries="frame.activityTimeline" />
    <LatestAgentText :key="frame.sessionId" :candidate="frame.latestText" :legacy-text="frame.text" :remote="remote" :host-id="hostId ?? null" />
    <p v-if="!frame.activityTimeline?.length && !frame.latestText?.text && !frame.text && !frame.steps.length" class="act-none">
      {{ t("console.noActivity") }}
    </p>

    <div v-if="frame.steps.length" class="steps">
      <div v-if="frame.stepsOmitted > 0" class="step omitted">
        {{ t("console.stepsOmitted", { n: frame.stepsOmitted }) }}
      </div>
      <div v-for="(st, i) in frame.steps" :key="i" class="step">
        <span class="step-dot" :class="st.state" />
        <span class="step-label">{{ stepLabel(st) }}</span>
        <span v-if="st.object" class="step-obj">{{ st.object }}</span>
      </div>
    </div>

    <div v-if="frame.todos.length" class="todos">
      <button class="todos-head" @click="todosOpen = !todosOpen">
        <svg class="chevron" :class="{ closed: !todosOpen }" viewBox="0 0 12 12">
          <path d="M4 2.5 L8 6 L4 9.5" fill="none" stroke="currentColor" stroke-width="1.6"
            stroke-linecap="round" stroke-linejoin="round" />
        </svg>
        <svg class="todos-icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M3 6l2 2 3-4m4 2h9M3 13l2 2 3-4m4 2h9" /></svg>
        <span class="todos-summary">{{ todoSummary }}</span>
      </button>
      <ul v-show="todosOpen" class="todo-list">
        <li v-for="(td, i) in frame.todos" :key="i" class="todo" :class="td.state">
          <span class="todo-dot" :class="td.state" />
          <span class="todo-text">{{ td.content }}</span>
        </li>
      </ul>
    </div>
  </template>
</template>

<style scoped>
.loading {
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 40px 0;
}
.spinner {
  width: 18px;
  height: 18px;
  border-radius: 50%;
  border: 2px solid color-mix(in srgb, var(--text-primary) 18%, transparent);
  border-top-color: var(--text-secondary);
  animation: con-spin 0.7s linear infinite;
}
@keyframes con-spin {
  to {
    transform: rotate(360deg);
  }
}
.act-none {
  font-size: 12.5px;
  color: var(--text-tertiary);
}
.steps {
  display: flex;
  flex-direction: column;
  gap: 5px;
  margin: 4px 0 16px;
}
.step {
  display: flex;
  align-items: center;
  gap: 9px;
  font-size: 12.5px;
  line-height: 18px;
  color: var(--text-secondary);
}
.step.omitted {
  color: var(--text-tertiary);
  font-size: 11.5px;
  padding-left: 16px;
}
.step-dot {
  flex: 0 0 auto;
  width: 7px;
  height: 7px;
  border-radius: 50%;
}
.step-dot.running {
  position: relative;
}
.step-dot.running::before,
.step-dot.running::after {
  content: "";
  position: absolute;
  inset: 0;
  border-radius: inherit;
}
.step-dot.running::before {
  background: #30d158;
  opacity: 0;
  animation: pulse-green 1.4s ease-in-out infinite;
}
.step-dot.running::after {
  background: var(--ind-working, #30d158);
}
.step-dot.done {
  background: var(--text-tertiary);
  opacity: 0.7;
}
.step-dot.failed {
  background: #ff453a;
}
@keyframes pulse-green {
  0%, 100% { transform: scale(1); opacity: .3; }
  50% { transform: scale(2.143); opacity: .14; }
}
@media (prefers-reduced-motion: reduce) {
  .spinner { animation: none; }
  .step-dot.running::before { animation: none; display: none; }
}
.step-label {
  flex: none;
  font-weight: 500;
}
.step-obj {
  min-width: 0;
  font-family: var(--font-mono);
  font-size: 11.5px;
  color: var(--text-tertiary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
/* The plan is the one block in the stream, and it is quiet: the fill of a hover, no edge and no shadow. */
.todos {
  border-radius: var(--ws-radius);
  background: var(--ws-hover);
  overflow: hidden;
}
.todos-head {
  display: flex;
  align-items: center;
  gap: 7px;
  width: 100%;
  border: none;
  background: transparent;
  padding: 9px 12px;
  font-size: 12.5px;
  font-weight: 560;
  color: var(--text-primary);
  cursor: pointer;
  text-align: left;
}
.todos-summary {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.todos-icon {
  flex: none;
  width: 15px;
  height: 15px;
  fill: none;
  stroke: var(--text-secondary);
  stroke-width: 1.8;
  stroke-linecap: round;
  stroke-linejoin: round;
}
.chevron {
  flex: 0 0 auto;
  width: 11px;
  height: 11px;
  color: var(--text-tertiary);
  transform: rotate(90deg);
  transition: transform 0.15s ease;
}
.chevron.closed {
  transform: rotate(0deg);
}
.todo-list {
  list-style: none;
  margin: 0;
  padding: 2px 14px 11px 35px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.todo {
  display: flex;
  align-items: center;
  gap: 9px;
  font-size: 12.5px;
}
.todo-dot {
  flex: 0 0 auto;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  border: 1.4px solid var(--text-tertiary);
  background: transparent;
}
.todo-dot.inProgress {
  background: var(--ind-working, #30d158);
  border-color: var(--ind-working, #30d158);
}
.todo-dot.completed {
  background: var(--text-tertiary);
  border-color: var(--text-tertiary);
}
.todo.inProgress .todo-text {
  font-weight: 600;
}
.todo.completed .todo-text {
  color: var(--text-tertiary);
  text-decoration: line-through;
}
</style>
