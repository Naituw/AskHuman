import { emit } from "@tauri-apps/api/event";
import type { AskRequest, ConfirmRequest, DraftLoad, OptionItem, PopupInboxRequest, PopupInit, Question, TodoEntry } from "../lib/types";
import { installLiveMock, makeNote, PROJECT, type LiveParams } from "./requestPageLiveMock";
import { todoRefCommands, todoRefMessage } from "./todoRefMock";
import { agentRefCommands, agentRefMessage } from "./agentRefMock";

type Theme = "light" | "dark";
type Language = "zh" | "en";

const option = (text: string, recommended = false): OptionItem => ({ text, recommended });
const image = {
  path: "/tmp/baseline-migration.svg", name: "baseline-migration.svg", size: 500, isImage: true,
};
const imageWidth = 320;
const imageHeight = 200;
const imageUrl = "data:image/svg+xml," + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="${imageWidth}" height="${imageHeight}" viewBox="0 0 320 200">
  <rect width="320" height="200" fill="#173c4e"/>
  <path d="M0 168 102 53 181 150 244 79 320 168V200H0Z" fill="#66c4ab"/>
  <circle cx="238" cy="42" r="20" fill="#ffca6b"/>
</svg>`);

function requestFor(form: string, theme: Theme, lang: Language, createdAtMs: number, scenario: string | null, id = `baseline-${form}`) {
  const say = (zh: string, en: string) => lang === "zh" ? zh : en;
  const item = makeNote(1, { long: false, files: false });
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
  let popupEdit: PopupInit["popupEdit"];
  switch (form) {
    case "note":
      Object.assign(ask, {
        async: true, replyMode: "interject", single: true, selectOnly: true, annotatable: false, quickReply: false, quickReplies: [],
        message: { text: message.join("\n\n"), files: [] },
        questions: [{ message: "", predefinedOptions: [option(say("已收到", "Received"))] }],
      });
      break;
    case "question":
      if (scenario === "preview") ask.message = { text: message.join("\n\n"), files: [image] };
      if (scenario === "docked") ask.message.text = `${longMessage}\n\n${longMessage}`;
      // Links to todos in every state, backed by `todoRefMock.ts`.
      if (scenario === "todo-ref") ask.message.text = todoRefMessage(lang);
      // Links to all 7 Agent session brands × states + grouped `@` mention, backed by `agentRefMock.ts`.
      if (scenario === "agent-ref") ask.message.text = agentRefMessage(lang);
      break;
    case "question-escalated":
      ask.escalated = "asked";
      break;
    case "question-draft":
      break;
    case "question-dev":
    case "question-dev-profile":
      ask.message.development = {
        id: "baseline-verification", worktree: PROJECT, delivery: "local", relay: false,
        build: {
          version: 1, worktree: PROJECT, binary: `${PROJECT}/.askhuman-dev/bin/AskHuman`,
          sourceFingerprint: "baseline-source", binaryFingerprint: "baseline-binary",
          gitCommit: null, createdAtMs,
        },
        ...(form === "question-dev-profile" ? { testProfile: "baseline-profile" } : {}),
      };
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
    case "permission":
    case "confirm-warning": {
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
      if (form === "confirm-warning") {
        const path = `${PROJECT}/.git/config`;
        confirm.title = say("允许编辑文件？", "Allow this file edit?");
        confirm.context = [{ id: "tool", label: "Tool", value: "Edit", kind: "text" }];
        confirm.detail = { summary: path, bodyMd: "" };
        popupEdit = {
          agentKind: "claude", nativeTool: "Edit", workspace: PROJECT,
          operation: { type: "textReplace", path, oldText: "filemode = true", newText: "filemode = false", replaceAll: false },
          initialDiff: {
            requestId: id, snapshotStatus: "protected_path", files: [], totalFiles: 1,
            additions: 0, deletions: 0, omittedFiles: 0, omittedHunks: 0, omittedLines: 0, truncated: false,
          },
        };
      }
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
    ...(popupEdit ? { popupEdit } : {}),
  };
  return { request, init, todos: form === "whats-next" || form === "stop" ? todos : [] };
}

export function installBaselineMock(form: string, theme: Theme, lang: Language, createdAtMs: number, scenario: string | null) {
  const query = new URLSearchParams(location.search);
  const footerGeometry = query.has("footerGeometry");
  const sidebarProbe = footerGeometry && query.has("sidebar");
  const multi = form === "group" || form === "list";
  const mixed = form === "mixed";
  const split = form === "split";
  const mixedFlow = scenario === "multi-vertical-last" ? "vertical" : scenario === "multi-sequential-last" ? "sequential" : null;
  const { request, init, todos } = requestFor(mixedFlow ?? (multi || mixed || split ? "question" : form), theme, lang, createdAtMs, scenario,
    mixedFlow ? "baseline-question" : undefined);
  if (footerGeometry && request.interaction.type === "ask") {
    const ask = request.interaction.request;
    const strict = query.has("strictChoice");
    ask.selectOnly = strict;
    ask.single = strict;
    ask.annotatable = !strict;
    ask.message.text = lang === "zh" ? "回滚脚本已准备好。" : "The rollback script is ready.";
    ask.questions = ask.questions.slice(0, 2).map(q => ({
      ...q, predefinedOptions: [option(lang === "zh" ? "按计划发布" : "Release as planned")],
    }));
  }
  const noteCount = scenario === "group-3-filled" ? 3 : scenario === "mini" && theme === "light" && lang === "en" ? 1 : 2;
  const params: LiveParams = {
    n: noteCount, theme, long: scenario === "group-3-filled",
    files: scenario === "group-preview" || scenario === "group-edge-file-only" || scenario === "group-edge-narrow-preview",
    company: false, wake: scenario === "group-footer-wake" ? [2] : [],
  };
  const group = Array.from({ length: params.n }, (_, index) => {
    const item = makeNote(index + 1, params);
    if (item.interaction.type === "ask") {
      if (scenario === "group-reply-off") item.interaction.request.replyMode = "off";
      if ((scenario === "group-edge-file-only" && index === 1) || (scenario === "group-edge-quiet-no-tools" && index === 0)) {
        item.interaction.request.message.text = "";
      }
    }
    return { ...item, createdAtMs: createdAtMs - (params.n - index) * 40_000 };
  });
  const lone = {
    ...makeNote(90, params, "baseline-other-session"), createdAtMs: createdAtMs - 20_000,
    agentSessionTitle: "检查幂等键",
  };
  const question = { ...request, sequence: 0, agentSessionId: "baseline-question-session" };
  const splitPage = split ? splitItems(lang, params, group, request, theme, createdAtMs, scenario) : null;
  const items = splitPage ? splitPage.items
    : mixed ? mixedItems(lang, group, request, scenario, mixedFlow !== null, footerGeometry)
    : form === "group" ? group
    : scenario === "list-hidden-prepared" ? [question, lone]
    : form === "list" ? [question, ...group, lone] : sidebarProbe ? [request, lone] : [request];
  let revision = 0;
  let inboxAllocation: { sidebar: boolean; preview: boolean; collapsed?: { width: number; height: number } };
  function layout(frozen: boolean) {
    const { innerWidth: width, innerHeight: height } = window;
    const { sidebar, preview, collapsed } = inboxAllocation;
    const sidebarWidth = collapsed?.width ?? (sidebar ? footerGeometry || width < 900 ? 180 : 240 : 0);
    // Rebase the native canvas to the browser viewport, with the list at x=0.
    const left = sidebarWidth > 0 ? sidebarWidth + 6 : 0;
    const bodyWidth = width - left;
    const previewWidth = !preview ? 0 : scenario === "group-edge-narrow-preview" ? bodyWidth - 6 - 242 : Math.round(bodyWidth * 0.4);
    const mainWidth = bodyWidth - (preview ? previewWidth + 6 : 0);
    return {
      revision, sidebarWidth, sidebarPreferred: 240, mainWidth, mainHeight: height, previewWidth,
      frame: { x: 0, y: 0, width: collapsed?.width ?? width, height: collapsed?.height ?? height },
      canvas: { left, width, height, frozen }, limited: false, collapsed: !!collapsed,
    };
  }
  function previewLayout(args: unknown) {
    const { open, version } = args as { open: boolean; version: number };
    return {
      revision: version, side: open ? "right" : "closed",
      mainWidth: open ? window.innerWidth - Math.round(window.innerWidth * 0.4) - 6 : window.innerWidth,
      mainHeight: window.innerHeight,
    };
  }
  const draft: DraftLoad = {
    answers: [{ userInput: "先验证迁移，再扩大范围。", selectedOptions: [], images: [], files: [] }],
    annotations: [], missingImages: 0,
  };
  const warning = init.popupEdit?.initialDiff;

  installLiveMock(params, {
    items,
    commands: {
      ...(mixed || split || sidebarProbe ? { popup_init: (args: unknown) => {
        const { requestId } = args as { requestId: string };
        const item = items.find(item => item.requestId === requestId)!;
        if (scenario === "question-init-error" && requestId === request.requestId) {
          throw new Error(lang === "zh" ? "问题表单不可用" : "Question form unavailable");
        }
        return {
          ...init, interaction: item.interaction, agentSessionId: item.agentSessionId,
          agentSessionTitle: item.agentSessionTitle, createdAtMs: item.createdAtMs,
        };
      } } : !multi ? { popup_init: () => {
        if (scenario === "load") return new Promise(() => {});
        if (scenario === "error") throw new Error("Baseline initialization failed");
        return init;
      } } : {}),
      popup_inbox_layout: args => { revision++; inboxAllocation = args as typeof inboxAllocation; return layout(true); },
      popup_inbox_commit: () => layout(true),
      popup_inbox_finish: () => layout(false),
      todos_list: () => todos,
      popup_update_state: () => ({ available: false, pending: false }),
      popup_draft_claim: () => form === "question-draft" ? draft : null,
      popup_inbox_draft: () => null,
      popup_inbox_activate: () => null,
      popup_show_window: () => null,
      popup_preview_cancel_read: () => null,
      popup_preview_prepare: previewLayout,
      popup_preview_layout: previewLayout,
      popup_preview_thumbnail: () => scenario === "preview" ? imageUrl : null,
      popup_preview_native: () => null,
      attachments_exist: args => (args as { paths: string[] }).paths.map(() => true),
      file_icon_data_url: () => imageUrl,
      ...(warning ? { enrich_permission_diff: () => warning } : {}),
      ...(scenario === "preview" ? { popup_preview_read: (args: unknown) => {
        const read = args as { requestId: string; index: number; generation: number };
        return { ...read, content: { kind: "image", url: imageUrl, width: imageWidth, height: imageHeight } };
      } } : {}),
      ...(scenario === "list-hidden-prepared" || scenario === "group-edge-sent" ? { submit_popup: () => new Promise(() => {}) } : {}),
      ...(mixed && scenario === "sending" ? { submit_popup: (args: unknown) => {
        const { requestId } = args as { requestId: string };
        if (requestId === "n1") return null;
        if (requestId === "n2") return new Promise<void>(() => {});
        throw new Error(`Unexpected submission while N2 is held: ${requestId}`);
      } } : {}),
      ...(scenario === "todo-ref" ? todoRefCommands(lang) : {}),
      ...(scenario === "agent-ref" ? agentRefCommands(lang, init.agentSessionId ?? "") : {}),
      confirm_popup_ready: () => null,
      "plugin:window|set_focus": () => null,
    },
  });
  if (scenario === "submit-error") window.__ng.failing.set(request.requestId, "Baseline submission failed");
  if (scenario === "group-submit-error") window.__ng.failing.set("n1", "Baseline submission failed");
  if (scenario === "group-edge-waiting-error") {
    window.__ng.failing.set("n1", "连接中断，无法把这条留言交给代理。回复已保留，请检查会话是否仍在运行并重试。若问题持续，请重开会话后重新发出这段回复。".repeat(2));
  }
  Object.assign(window, { baselineEmit: emit });
  if (splitPage) Object.assign(window, { baselineArrive: () => {
    items.push(splitPage.arrival);
    return emit("popup-inbox-show", splitPage.arrival);
  } });
}

function splitItems(lang: Language, params: LiveParams, older: PopupInboxRequest[], question: PopupInboxRequest,
  theme: Theme, createdAtMs: number, scenario: string | null) {
  const page = mixedItems(lang, older, question, null, false, false);
  const after = [
    lang === "zh" ? "上线清单也已更新。" : "The rollout checklist is up to date.",
    lang === "zh" ? "下一批测试将在明早开始。" : "The next round of testing starts tomorrow.",
  ].map((body, index) => {
    const note = makeNote(index + 3, params);
    if (note.interaction.type !== "ask") throw new Error("Expected a baseline note");
    note.interaction.request.message.text = body;
    note.interaction.request.questions[0].predefinedOptions = [option(lang === "zh" ? "已收到" : "Received")];
    return { ...note, lang, sequence: index + 4, createdAtMs, agentSessionTitle: question.agentSessionTitle };
  });
  const next = requestFor("question", theme, lang, createdAtMs, null, "q2").request;
  next.sequence = 6;
  if (next.interaction.type !== "ask") throw new Error("Expected a follow-up question");
  next.interaction.request.message.text = lang === "zh" ? "上线清单已更新。" : "The rollout checklist has been updated.";
  next.interaction.request.questions = [{ message: lang === "zh" ? "下一批什么时候开始？" : "When should the next round start?", predefinedOptions: [] }];
  const absorbs = scenario === "q2-before" || scenario === "q2-after";
  return {
    items: absorbs ? after : [...page, ...after.slice(0, scenario === "newer-arrives" ? 0 : scenario === "late-single" ? 1 : 2)],
    arrival: absorbs ? next : after[0],
  };
}

function mixedItems(lang: Language, notes: PopupInboxRequest[], question: PopupInboxRequest, scenario: string | null, multi: boolean, footerGeometry: boolean) {
  const zh = lang === "zh";
  const bodies = zh
    ? ["回滚脚本已准备好。", "测试组已完成迁移验证。"]
    : ["The rollback script is ready.", "The test group verified the migration."];
  for (const [index, note] of notes.entries()) {
    if (note.interaction.type !== "ask") throw new Error("Expected a baseline note");
    const { request } = note.interaction;
    request.message.text = bodies[index];
    request.questions[0].predefinedOptions = [option(zh ? "已收到" : "Received")];
    note.lang = lang;
    note.agentSessionTitle = question.agentSessionTitle;
  }
  if (question.interaction.type !== "ask") throw new Error("Expected a baseline question");
  question.sequence = 3;
  const { request } = question.interaction;
  request.message.text = zh ? "回滚和验证都已就绪。" : "Rollback and validation are covered.";
  if (multi) request.questions = request.questions.slice(0, 2);
  else if (!footerGeometry) {
    request.questions = [{ message: zh ? "怎样发布新存储？" : "How should we release the new store?", predefinedOptions: [] }];
  }
  const items = [...notes, question];
  if (scenario) {
    const bystander = structuredClone(question);
    bystander.requestId = "b";
    bystander.sequence = 4;
    bystander.agentSessionId = "baseline-other-session";
    bystander.agentSessionTitle = zh ? "独立发布" : "Separate release";
    if (bystander.interaction.type !== "ask") throw new Error("Expected a separate question");
    bystander.interaction.request.id = "b";
    bystander.interaction.request.message.text = zh ? "什么时候发布另一个版本？" : "When should the other release go out?";
    if (scenario === "mini") bystander.interaction.request.questions[0].message = bystander.interaction.request.message.text;
    if (multi && !footerGeometry) return [bystander, ...items];
    items.push(bystander);
  }
  return items;
}
