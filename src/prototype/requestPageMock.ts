// Mock-only backend for the "one page for a session's requests" design prototype (docs/specs/request-page.md). The real
// `PopupView` shows the session's newest request (here a question), the real `InboxSidebar` lists the requests (with the
// session's three as one folded row), and the real `MarkdownContent` draws the older notes; what the design adds (the
// stack of note cards above the question, the card heads, where a reply goes) is drawn around them by RequestPageFrame.vue.
// Nothing here ships.
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { AskRequest, PopupInboxRequest, PopupInit } from "../lib/types";
import type { NoteGroup } from "../views/popup/noteGroups";

/**
 * `before` is today's popup: one row per request and the question's page alone. The others are the design: `page` is the
 * page as it opens, `editing` a reply being typed under the second note, `ready` that reply finished (⌘↵ in the field)
 * and an answer chosen, so that Send is the one thing left to press, `mini` the small window's list.
 */
export type Scene = "before" | "page" | "editing" | "ready" | "mini";
export const SCENES: readonly Scene[] = ["before", "page", "editing", "ready", "mini"];

export interface PageParams {
  scene: Scene;
  theme: "light" | "dark";
  width: number;
  height: number;
}

export function readParams(search: string = location.search): PageParams {
  const q = new URLSearchParams(search);
  const num = (key: string, fallback: number) => {
    const value = Number(q.get(key));
    return Number.isFinite(value) && value > 0 ? value : fallback;
  };
  const scene = q.get("scene") as Scene;
  return {
    scene: SCENES.includes(scene) ? scene : "page",
    theme: q.get("theme") === "dark" ? "dark" : "light",
    width: num("w", 600),
    height: num("h", 760),
  };
}

export const PROJECT = "/Users/emily/Developer/AskHuman";
export const SESSION = "重构配对接口的超时处理";

export interface ProtoNote {
  id: string;
  time: string;
  text: string;
}

/** The two notes the Agent left before it asked. */
export const NOTES: ProtoNote[] = [
  { id: "rp-1", time: "14:20", text: "收到，我先把 `PairingClient` 的超时分支梳理一遍，再回头看重试。" },
  {
    id: "rp-2",
    time: "14:26",
    text: [
      "梳理完了，超时分支是这样的：",
      "",
      "- 直接抛出 `TimeoutError`，没有经过 `retry()` 包装",
      "- 两周前为了避免重复扣费，自动重试被去掉了，只在幂等的 `GET` 上保留",
    ].join("\n"),
  },
];

/** Then it asked: the request the window is showing. */
export const QUESTION = {
  id: "rp-3",
  time: "14:31",
  message: [
    "结论：现在的行为是有意的，不是 bug。",
    "",
    "如果希望 `POST /pair` 也能在超时后重试，要先给它加幂等键，否则重试可能重复扣费。这是一个独立的改动，涉及客户端与服务端各一处。",
  ].join("\n"),
  ask: "要现在加幂等键吗？",
  options: ["加，这一轮一起做掉", "加，但单独开一个改动", "先不加，保持现状"],
};

/** What the user typed against the second note, for the scenes that show a reply. */
export const REPLY_TEXT = "去掉重试的是哪个提交？想看下当时的讨论。";

const OPTION = (text: string, recommended = false) => ({ text, recommended });

function noteRequest(id: string, text: string): AskRequest {
  return {
    id,
    isMarkdown: true,
    message: { text, files: [] },
    questions: [{ message: "", predefinedOptions: [{ text: "已收到", recommended: false }] }],
    async: true,
    replyMode: "interject",
    selectOnly: true,
    single: true,
    outputFormat: "json",
    quickReply: false,
    annotatable: false,
  };
}

function questionRequest(): AskRequest {
  return {
    id: QUESTION.id,
    isMarkdown: true,
    message: { text: QUESTION.message, files: [] },
    questions: [{ message: QUESTION.ask, predefinedOptions: QUESTION.options.map((text, i) => OPTION(text, i === 0)) }],
    selectOnly: false,
    single: false,
    outputFormat: "text",
    annotatable: true,
  };
}

function initPayload(params: PageParams): PopupInit {
  return {
    callerCwd: PROJECT,
    interaction: { type: "ask", request: questionRequest() },
    theme: params.theme,
    alwaysOnTop: false,
    sourceName: "Codex",
    project: PROJECT,
    projectName: "AskHuman",
    agentKind: "codex",
    agentPid: 4242,
    agentConsoleSessionId: "proto-session",
    agentSessionId: "019d3a52-7c1e-7e41-b9a8-3f6a0c2d9e10",
    agentSessionTitle: SESSION,
    language: "zh",
    speechLanguage: "auto",
    speechShortcut: "",
    popupSubmitKey: "cmdEnter",
    verticalQuestions: true,
    perf: false,
    perfAutodismiss: false,
    warm: false,
    createdAtMs: Date.now() - 60 * 1000,
  };
}

type Row = {
  id: string;
  project: string;
  kind: "ask" | "note";
  agent: "codex" | "claude" | "cursor";
  session: string;
  title: string;
};

const MINE = (id: string, kind: "ask" | "note", title: string): Row => ({ id, project: PROJECT, kind, agent: "codex", session: SESSION, title });
const OTHERS: Row[] = [
  { id: "rp-q1", project: PROJECT, kind: "ask", agent: "claude", session: "修复登录页样式", title: "要采用哪种修复方式？" },
  { id: "rp-n9", project: PROJECT, kind: "note", agent: "cursor", session: "发布前检查清单", title: "单测补完了，另外发现两处无关的告警，已记进待办" },
  { id: "rp-q2", project: "/Users/emily/Developer/website", kind: "ask", agent: "cursor", session: "首页改版", title: "选择首页的内容布局" },
];

const firstLine = (text: string) => text.split("\n")[0];

/** Every pending request of the window, the session's three first (they are the same with the design or without it). */
export function sidebarRequests(): PopupInboxRequest[] {
  const base = Date.now() - 8 * 60 * 1000;
  const rows: Row[] = [
    ...NOTES.map((note) => MINE(note.id, "note", firstLine(note.text))),
    MINE(QUESTION.id, "ask", QUESTION.ask),
    ...OTHERS,
  ];
  return rows.map((row, n) => {
    const request: AskRequest =
      row.id === QUESTION.id
        ? questionRequest()
        : row.kind === "note"
          ? noteRequest(row.id, row.title)
          : { id: row.id, isMarkdown: true, message: { text: "", files: [] }, questions: [{ message: row.title, predefinedOptions: [] }], selectOnly: false, single: false, outputFormat: "text" };
    return {
      requestId: row.id,
      sequence: n + 1,
      interaction: { type: "ask", request },
      project: row.project,
      source: row.agent,
      lang: "zh",
      agentKind: row.agent,
      agentSessionId: row.session === SESSION ? "019d3a52-7c1e-7e41-b9a8-3f6a0c2d9e10" : undefined,
      agentSessionTitle: row.session,
      createdAtMs: base + (n + 1) * 40_000,
      kind: row.kind === "note" ? undefined : "ask",
    };
  });
}

/** The session's requests that the design folds into one row: the two notes and the question, oldest first. */
export const PAGE_GROUP: NoteGroup = { key: "rp-session", anchor: NOTES[0].id, members: [...NOTES.map((note) => note.id), QUESTION.id] };

/** Install the mock backend before the popup mounts. */
export function installMock(params: PageParams): void {
  mockWindows("main");
  mockIPC((cmd) => {
    switch (cmd) {
      case "popup_init":
        return initPayload(params);
      case "popup_agent_terminal":
        return "apple-terminal";
      case "popup_agent_resolved":
        return { kind: "codex", pid: 4242, launchId: null };
      case "popup_agent_info":
        return {
          model: "gpt-5.5",
          reasoning: "high",
          context: { usedTokens: 106_000, windowTokens: 200_000, remainingPercent: 50, estimated: false },
          reportedAt: Math.floor(Date.now() / 1000) - 40,
        };
      case "popup_project_info":
        return { branch: "main", detached: false, worktree: null, changes: { total: 3, staged: 1, unstaged: 2, untracked: 0 } };
      case "todos_list":
        return [];
      case "popup_setup_hint":
        return null;
      default:
        return null;
    }
  }, { shouldMockEvents: true });
}
