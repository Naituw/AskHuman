// Mock backend for the popup baseline scenario `agent-ref`: showcases all 7 Agent brand logos across
// all 5 live states (working, waiting, idle, ended, gone) plus ambiguous prefix fallback, inline
// beside a todo-ref chip, and backs the unified grouped `@` mention menu (Child sessions -> Sessions -> Todos).
import type { AgentMentionItem, AgentRefStateEntry } from "../lib/types";
import { todoRefCommands } from "./todoRefMock";

type Language = "zh" | "en";
type Handlers = Record<string, (args: unknown) => unknown>;

export function agentRefMessage(lang: Language): string {
  return lang === "zh"
    ? [
        "### Stage 2 并行轨道进度",
        "当前所有 7 种 Agent 会话引用与状态点展示：",
        "- [旧标题将被实时替换](askhuman://agent/antigravity:0195a1b2-3c4d-7e8f)：工作中（绿色状态点 + 实时标题）",
        "- [iOS 渲染轨道](askhuman://agent/claude:abcd1234)：等你回复（橙色状态点 + 暖色底纹）",
        "- [Android 轨道](askhuman://agent/codex:efgh5678)：空闲（中性灰点）",
        "- [Cursor 调研](askhuman://agent/cursor:11223344)：已结束（弱化文字，仍可点击跳转）",
        "- [Grok 压测](askhuman://agent/grok:55667788)：工作中",
        "- [Pi 插件验证](askhuman://agent/pi:99aabbcc)：空闲",
        "- [DeepSeek 适配](askhuman://agent/dsh:ddeeff00)：已离线 / 找不到（虚线圆环，不可点击）",
        "- [短前缀冲突会话](askhuman://agent/claude:cafe)：前缀歧义（回退作者标签，不可点击）",
        "也可以在句中混排引用 [桌面端轨道](askhuman://agent/antigravity:0195a1b2-3c4d-7e8f) 与待办 [补上草稿迁移测试](askhuman://todo/todo-migration)。",
      ].join("\n\n")
    : [
        "### Stage 2 Parallel Track Status",
        "All 7 Agent session logos and live states rendered inline:",
        "- [Stale author label](askhuman://agent/antigravity:0195a1b2-3c4d-7e8f): working (green dot + live title)",
        "- [iOS track](askhuman://agent/claude:abcd1234): waiting for your reply (amber dot + tint)",
        "- [Android track](askhuman://agent/codex:efgh5678): idle (neutral dot)",
        "- [Cursor audit](askhuman://agent/cursor:11223344): ended (muted text, still clickable)",
        "- [Grok bench](askhuman://agent/grok:55667788): working",
        "- [Pi extension](askhuman://agent/pi:99aabbcc): idle",
        "- [DeepSeek adapter](askhuman://agent/dsh:ddeeff00): gone (dashed ring, non-clickable)",
        "- [Ambiguous prefix](askhuman://agent/claude:cafe): prefix collision (author label, non-clickable)",
        "Mix session chips like [Desktop Track](askhuman://agent/antigravity:0195a1b2-3c4d-7e8f) inline with todos like [Add a draft migration test](askhuman://todo/todo-migration).",
      ].join("\n\n");
}

export function agentRefCommands(lang: Language, currentSessionId: string): Handlers {
  const say = (zh: string, en: string) => (lang === "zh" ? zh : en);
  const nowSec = Math.floor(Date.now() / 1000);

  const states = new Map<string, AgentRefStateEntry>([
    [
      "antigravity:0195a1b2-3c4d-7e8f",
      {
        id: "antigravity:0195a1b2-3c4d-7e8f",
        resolvedId: "antigravity:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
        agentKind: "antigravity",
        title: say("桌面端正文引用会话实现", "Desktop inline agent refs"),
        state: "working",
        ambiguous: false,
      },
    ],
    [
      "claude:abcd1234",
      {
        id: "claude:abcd1234",
        resolvedId: "claude:abcd1234-0000-4000-8000-000000000002",
        agentKind: "claude",
        title: say("iOS WebMarkdown 芯片渲染", "iOS WebMarkdown chip rendering"),
        state: "waiting",
        ambiguous: false,
      },
    ],
    [
      "codex:efgh5678",
      {
        id: "codex:efgh5678",
        resolvedId: "codex:efgh5678-0000-4000-8000-000000000003",
        agentKind: "codex",
        title: say("Android Jetpack Compose 适配", "Android Compose integration"),
        state: "idle",
        ambiguous: false,
      },
    ],
    [
      "cursor:11223344",
      {
        id: "cursor:11223344",
        resolvedId: "cursor:11223344-0000-4000-8000-000000000004",
        agentKind: "cursor",
        title: say("Stage 1 协议审计（已结束）", "Stage 1 protocol audit (ended)"),
        state: "ended",
        ambiguous: false,
      },
    ],
    [
      "grok:55667788",
      {
        id: "grok:55667788",
        resolvedId: "grok:55667788-0000-4000-8000-000000000005",
        agentKind: "grok",
        title: say("并发压测脚本", "Concurrency stress harness"),
        state: "working",
        ambiguous: false,
      },
    ],
    [
      "pi:99aabbcc",
      {
        id: "pi:99aabbcc",
        resolvedId: "pi:99aabbcc-0000-4000-8000-000000000006",
        agentKind: "pi",
        title: say("Pi 控制通道校验", "Pi control bridge check"),
        state: "idle",
        ambiguous: false,
      },
    ],
    [
      "dsh:ddeeff00",
      {
        id: "dsh:ddeeff00",
        resolvedId: null,
        agentKind: "dsh",
        title: null,
        state: "gone",
        ambiguous: false,
      },
    ],
    [
      "claude:cafe",
      {
        id: "claude:cafe",
        resolvedId: null,
        agentKind: "claude",
        title: null,
        state: "gone",
        ambiguous: true,
      },
    ],
  ]);

  const mentionItems: AgentMentionItem[] = [
    {
      kind: "antigravity",
      sessionId: "0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
      shortId: "0195a1b2-3c4d-7e8f",
      ref: `[${say("桌面端正文引用会话实现", "Desktop inline agent refs")}](askhuman://agent/antigravity:0195a1b2-3c4d-7e8f)`,
      title: say("桌面端正文引用会话实现", "Desktop inline agent refs"),
      state: "working",
      parentSessionId: currentSessionId,
      supervisorSessionId: currentSessionId,
      spawnLabel: "track-2-desktop",
      cwd: "/Users/me/AskHuman",
      lastActivity: nowSec - 15,
    },
    {
      kind: "claude",
      sessionId: "abcd1234-0000-4000-8000-000000000002",
      shortId: "abcd1234",
      ref: `[${say("iOS WebMarkdown 芯片渲染", "iOS WebMarkdown chip rendering")}](askhuman://agent/claude:abcd1234)`,
      title: say("iOS WebMarkdown 芯片渲染", "iOS WebMarkdown chip rendering"),
      state: "waiting",
      parentSessionId: currentSessionId,
      supervisorSessionId: currentSessionId,
      spawnLabel: "track-3-ios",
      cwd: "/Users/me/AskHuman",
      lastActivity: nowSec - 45,
    },
    {
      kind: "codex",
      sessionId: "efgh5678-0000-4000-8000-000000000003",
      shortId: "efgh5678",
      ref: `[${say("Android Jetpack Compose 适配", "Android Compose integration")}](askhuman://agent/codex:efgh5678)`,
      title: say("Android Jetpack Compose 适配", "Android Compose integration"),
      state: "idle",
      parentSessionId: null,
      supervisorSessionId: null,
      spawnLabel: null,
      cwd: "/Users/me/AskHuman",
      lastActivity: nowSec - 120,
    },
    {
      kind: "cursor",
      sessionId: "11223344-0000-4000-8000-000000000004",
      shortId: "11223344",
      ref: `[${say("Stage 1 协议审计", "Stage 1 protocol audit")}](askhuman://agent/cursor:11223344)`,
      title: say("Stage 1 协议审计", "Stage 1 protocol audit"),
      state: "ended",
      parentSessionId: null,
      supervisorSessionId: null,
      spawnLabel: null,
      cwd: "/Users/me/AskHuman",
      lastActivity: nowSec - 600,
    },
    {
      kind: "dsh",
      sessionId: "ddeeff00-0000-4000-8000-000000000007",
      shortId: "ddeeff00",
      ref: `[${say("DeepSeek 适配验证", "DeepSeek host check")}](askhuman://agent/dsh:ddeeff00)`,
      title: say("DeepSeek 适配验证", "DeepSeek host check"),
      state: "working",
      parentSessionId: null,
      supervisorSessionId: null,
      spawnLabel: null,
      cwd: "/Users/me/SampleApp",
      lastActivity: nowSec - 300,
    },
  ];

  return {
    ...todoRefCommands(lang),
    agent_ref_states: (args) => {
      const { ids } = args as { ids: string[] };
      return ids.map(
        (id): AgentRefStateEntry =>
          states.get(id) ?? {
            id,
            resolvedId: null,
            agentKind: null,
            title: null,
            state: "gone",
            ambiguous: false,
          },
      );
    },
    agent_mention_list: () => mentionItems,
    open_console_target: (args) => {
      Object.assign(window, { openedConsoleTarget: args });
      return null;
    },
  };
}
