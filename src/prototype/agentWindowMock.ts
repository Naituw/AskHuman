// Sample data for the Agent window prototype: what the daemon would push, shaped like the real payloads.
import type { AgentDetailFrame, AgentRecord, TranscriptEventJson, TranscriptPage } from "../lib/types";
import type { ConsoleHost } from "../lib/desktopV7";
import type { StoredSessionMark } from "../lib/sessionMarks";

export type SceneId = "default" | "multi" | "waiting" | "many" | "empty" | "loading";

const HOME = "/Users/wutian/Developer";
const now = () => Math.floor(Date.now() / 1000);
let seq = 0;

type Seed = Pick<AgentRecord, "kind" | "sessionId" | "title" | "cwd" | "state"> & Partial<AgentRecord>;

/** `ago` is how long ago the last activity was, in seconds. */
function record(seed: Seed, ago: number, elapsed = 0): AgentRecord {
  seq += 1;
  const at = now();
  return {
    seq,
    pid: 4000 + seq,
    startedAt: at - ago - 5400,
    lastActivity: at - ago,
    activeElapsedSecs: elapsed,
    terminal: "iterm2",
    canMessage: true,
    forkReady: true,
    projectName: seed.cwd ? seed.cwd.split("/").pop() : undefined,
    ...seed,
  };
}

export function localAgents(scene: SceneId): AgentRecord[] {
  seq = 0;
  if (scene === "empty" || scene === "loading") return [];
  const list: AgentRecord[] = [
    record({
      kind: "cursor", sessionId: "c-redesign", title: "Agent 窗口重新设计", cwd: `${HOME}/HumanInLoop`, state: "working",
      currentTool: { name: "Read", object: "src/views/AgentsView.vue", at: now() - 4 },
    }, 4, 37_500),
    // A question that waits for an answer keeps the session `working`; the window derives "waiting" from the request id.
    record({
      kind: "claude", sessionId: "cl-ios", title: "修复 iOS 多问题跳转", cwd: `${HOME}/HumanInLoop`, state: "working",
      currentTool: { name: "Bash", object: "pnpm test --run", at: now() - 20 },
    }, 20, 6_300),
    record({ kind: "codex", sessionId: "cx-marks", title: "整理标记同步的测试", cwd: `${HOME}/HumanInLoop`, state: "idle" }, 18 * 60, 11_040),
    record({ kind: "cursor", sessionId: "c-release", title: "发布 0.21.2 并更新说明", cwd: `${HOME}/HumanInLoop`, state: "idle" }, 3 * 3600, 5_200),
    record({
      kind: "claude", sessionId: "cl-album", title: "迁移相册布局到新网格", cwd: `${HOME}/DemoApp`, state: "working",
      currentTool: { name: "Edit", object: "Sources/Album/GridLayout.swift", at: now() - 9 },
    }, 9, 1_980),
    record({ kind: "grok", sessionId: "g-dark", title: "检查深色模式对比度", cwd: `${HOME}/DemoApp`, state: "idle" }, 52 * 60, 2_700),
    record({ kind: "codex", sessionId: "cx-cal", title: "同步日历权限弹窗的文案", cwd: `${HOME}/ios-notes`, state: "idle" }, 2 * 86400 + 600, 960),
    record({ kind: "claude", sessionId: "cl-old", title: "试验：把待办挪到侧栏", cwd: `${HOME}/ios-notes`, state: "ended", endedAt: now() - 3 * 86400 }, 3 * 86400, 1_100),
  ];
  if (scene === "waiting" || scene === "default" || scene === "multi" || scene === "many") {
    const waiting = list.find((a) => a.sessionId === "cl-ios")!;
    waiting.waitingRequestId = "req-ios-1";
    waiting.waitingPreview = "iOS 的多问题回答已经修好，是否把这一组改动合并到 main 并推送？";
    waiting.currentTool = null;
  }
  if (scene === "many") {
    const names = ["同步", "重构", "排查", "调研", "整理", "迁移", "补测试", "清理"];
    const projects = ["relay", "todo-sync-helper", "docs", "packaging"];
    for (let i = 0; i < 18; i += 1) {
      const project = projects[i % projects.length];
      list.push(record({
        kind: (["claude", "codex", "cursor", "grok"] as const)[i % 4], sessionId: `many-${i}`,
        title: `${names[i % names.length]} ${project} 的 ${i + 2} 号任务`, cwd: `${HOME}/${project}`,
        state: i % 5 === 0 ? "working" : "idle",
      }, 600 + i * 1700, 900 + i * 40));
    }
  }
  return list;
}

export function remoteHosts(scene: SceneId): ConsoleHost[] {
  if (scene !== "multi") return [];
  const at = now();
  const view = (kind: string, kindLabel: string, sessionId: string, title: string, project: string, state: string, ago: number) => ({
    key: `${kind}:${sessionId}`, kind, kindLabel, sessionId, title, project: { key: `/Users/dev/Developer/${project}`, name: project },
    state, startedAt: at - ago - 4000, lastActivityAt: at - ago, activeElapsedSecs: 1800, turnSteps: 6,
    canInterject: { ok: true }, followed: false,
  });
  return [
    {
      hostId: "mac-studio", hostName: "Mac Studio", online: true, receivePaused: false, brokerConnected: true,
      recentProjects: [],
      agents: [
        view("claude", "Claude Code", "st-it", "在 Studio 上跑集成测试", "AskHuman", "working", 15),
        view("cursor", "Cursor", "st-clean", "清理旧分支和临时文件", "AskHuman", "idle", 40 * 60),
      ],
    },
    {
      hostId: "mac-air", hostName: "MacBook Air", online: false, receivePaused: false, brokerConnected: true,
      recentProjects: [],
      agents: [view("codex", "Codex", "air-trip", "旅行手记封面", "TravelNotes", "idle", 5 * 3600)],
    },
  ];
}

export function localHost(): ConsoleHost {
  return {
    hostId: "local", hostName: "MacBook Pro", hostIcon: "macbook", online: true, receivePaused: false,
    brokerConnected: true, recentProjects: [], agents: [],
  };
}

export function sampleMarks(): Record<string, StoredSessionMark> {
  const at = Date.now();
  return {
    "cursor:c-redesign": { glyph: "i:globe", color: "pink", label: "UI", updatedAtMs: at },
    "claude:cl-ios": { glyph: "i", color: "blue", label: "iOS", updatedAtMs: at },
    "claude:cl-album": { glyph: "A", color: "teal", label: "", updatedAtMs: at },
  };
}

const LATEST: Record<string, string> = {
  "c-redesign": "我已经读完了 `AgentsView.vue` 和常驻窗口的样式，整体方向是：\n\n1. 侧栏贯通整个窗口高度，使用同样的半透明材质；\n2. 顶部放置固定的 **新建任务** 按钮，点开后先选项目；\n3. 详情区只保留一条精简的标题栏，其余操作收进「更多」菜单。\n\n下一步先把原型搭起来，再给你看截图。",
  "cl-ios": "iOS 的多问题回答已经修好，`Next` 现在会跳过已经回答过的问题。测试全部通过。\n\n需要你决定：是否把这一组改动合并到 `main` 并推送？",
  "cx-marks": "标记同步的测试已经整理完毕：\n\n- 增量帧与全量帧各一组；\n- 离线 Mac 的重连场景。\n\n全部通过，没有遗留问题。",
};

export function detailFrame(a: AgentRecord): AgentDetailFrame {
  const text = LATEST[a.sessionId] ?? `${a.title || "这个会话"} 目前没有新的输出。`;
  const working = a.state === "working";
  return {
    type: "watchFrame",
    sessionId: a.sessionId,
    seq: 1,
    kindLabel: a.kind,
    phase: a.state,
    title: a.title,
    project: a.cwd,
    latestText: { id: `${a.sessionId}-1`, revision: "1", kind: "assistant", text, truncated: false, at: now() - 12 },
    steps: working
      ? [
          { kind: "read", object: "src/views/AgentsView.vue", state: "done" },
          { kind: "read", object: "src/views/popup/workspace.css", state: "done" },
          { kind: "run", object: "rg -n \"plus-btn\" src/views", state: "done" },
          { kind: "write", object: "src/views/console/Sidebar.vue", state: "running" },
        ]
      : [
          { kind: "run", object: "pnpm test --run", state: "done" },
          { kind: "write", object: "src/lib/sessionMarkStore.test.ts", state: "done" },
        ],
    stepsOmitted: working ? 148 : 12,
    todos: working
      ? [
          { content: "搭建原型页面", state: "completed" },
          { content: "重做侧栏与新建任务入口", state: "inProgress" },
          { content: "重做详情区标题栏", state: "pending" },
          { content: "补充测试", state: "pending" },
        ]
      : [],
    activeElapsedSecs: a.activeElapsedSecs ?? 0,
    at: now(),
  };
}

/** The Agents a task can start on: what the new task page offers. */
export function readinessList() {
  const row = (kind: string, label: string, command: string) => ({
    kind, label, command, executable: `/usr/local/bin/${command}`, version: "1.0.0", binaryReady: true, lifecycleReady: true,
    integrationReady: true, integrationMode: "hooks", ready: true, launchSupported: true, startable: true, startRoute: "terminal",
  });
  return [
    row("claude", "Claude Code", "claude"),
    row("codex", "Codex", "codex"),
    row("cursor", "Cursor", "cursor-agent"),
    row("grok", "Grok", "grok"),
  ];
}

/** The project's todos, offered as the source of a task. */
export function sampleTodos() {
  const ago = (minutes: number) => Date.now() - minutes * 60_000;
  return [
    { id: "t1", text: "Agent 窗口：把新建任务做成侧栏顶部的固定按钮", createdAtMs: ago(50) },
    { id: "t2", text: "修复 iOS 回答下一条只选择未答问题的跳转", createdAtMs: ago(380) },
    { id: "t3", text: "标记同步：压缩与筛选跑 2–3 周后看流量账", createdAtMs: ago(2900) },
  ];
}

/** One page of a conversation: what the user said, what the agent did, and a question that was answered. */
export function transcriptPage(): TranscriptPage {
  const events: TranscriptEventJson[] = [
    { type: "user", text: "把 Agent 窗口的新建任务入口做得明显一点，整个窗口按常驻窗口的风格重做。", atLabel: "10:02:11" },
    { type: "thinking", text: "先读一遍 AgentsView 和 Sidebar，再对照常驻窗口的 workspace.css，确认哪些变量可以共用。" },
    { type: "tool", label: "读取", object: "src/views/AgentsView.vue", isError: false },
    { type: "tool", label: "读取", object: "src/views/popup/workspace.css", isError: false },
    { type: "assistant", text: "我已经读完了两个文件，整体方向是：\n\n1. 侧栏贯通整个窗口高度，使用同样的半透明材质；\n2. 顶部放置固定的 **新建任务** 按钮，点开后先选项目。" },
    {
      type: "ask", kind: "ask", message: "新建任务的入口放在哪里更合适？我建议放在侧栏顶部，始终可见。",
      questions: [{ text: "入口位置", answer: "侧栏顶部一个固定的「新建任务」按钮。" }], atLabel: "10:05:40",
    },
    { type: "tool", label: "编辑", object: "src/views/console/Sidebar.vue", isError: false },
    { type: "tool", label: "运行命令", object: "pnpm typecheck", isError: true },
    { type: "meta", text: "上下文已压缩" },
    { type: "assistant", text: "类型检查发现 `MacOption` 缺少导出，已补上并重新通过。" },
  ];
  return { events, start: 0, total: events.length, truncatedHead: false, partial: false };
}
