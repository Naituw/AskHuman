// Mock backend for the popup baseline scenario `todo-ref`: a message that refers to five todos in every state a
// chip shows, with writes that really change them, so the right-hand panel can be tried in a plain browser.
import { emit } from "@tauri-apps/api/event";
import { PROJECT } from "./requestPageLiveMock";
import type {
  TodoActor,
  TodoDoneEntry,
  TodoEntry,
  TodoRefDetail,
  TodoRefState,
  TodoRefStateEntry,
  TodoThreadItem,
} from "../lib/types";

type Language = "zh" | "en";
type Handlers = Record<string, (args: unknown) => unknown>;

/** The project of the scenario's popup: its todos are the popup's own, so the panel lets them be written on. */
export const TODO_REF_PROJECT = PROJECT;
const AGENT: TodoActor = { kind: "agent", agentKind: "cursor" };
const HUMAN: TodoActor = { kind: "human" };

/** The message the scenario shows: one link to each todo, in the order of the states a chip can have. */
export function todoRefMessage(lang: Language): string {
  return lang === "zh"
    ? [
        "### 会话存储迁移",
        "测试环境已完成初次迁移，下面几条待办和这次发布有关：",
        "- [补上草稿迁移测试](askhuman://todo/todo-migration)：已有 Agent 在做",
        "- [更新发布说明](askhuman://todo/todo-release)：有一个问题等你回复",
        "- [侧边栏路径省略](askhuman://todo/todo-sidebar)：还没人认领",
        "- [清理旧迁移脚本](askhuman://todo/todo-done)：已经完成",
        "- [已删除的待办](askhuman://todo/todo-missing)：找不到",
        "也可以直接点击句中的 [发布说明](askhuman://todo/todo-release) 查看它的讨论。",
      ].join("\n\n")
    : [
        "### Session storage migration",
        "The first migration passed in staging. These todos belong to this release:",
        "- [Add a draft migration test](askhuman://todo/todo-migration): an Agent is on it",
        "- [Update the release notes](askhuman://todo/todo-release): one question waits for you",
        "- [Elide long sidebar paths](askhuman://todo/todo-sidebar): nobody has claimed it",
        "- [Remove the old migration script](askhuman://todo/todo-done): finished",
        "- [A deleted todo](askhuman://todo/todo-missing): not found",
        "Or click the [release notes](askhuman://todo/todo-release) in the middle of a sentence to read its discussion.",
      ].join("\n\n");
}

export function todoRefCommands(lang: Language): Handlers {
  const say = (zh: string, en: string) => (lang === "zh" ? zh : en);
  const hour = 3_600_000;
  const now = () => Date.now();

  const note = (id: string, by: TodoActor, text: string, agoMs: number): TodoThreadItem => ({
    kind: "note", id, atMs: now() - agoMs, by, text, files: [],
  });
  const pending = new Map<string, TodoEntry>();
  const done = new Map<string, TodoDoneEntry>();

  pending.set("todo-migration", {
    id: "todo-migration",
    text: say("补上草稿迁移测试", "Add a draft migration test"),
    createdAtMs: now() - 5 * hour,
    agentKind: "cursor",
    claim: { agentKind: "cursor", leaseUntilMs: now() + 2 * hour },
    thread: [note("m1", AGENT, say("已开始：先覆盖尚未同步的草稿。", "Started: covering drafts that have not synced first."), 20 * 60_000)],
  });
  const question: TodoThreadItem = {
    kind: "question", id: "r2", atMs: now() - 40 * 60_000, by: AGENT,
    question: say("发布说明里要不要单独列出破坏性变更？", "Should the release notes list breaking changes on their own?"),
    options: [
      { text: say("单独列出", "List them on their own"), recommended: true },
      { text: say("并入各条目", "Fold them into each entry"), recommended: false },
    ],
    answer: null,
  };
  pending.set("todo-release", {
    id: "todo-release",
    text: say("更新发布说明", "Update the release notes"),
    createdAtMs: now() - 26 * hour,
    thread: [note("r1", HUMAN, say("别忘了迁移的回滚步骤。", "Don't forget the rollback steps."), 50 * 60_000), question],
  });
  pending.set("todo-sidebar", {
    id: "todo-sidebar",
    text: say("把侧边栏的长路径改成中间省略，而不是截断结尾。这样项目名和深层目录都还看得见。", "Elide long sidebar paths in the middle instead of cutting the end, so the project name and the deep folder both stay visible."),
    createdAtMs: now() - 2 * hour,
    thread: [],
  });
  done.set("todo-done", {
    id: "todo-done",
    text: say("清理旧的迁移脚本", "Remove the old migration script"),
    createdAtMs: now() - 70 * hour,
    doneAtMs: now() - 3 * hour,
    doneBy: "cursor",
    doneHow: "agent",
    thread: [note("d1", AGENT, say("已删除 scripts/migrate-v1.sh，并更新了引用它的文档。", "Deleted scripts/migrate-v1.sh and updated the docs that mentioned it."), 3 * hour)],
  });

  function withWaiting(entry: TodoEntry): TodoEntry {
    const open = (entry.thread ?? []).filter((item) => item.kind === "question" && !item.answer);
    const first = open[0];
    return {
      ...entry,
      waiting: first && first.kind === "question"
        ? { itemId: first.id, askedAtMs: first.atMs, question: first.question, open: open.length }
        : null,
    };
  }
  function stateOf(id: string): TodoRefState {
    const entry = pending.get(id);
    if (entry) {
      const shown = withWaiting(entry);
      return shown.waiting ? "waiting" : shown.claim ? "claimed" : "pending";
    }
    return done.has(id) ? "done" : "gone";
  }
  const touched = () => void emit("todos-updated");

  return {
    // The project's queue: what the reply box offers when an `@` is typed.
    todos_list: () => [...pending.values()].map(withWaiting),
    todos_ref_states: (args) => {
      const { ids } = args as { ids: string[] };
      return ids.map((id): TodoRefStateEntry => ({
        id, state: stateOf(id), project: stateOf(id) === "gone" ? "" : TODO_REF_PROJECT,
      }));
    },
    todos_get_ref: (args) => {
      const { id } = args as { id: string };
      const entry = pending.get(id);
      const finished = done.get(id);
      if (!entry && !finished) return null;
      return {
        project: TODO_REF_PROJECT,
        pending: entry ? withWaiting(entry) : null,
        done: finished ?? null,
        threadTextMax: 4000,
      } satisfies TodoRefDetail;
    },
    todos_note: (args) => {
      const { id, text } = args as { id: string; text: string };
      const entry = pending.get(id);
      if (!entry) throw new Error("no such todo");
      entry.thread = [...(entry.thread ?? []), note(`h${now()}`, HUMAN, text, 0)];
      touched();
      return withWaiting(entry);
    },
    todos_answer: (args) => {
      const { id, itemId, selected, text } = args as { id: string; itemId: string; selected: string[]; text: string | null };
      const entry = pending.get(id);
      if (!entry) throw new Error("no such todo");
      entry.thread = (entry.thread ?? []).map((item) =>
        item.kind === "question" && item.id === itemId
          ? { ...item, answer: { atMs: now(), by: HUMAN, selected, text } }
          : item,
      );
      touched();
      return null;
    },
    todos_thread_remove: (args) => {
      const { id, itemId } = args as { id: string; itemId: string };
      const entry = pending.get(id);
      if (!entry) return false;
      entry.thread = (entry.thread ?? []).filter((item) => item.id !== itemId);
      touched();
      return true;
    },
    open_todos: (args) => {
      const { dir, todo } = args as { dir: string | null; todo?: string };
      Object.assign(window, { openedTodos: dir, openedTodoId: todo });
      return null;
    },
    todo_attachment_thumbnail: () => null,
  };
}
