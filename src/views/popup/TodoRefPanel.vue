<script setup lang="ts">
// The todo a message refers to, beside the message (element `todo-ref` of docs/message-elements.json): its words,
// attachments and thread, which can be written on right here. A finished todo is shown as it was and cannot be
// written on; nor can one of another project than the message's (docs/specs/todo-collaboration.md I12): it is
// there to read, and "open in the todo window" goes to its own project. The panel reads the todo by id and
// follows `todos-updated`; it keeps nothing of its own.
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { widenLocaleToFull } from "../../i18n";
import { openTodos, todosGetRef } from "../../lib/ipc";
import { primaryShortcutLabel } from "../../lib/platform";
import { absoluteTimeLabel, relativeTimeLabel } from "../../lib/relativeTime";
import type { TodoDoneEntry, TodoEntry, TodoRefDetail } from "../../lib/types";
import TodoAttachmentList from "../todos/TodoAttachmentList.vue";
import TodoThreadPanel from "../todos/TodoThreadPanel.vue";

const props = defineProps<{
  id: string;
  /** The project of the message that names the todo; empty when the host cannot tell. */
  ownerProject?: string;
  submitWithBareEnter: boolean;
}>();
const { t, locale } = useI18n();

type Phase = "loading" | "ready" | "missing";
const phase = ref<Phase>("loading");
const detail = ref<TodoRefDetail | null>(null);
/** The thread's words live in the full catalog; the popup's own does not carry them. */
const stringsReady = ref(false);
let disposed = false;
let reads = 0;
let unlisten: UnlistenFn | undefined;

async function load(): Promise<void> {
  const mine = ++reads;
  try {
    const found = await todosGetRef(props.id, props.ownerProject);
    if (disposed || mine !== reads) return;
    detail.value = found;
    phase.value = found && (found.pending || found.done) ? "ready" : "missing";
  } catch (err) {
    console.warn("todo reference read failed", err);
    // A read that fails once must not blank a panel that has something to show.
    if (disposed || mine !== reads) return;
    if (!detail.value) phase.value = "missing";
  }
}

onMounted(() => {
  void widenLocaleToFull(locale.value)
    .catch((err) => console.warn("full locale load failed", err))
    .finally(() => {
      if (!disposed) stringsReady.value = true;
    });
  void load();
  void listen("todos-updated", () => void load()).then((off) => {
    if (disposed) off();
    else unlisten = off;
  });
});
onBeforeUnmount(() => {
  disposed = true;
  unlisten?.();
});
watch(
  () => [props.id, props.ownerProject],
  () => {
    detail.value = null;
    phase.value = "loading";
    void load();
  },
);

/** The todo as the thread panel takes it; a finished one is turned into the same shape. */
const entry = computed<TodoEntry | null>(() => {
  const found = detail.value;
  if (found?.pending) return found.pending;
  const done = found?.done;
  if (!done) return null;
  return {
    id: done.id,
    text: done.text,
    createdAtMs: done.createdAtMs,
    agentKind: done.agentKind,
    attachments: done.attachments ?? [],
    thread: done.thread ?? [],
    claim: null,
    reminderOnly: false,
    waiting: null,
  };
});
const done = computed<TodoDoneEntry | null>(() =>
  detail.value && !detail.value.pending ? (detail.value.done ?? null) : null,
);

function agentLabel(kind?: string | null): string {
  if (!kind) return "";
  const key = `agents.kind.${kind}`;
  const label = t(key);
  return label === key ? kind : label;
}
function relativeTime(ms: number): string {
  return relativeTimeLabel(ms, t, locale.value);
}
const claimLabel = computed(() => {
  const claim = entry.value?.claim;
  if (!claim || claim.leaseUntilMs <= Date.now()) return null;
  return t("popup.todos.claimedBy", { agent: agentLabel(claim.agentKind) || claim.agentKind });
});
const doneNote = computed(() => {
  const finished = done.value;
  if (!finished) return "";
  const when = relativeTime(finished.doneAtMs);
  const who =
    finished.doneHow === "agent" && finished.doneBy
      ? t("todosWin.doneByAgent", { agent: agentLabel(finished.doneBy) })
      : finished.doneHow === "dispatched"
        ? t("todosWin.doneDispatched")
        : "";
  return who ? t("popup.todoRef.doneBy", { who, when }) : t("popup.todoRef.done", { when });
});
const submitKeyLabel = computed(() => (props.submitWithBareEnter ? "↵" : primaryShortcutLabel("enter")));
/** The todo sits under another project than the message that names it: it is read here, not written on. */
const elsewhere = computed(
  () => !!props.ownerProject && !!detail.value?.project && detail.value.project !== props.ownerProject,
);
const projectName = computed(() => {
  const project = detail.value?.project ?? "";
  return project.split(/[\\/]/).filter(Boolean).pop() ?? project;
});

function openInTodos(project: string, id: string): void {
  void openTodos(project, id).catch((err) => console.warn("open todos failed", err));
}
</script>

<template>
  <!-- A paste here is for the note being written: the popup's own paste (an image for the answer) stays out of it. -->
  <div class="todo-ref-panel" data-testid="todo-ref-panel" @paste.stop>
    <p v-if="phase === 'loading' || !stringsReady" class="todo-ref-status" role="status">{{ t("common.loading") }}</p>
    <div v-else-if="phase === 'missing' || !entry || !detail" class="todo-ref-status" role="status">
      <strong>{{ t("common.todoRef.gone") }}</strong>
      <p>{{ t("popup.todoRef.goneHint") }}</p>
    </div>
    <TodoThreadPanel
      v-else
      embedded
      :readonly="!!done || elsewhere"
      :project="detail.project"
      :entry="entry"
      :text-max="detail.threadTextMax"
      :submit-with-bare-enter="submitWithBareEnter"
      :submit-key-label="submitKeyLabel"
      :claim-label="claimLabel"
      :agent-label="agentLabel"
      :relative-time="relativeTime"
      :absolute-time="absoluteTimeLabel"
      @changed="load"
    >
      <template #actions>
        <button type="button" class="todo-ref-open" @click.stop="openInTodos(detail.project, entry.id)">
          {{ t("popup.todoRef.openInTodos") }}
        </button>
      </template>
      <template #before>
        <p v-if="elsewhere" class="todo-ref-elsewhere" data-testid="todo-ref-elsewhere">
          {{ t("popup.todoRef.elsewhere", { project: projectName }) }}
        </p>
        <p v-if="done" class="todo-ref-done" data-testid="todo-ref-done">{{ doneNote }}</p>
        <TodoAttachmentList
          v-if="entry.attachments?.length"
          :project="detail.project"
          :todo-id="entry.id"
          :attachments="entry.attachments"
        />
      </template>
    </TodoThreadPanel>
  </div>
</template>

<style scoped>
.todo-ref-panel {
  flex: 1 1 auto;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
.todo-ref-status {
  margin: 0;
  padding: 24px 16px;
  color: var(--text-secondary);
  font-size: 13px;
  text-align: center;
}
.todo-ref-status p {
  margin: 6px 0 0;
}
.todo-ref-done,
.todo-ref-elsewhere {
  margin: 0 0 8px;
  color: var(--text-secondary);
  font-size: 12px;
}
.todo-ref-open {
  flex: none;
  align-self: flex-start;
  height: 24px;
  padding: 0 8px;
  border: 1px solid var(--control-border);
  border-radius: var(--radius-sm);
  background: var(--control-bg);
  color: var(--text-primary);
  font-size: 12px;
  white-space: nowrap;
  cursor: pointer;
}
.todo-ref-open:hover {
  background: var(--control-hover-bg);
}
.todo-ref-open:focus-visible {
  outline: none;
  box-shadow: var(--focus-ring);
}
</style>
