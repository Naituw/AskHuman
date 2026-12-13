import type { AppConfig } from "./types";

export const labels: Record<string, [string, string]> = {
  "general.theme": ["主题", "Theme"],
  "general.language": ["界面语言", "Language"],
  "general.alwaysOnTop": ["弹窗置顶", "Always on top"],
  "general.appearAnimation": ["出现动画", "Popup animation"],
  "general.windowEffect": ["窗口材质", "Window material"],
  "general.popupSound": ["提示音", "Popup sound"],
  "channels.popup.rememberSize": ["记住窗口大小", "Remember size"],
  "experimental.verticalQuestions": ["多题纵向显示", "Vertical questions"],
  "general.popupSubmitKey": ["提交键", "Submit key"],
  "general.speechLanguage": ["语音识别语言", "Speech language"],
  "general.speechShortcut": ["弹窗语音快捷键", "Speech shortcut"],
  "sessionTitle.enabled": ["允许 Agent 更新会话标题", "Agent session titles"],
  "sessionTitle.perAgent.cursor": ["Cursor 标题规则", "Cursor title rule"],
  "sessionTitle.perAgent.claude": ["Claude 标题规则", "Claude title rule"],
  "sessionTitle.perAgent.codex": ["Codex 标题规则", "Codex title rule"],
  "sessionTitle.perAgent.grok": ["Grok 标题规则", "Grok title rule"],
  "sessionTitle.perAgent.pi": ["Pi 标题规则", "Pi title rule"],
  "sessionTitle.perAgent.antigravity": ["Antigravity 标题规则", "Antigravity title rule"],
  "sessionTitle.perAgent.dsh": ["DSH 标题规则", "DSH title rule"],
  "sessionTitle.syncTerminal": ["同步终端标题", "Terminal titles"],
  "sessionTitle.syncNative": ["同步原生标题", "Native titles"],
  "sessionTitle.recordHistory": ["记录标题历史", "Keep title history"],
  "general.away.capsule": ["离开悬浮胶囊", "Away capsule"],
  "general.away.welcomeBack": ["欢迎回来", "Welcome back"],
  "general.away.pushAfterSecs": ["离开后推送等待（秒）", "Away push delay (s)"],
  "channels.ios.alertAfterSecs": ["手机推送等待（秒）", "Mobile push delay (s)"],
  "channels.dingding.inlineSmallText": ["钉钉小文本内联", "DingTalk inline text"],
  "channels.dingding.convertTextToDocx": ["钉钉文本转 Word", "DingTalk Word attachments"],
  "codexDesktop.launchPreference": ["Codex 启动位置", "Codex launch target"],
  "cursorDesktop.launchPreference": ["Cursor 启动位置", "Cursor launch target"],
  "antigravityDesktop.launchPreference": ["Antigravity 启动位置", "Antigravity launch target"],
  "dshHost.launchPreference": ["DSH 启动位置", "DSH launch target"],
  "agentTasks.terminal": ["首选终端", "Terminal"],
  "agentTasks.rexSessionMode": ["Rex 会话方式", "Rex sessions"],
  "cursorDesktop.suppressBackgroundCompletionFollowUp": [
    "Cursor 后台任务完成防护",
    "Cursor background follow-up protection",
  ],
  "agentTasks.cursorMax.policy": ["Cursor 的 Max 模式限制", "Cursor Max policy"],
  "general.quickReplies": ["快捷回复", "Quick replies"],
  "general.collaborationStyle": ["协作风格与自定义内容", "Collaboration style and text"],
  "general.collaborationStyleCustomText": ["自定义协作内容", "Custom instructions"],
  "general.agentCollaborationStyles": ["各 Agent 协作风格与自定义内容", "Per-agent styles and text"],
  "experimental.enabled": ["显示实验室", "Show Labs"],
  "experimental.agentNotes": ["允许 Agent 留言", "Allow agent notes"],
  "experimental.noteAlert": ["像提问一样提醒留言", "Alert me to notes like questions"],
  "general.menuBarIcon": ["菜单栏图标", "Menu bar icon"],
  "general.popupPrewarm": ["弹窗预热", "Prewarm popups"],
  "general.daemonLifecycle": ["守护进程常驻", "Daemon lifecycle"],
  "general.historyLimit": ["回复历史保留条数", "Reply history limit"],
  "general.todoHistoryLimit": ["待办历史保留条数（每项目）", "Todo history per project"],
  "channels.autoActivation": ["按需激活投递渠道", "On-demand activation"],
  "channels.autoEndWatch": ["切换渠道后结束关注", "End watches on channel switch"],
  "cursorDesktop.endEscalationsWhileAway": [
    "Cursor 离开时自动结束并保留报告",
    "End Cursor escalations while away",
  ],
};

export interface Impact {
  confirm?: "background" | "max" | "login" | "history";
  count: number;
  blocked?: "version" | "rex" | "tasks" | "shortcut" | "application";
}
export type Preference =
  | string
  | number
  | boolean
  | string[]
  | { style: string | null; customText: string | null }
  | null;
export interface Candidate {
  item: { value: Preference; author: string; at: number };
  effective: Preference;
  impact: Impact;
}
export type Action = "send" | "take" | "later" | "same" | "pin" | "reset" | "merge";
export interface Decision {
  token: string;
  action: Action;
  index?: number;
  confirm?: boolean;
  merged?: string[];
}
export interface PreferenceRow {
  key: string;
  local: Preference;
  saved: boolean;
  defaultValue: Preference;
  resetImpact: Impact;
  action: Action;
  common: Preference;
  hasBase: boolean;
  candidates: Candidate[];
  reason: string;
  pinned: boolean;
  pending: boolean;
  resolves: boolean;
  token: string;
}
export interface PreferencesRequest {
  icloud?: boolean;
  op: "status" | "preview" | "apply" | "check" | "pause" | "resume" | "disconnect" | "retry";
  mode?: "" | "restore" | "undo";
  folder?: string;
  alias?: string;
  optional?: string[];
  profile?: string;
  create?: boolean;
  choices?: Record<string, Decision>;
}
export interface SyncView {
  connected: boolean;
  icloud?: boolean;
  folder?: string;
  alias?: string;
  profile?: string;
  optional?: string[];
  agents?: string[];
  devices?: string[];
  paused?: boolean;
  pending?: string[];
  pins?: string[];
  checked?: number;
  written?: number;
  applied?: number;
  canUndo?: boolean;
  issues?: Record<string, string>;
  stale?: string[];
  rows?: PreferenceRow[];
}
export const optionalPreferences = Object.keys(labels)
  .slice(36)
  .filter((k) => k !== "general.collaborationStyleCustomText");

// A settings save carries every field, including fields that may have just changed on disk.
export function preferenceSnapshot(config: AppConfig) {
  return Object.fromEntries(
    Object.keys(labels).map((key) => {
      const value = key.split(".").reduce<unknown>((obj, k) => (obj as Record<string, unknown>)?.[k], config);
      return [key, JSON.stringify(value)];
    }),
  );
}

export function refreshPreferences(
  config: AppConfig,
  previous: Record<string, string>,
  updates: Record<string, unknown>,
) {
  const current = preferenceSnapshot(config);
  for (const key of Object.keys(labels)) {
    if (!(key in updates) || current[key] !== previous[key]) continue;
    const parts = key.split(".");
    const leaf = parts.pop()!;
    const target = parts.reduce(
      (o, name) => o[name] as Record<string, unknown>,
      config as unknown as Record<string, unknown>,
    );
    if (!target) continue;
    target[leaf] = updates[key];
    previous[key] = JSON.stringify(updates[key]);
  }
}

export function decisionImpact(row: PreferenceRow, choice: Decision) {
  if (choice.action === "reset") return row.resetImpact;
  return choice.action === "take" ? row.candidates[choice.index ?? 0]?.impact : undefined;
}

export function proposedValue(row: PreferenceRow, choice: Decision) {
  switch (choice.action) {
    case "take":
      return row.candidates[choice.index ?? 0].effective;
    case "reset":
      return row.defaultValue;
    case "merge":
      return choice.merged ?? [];
    default:
      return row.local;
  }
}

export function destination(row: PreferenceRow, choice: Decision, mode: PreferencesRequest["mode"]) {
  switch (choice.action) {
    case "take":
      return row.resolves || mode === "undo" ? "both" : "local";
    case "send":
      return "folder";
    case "merge":
    case "reset":
      return "both";
    default:
      return choice.action;
  }
}

// Keep each side in order, including repeated lines. The full text remains visible alongside it.
export function wordingChanges(local: Preference, remote: Preference) {
  const lines = (value: Preference) =>
    value && typeof value === "object" && !Array.isArray(value) ? (value.customText?.split("\n") ?? []) : [];
  const before = lines(local);
  const after = lines(remote);
  let start = 0;
  while (start < Math.min(before.length, after.length) && before[start] === after[start]) start++;
  let end = 0;
  while (
    end < Math.min(before.length, after.length) - start &&
    before[before.length - 1 - end] === after[after.length - 1 - end]
  )
    end++;
  return [
    ...before.slice(start, before.length - end).map((line) => "− " + line),
    ...after.slice(start, after.length - end).map((line) => "+ " + line),
  ];
}
