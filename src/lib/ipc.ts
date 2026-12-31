import { invoke } from "@tauri-apps/api/core";
import type { PreferencesRequest, SyncView } from "./preferenceSync";
import type { SessionMark, StoredSessionMark } from "./sessionMarks";
import type {
  AgentCollaborationConfig,
  AgentsInit,
  AppConfig,
  AwayOp,
  AwaySnapshot,
  CapsuleInit,
  ChannelIssue,
  CollaborationStyle,
  CollaborationStyleSaved,
  DingTalkDetectArgs,
  DingTalkTestArgs,
  DingTalkWaitArgs,
  FeishuDetectArgs,
  FeishuTestArgs,
  FeishuWaitArgs,
  AgentId,
  SupervisorInboxItem,
  AgentKind,
  AgentTaskReadiness,
  AgentTaskTerminalStatus,
  AgentTaskWorkspace,
  LaunchCommandInspectResult,
  LaunchCommandTestResult,
  AgentMode,
  AgentModeStatus,
  HistoryEntry,
  HistoryEntryResponse,
  HistoryInit,
  HistoryListResponse,
  HistorySearchResponse,
  HistorySessionTitleRequest,
  HistorySessionTitleResult,
  HistoryTitleTimeline,
  InterjectInit,
  InterjectPending,
  IosConnectionFields,
  IosOp,
  IosResult,
  IosTestResult,
  IosTransportMode,
  NewTaskInit,
  NewTaskOptions,
  NewTaskProject,
  ForkTaskInit,
  PopupInit,
  PopupInboxSnapshot,
  PopupSessionHistoryPage,
  PermissionDiffModel,
  PopupSoundSupport,
  PushedAgent,
  PushedUpdateState,
  PermissionRulesOp,
  PermissionRulesResult,
  PopupSubmission,
  ProjectInfo,
  SecretActions,
  QuickReplyDefaults,
  SessionTitleConfig,
  SessionTitlePeriod,
  SessionTitleSaved,
  SessionTitleSearchHit,
  SettingsPayload,
  SetupAgentRow,
  SetupApplyResult,
  SetupChannelStatus,
  SetupEnvReport,
  SetupHint,
  SetupProbeKind,
  SetupSelection,
  SetupStatus,
  SlackDetectArgs,
  SlackTestArgs,
  SlackWaitArgs,
  TaskSkillsResult,
  TelegramTestArgs,
  ThemeMode,
  DiffFileView,
  DiffStatPage,
  DraftLoad,
  DraftSave,
  DropLogEntry,
  ReloadDraftPayload,
  ReloadSnapshotInput,
  ImageAttachment,
  LinkedFile,
  TodoDoneEntry,
  TodoEntry,
  TodoGroup,
  TodoRefDetail,
  TodoRefStateEntry,
  AgentRefStateEntry,
  AgentMentionItem,
  TodoSyncProject,
  TodoSyncProjectDetails,
  TodoSyncRepair,
  TodoSyncStatus,
  TodoProjectInfo,
  TodosInit,
  TranscriptPage,
  UpdateInfo,
  WindowEffect,
} from "./types";

export const popupInit = (requestId?: string) => invoke<PopupInit>("popup_init", { requestId });
export const popupInboxInit = () => invoke<PopupInboxSnapshot>("popup_inbox_init");
/** `page`: the other requests shown on the same page as `requestId` (a session's notes); they are as active as it is. */
export const popupInboxActivate = (requestId: string, page?: readonly string[]) =>
  invoke<void>("popup_inbox_activate", page ? { requestId, page } : { requestId });
export const popupInboxIdle = () => invoke<void>("popup_inbox_idle");
/**
 * The reply to a `popup-inbox-terminal` event that carries `keepDraft` (the caller went away): what the card held, or
 * null when it held nothing. The host keeps it in the history; it answers once the draft is kept or given up.
 */
export const popupInboxDraft = (requestId: string, draft: DraftSave | null) =>
  invoke<void>("popup_inbox_draft", { requestId, draft });

/**
 * A new card asks for what an abandoned ask of the same session and question left (docs/specs/popup-draft-on-cancel.md
 * D6). Each draft is handed out once; null means there is nothing to load.
 */
export const popupDraftClaim = (requestId: string) =>
  invoke<DraftLoad | null>("popup_draft_claim", { requestId });

export const popupInboxReload = () => invoke<void>("popup_inbox_reload");

export const popupInboxReloadCommit = (
  handoffId: string,
  snapshot: ReloadSnapshotInput | null,
) => invoke<void>("popup_inbox_reload_commit", { handoffId, snapshot });

export const popupReloadDraftTake = (requestId: string) =>
  invoke<ReloadDraftPayload | null>("popup_reload_draft_take", { requestId });

export const enrichPermissionDiff = (requestId: string) =>
  invoke<PermissionDiffModel>("enrich_permission_diff", { requestId });

/** 上报一个前端性能埋点（`stage` + 前端 epoch ms 时间戳）；埋点关闭时后端为 no-op。 */
export const perfMark = (stage: string, ts: number) =>
  invoke<void>("perf_mark", { stage, ts });

/** 异步解析指定 agent pid 所在终端类型（独立于 popup_init，避免进程链 ps 拖慢弹窗首屏）。 */
export const popupAgentTerminal = (pid: number) =>
  invoke<string | null>("popup_agent_terminal", { pid });

/** 拉取调用方 agent 的异步解析结果初值（方案5/b；之后靠 `agent-resolved` 事件实时更新）。 */
export const popupAgentResolved = (requestId?: string) =>
  invoke<PushedAgent>("popup_agent_resolved", { requestId });

/** Report that popup content is ready; daemon authorizes foreground or background presentation. */
export const popupShowWindow = (requestId?: string) => invoke<void>("popup_show_window", { requestId });

export const submitPopup = (submission: PopupSubmission, requestId?: string, wake?: boolean) =>
  invoke<void>("submit_popup", { submission, requestId, ...(wake ? { wake } : {}) });

/**
 * Turn global away mode off on this Mac and on every other paired Mac that has it on (the escalation
 * banner, the quick-reply menu and the capsule; docs/specs/special-replies.md D21). A Mac that is
 * offline keeps its switch; that is not an error.
 */
export const awayEnd = () => invoke<void>("away_end");

export interface RemoteTodoItem {
  id: string;
  text: string;
  createdAtMs: number;
  agent?: string | null;
  claimedBy?: string | null;
  att?: number;
  thread?: number;
}
export interface RemoteTodoList {
  id: string;
  found: boolean;
  rev: number;
  name: string;
  pending: RemoteTodoItem[];
  pendingTotal?: number;
}
export interface RemoteTodoAck {
  clientMsgId: string;
  status: string;
  reason?: string | null;
  todoId?: string | null;
  list?: RemoteTodoList | null;
}
export const popupRemoteSeen = (requestId: string) =>
  invoke<void>("popup_remote_seen", { requestId });
export const popupRemoteDismiss = (requestId: string) =>
  invoke<void>("popup_remote_dismiss", { requestId });
export const popupRemoteRetryBody = (requestId: string, generation: number) =>
  invoke<void>("popup_remote_retry_body", { requestId, generation });
export const popupRemoteTodosGet = (requestId: string) =>
  invoke<RemoteTodoList>("popup_remote_todos_get", { requestId });
export const popupRemoteTodoOp = (
  requestId: string,
  payload: { op: string; todoId?: string; text?: string; order?: string[]; clientMsgId?: string },
) => invoke<RemoteTodoAck>("popup_remote_todo_op", { requestId, ...payload });
/** The key of this Mac's own todo project for the repository of a remote popup (todo sync), `null` when there is none. */
export const popupRemoteTodosProject = (requestId: string) =>
  invoke<string | null>("popup_remote_todos_project", { requestId });
/** Opens this Mac's Todos window on that project; `false` when there is none (the popup falls back to its own list). */
export const popupRemoteTodosOpen = (requestId: string) =>
  invoke<boolean>("popup_remote_todos_open", { requestId });

/** Any away-mode operation (console banner and per-session menu, desktop capsule); answers with the state afterwards. */
export const awayApply = (op: AwayOp) => invoke<AwaySnapshot>("away_apply", { op });

/** The picture the GUI Host last heard of the daemon (no daemon round trip); empty while nothing is set. */
export const awayCached = () => invoke<AwaySnapshot>("away_cached");

/** The away capsule window: its state with the app's theme and language, asked once when it opens. */
export const capsuleInit = () => invoke<CapsuleInit>("capsule_init");

/** The capsule page reports the size it needs (capsule or card); the window follows, centred. */
export const capsuleResize = (width: number, height: number) =>
  invoke<void>("capsule_resize", { width, height });

/** "Keep away" on the welcome-back card. */
export const capsuleDismissWelcome = () => invoke<void>("capsule_dismiss_welcome");

/** The card's "view" button: bring the waiting question's popup forward. */
export const capsuleFocusWaiting = () => invoke<void>("capsule_focus_waiting");

/** Open the reply history filtered to the automatic replies of one channel (`away` / `mute`). */
export const openHistoryChannel = (channel: string) =>
  invoke<void>("open_history_channel", { channel });

export const submitConfirmAction = (
  choiceIndex: number,
  comment?: string | null,
  requestId?: string,
) => invoke<void>("submit_confirm_action", { choiceIndex, comment, requestId });

export const confirmPopupReady = (requestId?: string) => invoke<void>("confirm_popup_ready", { requestId });

export const cancelPopup = (requestId?: string) => invoke<void>("cancel_popup", { requestId });

export const openPath = (path: string, requestId?: string) => invoke<void>("open_path", { path, requestId });
export const openTerminalPath = (path: string) => invoke<void>("open_terminal_path", { path });

/**
 * Register the file a text links to with its owner (the request id in a Popup, `history:<entry id>` in History).
 * The preview commands then address it by the returned index, after the owner's attachments.
 */
export const popupPreviewLink = (requestId: string, path: string) =>
  invoke<LinkedFile>("popup_preview_link", { requestId, path });

export interface RemoteSavedInfo {
  path: string;
  fileName: string;
}

export interface RemoteAttachmentStates {
  readyPaths: Record<number, string>;
  savedFiles: Record<number, RemoteSavedInfo>;
  historyReadyPaths: Record<string, string>;
}

export interface RemoteFetchResult {
  exportPath: string;
  name: string;
  size: number;
}

export interface RemoteDownloadResult {
  path: string;
  fileName: string;
  exportPath: string;
}

export interface RemoteDocumentImageResult {
  index: number;
  assetId: string;
  name: string;
  size: number;
  thumbDataUrl: string | null;
  readyExportPath: string | null;
}

export const popupRemoteAttachmentStates = (requestId: string) =>
  invoke<RemoteAttachmentStates>("popup_remote_attachment_states", { requestId });

export const popupRemoteAttachmentFetch = (requestId: string, index: number) =>
  invoke<RemoteFetchResult>("popup_remote_attachment_fetch", { requestId, index });

export const popupRemoteAttachmentDownload = (requestId: string, index: number) =>
  invoke<RemoteDownloadResult>("popup_remote_attachment_download", { requestId, index });

export const popupRemoteAttachmentSaveAs = (requestId: string, index: number) =>
  invoke<RemoteDownloadResult | null>("popup_remote_attachment_save_as", { requestId, index });

export const popupRemoteAttachmentOpen = (requestId: string, index: number) =>
  invoke<RemoteFetchResult>("popup_remote_attachment_open", { requestId, index });

export const popupRemoteAttachmentRevealSaved = (requestId: string, index: number) =>
  invoke<void>("popup_remote_attachment_reveal_saved", { requestId, index });

export const popupRemoteDocumentImage = (
  requestId: string,
  parentIndex: number,
  refKey: string,
) =>
  invoke<RemoteDocumentImageResult>("popup_remote_document_image", {
    requestId,
    parentIndex,
    refKey,
  });

export const popupRemoteCachedImage = (requestId: string, index: number, thumbnail?: boolean) =>
  invoke<{ token: string; width: number; height: number } | null>("popup_remote_cached_image", {
    requestId,
    index,
    ...(thumbnail && { thumbnail }),
  });

export const popupSessionHistory = (
  requestId: string,
  beforeMs: number,
  beforeId?: string | null,
  limit = 5,
) =>
  invoke<PopupSessionHistoryPage>("popup_session_history", {
    requestId,
    beforeMs,
    beforeId: beforeId ?? null,
    limit,
  });

export const popupRemoteHistoryLink = (
  requestId: string,
  exchangeId: string,
  path: string,
) =>
  invoke<LinkedFile>("popup_remote_history_link", {
    requestId,
    exchangeId,
    path,
  });

export const previewAttachments = (paths: string[], index: number) =>
  invoke<void>("preview_attachments", { paths, index });

export const readImageDataUrl = (path: string) =>
  invoke<string>("read_image_data_url", { path });

/** Read a dropped picture. A failure rejects with a `DropReadError` (why, and where the file is), not a string. */
export const popupDropReadImage = (path: string) =>
  invoke<string>("popup_drop_read_image", { path });

/** Append one drag event to the diagnostic log. Best-effort: a log that cannot be written never reaches the drop. */
export const popupDropLog = async (entry: DropLogEntry): Promise<void> => {
  try { await invoke<void>("popup_drop_log", { entry }); } catch { /* diagnostics only */ }
};

export const localImageCreateScope = () => invoke<string>("local_image_create_scope");
export const localImagePrepare = (scope: string, path: string, requestId?: string, project?: string, thumbnail?: boolean) =>
  invoke<{ token: string; width: number; height: number }>("local_image_prepare", {
    scope, path, requestId, project, ...(thumbnail && { thumbnail }),
  });
export const localImageReleaseScope = (scope: string) => invoke<void>("local_image_release_scope", { scope });
export const localImageReleaseAsset = (scope: string, token: string) => invoke<void>("local_image_release_asset", { scope, token });
export const htmlSandboxRegister = (html: string) => invoke<string>("html_sandbox_register", { html });
export const htmlSandboxRelease = (token: string) => invoke<void>("html_sandbox_release", { token });

export const fileIconDataUrl = (path: string, requestId?: string) =>
  invoke<string>("file_icon_data_url", { path, requestId });

/** Per path, in the order given: false only when the file is no longer there (a path that cannot be examined stays true). */
export const attachmentsExist = (paths: string[], requestId?: string) =>
  invoke<boolean[]>("attachments_exist", { paths, requestId });

export const showAttachmentMenu = (path: string) =>
  invoke<void>("show_attachment_menu", { path });

export const getSettings = () => invoke<SettingsPayload>("get_settings");
type FastSettingsPayload = Omit<SettingsPayload, "secretsPresent"> & { secretsReady: false };
export const getSettingsFast = () => invoke<FastSettingsPayload>("get_settings_fast");
export const getSettingsSecretPresence = () =>
  invoke<SettingsPayload["secretsPresent"]>("get_settings_secret_presence");

/** The factory quick replies in both interface languages, shown by the settings card until the list is edited. */
export const quickReplyDefaults = () => invoke<QuickReplyDefaults>("quick_reply_defaults");

/** Codex 权限授权管理面板（spec codex-permission-remember §6.3）：全部操作经 daemon 完成。 */
export const permissionRulesPanel = (op: PermissionRulesOp) =>
  invoke<PermissionRulesResult>("permission_rules_panel", { op });

/** iOS 渠道管理：配对 / 设备列表 / 撤销 / 改名，全部经 daemon 的网关完成。 */
export const iosOp = (op: IosOp) => invoke<IosResult>("ios_op", { op });
export const iosTest = (args: {
  mode?: IosTransportMode;
  directHost?: string;
  directPort?: number;
  host: string;
  port: number;
  wsPort: number;
  username: string;
  password: string;
  /** Push relay address; empty means the public relay built into this build (if it has one). The relay in effect has its health checked too. */
  relayUrl?: string;
  // A failure rejects with an `IosTestError`.
}) => invoke<IosTestResult>("ios_test", { args });
/** The public push relay built into this build; empty when it has none. */
export const iosDefaultRelayUrl = () => invoke<string>("ios_default_relay_url");
export const iosConnectionExport = () => invoke<string>("ios_connection_export");
export const iosConnectionImport = (text: string) =>
  invoke<IosConnectionFields>("ios_connection_import", { text });
export const iosPairQr = (text: string) => invoke<string>("ios_pair_qr", { text });

export const saveSettings = (config: AppConfig, secretActions: SecretActions, changedPreferences?: string[]) =>
  invoke<void>("save_settings", { config, secretActions, changedPreferences });
export const preferenceSync = (request: PreferencesRequest) =>
  invoke<SyncView>("preference_sync", { request });

export const agentTaskWorkspaces = (refresh = false) =>
  invoke<AgentTaskWorkspace[]>("agent_task_workspaces", { refresh });
export const agentTaskWorkspaceAdd = (path: string) =>
  invoke<AgentTaskWorkspace>("agent_task_workspace_add", { path });
export const agentTaskWorkspacePin = (path: string, pinned: boolean) =>
  invoke<void>("agent_task_workspace_pin", { path, pinned });
export const agentTaskWorkspaceHide = (path: string, hidden: boolean) =>
  invoke<void>("agent_task_workspace_hide", { path, hidden });
export const agentTaskWorkspaceForget = (path: string) =>
  invoke<void>("agent_task_workspace_forget", { path });
export const agentTaskReadiness = (opts?: { kind?: AgentKind; force?: boolean }) =>
  invoke<AgentTaskReadiness[]>(
    "agent_task_readiness",
    opts ? { kind: opts.kind, force: opts.force } : undefined,
  );
export const agentTaskTerminalStatus = () =>
  invoke<AgentTaskTerminalStatus>("agent_task_terminal_status");
export const agentTaskTestTerminal = () =>
  invoke<void>("agent_task_test_terminal");
export const agentLaunchCommandInspect = (kind: AgentKind, command: string) =>
  invoke<LaunchCommandInspectResult>("agent_launch_command_inspect", { kind, command });
export const agentLaunchCommandTest = (kind: AgentKind, command?: string) =>
  invoke<LaunchCommandTestResult>("agent_launch_command_test", {
    kind,
    ...(command !== undefined ? { command } : {}),
  });
/** The plan Cursor's own local data reports (read-only, beside the Max plan setting). */
export const agentTaskCursorPlan = () =>
  invoke<"legacy" | "token-based" | "unknown">("agent_task_cursor_plan");

export const getPrompt = (variant?: "cli" | "mcp", agent?: AgentId) =>
  invoke<string>("get_prompt", { variant, agent });

export const saveCollaborationStyle = (
  agent: AgentId | null,
  style: CollaborationStyle | null,
  customText?: string | null,
  retry = false,
) => invoke<CollaborationStyleSaved>("save_collaboration_style", { agent, style, customText, retry });

export const saveAgentCollaborationSettings = (settings: AgentCollaborationConfig, previous: AgentCollaborationConfig) =>
  invoke<AgentCollaborationConfig>("save_agent_collaboration_settings", { settings, previous });

export const saveSessionTitleSettings = (sessionTitle: SessionTitleConfig, retry = false) =>
  invoke<SessionTitleSaved>("save_session_title_settings", { settings: sessionTitle, retry });

/** Forgets every recorded session title change; resolves to how many changes that was. */
export const clearSessionTitleHistory = () => invoke<number>("clear_session_title_history");

export const collaborationStyleDefaults = () =>
  invoke<{ aligned: string; autonomous: string }>("collaboration_style_defaults");

export const openInbox = () => invoke<void>("open_inbox");

export const openTestPopup = () => invoke<void>("open_test_popup");

export const popupSoundSupport = () =>
  invoke<PopupSoundSupport>("popup_sound_support");

export const playPopupSound = (name: string) =>
  invoke<void>("play_popup_sound", { name });

export const setTheme = (theme: ThemeMode) =>
  invoke<void>("set_theme", { theme });

export const openSettings = (tab?: string) =>
  invoke<void>("open_settings", { tab: tab ?? null });

/** 打开 Agent Window 并定位到 daemon 为当前弹窗严格匹配的会话。 */
export const openAgentConsole = (requestId?: string) => invoke<void>("open_agent_console", { requestId });

// ===== Setup wizard (docs/specs/onboarding.md) =====

export const setupStatus = () => invoke<SetupStatus>("setup_status");

export const setupAgentsScan = () => invoke<SetupAgentRow[]>("setup_agents_scan");

export const setupEnvCheck = () => invoke<SetupEnvReport>("setup_env_check");

/** Apply the confirmed Agent rows one by one; a failure on one never stops the others. */
export const setupApplyAgents = (selections: SetupSelection[]) =>
  invoke<SetupApplyResult[]>("setup_apply_agents", { selections });

export const setupChannelStatus = () =>
  invoke<SetupChannelStatus[]>("setup_channel_status");

/**
 * Record that the user passed on a wizard step on purpose (it stops being offered); `phoneTasks`
 * is the Agent-task offer turned down with "Not now".
 */
export const setupSkip = (domain: "agents" | "remote" | "phoneTasks") =>
  invoke<void>("setup_skip", { domain });

/** The wizard's last page: records the background choice and settles anything still open. */
export const setupFinish = () => invoke<void>("setup_finish");

/** Install the login item for a menu-bar icon that is set to "always". */
export const setupLoginItemEnable = () => invoke<void>("setup_login_item_enable");

/**
 * Start one of the optional checks and get its id; how it ended arrives as the
 * `setup-probe-result` event. A check of the same kind that is still running is stopped first.
 */
export const setupProbeStart = (kind: SetupProbeKind, channel?: string) =>
  invoke<string>("setup_probe_start", { kind, channel: channel ?? null });

/** Stop a running check (cancelled by the person, or the window closed). */
export const setupProbeCancel = (probeId: string) =>
  invoke<void>("setup_probe_cancel", { probeId });

/** Open (or focus) the setup wizard, optionally on a page (`agents` | `remote` | `done`). */
export const openSetup = (page?: string) =>
  invoke<void>("open_setup", { page: page ?? null });

/** The popup footer's pointer to an unfinished wizard page, or `null` when nothing is open. */
export const popupSetupHint = () => invoke<SetupHint | null>("popup_setup_hint");

export const popupSetupHintDismiss = (id: string) =>
  invoke<void>("popup_setup_hint_dismiss", { id });

export const openHistory = (requestId?: string) => invoke<void>("open_history", { requestId });

/** Open the History window as its reader left it (scope, search words, attachment filters), not scoped to a session. */
export const openHistoryAsLeft = () => invoke<void>("open_history", { requestId: null, keep: true });

export const historyInit = () => invoke<HistoryInit>("history_init");

export const agentsInit = () => invoke<AgentsInit>("agents_init");

export const agentsStartSubscription = () =>
  invoke<void>("agents_start_subscription");

// ===== Agent 控制台（spec gui-agent-console）=====

/** 控制台焦点会话（C8）：daemon 对焦点会话按签名推 `agent-detail` 帧；null＝取消焦点。 */
export const agentsFocus = (sessionId: string | null) =>
  invoke<void>("agents_focus", { sessionId });

/** 「去回答」（C7）：请求 daemon 聚焦对应请求的弹窗（托盘同款链路）。 */
export const focusRequest = (requestId: string) =>
  invoke<void>("focus_request", { requestId });

/** Open (or focus) the Agents Console window targeting a host and optional session. */
export const openConsoleTarget = (targetHost?: string | null, session?: string | null) =>
  invoke<void>("open_console_target", {
    targetHost: targetHost ?? null,
    session: session ?? null,
  });

export type AgentDeliveryOutcome =
  | {
      status: "delivered";
      tier: "nativeProtocol" | "rexTerminal";
      transport: string;
      startedControl?: { phoneId: string; operationId: string; turnId: string } | null;
    }
  | { status: "nativeQueued"; tier: "nativeProtocol" | "rexTerminal"; transport: string }
  | { status: "hookQueued"; tier: "losslessHook" | "hookDeny"; pending: number };

type AcceptedMessage = { status: "accepted"; delivery?: AgentDeliveryOutcome };
export type AgentMessageReceipt =
  | AcceptedMessage
  | { status: "rejected" | "unknown"; reason?: string; message?: string };

/** Retry a lost reply with the same operation ID and payload. */
export const interjectAppend = (
  sessionId: string,
  text: string,
  filePaths: string[] = [],
  pastedImages: ImageAttachment[] = [],
  operationId?: string,
) => invoke<AgentMessageReceipt>("interject_append", { sessionId, text, filePaths, pastedImages, operationId });

/** The daemon's verdict on a message sent straight to a chat that is not working. */
export type AgentsMessageResult =
  | AcceptedMessage
  /** Nothing was sent, and `id` is spent: the next attempt needs a new one. */
  | {status: "rejected"; reason: string; message: string}
  /** It may have been sent; `message` says to check the chat first. */
  | {status: "unknown"; message: string};
/** Send a message straight to a chat the console can message (`AgentRecord.canMessage`). Files must
 *  already be on disk (`codexDesktopAttachments`), and a retry of the same `id` must carry the same
 *  text and files. A thrown error means no verdict arrived: retry with the same `id`. */
export const agentsMessage = (id: string, kind: AgentKind, sessionId: string, text: string, filePaths: string[]) =>
  invoke<AgentsMessageResult>("agents_message", {id, kind, sessionId, text, filePaths});

/** 待送达气泡内容查询；daemon 未运行时返回空状态。 */
export const interjectPeek = (sessionId: string) =>
  invoke<InterjectPending>("interject_peek", { sessionId });

/** 完整会话分页（C14）：`before` 为事件绝对下标游标（null＝末尾），每页默认 200 条。 */
export const consoleTranscript = (
  kind: string,
  sessionId: string,
  before: number | null,
) => invoke<TranscriptPage>("console_transcript", { kind, sessionId, before, limit: null });

/** 项目未暂存变更统计（C15 第一级）。busy/超时以 Err 返回，调用方跳过本次刷新。 */
export const consoleDiffStat = (project: string) =>
  invoke<DiffStatPage>("console_diff_stat", { project });

/** 单文件 hunk 视图（C15 第二级，展开时才调）。 */
export const consoleDiffFile = (project: string, path: string) =>
  invoke<DiffFileView>("console_diff_file", { project, path });

/** 暂存指定路径（单文件与全部共用），返回实际暂存数。 */
export const consoleStage = (project: string, paths: string[]) =>
  invoke<number>("console_stage", { project, paths });

export const getHistory = (project: string | null, all: boolean) =>
  invoke<HistoryEntry[]>("get_history", { project, all });

export const getHistoryProjects = () =>
  invoke<ProjectInfo[]>("get_history_projects");

export const historyList = (words?: string[]) =>
  invoke<HistoryListResponse>("history_list", { words });

export const historySearch = (revision: string, words: string[]) =>
  invoke<HistorySearchResponse>("history_search", { revision, words });

export const historyEntry = (revision: string, id: string) =>
  invoke<HistoryEntryResponse>("history_entry", { revision, id });

export const historyCount = () => invoke<number>("history_count");

export const trimHistory = (limit: number) =>
  invoke<number>("trim_history", { limit });

export const deleteHistoryEntries = (ids: string[]) =>
  invoke<number>("delete_history_entries", { ids });

export const clearAllHistory = () => invoke<number>("clear_all_history");

export const resolveHistorySessionTitles = (
  requests: HistorySessionTitleRequest[],
  force = false
) =>
  invoke<HistorySessionTitleResult[]>("resolve_history_session_titles", {
    requests,
    force,
  });

/** The titles the sessions of History requests have had; sessions with none are left out. */
export const resolveHistoryTitleTimelines = (
  requests: HistorySessionTitleRequest[]
) =>
  invoke<HistoryTitleTimeline[]>("resolve_history_title_timelines", {
    requests,
  });

/** What one layer of a title change came to (`docs/specs/session-marks.md` §5). */
export interface SessionTitleLayer {
  id: "askhuman" | "terminal" | "native";
  state: "done" | "queued" | "skipped" | "failed";
  /** Why, in English: for the tooltip. The window words the state in the user's language. */
  detail: string;
  /** Native layer only: when the Agent shows the title that was written to it. */
  level?: "live" | "later" | "none";
}

/** The answer to a title change: the title as stored, and how far each layer got. */
export interface SessionTitleReport {
  title: string;
  layers: SessionTitleLayer[];
}

/** Every session mark, keyed `{agent}:{session id}`, with the time each was written. */
export const sessionMarksLoad = () => invoke<Record<string, StoredSessionMark>>("session_marks_load");

/** The marks on the sessions of the other paired Macs: by host id, then `{agent}:{session id}`; what each Mac last sent. */
export const sessionMarksRemoteLoad = () =>
  invoke<Record<string, Record<string, StoredSessionMark>>>("session_marks_remote_load");

export const collabDetachSession = (agent: AgentKind, sessionId: string) =>
  invoke<unknown>("collab_detach_session", { agent, sessionId });

export const collabCloseSession = (agent: AgentId, sessionId: string, force = false, expectedProcessGen?: number) =>
  invoke<{
    ok: boolean;
    action?: string;
    code?: string;
    reason?: string;
    processClosed?: boolean;
    paneClosed?: boolean;
    partial?: boolean;
    stage?: string;
    processGen?: number;
    auditError?: string;
    confirmReason?: string;
  }>("collab_close_session", { agent, sessionId, force, expectedProcessGen });

export const collabAdoptSession = (
  targetAgent: AgentKind, targetSessionId: string, supervisorAgent: AgentKind, supervisorSessionId: string,
) => invoke<unknown>("collab_adopt_session", { targetAgent, targetSessionId, supervisorAgent, supervisorSessionId });

export const collabPromoteSupervisedRequest = (requestId: string) =>
  invoke<unknown>("collab_promote_supervised_request", { requestId });

export const collabReadSupervisorInbox = (agent: AgentKind, sessionId: string) =>
  invoke<SupervisorInboxItem[]>("collab_read_supervisor_inbox", { agent, sessionId });

/**
 * Put a mark on a session, or take it off (`null`). Rejects with the reason when it is no valid mark. `hostId` names the
 * paired Mac a session belongs to when it is not this one: that Mac applies the change, and the reason may be that it
 * is offline or too old.
 */
export const sessionEditMark = (agent: AgentKind, sessionId: string, mark: SessionMark | null, hostId?: string | null) =>
  invoke<{ mark: SessionMark | null }>("session_edit_mark", { agent, sessionId, mark, ...(hostId ? { hostId } : {}) });

/** Give a session the title the person typed: pinned, shown everywhere, carried to the terminal and the Agent. */
export const sessionEditTitle = (agent: AgentKind, sessionId: string, title: string, hostId?: string | null) =>
  invoke<SessionTitleReport>("session_edit_title", { agent, sessionId, title, ...(hostId ? { hostId } : {}) });

/** Whether the person chose this session's title in AskHuman (so the Agent's own naming of it is refused). */
export const sessionTitlePinned = (agent: AgentKind, sessionId: string) =>
  invoke<boolean>("session_title_pinned", { agent, sessionId });

/** Every title one session has had, oldest first, with the requests it sent under each. */
export const sessionTitleTimeline = (agentKind: string, sessionId: string) =>
  invoke<SessionTitlePeriod[]>("session_title_timeline", {
    agentKind,
    sessionId,
  });

/** Sessions that once had a title containing every word of `query`, most recently active first. */
export const searchSessionTitles = (query: string, limit?: number) =>
  invoke<SessionTitleSearchHit[]>("search_session_titles", { query, limit });

/**
 * Open History on one session. With `fromMs` it shows only the requests sent from then until
 * `toMs` (none: until now): the stretch in which one of the session's titles was in force.
 */
export const openHistorySession = (
  agentKind: string,
  sessionId: string,
  fromMs?: number,
  toMs?: number | null
) =>
  invoke<void>("open_history_session", {
    agentKind,
    sessionId,
    fromMs,
    toMs: toMs ?? undefined,
  });

export const applyWindowEffect = (effect: WindowEffect) =>
  invoke<void>("apply_window_effect", { effect });

export const startSpeech = (locale: string) =>
  invoke<void>("start_speech", { locale });

export const stopSpeech = () => invoke<void>("stop_speech");

export const flushSpeech = () => invoke<void>("flush_speech");

export const speechAvailable = () => invoke<boolean>("speech_available");

export const agentRuleReveal = (agent: AgentId) =>
  invoke<void>("agent_rule_reveal", { agent });

export const agentRuleOpen = (agent: AgentId) =>
  invoke<void>("agent_rule_open", { agent });

export const agentModeStatus = (agent: AgentId) =>
  invoke<AgentModeStatus>("agent_mode_status", { agent });

export const agentModeSet = (agent: AgentId, mode: AgentMode) =>
  invoke<void>("agent_mode_set", { agent, mode });

export const agentModeUpdate = (agent: AgentId) =>
  invoke<void>("agent_mode_update", { agent });

export const agentModeUpdateArtifact = (
  agent: AgentId,
  artifact: "rule" | "hook" | "mcp",
) => invoke<void>("agent_mode_update_artifact", { agent, artifact });

export const agentProfileAdd = (
  agent: AgentId,
  root: string,
  label?: string,
  source?: "discovered" | "manual",
  enabled = true,
) =>
  invoke<import("./types").ExtraProfileStatus>("agent_profile_add", {
    agent,
    root,
    label: label ?? null,
    source: source ?? null,
    enabled,
  });

export const agentProfileSetEnabled = (
  agent: AgentId,
  id: string,
  enabled: boolean,
  detach = false,
) =>
  invoke<import("./types").ExtraProfileStatus>("agent_profile_set_enabled", {
    agent,
    id,
    enabled,
    detach,
  });

export const agentProfileRemove = (agent: AgentId, id: string, detach = false) =>
  invoke<void>("agent_profile_remove", { agent, id, detach });

export const agentProfileSync = (agent: AgentId, id: string) =>
  invoke<import("./types").ExtraProfileStatus>("agent_profile_sync", { agent, id });

export const agentProfileDismissDiscovered = (agent: AgentId, root: string) =>
  invoke<void>("agent_profile_dismiss_discovered", { agent, root });

export const agentProfileReveal = (agent: AgentId, id: string) =>
  invoke<void>("agent_profile_reveal", { agent, id });

export const agentPermissionSet = (agent: AgentId, enabled: boolean) =>
  invoke<void>("agent_permission_set", { agent, enabled });

export const agentStopSet = (agent: AgentId, enabled: boolean) =>
  invoke<void>("agent_stop_set", { agent, enabled });

export const agentDelegatedSet = (agent: AgentId, enabled: boolean) =>
  invoke<void>("agent_delegated_set", { agent, enabled });

export const agentAskQuestionSet = (agent: AgentId, enabled: boolean) =>
  invoke<void>("agent_ask_question_set", { agent, enabled });

export const mcpConfigReveal = (agent: AgentId) =>
  invoke<void>("mcp_config_reveal", { agent });

export const mcpConfigOpen = (agent: AgentId) =>
  invoke<void>("mcp_config_open", { agent });

export const mcpCommandPath = () => invoke<string>("mcp_command_path");

export const agentHookReveal = (agent: AgentId) =>
  invoke<void>("agent_hook_reveal", { agent });

export const agentHookOpen = (agent: AgentId) =>
  invoke<void>("agent_hook_open", { agent });

export const agentLifecycleInstall = (agent: AgentKind) =>
  invoke<string>("agent_lifecycle_install", { agent });

export const agentLifecycleUninstall = (agent: AgentKind) =>
  invoke<string>("agent_lifecycle_uninstall", { agent });

/** Focus the exact registered terminal surface. Failures are handled silently by callers. */
export const focusAgentTerminal = (
  pid?: number | null,
  launchId?: string | null
) => invoke<void>("focus_agent_terminal", { pid, launchId });

/** 手动把某 agent 置为「空闲」（纠正漏 hook 卡「工作中」）。即发即走，daemon 改后推回新快照。 */
export const agentForceIdle = (sessionId: string) =>
  invoke<void>("agent_force_idle", { sessionId });

/** Load window settings and the editable queue snapshot. */
export const interjectInit = (sessionId: string) =>
  invoke<InterjectInit>("interject_init", { sessionId });

/** Submit the draft or clear the queue with an empty draft. */
export const interjectSubmit = (
  sessionId: string,
  text: string,
  filePaths: string[] = [],
  pastedImages: ImageAttachment[] = [],
  options?: { operationId?: string; expectedRevision?: number | null },
) => invoke<AgentMessageReceipt>("interject_submit", {
  sessionId, text, filePaths, pastedImages,
  operationId: options?.operationId,
  expectedRevision: options?.expectedRevision ?? undefined,
});

/** Close the window without changing the queue. */
export const interjectCancel = (sessionId: string) =>
  invoke<void>("interject_cancel", { sessionId });

/** 撤回某 session 的全部待送达插话。 */
export const interjectClear = (sessionId: string) =>
  invoke<void>("interject_clear", { sessionId });

export const telegramTest = (args: TelegramTestArgs) =>
  invoke<string>("telegram_test", { args });

export const dingtalkTest = (args: DingTalkTestArgs) =>
  invoke<string>("dingtalk_test", { args });

export const dingtalkDetectPrepare = (args: DingTalkDetectArgs) =>
  invoke<string>("dingtalk_detect_prepare", { args });

export const dingtalkDetectWait = (args: DingTalkWaitArgs) =>
  invoke<string>("dingtalk_detect_wait", { args });

export const feishuTest = (args: FeishuTestArgs) =>
  invoke<string>("feishu_test", { args });

export const feishuDetectPrepare = (args: FeishuDetectArgs) =>
  invoke<string>("feishu_detect_prepare", { args });

export const feishuDetectWait = (args: FeishuWaitArgs) =>
  invoke<string>("feishu_detect_wait", { args });

export const slackTest = (args: SlackTestArgs) =>
  invoke<string>("slack_test", { args });

export const slackDetectPrepare = (args: SlackDetectArgs) =>
  invoke<string>("slack_detect_prepare", { args });

export const slackDetectWait = (args: SlackWaitArgs) =>
  invoke<string>("slack_detect_wait", { args });

// 取消正在进行的「自动识别」等待（三家共用）。
export const detectCancel = () => invoke<void>("detect_cancel");

// ===== 版本自更新 =====

export const getAppVersion = () => invoke<string>("get_app_version");

export const updateCheck = (manual: boolean) =>
  invoke<UpdateInfo>("update_check", { manual });

export const updateGetNotes = (aggregate: boolean) =>
  invoke<string>("update_get_notes", { aggregate });

export const updateGetVersionNotes = (version: string) =>
  invoke<string>("update_get_version_notes", { version });

export const updateApply = () => invoke<void>("update_apply");

export const updatePrepare = () => invoke<void>("update_prepare");

/** Stop proactively prompting for one version (spec D9); a manual check clears the record. */
export const updateDismiss = (version: string) =>
  invoke<void>("update_dismiss", { version });

export const restartSettings = () => invoke<void>("restart_settings");

/** 渠道健康快照（R7）：各渠道最近未恢复的故障；daemon 未运行返回空。 */
export const settingsChannelHealth = () =>
  invoke<{ issues: ChannelIssue[]; connected: string[] | null }>("settings_channel_health");

export const channelHealth = () =>
  invoke<ChannelIssue[]>("channel_health");

export const popupUpdateState = () =>
  invoke<PushedUpdateState>("popup_update_state");

// ===== 项目级待办队列（spec todo-whats-next D7/D9）：直读直写 todos.json =====

export const todosList = (project: string) =>
  invoke<TodoEntry[]>("todos_list", { project });

export const todosAdd = (
  project: string,
  text: string,
  filePaths: string[] = [],
  pastedImages: ImageAttachment[] = []
) =>
  invoke<TodoEntry>("todos_add", {
    project,
    text,
    filePaths,
    pastedImages,
  });

export const todosUpdate = (
  project: string,
  id: string,
  expectedText: string,
  expectedAttachmentIds: string[],
  text: string,
  keepAttachmentIds: string[],
  addPaths: string[]
) =>
  invoke<TodoEntry>("todos_update", {
    project,
    id,
    expectedText,
    expectedAttachmentIds,
    text,
    keepAttachmentIds,
    addPaths,
  });

export const todosUpdateAttachments = (
  project: string,
  id: string,
  addPaths: string[] = [],
  removeAttachmentIds: string[] = []
) =>
  invoke<TodoEntry>("todos_update_attachments", {
    project,
    id,
    addPaths,
    removeAttachmentIds,
  });

export const todosAttachPastedImages = (
  project: string,
  id: string,
  images: ImageAttachment[]
) => invoke<TodoEntry>("todos_attach_pasted_images", { project, id, images });

export const todoAttachmentThumbnail = (
  project: string,
  todoId: string,
  attachmentId: string
) =>
  invoke<string | null>("todo_attachment_thumbnail", {
    project,
    todoId,
    attachmentId,
  });

export const todosRemove = (project: string, id: string) =>
  invoke<boolean>("todos_remove", { project, id });

/** GUI 勾选完成：出队并写入执行历史（与 whats-next take 同路径）。 */
export const todosComplete = (project: string, id: string) =>
  invoke<boolean>("todos_complete", { project, id });

export const todosClear = (project: string) =>
  invoke<number>("todos_clear", { project });

/** Let go of an Agent's claim on a todo (the person's "release"): it goes back to the queue. */
export const todosReleaseClaim = (project: string, id: string) =>
  invoke<boolean>("todos_release_claim", { project, id });

/** The "reminder only" switch: while on, no Agent claims or completes the todo. */
export const todosSetReminderOnly = (
  project: string,
  id: string,
  reminderOnly: boolean
) => invoke<boolean>("todos_set_reminder_only", { project, id, reminderOnly });

/** The person writes on a todo's thread; `addPaths` are files to attach to the todo and name in the note. */
export const todosNote = (
  project: string,
  id: string,
  text: string,
  addPaths: string[] = [],
  pastedImages: ImageAttachment[] = []
) =>
  invoke<TodoEntry>("todos_note", {
    project,
    id,
    text,
    addPaths,
    ...(pastedImages.length ? { pastedImages } : {}),
  });

/** The person answers a question on a todo's thread: options picked and/or their own words. */
export const todosAnswer = (
  project: string,
  id: string,
  itemId: string,
  selected: string[],
  text: string | null = null
) => invoke<void>("todos_answer", { project, id, itemId, selected, text });

/** The person takes an item off a thread (an open question leaves with it). */
export const todosThreadRemove = (project: string, id: string, itemId: string) =>
  invoke<boolean>("todos_thread_remove", { project, id, itemId });

/** 拖拽排序（GUI 待办窗口）：按给定 id 顺序重排。 */
export const todosReorder = (project: string, ids: string[]) =>
  invoke<boolean>("todos_reorder", { project, ids });

/** 清空本项目的执行历史。 */
export const todosHistoryClear = (project: string) =>
  invoke<number>("todos_history_clear", { project });

/** 执行历史（最新在前）。 */
export const todosHistory = (project: string) =>
  invoke<TodoDoneEntry[]>("todos_history", { project });

/** 从历史一键恢复回待办队列末尾。 */
export const todosRestore = (project: string, id: string) =>
  invoke<boolean>("todos_restore", { project, id });

/** 待办窗口初始化：主题 + 语言。 */
export const todosInit = () => invoke<TodosInit>("todos_init");

/** 待办窗口项目选择器（本地快路径：有待办 ∪ 最近 workspace，不连 daemon）。 */
export const todosProjects = () =>
  invoke<TodoProjectInfo[]>("todos_projects");

/** 在本地列表上合并活跃 agent 项目；前端首屏后后台调用。 */
export const todosProjectsEnriched = () =>
  invoke<TodoProjectInfo[]>("todos_projects_enriched");

/** The state of each todo a message refers to, found by id alone (`gone` for one that is not on this Mac). */
export const todosRefStates = (ids: string[]) =>
  invoke<TodoRefStateEntry[]>("todos_ref_states", { ids });

/** Live state and title of inline Agent session references on local or a paired remote Mac. */
export const agentRefStates = (ids: string[], hostId?: string | null) =>
  invoke<AgentRefStateEntry[]>("agent_ref_states", { ids, hostId: hostId ?? null });

/** One-shot list of sessions on local or a paired remote Mac for Popup `@` mention. */
export const agentMentionList = (hostId?: string | null) =>
  invoke<AgentMentionItem[]>("agent_mention_list", { hostId: hostId ?? null });

/**
 * The todo a reference names, found by id alone; null when it is not on this Mac. `project` is the project of
 * the message that names it: replicas of one todo are read from that project's copy.
 */
export const todosGetRef = (id: string, project?: string | null) =>
  invoke<TodoRefDetail | null>("todos_get_ref", { id, project: project || null });

/** Pending todos of every project in one read (the "All todos" view). */
export const todosAllPending = () => invoke<TodoGroup[]>("todos_all_pending");

// ---- iCloud todo sync (spec todo-sync) ----------------------------------------------------

export const todoSyncStatus = () => invoke<TodoSyncStatus>("todo_sync_status");
export const todoSyncEnable = () => invoke<TodoSyncStatus>("todo_sync_enable");
export const todoSyncDisable = () => invoke<TodoSyncStatus>("todo_sync_disable");
export const todoSyncNow = () => invoke<TodoSyncStatus>("todo_sync_now");
/** The window opened or got focus: the backend pulls if the last pull is stale. Returns at once. */
export const todoSyncTouch = () => invoke<void>("todo_sync_touch");
export const todoSyncClearCloud = () => invoke<TodoSyncStatus>("todo_sync_clear_cloud");
export const todoSyncRestartFromLocal = () => invoke<TodoSyncStatus>("todo_sync_restart_from_local");
export const todoSyncResume = () => invoke<TodoSyncStatus>("todo_sync_resume");
export const todoSyncRepair = () => invoke<TodoSyncRepair>("todo_sync_repair");
export const todoSyncOpenLoginItems = () => invoke<void>("todo_sync_open_login_items");
/** Finished todos of the project in the cloud (what "clear history" erases everywhere); null = not synced. */
export const todoSyncHistoryCount = (project: string) =>
  invoke<number | null>("todo_sync_history_count", { project });

/** Synced projects with this Mac's directories and the Macs working on them; `[]` while sync is off. */
export const todoSyncProjects = () => invoke<TodoSyncProject[]>("todo_sync_projects");
/** Origins of the todos of `project` (created / finished on which Mac, attachments elsewhere). */
export const todoSyncProjectDetails = (project: string) =>
  invoke<TodoSyncProjectDetails>("todo_sync_project_details", { project });
/** "Remove from iCloud": deletes the project's todos and history on every Mac; returns how many. */
export const todoSyncRemoveProject = (project: string) =>
  invoke<number>("todo_sync_remove_project", { project });

/** 打开（或聚焦）项目待办窗口（经统一宿主路由，全局单窗）；`dir` 为预选项目定位目录。 */
export const openTodos = (dir: string | null, todo?: string) =>
  invoke<void>("open_todos", todo === undefined ? { dir } : { dir, todo });

/** Open the Todos window with the project its reader last had selected, not one of the caller's. */
export const openTodosAsLeft = () => invoke<void>("open_todos", { dir: null, keep: true });

// ===== 「新建 Agent 任务」窗口（spec gui-agent-task-launch）=====

/** 打开（或聚焦）新建任务窗口；可带预选项目 key 与待办 id（待办行入口）。 */
export const openNewTask = (project?: string | null, todo?: string | null) =>
  invoke<void>("open_new_task", { project: project ?? null, todo: todo ?? null });

/** 新建任务窗口初始化：主题 + 语言 + 提交快捷键 + 权限选择方式。 */
export const newTaskInit = () => invoke<NewTaskInit>("new_task_init");

/** 项目候选（本地快路径：workspace 索引 + 待办项目）。 */
export const newTaskProjects = () =>
  invoke<NewTaskProject[]>("new_task_projects");

/** 项目候选（含五家有界冷扫描合并）；首屏后后台调用。 */
export const newTaskProjectsRefreshed = () =>
  invoke<NewTaskProject[]>("new_task_projects_refreshed");

/** 目录 → 项目 key（git 根，回退自身）；按所选 workspace 读取所属项目待办。 */
export const projectKeyOf = (dir: string) =>
  invoke<string>("project_key_of", { dir });

/** Models, reasoning efforts and per-task Fast / Max controls for the current launch route. */
export const newTaskOptions = (kind: string, forceReload?: boolean) =>
  invoke<NewTaskOptions>(
    "new_task_options",
    forceReload ? { kind, forceReload: true } : { kind },
  );

export const newTaskSkills = (workspace: string, kind: AgentKind, forceReload?: boolean) =>
  invoke<TaskSkillsResult>("new_task_skills", { workspace, kind, forceReload });

/** Start a task through the private LaunchRecord and platform-terminal bridge. */
export const newTaskLaunch = (payload: {
  launchTarget?: "terminal" | "desktop";
  operationId?: string;
  workspace: string;
  kind: string;
  permission: "agent-default" | "yolo";
  task: string;
  skills?: string[];
  todoProject?: string | null;
  todoId?: string | null;
  todoAttachments?: import("./types").TodoAttachmentSnapshot[];
  filePaths?: string[];
  pastedImages?: ImageAttachment[];
  /** Absent model / effort follows the Agent's own settings. */
  model?: string | null;
  effort?: string | null;
  speed?: "standard" | "fast" | null;
  /** Cursor only: let the task use Max; absent means no. */
  allowMax?: boolean;
  /** Terminal tasks only: put on the task's session when its Agent first reports (docs/specs/session-marks.md §7). */
  mark?: SessionMark | null;
}) =>
  invoke<void>("new_task_launch", {
    launchTarget: payload.launchTarget ?? null,
    operationId: payload.operationId ?? null,
    workspace: payload.workspace,
    kind: payload.kind,
    permission: payload.permission,
    task: payload.task,
    ...(payload.skills?.length ? { skills: payload.skills } : {}),
    todoProject: payload.todoProject ?? null,
    todoId: payload.todoId ?? null,
    todoAttachments: payload.todoAttachments ?? [],
    ...(payload.filePaths?.length ? { filePaths: payload.filePaths } : {}),
    ...(payload.pastedImages?.length ? { pastedImages: payload.pastedImages } : {}),
    model: payload.model ?? null,
    effort: payload.effort ?? null,
    speed: payload.speed ?? null,
    allowMax: payload.allowMax ?? null,
    ...(payload.mark ? { mark: payload.mark } : {}),
  });

// ===== Native Agent session Fork =====

export const openForkTask = (session: string) =>
  invoke<void>("open_fork_task", { session });

export const forkTaskInit = (session: string) =>
  invoke<ForkTaskInit>("fork_task_init", { session });

export const forkTaskLaunch = (payload: {
  session: string;
  permission: "agent-default" | "yolo";
  task: string;
  filePaths?: string[];
  pastedImages?: ImageAttachment[];
}) =>
  invoke<void>("fork_task_launch", {
    session: payload.session,
    permission: payload.permission,
    task: payload.task,
    ...(payload.filePaths?.length ? { filePaths: payload.filePaths } : {}),
    ...(payload.pastedImages?.length ? { pastedImages: payload.pastedImages } : {}),
  });

export interface CodexDesktopStatus {
  supported: boolean; enabled: boolean; installed: boolean; connected: boolean;
  error?: string; installation?: { app: string; home: string };
  sessions: { id: string; title: string; cwd: string; connected: boolean; active: boolean; error?: string }[];
}

/** Running-chat protection of one window; counts only, never a chat id or content. */
export interface CursorRetentionStatus {
  state: "active" | "notApplicable" | "unavailable" | "pending" | string;
  error?: string | null;
  checks: number;
  skipped: number;
  skippedBubbles: number;
  passed: number;
  lastSkippedAt: number;
  recent: {at: number; bubbles: number; scope: "all" | "partial" | string}[];
  atRisk?: number | null;
  atRiskAt: number;
}
/** `phase`, `verified` and `checks` describe the background-completion guard. */
export interface CursorDesktopWindow {
  pid: number; id: number; phase: string; surface?: string; suppressed: number; verified: boolean; checks: number; error?: string;
  retention?: CursorRetentionStatus | null;
  stall?: {
    state: string;
    error?: string | null;
    timeoutMs?: number | null;
    retryWindowMs?: number | null;
  } | null;
  isolation?: { state: string; error?: string | null } | null;
}
export interface CursorDesktopStatus {
  supported: boolean;
  preferenceEnabled: boolean;
  enabled: boolean;
  active: boolean;
  phase: string;
  processes: number;
  windows: CursorDesktopWindow[];
  error?: string;
}
export const cursorDesktopStatus = () => invoke<CursorDesktopStatus>("cursor_desktop_status");
export type CodexDesktopOperation = {op: "status"} | {op: "open"; sessionId?: string}
  | {op: "send"; sessionId: string; text: string; files: string[]; id: string}
  | {op: "stop"; sessionId: string; id: string};
export const codexDesktop = <T = Record<string, unknown>>(operation: CodexDesktopOperation) => invoke<T>("codex_desktop", {operation});
export const codexDesktopAttachments = (filePaths: string[], pastedImages: import("./types").ImageAttachment[]) => invoke<string[]>("codex_desktop_attachments", {filePaths, pastedImages});

export type CodexUnavailableReason = "appNotDetected" | "appRuntimeMissing" | "appDataUnavailable" | "appIpcUnavailable" | "cliNotDetected" | "cliTrackingDisabled" | "cliTrackingNeedsUpdate" | "cliTrackingNotConfigured" | "cliIntegrationNotConfigured" | "terminalUnavailable" | "unsupportedPlatform" | "integrationDisabled";
export type CodexCreateTransport = "legacyIpc" | "queue";
export interface CodexLaunchStatus {
  preference: "desktop" | "terminal";
  target: "desktop" | "terminal" | null;
  desktopAvailable: boolean;
  terminalAvailable: boolean;
  desktopReason: CodexUnavailableReason | null;
  terminalReason: CodexUnavailableReason | null;
  integrated: boolean;
  createTransport?: CodexCreateTransport | null;
}
export const codexLaunchStatus = (force = false) => invoke<CodexLaunchStatus>("codex_launch_status", {force});

export type CursorUnavailableReason = "unsupportedPlatform" | "devInstance" | "integrationDisabled" | "trackingNotConfigured" | "appNotRunning" | "multipleApps" | "inspectorDisabled" | "cliNotDetected" | "cliIntegrationNotConfigured" | "cliTrackingDisabled" | "cliTrackingNeedsUpdate" | "cliTrackingNotConfigured" | "terminalUnavailable";
/** Where a new Cursor task would run: the CLI in a terminal, or Cursor's Agents window. */
export interface CursorLaunchStatus {
  preference: "desktop" | "terminal";
  target: "desktop" | "terminal" | null;
  desktopAvailable: boolean;
  terminalAvailable: boolean;
  desktopReason: CursorUnavailableReason | null;
  terminalReason: CursorUnavailableReason | null;
  integrated: boolean;
}
export const cursorLaunchStatus = (force = false) => invoke<CursorLaunchStatus>("cursor_launch_status", {force});

export type AntigravityUnavailableReason = "unsupportedPlatform" | "devInstance" | "appNotInstalled" | "integrationDisabled" | "mcpModeRequired" | "pluginDisabled" | "sidecarsNotAllowed" | "cliNotDetected" | "cliIntegrationNotConfigured" | "cliTrackingDisabled" | "cliTrackingNeedsUpdate" | "cliTrackingNotConfigured" | "terminalUnavailable";
/** Where a new Antigravity task would run: the App through a folder's sidecar, or `agy` in a terminal. */
export interface AntigravityLaunchStatus {
  preference: "desktop" | "terminal";
  target: "desktop" | "terminal" | null;
  desktopAvailable: boolean;
  terminalAvailable: boolean;
  desktopReason: AntigravityUnavailableReason | null;
  terminalReason: AntigravityUnavailableReason | null;
  integrated: boolean;
}
export const antigravityLaunchStatus = (force = false) => invoke<AntigravityLaunchStatus>("antigravity_launch_status", {force});

export type DshUnavailableReason = "integrationDisabled" | "noHost" | "hostCannotCreate" | "cliNotDetected" | "cliIntegrationNotConfigured" | "cliTrackingDisabled" | "cliTrackingNeedsUpdate" | "cliTrackingNotConfigured" | "unsupportedPlatform" | "terminalUnavailable";
/** A DeepSeek Harness host (`dsh web`, the Desktop App, `dsh headless`) that is connected to AskHuman right now. */
export interface DshHost {
  id: string;
  pid: number;
  profile: string | null;
  dshVersion: string | null;
  home: string | null;
  /** The launch AskHuman started this host for, when it did. */
  launchId: string | null;
  /** What the host can do; each one it cannot is named, with why, in `missing`. */
  send: boolean;
  steer: boolean;
  create: boolean;
  catalog: boolean;
  title: boolean;
  missing: string[];
  connectedAt: number;
}
/** Where a new DeepSeek Harness task would run: a host that is already running (`desktop`), or `dsh web` in a terminal. */
export interface DshLaunchStatus {
  preference: "desktop" | "terminal";
  target: "desktop" | "terminal" | null;
  desktopAvailable: boolean;
  terminalAvailable: boolean;
  desktopReason: DshUnavailableReason | null;
  terminalReason: DshUnavailableReason | null;
  integrated: boolean;
  hosts: DshHost[];
}
export const dshLaunchStatus = (force = false) => invoke<DshLaunchStatus>("dsh_launch_status", {force});

/** One sidecar AskHuman keeps for the Antigravity App, as Settings lists it. */
export interface AntigravitySidecar {
  id: string;
  /** `workspace` is a whitelist of grants, `yolo` has every grant, `control` only carries messages. */
  kind: "workspace" | "yolo" | "control";
  directory: string;
  /** The project folder still exists. */
  directoryExists: boolean;
  rules: string[];
  createdAt: number;
  /** Milliseconds since the epoch; 0 when it has never been used. */
  lastUsedAt: number;
  files: "present" | "missing" | "conflict";
  conflict?: string;
  enabled: boolean;
  tracked: boolean;
  /** Whether it is connected to AskHuman right now. */
  online: boolean;
}
export interface AntigravitySidecarList {
  status: "done";
  /** Whether AskHuman may create, change and remove sidecars. */
  managing: boolean;
  limit: number;
  sidecars: AntigravitySidecar[];
}
/** What a sidecar operation answers when AskHuman refuses on purpose (an answer, not a failure). */
export interface AntigravityRefusal {
  status: "refused";
  reason: "limitReached" | "conflict" | "notManaged" | "invalidRules" | "managingOff" | string;
  message: string;
}
export type AntigravitySidecarOperation =
  | {op: "sidecars"}
  | {op: "remove"; id: string}
  | {op: "removeAll"}
  | {op: "setRules"; id: string; rules: string[]};
export const antigravityDesktop = <T = Record<string, unknown>>(operation: AntigravitySidecarOperation) => invoke<T>("antigravity_desktop", {operation});

export const popupAgentInfo = (requestId: string) => invoke<import("./types").PopupAgentInfo>("popup_agent_info", { requestId });
export const popupProjectInfo = (requestId: string) => invoke<import("./types").PopupProjectInfo>("popup_project_info", { requestId });
export const popupOpenTerminal = (requestId: string, target: "project" | "caller") => invoke<void>("popup_open_terminal", { requestId, target });
/** Put the Agent session title into the popup window's native title (Windows / Linux); `null` restores the plain title. */
export const popupSetSessionTitle = (title: string | null) => invoke<void>("popup_set_session_title", { title });
