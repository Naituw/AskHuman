<script setup lang="ts">
import { computed, defineAsyncComponent } from "vue";
// 弹窗是关键路径：保持静态导入，入口 chunk 直接含 PopupView，不引入额外动态 import 往返。
import PopupView from "./views/PopupView.vue";
import PopupInboxView from "./views/PopupInboxView.vue";
const InboxFlightView = defineAsyncComponent(() => import("./views/popup/InboxFlightView.vue"));
const InboxMiniView = defineAsyncComponent(() => import("./views/popup/InboxMiniView.vue"));
// 设置 / 历史 / Agents 非关键路径：异步加载，Vite 自动分块，使弹窗入口 chunk 不再
// 携带这三个视图及其依赖（减少解析/执行，落在 page boot 与 frontend boot 段）。
const DevelopmentView = import.meta.env.VITE_ASKHUMAN_DEV_WORKBENCH === "1"
  ? defineAsyncComponent(() => import("./views/DevelopmentView.vue")) : null;
const SettingsView = defineAsyncComponent(() => import("./views/SettingsView.vue"));
const SetupView = defineAsyncComponent(() => import("./views/SetupView.vue"));
const HistoryView = defineAsyncComponent(() => import("./views/HistoryView.vue"));
const AgentsView = defineAsyncComponent(() => import("./views/AgentsView.vue"));
const InterjectView = defineAsyncComponent(() => import("./views/InterjectView.vue"));
const TodosView = defineAsyncComponent(() => import("./views/TodosView.vue"));
const NewTaskView = defineAsyncComponent(() => import("./views/NewTaskView.vue"));
const ForkTaskView = defineAsyncComponent(() => import("./views/ForkTaskView.vue"));
const AwayCapsuleView = defineAsyncComponent(() => import("./views/AwayCapsuleView.vue"));

// 视图模式由 Rust 侧通过窗口 URL 的查询参数注入：
// ?view=popup | settings | setup | history | agents | interject | todos | newtask | forktask | away-capsule
const view = computed(() => {
  const params = new URLSearchParams(window.location.search);
  return params.get("view") ?? "popup";
});
</script>

<template>
  <DevelopmentView v-if="DevelopmentView && view === 'development'" />
  <SettingsView v-else-if="view === 'settings'" />
  <SetupView v-else-if="view === 'setup'" />
  <HistoryView v-else-if="view === 'history'" />
  <AgentsView v-else-if="view === 'agents'" />
  <InterjectView v-else-if="view === 'interject'" />
  <TodosView v-else-if="view === 'todos'" />
  <NewTaskView v-else-if="view === 'newtask'" />
  <ForkTaskView v-else-if="view === 'forktask'" />
  <AwayCapsuleView v-else-if="view === 'away-capsule'" />
  <InboxFlightView v-else-if="view === 'popup-flight'" />
  <InboxMiniView v-else-if="view === 'popup-mini'" />
  <PopupInboxView v-else-if="view === 'popup-inbox'" />
  <PopupView v-else />
</template>
