// Mock backend for the README hero screenshots. Like annotationsMock.ts it lets the product's own window run in a plain
// browser: here the persistent inbox window (`PopupInboxView` with `persistent: true`: the Sidebar with requests from
// different Agents, and the open request beside it). The open request is an Agent-style report (English or Chinese,
// `?lang=`) that exercises what the README promises: an inline image, inline code, a recommended answer and notes
// written on the message. Nothing here ships; the screenshots are the only output.
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { AskRequest, PopupInboxRequest, PopupInit } from "../lib/types";
import { readParams as readBase, type FrameParams } from "./replyMenuMock";

export type Lang = "en" | "zh";
export interface HeroParams extends FrameParams {
  lang: Lang;
}

/** `w` and `h` are the size of the whole window, Sidebar included. */
export function readParams(search: string = location.search): HeroParams {
  const q = new URLSearchParams(search);
  const size = (key: string, fallback: number) => {
    const value = Number(q.get(key));
    return Number.isFinite(value) && value > 0 ? value : fallback;
  };
  return { ...readBase(search), width: size("w", 1000), height: size("h", 640), lang: q.get("lang") === "zh" ? "zh" : "en" };
}

type AgentKind = "claude" | "codex" | "cursor" | "grok" | "antigravity" | "pi";

/** A request waiting in the Sidebar beside the one that is open. */
interface Other {
  agent: AgentKind;
  project: string;
  session: string;
  question: string;
  options: [string, string];
}

interface Copy {
  sessionTitle: string;
  intro: string;
  outro: string;
  question: string;
  options: [string, string];
  chart: { title: string; subtitle: string; lru: string; redis: string; alt: string };
  /** Passages of the message that carry a note, and the notes. */
  notes: [{ phrase: string; text: string }, { phrase: string; text: string }];
  /** The other requests in the Sidebar, in the order they arrived. */
  others: [Other, Other, Other, Other, Other];
}

const COPY: Record<Lang, Copy> = {
  en: {
    sessionTitle: "Add rate limiting to the API",
    intro:
      "`RateLimiter` is in and the tests pass. One decision before I merge: **where to keep the counters**.",
    outro: "Redis adds a network hop, but without it each replica enforces its own limit, so a limit of 100 quietly becomes 400 behind four replicas.",
    question: "Which store should I use?",
    options: ["Redis, shared across replicas", "In-process LRU"],
    chart: { title: "p99 request latency", subtitle: "staging · 10,000 requests · lower is better", lru: "In-process LRU", redis: "Redis", alt: "p99 request latency by store" },
    notes: [
      { phrase: "each replica enforces its own limit", text: "Do we have sticky sessions?" },
      { phrase: "four replicas", text: "We run six in prod, not four." },
    ],
    others: [
      { agent: "codex", project: "acme-api", session: "Migrate the users table", question: "Run the migration?", options: ["Run it", "Wait"] },
      { agent: "cursor", project: "acme-web", session: "Fix the flaky checkout test", question: "Retry or quarantine?", options: ["Retry", "Quarantine"] },
      { agent: "grok", project: "acme-web", session: "Update the build tooling", question: "Merge the upgrade?", options: ["Merge", "Hold"] },
      { agent: "antigravity", project: "docs", session: "Draft the 2.4 release notes", question: "Which tone to use?", options: ["Formal", "Casual"] },
      { agent: "pi", project: "docs", session: "Tidy up the changelog", question: "Drop the old entries?", options: ["Drop", "Keep"] },
    ],
  },
  zh: {
    sessionTitle: "为 API 添加限流",
    intro: "`RateLimiter` 已接入，测试全部通过。合并前需要你定一件事：**计数器放在哪里**。",
    outro: "Redis 多一次网络往返，但没有它的话，每个副本各自限流：限额 100 在 4 个副本后面会悄悄变成 400，而且不会有任何报错。",
    question: "计数器用哪种存储？",
    options: ["Redis，多副本共享", "进程内 LRU"],
    chart: { title: "p99 请求延迟", subtitle: "staging · 10,000 次请求 · 越低越好", lru: "进程内 LRU", redis: "Redis", alt: "两种存储的 p99 请求延迟" },
    notes: [
      { phrase: "每个副本各自限流", text: "有做会话粘滞吗？" },
      { phrase: "4 个副本", text: "线上是 6 个副本，不是 4 个。" },
    ],
    others: [
      { agent: "codex", project: "acme-api", session: "迁移 users 表", question: "要执行迁移吗？", options: ["执行", "等一等"] },
      { agent: "cursor", project: "acme-web", session: "修复结算页的不稳定测试", question: "重试还是隔离？", options: ["重试", "隔离"] },
      { agent: "grok", project: "acme-web", session: "升级构建工具", question: "要合并这次升级吗？", options: ["合并", "暂缓"] },
      { agent: "antigravity", project: "docs", session: "撰写 2.4 发布说明", question: "用什么语气？", options: ["正式", "轻松"] },
      { agent: "pi", project: "docs", session: "整理更新日志", question: "要删掉旧条目吗？", options: ["删掉", "保留"] },
    ],
  },
};

export function notesFor(lang: Lang): Copy["notes"] {
  return COPY[lang].notes;
}

const ROOT = "/Users/emily/Developer";
const PROJECT = `${ROOT}/acme-api`;
// The Markdown names a path inside the project, as an agent would; the mock serves the same picture for it.
const CHART_PATH = `${PROJECT}/docs/latency.svg`;
const CHART_SIZE = { width: 688, height: 104 };
const AGENT_NAMES: Record<AgentKind, string> = {
  claude: "Claude Code", codex: "Codex", cursor: "Cursor", grok: "Grok", antigravity: "Antigravity", pi: "Pi",
};

/** The latency chart an agent would have drawn, as an SVG data URL in the popup's own light or dark palette. */
function chartUrl(theme: "light" | "dark", text: Copy["chart"]): string {
  const c =
    theme === "dark"
      ? { card: "#1c1c1f", stroke: "#38383d", title: "#f2f2f5", muted: "#8e8e96", label: "#b4b4bc", lru: "#5d6b8a", redis: "#4c8dff" }
      : { card: "#ffffff", stroke: "#e3e5ea", title: "#1d1d1f", muted: "#86868b", label: "#515154", lru: "#a8b8d8", redis: "#3b82f6" };
  const { width: w, height: h } = CHART_SIZE;
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}" font-family="-apple-system, BlinkMacSystemFont, 'SF Pro Text', 'PingFang SC', 'Helvetica Neue', Arial, sans-serif">
  <rect x="0.5" y="0.5" width="${w - 1}" height="${h - 1}" rx="10" fill="${c.card}" stroke="${c.stroke}"/>
  <text x="18" y="25" font-size="12" font-weight="600" fill="${c.title}">${text.title}</text>
  <text x="18" y="41" font-size="11" fill="${c.muted}">${text.subtitle}</text>
  <g font-size="11" fill="${c.label}">
    <text x="18" y="65">${text.lru}</text>
    <rect x="122" y="54" width="200" height="14" rx="3" fill="${c.lru}"/><text x="330" y="65">2.1 ms</text>
    <text x="18" y="87">${text.redis}</text>
    <rect x="122" y="76" width="458" height="14" rx="3" fill="${c.redis}"/><text x="588" y="87">4.8 ms</text>
  </g>
</svg>`;
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

const OPTION = (text: string, recommended = false) => ({ text, recommended });

/** The open request: the Agent's report with a chart, then a question with a recommended answer. */
function reportRequest(id: string, copy: Copy): AskRequest {
  return {
    id,
    isMarkdown: true,
    selectOnly: false,
    single: false,
    outputFormat: "text",
    annotatable: true,
    message: {
      text: [
        copy.intro,
        "",
        `![${copy.chart.alt}](${CHART_PATH})`,
        "",
        copy.outro,
      ].join("\n"),
      files: [],
    },
    questions: [
      {
        message: copy.question,
        predefinedOptions: [OPTION(copy.options[0], true), OPTION(copy.options[1])],
      },
    ],
  };
}

/** A request that only has to stand in the Sidebar: a short question. */
function plainRequest(id: string, other: Other): AskRequest {
  return {
    id,
    isMarkdown: true,
    selectOnly: false,
    single: false,
    outputFormat: "text",
    message: { text: "", files: [] },
    questions: [{ message: other.question, predefinedOptions: other.options.map((text) => OPTION(text)) }],
  };
}

/** The requests of the window, the open one first, each from its own Agent and session. */
function inboxRequests(params: HeroParams): PopupInboxRequest[] {
  const copy = COPY[params.lang];
  const now = Date.now();
  const request = (n: number, agent: AgentKind, project: string, session: string, ask: AskRequest, minutesAgo: number): PopupInboxRequest => ({
    requestId: ask.id,
    sequence: n,
    interaction: { type: "ask", request: ask },
    project,
    source: AGENT_NAMES[agent],
    lang: params.lang,
    agentKind: agent,
    agentSessionId: `hero-session-${n}`,
    agentSessionTitle: session,
    createdAtMs: now - minutesAgo * 60 * 1000,
    kind: "ask",
  });
  return [
    request(1, "claude", PROJECT, copy.sessionTitle, reportRequest("hero-1", copy), 3),
    ...copy.others.map((other, i) =>
      request(i + 2, other.agent, `${ROOT}/${other.project}`, other.session, plainRequest(`hero-${i + 2}`, other), 2 - i * 0.5)),
  ];
}

function initPayload(params: HeroParams, request: PopupInboxRequest): PopupInit {
  return {
    callerCwd: request.project,
    interaction: request.interaction,
    theme: params.theme,
    alwaysOnTop: false,
    sourceName: request.source,
    project: request.project,
    projectName: request.project.split("/").pop() ?? "",
    agentKind: request.agentKind,
    agentPid: 4242,
    agentConsoleSessionId: `hero-console-${request.sequence}`,
    agentSessionId: request.agentSessionId,
    agentSessionTitle: request.agentSessionTitle,
    language: params.lang,
    speechLanguage: "auto",
    speechShortcut: "",
    popupSubmitKey: "cmdEnter",
    verticalQuestions: true,
    perf: false,
    perfAutodismiss: false,
    warm: false,
    createdAtMs: request.createdAtMs,
  };
}

let layoutRevision = 1;

/** Install the mock backend before the window mounts. */
export function installMock(params: HeroParams): void {
  const copy = COPY[params.lang];
  const items = inboxRequests(params);
  mockWindows("main");
  mockIPC((cmd, args) => {
    const requestId = (args as { requestId?: string } | undefined)?.requestId;
    const request = items.find((item) => item.requestId === requestId) ?? items[0];
    switch (cmd) {
      case "popup_inbox_init":
        return {
          persistent: true,
          preferredPersistent: true,
          recovered: false,
          presented: true,
          requests: items,
          focusedRequestId: items[0].requestId,
        };
      case "popup_inbox_layout":
      case "popup_inbox_resize_preview": {
        // The Sidebar is 260 px and a 6 px divider; the request takes the rest of the window.
        const sidebarWidth = 260;
        const mainWidth = window.innerWidth - sidebarWidth - 6;
        return {
          revision: ++layoutRevision,
          sidebarWidth,
          sidebarPreferred: sidebarWidth,
          mainWidth,
          mainHeight: window.innerHeight,
          previewWidth: 0,
          limited: false,
          frame: { width: window.innerWidth, height: window.innerHeight },
        };
      }
      case "popup_workspace":
        return null;
      case "popup_init":
        return initPayload(params, request);
      case "popup_agent_terminal":
        return "apple-terminal";
      case "popup_agent_resolved":
        return { kind: request.agentKind, pid: 4242, launchId: null, replyMode: "interject" };
      case "popup_agent_info":
        return {
          model: "claude-opus-4.5",
          reasoning: "high",
          context: { usedTokens: 62_000, windowTokens: 200_000, remainingPercent: 69, estimated: false },
          reportedAt: Math.floor(Date.now() / 1000) - 40,
        };
      case "popup_project_info":
        return { branch: "main", detached: false, worktree: null, changes: { total: 4, staged: 0, unstaged: 4, untracked: 0 } };
      case "popup_app_active":
        return true;
      case "speech_available":
        return false;
      case "todos_list":
        return [];
      case "session_marks_load":
      case "session_marks_remote_load":
        return {};
      case "session_title_pinned":
        return false;
      case "popup_update_state":
        return { available: false, pending: false, latestVersion: "", applyMode: "automatic" };
      case "popup_setup_hint":
        return null;
      case "popup_session_history":
        return { origin: "local", items: [], more: false, historyEnabled: true };
      case "local_image_create_scope":
        return "readme-scope";
      case "local_image_prepare":
        return { token: chartUrl(params.theme, copy.chart), ...CHART_SIZE };
      default:
        return null;
    }
  }, { shouldMockEvents: true });
  // The product turns the prepared token into a custom-protocol URL; the browser has no such protocol, so the token
  // (here a data URL) stands for the URL itself.
  (window as unknown as { __TAURI_INTERNALS__: { convertFileSrc: (token: string) => string } })
    .__TAURI_INTERNALS__.convertFileSrc = (token) => token;
}
