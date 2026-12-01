import type { AskRequest, ConfirmRequest, OptionItem, PopupInboxRequest, PopupInit, Question, TodoEntry } from "../lib/types";
import { installLiveMock, makeNote, PROJECT } from "./noteGroupLiveMock";

type Theme = "light" | "dark";
type Language = "zh" | "en";

const option = (text: string, recommended = false): OptionItem => ({ text, recommended });

function requestFor(form: string, theme: Theme, lang: Language, createdAtMs: number) {
  const say = (zh: string, en: string) => lang === "zh" ? zh : en;
  const item = makeNote(1, { long: false, files: false });
  const id = `baseline-${form}`;
  const message = [
    say("### 会话存储迁移", "### Session storage migration"),
    say("测试环境已完成初次迁移。请确认如何发布这项改动，再把新配置交给下一批用户。", "The first migration passed in staging. Choose how to release the change before the new configuration reaches the next group of users."),
    say("- 保留尚未同步的草稿。\n- 记录迁移前后的会话数量。\n- 在加载失败时保留旧存储。", "- Keep drafts that have not synced.\n- Record the session count before and after migration.\n- Keep the old store if loading fails."),
    "```text\nstore_version = 2\nmigration_batch = 20\nkeep_legacy_store = true\n```",
    say("查看[迁移文档](https://example.com/session-migration)。", "See the [migration notes](https://example.com/session-migration)."),
  ];
  const longMessage = [
    ...message,
    ...Array.from({ length: 4 }, (_, index) => say(
      `**检查 ${index + 1}。** 打开一条仍有本地草稿的旧会话，确认能通过原入口读取往来消息和附件。记录失败原因，再考虑扩大测试范围。`,
      `**Check ${index + 1}.** Open an older session with a local draft and confirm that messages and attachments remain accessible through the same entry point. Record any failures before widening the rollout.`,
    )),
  ].join("\n\n");
  const choices = [
    option(say("先向测试组发布", "Release to the test group first"), true),
    option(say("本周向所有用户发布", "Release to everyone this week")),
    option(say("先保留旧存储", "Keep the old store for now")),
  ];
  const question: Question = { message: say("新存储应当怎样发布？", "How should we release the new store?"), predefinedOptions: choices };
  const questions = [
    question,
    { message: say("如果需要回滚，要保留哪些数据？", "Which data should we keep on rollback?"), predefinedOptions: choices },
    { message: say("何时检查发布结果？", "When should we check the rollout?"), predefinedOptions: choices },
  ];
  const todos: TodoEntry[] = [
    { id: "todo-migration-test", text: say("补上草稿迁移测试", "Add a draft migration test"), createdAtMs },
    { id: "todo-release-notes", text: say("更新发布说明", "Update the release notes"), createdAtMs },
  ];
  const todoOptions = todos.map(todo => ({
    ...option(say(`执行待办：${todo.text}`, `Run todo: ${todo.text}`)),
    todoId: todo.id, todoText: todo.text,
  }));
  const ask: AskRequest = {
    id, isMarkdown: true, selectOnly: false, single: false, outputFormat: "json",
    annotatable: true, quickReply: true,
    quickReplies: [say("继续", "Continue"), say("按推荐方案做", "Use the recommended option")],
    message: { text: longMessage, files: [] },
    questions: [question],
  };
  let interaction: PopupInboxRequest["interaction"] = { type: "ask", request: ask };
  let kind: PopupInboxRequest["kind"] = "ask";
  switch (form) {
    case "note":
      Object.assign(ask, {
        async: true, replyMode: "interject", single: true, selectOnly: true, annotatable: false, quickReply: false, quickReplies: [],
        message: { text: message.join("\n\n"), files: [] },
        questions: [{ message: "", predefinedOptions: [option(say("已收到", "Received"))] }],
      });
      break;
    case "question":
      break;
    case "strict":
      Object.assign(ask, { selectOnly: true, single: true, annotatable: false, quickReplies: [], message: { text: message.join("\n\n"), files: [] } });
      break;
    case "vertical":
    case "sequential":
      ask.questions = questions;
      break;
    case "whats-next":
      Object.assign(ask, {
        whatsNext: true, single: true, quickReplies: [], message: { text: message.join("\n\n"), files: [] },
        questions: [{ message: say("接下来做什么？", "What should we do next?"), predefinedOptions: [...todoOptions, option(say("结束本轮", "End this turn"))] }],
      });
      break;
    case "permission": {
      kind = "permission";
      const confirm: ConfirmRequest = {
        id, title: say("允许运行命令？", "Allow this command?"),
        context: [{ id: "cwd", label: say("工作目录", "Working directory"), value: PROJECT, kind: "path" }],
        detail: { summary: say("验证会话迁移", "Verify the session migration"), bodyMd: "```text\npnpm test -- session-migration\n```" },
        choices: [
          { id: "allow", label: say("允许一次", "Allow once"), description: "", role: "primary" },
          { id: "deny", label: say("拒绝", "Deny"), description: "", role: "destructive" },
        ],
        presentation: { type: "singleSelectSubmit", submitLabel: say("提交", "Submit") },
        dismissActionId: "deny", createdAtMs, expiresAtMs: createdAtMs + 86_400_000,
      };
      interaction = { type: "confirm", request: confirm };
      break;
    }
    case "stop":
      kind = "stop";
      Object.assign(ask, {
        todoQueue: true, single: true, quickReply: false, quickReplies: [], message: { text: message.join("\n\n"), files: [] },
        questions: [{
          message: say("Agent 准备结束本轮对话，接下来怎么做？", "The Agent is ready to end this turn. What should happen next?"),
          predefinedOptions: [...todoOptions, option(say("继续对话", "Continue conversation"), true), option(say("结束对话", "End conversation"))],
        }],
      });
      break;
    default:
      throw new Error(`Unknown popup baseline form: ${form}`);
  }

  const agentSessionTitle = say("迁移会话存储", "Migrate session storage");
  const request: PopupInboxRequest = { ...item, kind, interaction, requestId: id, lang, createdAtMs, agentSessionTitle };
  const init: PopupInit = {
    callerCwd: PROJECT, interaction, theme, alwaysOnTop: false, sourceName: item.source,
    project: PROJECT, projectName: "AskHuman", agentKind: item.agentKind, agentPid: 4242,
    agentConsoleSessionId: "baseline-session", agentSessionId: item.agentSessionId, agentSessionTitle,
    language: lang, speechLanguage: "auto", popupSubmitKey: "cmdEnter", verticalQuestions: form !== "sequential", createdAtMs,
  };
  return { request, init, todos: form === "whats-next" || form === "stop" ? todos : [] };
}

export function installBaselineMock(form: string, theme: Theme, lang: Language, createdAtMs: number) {
  const { request, init, todos } = requestFor(form, theme, lang, createdAtMs);
  let revision = 0;
  function layout(frozen: boolean) {
    const { innerWidth: width, innerHeight: height } = window;
    // An expanded one-request inbox has no sidebar. Rebase the native canvas to the visible window's origin.
    return {
      revision, sidebarWidth: 0, sidebarPreferred: 240, mainWidth: width, mainHeight: height, previewWidth: 0,
      frame: { x: 0, y: 0, width, height }, canvas: { left: 0, width, height, frozen }, limited: false, collapsed: false,
    };
  }

  installLiveMock({ n: 1, theme, long: false, files: false, company: false, wake: [] }, {
    items: [request],
    commands: {
      popup_init: () => init,
      popup_inbox_layout: () => { revision++; return layout(true); },
      popup_inbox_commit: () => layout(true),
      popup_inbox_finish: () => layout(false),
      todos_list: () => todos,
      popup_update_state: () => ({ available: false, pending: false }),
      popup_draft_claim: () => null,
      popup_inbox_draft: () => null,
      popup_inbox_activate: () => null,
      popup_show_window: () => null,
      popup_preview_cancel_read: () => null,
      confirm_popup_ready: () => null,
      "plugin:window|set_focus": () => null,
    },
  });
}
