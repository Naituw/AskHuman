// Mock-only backend for the session title history prototype (docs/specs/session-title-sync.md §7). The real
// `HistoryView` runs unchanged in a plain browser: Tauri's IPC and event bus are replaced by `mockIPC`, so the
// product's History window, its search and its title timeline are the components under review, not look-alikes.
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { createHistoryAdapter } from "../views/history/testHistoryAdapter";
import type {
  HistoryEntry,
  HistoryInit,
  HistorySessionTitleRequest,
  ProjectInfo,
  SessionTitlePeriod,
  SessionTitleSearchHit,
  SessionTitleSource,
  ThemeMode,
} from "../lib/types";

export interface HistoryParams {
  theme: ThemeMode;
  lang: "zh" | "en";
  /** Open onto one session's single title stretch, as the popup's "view this period" button does. */
  period: boolean;
}

export function readParams(search: string = location.search): HistoryParams {
  const q = new URLSearchParams(search);
  return {
    theme: q.get("theme") === "dark" ? "dark" : "light",
    lang: q.get("lang") === "en" ? "en" : "zh",
    period: q.get("period") === "1",
  };
}

const HOUR = 3_600_000;
const NOW = Date.now();
const ago = (hours: number) => NOW - hours * HOUR;

const ASKHUMAN = "/Users/emily/Developer/AskHuman";
const WEBSITE = "/Users/emily/Developer/website";

interface SessionSpec {
  agentKind: string;
  source: string;
  project: string;
  sessionId: string;
  /** Oldest first; a title lasts until the next one's start, the last one until now. */
  titles: Array<{ title: string; src: SessionTitleSource; startHoursAgo: number }>;
}

export const SESSIONS: SessionSpec[] = [
  {
    agentKind: "codex",
    source: "Codex",
    project: ASKHUMAN,
    sessionId: "019d3a52-7c1e-7e41-b9a8-3f6a0c2d9e10",
    titles: [
      { title: "分析 Hopper 反编译输出", src: "backfill", startHoursAgo: 74 },
      { title: "修复弹窗 Agent 标题", src: "agent", startHoursAgo: 58 },
      { title: "标题历史存储与漏斗", src: "manual", startHoursAgo: 31 },
      { title: "设计会话标题同步与历史", src: "agent", startHoursAgo: 12 },
    ],
  },
  {
    agentKind: "claude",
    source: "Claude Code",
    project: ASKHUMAN,
    sessionId: "6b2f0f4e-3c1a-4d56-9a77-0e2c1d8b5a41",
    titles: [
      { title: "迁移历史记录到 SQLite", src: "agent", startHoursAgo: 40 },
      { title: "SQLite 迁移收尾", src: "agent", startHoursAgo: 20 },
    ],
  },
  {
    agentKind: "cursor",
    source: "Cursor",
    project: WEBSITE,
    sessionId: "c8d2a1f0-77be-4a29-b1d3-52a8f4e60b19",
    titles: [{ title: "首页改版", src: "agent", startHoursAgo: 26 }],
  },
  {
    // Never asked anything: only the title history knows this session had a Hopper title.
    agentKind: "codex",
    source: "Codex",
    project: ASKHUMAN,
    sessionId: "019c88aa-1d2b-7c3e-8f10-aa42b7c1d0e5",
    titles: [
      { title: "整理 Hopper 使用文档", src: "agent", startHoursAgo: 120 },
      { title: "文档收尾", src: "agent", startHoursAgo: 100 },
    ],
  },
];

export function periodsOf(spec: SessionSpec): SessionTitlePeriod[] {
  return spec.titles.map((item, index) => ({
    title: item.title,
    src: item.src,
    fromMs: ago(item.startHoursAgo),
    toMs: index + 1 < spec.titles.length ? ago(spec.titles[index + 1].startHoursAgo) : null,
  }));
}

function entry(
  id: string,
  spec: SessionSpec,
  hoursAgo: number,
  question: string,
  answer: string,
  snapshot?: string,
): HistoryEntry {
  return {
    id,
    timestampMs: ago(hoursAgo),
    project: spec.project,
    source: spec.source,
    agentKind: spec.agentKind,
    agentSessionId: spec.sessionId,
    mcpInstanceId: null,
    channel: "popup",
    action: "send",
    isMarkdown: true,
    message: { text: question, files: [] },
    questions: [{ message: question, predefinedOptions: [] }],
    answers: [{ selectedOptions: [], userInput: answer, images: [], files: [] }],
    sessionTitle: snapshot,
  };
}

const [hopper, sqlite, site] = SESSIONS;

// Newest first, as the backend returns them.
export const ENTRIES: HistoryEntry[] = [
  entry("h8", hopper, 3, "标题历史的 History 搜索入口，要不要加“曾用名”标记？", "加，并且只匹配生效时段。", "设计会话标题同步与历史"),
  entry("h7", hopper, 9, "Dev Worktree 用哪个目录？", "../HumanInLoop-title-sync", "设计会话标题同步与历史"),
  entry("h6", hopper, 17, "标题历史保留多久？", "一直保留，全局上限 5 万条。", "标题历史存储与漏斗"),
  entry("h5", hopper, 24, "回填历史标题时，来源标成什么？", "backfill，界面上不显示作者。", "标题历史存储与漏斗"),
  entry("h4", hopper, 33, "弹窗标题条要不要放下拉入口？", "放：条上一个小按钮，只有 ≥2 个标题才出现。", "修复弹窗 Agent 标题"),
  entry("h3", hopper, 50, "Agent 标题在弹窗里被截断，要不要换行？", "不换行，截断并保留 tooltip。", "修复弹窗 Agent 标题"),
  entry("h2", hopper, 65, "反编译伪代码返回空怎么办？", "先切换当前文档再重试。"),
  entry("h1", hopper, 70, "要不要把反编译结果保存到文件？", "保存到 /tmp/decompiled。"),
  entry("h0", hopper, 73, "先看一下这个二进制的入口点。", "好，从 start 开始。"),
  entry("c2", sqlite, 22, "旧的 jsonl 迁移完成后要不要保留？", "保留一周后自动清理。", "SQLite 迁移收尾"),
  entry("c1", sqlite, 38, "迁移前是否需要备份？", "需要，备份到 history.bak。", "迁移历史记录到 SQLite"),
  entry("w2", site, 25, "首页第二屏用哪个插画？", "用第二套。", "首页改版"),
  entry("w1", site, 27, "首页文案已更新，请确认。", "确认。", "首页改版"),
];

export const PROJECTS: ProjectInfo[] = [
  { key: ASKHUMAN, name: "AskHuman", count: 11, lastMs: ago(3) },
  { key: WEBSITE, name: "website", count: 2, lastMs: ago(25) },
];

const tokenOf = (spec: SessionSpec) => JSON.stringify(["agent", spec.agentKind, spec.sessionId]);
const specOf = (sessionId: string) => SESSIONS.find((spec) => spec.sessionId === sessionId);

function searchHits(query: string): SessionTitleSearchHit[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return [];
  const hits: SessionTitleSearchHit[] = [];
  for (const spec of SESSIONS) {
    const periods = periodsOf(spec);
    const matches = periods.filter((period) => words.every((word) => period.title.toLowerCase().includes(word)));
    if (!matches.length) continue;
    hits.push({
      agentKind: spec.agentKind,
      sessionId: spec.sessionId,
      project: spec.project,
      currentTitle: periods[periods.length - 1].title,
      lastActiveMs: periods[periods.length - 1].fromMs,
      titleCount: periods.length,
      matches,
    });
  }
  return hits;
}

export function installMock(params: HistoryParams): void {
  const history = createHistoryAdapter(() => ENTRIES, () => PROJECTS);
  mockWindows("main");
  mockIPC(
    (cmd, payload) => {
      const args = (payload ?? {}) as Record<string, unknown>;
      switch (cmd) {
        case "history_init":
          return {
            theme: params.theme,
            lang: params.lang,
            project: ASKHUMAN,
            projectName: "AskHuman",
          } satisfies HistoryInit;
        case "history_list":
          return history.historyList(args.words as string[]);
        case "history_search":
          return history.historySearch(String(args.revision), args.words as string[]);
        case "history_entry":
          return history.historyEntry(String(args.revision), String(args.id));
        case "get_history":
          return ENTRIES;
        case "get_history_projects":
          return PROJECTS;
        case "resolve_history_session_titles": {
          const requests = (args.requests ?? []) as HistorySessionTitleRequest[];
          return requests.flatMap((request) => {
            const spec = specOf(request.sessionId);
            return spec ? [{ token: request.token, title: spec.titles[spec.titles.length - 1].title }] : [];
          });
        }
        case "resolve_history_title_timelines": {
          const requests = (args.requests ?? []) as HistorySessionTitleRequest[];
          return requests.flatMap((request) => {
            const spec = specOf(request.sessionId);
            return spec ? [{ token: tokenOf(spec), periods: periodsOf(spec) }] : [];
          });
        }
        case "search_session_titles":
          return searchHits(String(args.query ?? ""));
        default:
          return null;
      }
    },
    { shouldMockEvents: true },
  );
}

/** The payload of the event that re-targets the window onto one title's stretch of the first session. */
export function periodTarget(): unknown {
  const periods = periodsOf(hopper);
  const stretch = periods[1];
  return {
    all: true,
    project: "",
    target: { type: "agent", agentKind: hopper.agentKind, sessionId: hopper.sessionId, fromMs: stretch.fromMs, toMs: stretch.toMs },
  };
}
