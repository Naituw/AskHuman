// Mock-only backend for the "grouped notes" design prototype (docs/specs/agent-notes.md, decisions D25+). The real
// `PopupView` shows the newest note of a session, the real `InboxSidebar` lists the requests, and the real
// `MarkdownContent` draws the older notes; what the design adds (one list row for the session, the stack of cards,
// where a reply goes) is drawn around them by NotesPageFrame.vue. Nothing here ships.
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { AskRequest, PopupInboxRequest, PopupInit } from "../lib/types";

/**
 * `before` is today's popup (one row and one card per note); the others are the design. `page` is the page as it opens,
 * `editing` a reply being typed under the second note, `done` that reply finished (⌘↵ in the field) and waiting to be
 * sent, `two` two finished replies. `reply` and `pick` belong to the dock and inline variants.
 */
export type Scene = "before" | "page" | "editing" | "done" | "two" | "reply" | "pick" | "mini";
/** Where the reply is typed: one field at the bottom with a target chip, a quiet reply under each note that opens into
 *  a field, or a field under every note. */
export type Variant = "dock" | "ghost" | "inline";

export const SCENES: readonly Scene[] = ["before", "page", "editing", "done", "two", "reply", "pick", "mini"];

export interface GroupParams {
  scene: Scene;
  variant: Variant;
  theme: "light" | "dark";
  width: number;
  height: number;
}

export function readParams(search: string = location.search): GroupParams {
  const q = new URLSearchParams(search);
  const num = (key: string, fallback: number) => {
    const value = Number(q.get(key));
    return Number.isFinite(value) && value > 0 ? value : fallback;
  };
  const scene = q.get("scene") as Scene;
  return {
    scene: SCENES.includes(scene) ? scene : "page",
    variant: q.get("variant") === "dock" ? "dock" : q.get("variant") === "inline" ? "inline" : "ghost",
    theme: q.get("theme") === "dark" ? "dark" : "light",
    width: num("w", 580),
    height: num("h", 700),
  };
}

export const PROJECT = "/Users/emily/Developer/AskHuman";
export const SESSION = "重构配对接口的超时处理";

export interface ProtoNote {
  id: string;
  time: string;
  text: string;
}

/** Three notes one Agent session sent in a row, none acknowledged yet. */
export const NOTES: ProtoNote[] = [
  { id: "ng-1", time: "14:20", text: "收到，我先把 `PairingClient` 的超时分支梳理一遍，再回头看重试。" },
  {
    id: "ng-2",
    time: "14:26",
    text: [
      "梳理完了，超时分支是这样的：",
      "",
      "- 直接抛出 `TimeoutError`，没有经过 `retry()` 包装",
      "- 两周前为了避免重复扣费，自动重试被去掉了，只在幂等的 `GET` 上保留",
    ].join("\n"),
  },
  {
    id: "ng-3",
    time: "14:31",
    text: "结论：现在的行为是有意的，不是 bug。如果希望 `POST /pair` 也能重试，要先给它加幂等键。这是一个独立的改动，我先不动，这一轮收尾后再和你确认。",
  },
];

/** What the user typed against the second note, for the scenes that show a reply. */
export const REPLY_TEXT = "幂等键大概要改几处？如果不多，这一轮顺手做掉吧。";
/** And against the first, for the scene with two replies. */
export const FIRST_REPLY = "先别动重试，只看超时这一段。";
/** The annotation the reply scenes carry: a passage of the second note and what the user wrote against it. */
export const ANNOTATION = { phrase: "两周前为了避免重复扣费", text: "是哪个提交去掉的？想看下当时的讨论。" };

// A note the Agent did not wait on: `async` marks it, `replyMode` says the Agent takes a reply as an interjection. On the
// wire it still carries the one question with the single option "Received" (a build that knows notes hides it).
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

function initPayload(params: GroupParams): PopupInit {
  const newest = NOTES[NOTES.length - 1];
  return {
    callerCwd: PROJECT,
    interaction: { type: "ask", request: noteRequest(newest.id, newest.text) },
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
    verticalQuestions: false,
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

const OTHERS: Row[] = [
  { id: "ng-q1", project: PROJECT, kind: "ask", agent: "claude", session: "修复登录页样式", title: "要采用哪种修复方式？" },
  { id: "ng-n9", project: PROJECT, kind: "note", agent: "cursor", session: "发布前检查清单", title: "单测补完了，另外发现两处无关的告警，已记进待办" },
  { id: "ng-q2", project: "/Users/emily/Developer/website", kind: "ask", agent: "cursor", session: "首页改版", title: "选择首页的内容布局" },
];

function firstLine(text: string): string {
  return text.split("\n")[0];
}

/**
 * The rows of the Sidebar. Today every note is a row; with the design one row stands for the session's notes (the
 * newest one's text is its title), and the frame decorates it (the "×3" tag and the stack under it).
 */
export function sidebarRequests(grouped: boolean): PopupInboxRequest[] {
  const base = Date.now() - 8 * 60 * 1000;
  const rows: Row[] = [];
  const mine = (note: ProtoNote): Row => ({
    id: note.id,
    project: PROJECT,
    kind: "note",
    agent: "codex",
    session: SESSION,
    title: firstLine(note.text),
  });
  if (grouped) rows.push(mine(NOTES[NOTES.length - 1]));
  else for (const note of NOTES) rows.push(mine(note));
  rows.push(...OTHERS);
  return rows.map((row, n) => {
    const request: AskRequest =
      row.kind === "note"
        ? noteRequest(row.id, row.title)
        : {
            id: row.id,
            isMarkdown: true,
            message: { text: "", files: [] },
            questions: [{ message: row.title, predefinedOptions: [] }],
            selectOnly: false,
            single: false,
            outputFormat: "text",
          };
    return {
      requestId: row.id,
      sequence: n + 1,
      interaction: { type: "ask", request },
      project: row.project,
      source: row.agent,
      lang: "zh",
      agentKind: row.agent,
      agentSessionTitle: row.session,
      createdAtMs: base + (n + 1) * 40_000,
      kind: row.kind as PopupInboxRequest["kind"],
    };
  });
}

/** Install the mock backend before the popup mounts. */
export function installMock(params: GroupParams): void {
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
