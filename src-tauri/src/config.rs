//! 应用配置：`~/.askhuman/config.json` 读写、默认值、容错解码。
//! 读取时若新位置缺失则回退旧 `~/.humaninloop/config.json`（向后兼容）。

use crate::agents::AgentKind;
use crate::config_store::{self, ConfigPatchOp};
use crate::paths;
use crate::secrets;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Maps each channel secret to its keychain account and its `&mut String` field in `AppConfig`.
pub(crate) struct SecretSpec {
    pub(crate) account: &'static str,
    field: fn(&mut AppConfig) -> &mut String,
}

pub(crate) const SECRET_SPECS: [SecretSpec; 6] = [
    SecretSpec {
        account: secrets::ACCOUNT_DINGTALK_SECRET,
        field: |c| &mut c.channels.dingding.client_secret,
    },
    SecretSpec {
        account: secrets::ACCOUNT_FEISHU_SECRET,
        field: |c| &mut c.channels.feishu.app_secret,
    },
    SecretSpec {
        account: secrets::ACCOUNT_TELEGRAM_TOKEN,
        field: |c| &mut c.channels.telegram.bot_token,
    },
    SecretSpec {
        account: secrets::ACCOUNT_SLACK_BOT_TOKEN,
        field: |c| &mut c.channels.slack.bot_token,
    },
    SecretSpec {
        account: secrets::ACCOUNT_SLACK_APP_TOKEN,
        field: |c| &mut c.channels.slack.app_token,
    },
    SecretSpec {
        account: secrets::ACCOUNT_IOS_BROKER_PASSWORD,
        field: |c| &mut c.channels.ios.password,
    },
];

// A legacy null credential has the same meaning as an omitted plaintext fallback.
fn deserialize_secret<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

/// 弹窗出现动画样式（对应 macOS `NSWindowAnimationBehavior`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PopupAnimation {
    /// 无动画（NSWindowAnimationBehaviorNone = 2）。
    None,
    /// 文档窗口动画（NSWindowAnimationBehaviorDocumentWindow = 3）。
    Document,
    /// 提示面板动画（NSWindowAnimationBehaviorAlertPanel = 5），更明显。
    #[default]
    Alert,
}

impl PopupAnimation {
    /// 映射到 macOS `NSWindowAnimationBehavior` 原始取值。
    #[cfg(target_os = "macos")]
    pub fn ns_animation_behavior(self) -> isize {
        match self {
            PopupAnimation::None => 2,
            PopupAnimation::Document => 3,
            PopupAnimation::Alert => 5,
        }
    }
}

/// Menu bar / tray icon mode (spec D4). Available on macOS, Windows, and Linux desktops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MenuBarIconMode {
    /// Hide the icon while keeping the GUI host available on demand for singleton windows.
    Off,
    /// Show the icon while the daemon is active and exit the host after the daemon becomes idle.
    Active,
    /// Keep the icon resident and launch it at login; show the stopped state when the daemon exits.
    /// Only the formal instance keeps a resident host; a Dev or isolated instance runs this as
    /// `Active` (spec D16, `app::gui_host::effective_mode`).
    #[default]
    Always,
}

/// Daemon lifecycle mode (cross-platform; set under Settings → General → Menu bar & background).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DaemonLifecycleMode {
    /// 按 agent 活动：首次提问 / hook 拉起，无在途/无「工作中」agent 且空闲超时后自动退出。默认（旧行为）。
    #[default]
    Activity,
    /// 保活：不再空闲退出；装 daemon 登录项开机自启（作用于 daemon 本体，类似托盘 always）。
    /// 让 IM 随时可收消息，代价是常驻少量资源 + 保持 IM 通道连接。
    KeepAlive,
}

/// macOS 窗口材质。Glass 在不支持 Liquid Glass 的系统上解析为 Blur。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WindowEffect {
    /// macOS 26+ Liquid Glass（`NSGlassEffectView`，由插件应用）。
    Glass,
    /// 传统毛玻璃模糊（`NSVisualEffectView` / UnderWindowBackground）。
    /// 默认值：Glass 下文字可读性受壁纸影响大，macOS 26+ 也默认用 Blur。
    #[default]
    Blur,
    /// 完全不透明的主题纯色，不使用任何 Visual Effects 视图。
    Solid,
}

impl WindowEffect {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Glass => "glass",
            Self::Blur => "blur",
            Self::Solid => "solid",
        }
    }
}

/// Collaboration style for installed agent prompts (spec collaboration-style.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum CollaborationStyle {
    /// Relentless interview until shared understanding (historical default).
    #[default]
    Aligned,
    /// Fewer mid-task questions; ask on blockers / high blast radius only.
    Autonomous,
    /// User-supplied collaboration paragraph (`collaboration_style_custom_text`).
    Custom,
}

impl CollaborationStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Aligned => "aligned",
            Self::Autonomous => "autonomous",
            Self::Custom => "custom",
        }
    }
}

/// A missing style inherits the default. Draft text survives selecting another style.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AgentCollaborationStyle {
    pub style: Option<CollaborationStyle>,
    pub custom_text: Option<String>,
}

/// Popup / Confirm submit keyboard shortcut mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum PopupSubmitKey {
    /// ⌘/Ctrl+Enter submits; plain Enter and other modified Enter insert newline. Default.
    #[default]
    CmdEnter,
    /// Bare Enter submits (same multi-question advance semantics); any modifier+Enter inserts newline.
    Enter,
}

impl PopupSubmitKey {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CmdEnter => "cmdEnter",
            Self::Enter => "enter",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GeneralConfig {
    pub theme: ThemeMode,
    /// 界面语言：`"auto"`（跟随系统）/ `"en"` / `"zh"`。回退英文。
    pub language: String,
    /// Keep the merged inbox accessible between requests.
    pub new_window_design: bool,
    pub always_on_top: bool,
    pub appear_animation: PopupAnimation,
    pub window_effect: WindowEffect,
    /// 语音识别语言（BCP-47，如 "zh-CN"/"en-US"）；"auto" 表示跟随系统首选语言。
    pub speech_language: String,
    /// 语音输入快捷键（弹窗内）。规范串如 "cmd+d"/"cmd+shift+d"；空串表示关闭。
    pub speech_shortcut: String,
    /// 弹窗/Confirm 提交快捷键：`cmdEnter`（默认）或 `enter`。
    pub popup_submit_key: PopupSubmitKey,
    /// 协作风格：对齐 / 自主 / 自定义（写入 Agent rules/skill 的可替换段）。
    pub collaboration_style: CollaborationStyle,
    /// 自定义协作风格正文（英文契约段）；`collaboration_style == custom` 时使用，空则回退对齐默认。
    #[serde(default)]
    pub collaboration_style_custom_text: String,
    /// Per-family preferences. Missing entries inherit the default style and text.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub agent_collaboration_styles: BTreeMap<String, AgentCollaborationStyle>,
    /// Maximum number of reply history entries to retain. `None` follows the release default
    /// (`DEFAULT_HISTORY_LIMIT = 2000`); `Some(0)` stops recording new entries while preserving existing ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_limit: Option<u32>,
    /// 待办执行历史保留条数（按项目各留 N 条，第 16 轮定案）。默认 100；`0` 同 history_limit
    /// 语义：停止新增记录，既有历史保留。
    pub todo_history_limit: u32,
    /// Built-in sound played when a popup appears. Empty string disables it.
    /// macOS stores a sound name, such as "Glass"; Linux and Windows treat any non-empty
    /// value as enabled and play the platform notification sound.
    pub popup_sound: String,
    /// Menu bar / tray icon mode (off/active/always, spec D4). Defaults to always.
    pub menu_bar_icon: MenuBarIconMode,
    /// 弹窗预热（方案6）：daemon 常驻一个已挂载、隐藏待命的 `--popup --warm` 进程，来请求时直接喂
    /// `Show` 上屏（省掉 WebView 初始化 + 页面加载 + 挂载的关键路径开销）。默认开；可关（非实验项）。
    /// 代价是常驻一个隐藏 WebView 进程（少量内存）。无显示环境（headless）自动不生效。
    pub popup_prewarm: bool,
    /// 守护进程生命周期模式（activity 默认 / keepalive 保活）。三平台共享 daemon；UI 入口在「高级」Tab。
    pub daemon_lifecycle: DaemonLifecycleMode,
    /// Away mode on the desktop (`docs/specs/special-replies.md` D14, D22, D23, D26).
    pub away: AwayConfig,
    /// The user's own quick replies (`docs/specs/special-replies.md` D27). `None` is "never edited": the
    /// factory list in the interface language applies. Once edited it is the user's list, even an empty one.
    pub quick_replies: Option<Vec<String>>,
}

/// The most quick replies the menu holds.
pub const QUICK_REPLIES_MAX: usize = 10;
/// The longest one quick reply, in characters.
pub const QUICK_REPLY_MAX_CHARS: usize = 200;

/// A quick-reply list as the menu may hold it: every entry trimmed, blank ones dropped, each cut to
/// `QUICK_REPLY_MAX_CHARS` characters, at most `QUICK_REPLIES_MAX` entries.
pub fn sanitize_quick_replies(list: &[String]) -> Vec<String> {
    list.iter()
        .map(|reply| reply.trim())
        .filter(|reply| !reply.is_empty())
        .map(|reply| {
            reply
                .chars()
                .take(QUICK_REPLY_MAX_CHARS)
                .collect::<String>()
        })
        .map(|reply| reply.trim_end().to_string())
        .take(QUICK_REPLIES_MAX)
        .collect()
}

/// Default reply history retention limit when `general.historyLimit` is omitted.
pub const DEFAULT_HISTORY_LIMIT: u32 = 2000;

impl GeneralConfig {
    /// Effective reply history retention limit (`DEFAULT_HISTORY_LIMIT` when omitted).
    pub fn history_limit(&self) -> u32 {
        self.history_limit.unwrap_or(DEFAULT_HISTORY_LIMIT)
    }

    /// Materialize sparse general defaults for UI and CLI display boundaries.
    pub fn for_display(mut self) -> Self {
        self.history_limit = Some(self.history_limit());
        self
    }

    /// The quick replies the menu offers: the user's list when there is one, else the factory five in
    /// the given language.
    pub fn effective_quick_replies(&self, lang: crate::i18n::Lang) -> Vec<String> {
        match &self.quick_replies {
            Some(list) => sanitize_quick_replies(list),
            None => crate::i18n::quick_reply_factory(lang),
        }
    }
}

/// Away-mode surfaces and timing. The mode itself lives in the daemon's state file, not here.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AwayConfig {
    /// Keep the small always-on-top capsule on screen while away mode is on (macOS only).
    pub capsule: bool,
    /// Expand the capsule into "welcome back" when the user returns after being idle (macOS only).
    pub welcome_back: bool,
    /// While away mode is on, a question that was escalated is pushed to the phone once the Mac has
    /// been idle this long (seconds; `0` pushes at once). Normally the iOS channel's own push timing
    /// applies; this only ever makes the push earlier.
    pub push_after_secs: u64,
}

/// Default of `AwayConfig::push_after_secs`: one minute.
pub const AWAY_PUSH_AFTER_SECS_DEFAULT: u64 = 60;
/// Upper bound of `AwayConfig::push_after_secs`: 24 hours (the same bound as the iOS push timing).
pub const AWAY_PUSH_AFTER_SECS_MAX: u64 = IOS_ALERT_AFTER_SECS_MAX;

impl AwayConfig {
    /// The wait in effect, clamped to `0..=AWAY_PUSH_AFTER_SECS_MAX`; the file keeps what was written.
    pub fn effective_push_after_secs(&self) -> u64 {
        self.push_after_secs.min(AWAY_PUSH_AFTER_SECS_MAX)
    }

    /// The wait before an unseen question is pushed to the phone: the iOS channel's own timing,
    /// cut down to `push_after_secs` while any away mode is on (it never makes the push later).
    pub fn alert_after_secs(&self, ios_secs: u64, away_now: bool) -> u64 {
        if away_now {
            ios_secs.min(self.effective_push_after_secs())
        } else {
            ios_secs
        }
    }
}

impl Default for AwayConfig {
    fn default() -> Self {
        Self {
            capsule: true,
            welcome_back: true,
            push_after_secs: AWAY_PUSH_AFTER_SECS_DEFAULT,
        }
    }
}

/// Default per-project todo execution history retention limit.
fn default_todo_history_limit() -> u32 {
    100
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            theme: ThemeMode::System,
            language: "auto".to_string(),
            new_window_design: true,
            always_on_top: true,
            appear_animation: PopupAnimation::Alert,
            window_effect: WindowEffect::Blur,
            speech_language: "auto".to_string(),
            speech_shortcut: "cmd+d".to_string(),
            popup_submit_key: PopupSubmitKey::CmdEnter,
            collaboration_style: CollaborationStyle::Aligned,
            collaboration_style_custom_text: String::new(),
            agent_collaboration_styles: BTreeMap::new(),
            history_limit: None,
            todo_history_limit: default_todo_history_limit(),
            popup_sound: String::new(),
            menu_bar_icon: MenuBarIconMode::Always,
            popup_prewarm: true,
            daemon_lifecycle: DaemonLifecycleMode::Activity,
            away: AwayConfig::default(),
            quick_replies: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PopupWindowMode {
    #[default]
    Merged,
    Independent,
}

impl PopupWindowMode {
    pub fn is_merged(&self) -> bool {
        matches!(self, Self::Merged)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PopupChannelConfig {
    pub enabled: bool,
    // Legacy preference retained in Phase 1 soft sunset so Settings can show a one-time notice to
    // users whose config.json still specifies "independent"; omitted once cleared to "merged".
    #[serde(default, skip_serializing_if = "PopupWindowMode::is_merged")]
    pub window_mode: PopupWindowMode,
    pub width: f64,
    pub height: f64,
    pub remember_size: bool,
    pub preview_width: f64,
    pub sidebar_width: f64,
}

impl Default for PopupChannelConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            window_mode: PopupWindowMode::Merged,
            width: 560.0,
            height: 620.0,
            remember_size: true,
            preview_width: 700.0,
            sidebar_width: 240.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TelegramChannelConfig {
    pub enabled: bool,
    #[serde(deserialize_with = "deserialize_secret")]
    pub bot_token: String,
    pub chat_id: String,
    pub api_base_url: String,
}

impl Default for TelegramChannelConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bot_token: String::new(),
            chat_id: String::new(),
            api_base_url: "https://api.telegram.org".to_string(),
        }
    }
}

/// 钉钉渠道配置。robotCode 不单独配置——企业内部应用机器人 robotCode = clientId(AppKey)。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DingTalkChannelConfig {
    pub enabled: bool,
    /// 企业内部应用 AppKey（同时用作机器人 robotCode）。
    pub client_id: String,
    /// 企业内部应用 AppSecret。
    #[serde(deserialize_with = "deserialize_secret")]
    pub client_secret: String,
    /// 接收/作答用户的 userId（单聊）。
    pub user_id: String,
    /// 互动卡片高级版模板 ID（可空）。留空则用代码内置默认模板（见 channels::dingding）。
    pub card_template_id: String,
    /// 通用确认卡模板 ID（`/stage` 等；双按钮 + finalized。见 docs/assets/dingtalk-confirm-card-template.json）。
    #[serde(default)]
    pub confirm_card_template_id: String,
    /// Permission approval single-select + Submit card template override.
    #[serde(default)]
    pub permission_confirm_card_template_id: String,
    /// 文本类附件：短文本（≤阈值）是否内联进消息正文（默认开）。见
    /// `docs/plans/dingtalk-attachment-preview.md`。
    pub inline_small_text: bool,
    /// 文本类附件：未内联的文本文件是否转 docx 发送（默认开）。关则发送源文件。
    pub convert_text_to_docx: bool,
}

impl Default for DingTalkChannelConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            client_id: String::new(),
            client_secret: String::new(),
            user_id: String::new(),
            card_template_id: String::new(),
            confirm_card_template_id: String::new(),
            permission_confirm_card_template_id: String::new(),
            // 文本附件预览能力默认开启（旧配置缺字段时经 serde(default) 取此默认）。
            inline_small_text: true,
            convert_text_to_docx: true,
        }
    }
}

/// 飞书（Feishu / Lark）渠道配置。
/// 形态：企业自建应用 + 机器人 + 长连接(WebSocket) + 单聊；发消息统一用 tenant_access_token。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FeishuChannelConfig {
    pub enabled: bool,
    /// 企业自建应用 App ID（`cli_...`）。
    pub app_id: String,
    /// 企业自建应用 App Secret。
    #[serde(deserialize_with = "deserialize_secret")]
    pub app_secret: String,
    /// 接收/作答用户的 Open ID（单聊，发消息用 receive_id_type=open_id）。
    pub open_id: String,
    /// 开放平台域名：默认飞书国内 `https://open.feishu.cn`；Lark 国际版填 `https://open.larksuite.com`。
    pub base_url: String,
}

impl Default for FeishuChannelConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            app_id: String::new(),
            app_secret: String::new(),
            open_id: String::new(),
            base_url: "https://open.feishu.cn".to_string(),
        }
    }
}

/// Slack 渠道配置。
/// 形态：Slack App + Socket Mode 长连接(WebSocket) + 机器人 + 单聊(DM)。
/// 鉴权双 token：Bot Token（`xoxb-…`，Web API 发送）+ App-Level Token（`xapp-…`，Socket Mode 建连）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[derive(Default)]
pub struct SlackChannelConfig {
    pub enabled: bool,
    /// Bot Token（`xoxb-…`）：所有 Web API 调用（chat.* / conversations.* / files.* / auth.test）。
    #[serde(deserialize_with = "deserialize_secret")]
    pub bot_token: String,
    /// App-Level Token（`xapp-…`，scope=connections:write）：Socket Mode 建连。
    #[serde(deserialize_with = "deserialize_secret")]
    pub app_token: String,
    /// 接收/作答用户的 Slack User ID（`U…`，单聊；发送前经 conversations.open 解析 DM 频道）。
    pub user_id: String,
}

pub const IOS_DIRECT_DEFAULT_PORT: u16 = 48791;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum IosTransportMode {
    #[default]
    Broker,
    Direct,
}
impl IosTransportMode {
    pub fn is_broker(&self) -> bool {
        matches!(self, Self::Broker)
    }
    pub fn is_direct(&self) -> bool {
        matches!(self, Self::Direct)
    }
}

pub(crate) fn is_zero_u16(value: &u16) -> bool {
    *value == 0
}

/// iOS 渠道配置（docs/specs/ios-channel.md）。
/// Shape: a bring-your-own MQTT broker (requirements: docs/wiki/ios-broker.md) plus a push relay; the phone and the
/// Mac encrypt end to end, so the broker only sees ciphertext.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IosChannelConfig {
    #[serde(default, skip_serializing_if = "IosTransportMode::is_broker")]
    pub mode: IosTransportMode,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub direct_host: String,
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub direct_port: u16,
    pub enabled: bool,
    /// Broker host name.
    pub host: String,
    /// MQTT over TLS 端口。
    pub port: u16,
    /// MQTT over WSS 端口（TLS 端口被封时的备用）。
    pub ws_port: u16,
    /// Broker 用户名（只用字母数字，同时是话题命名空间 `ah/{username}/`）。
    pub username: String,
    /// Broker 密码（进钥匙串，见 `SECRET_SPECS`）。
    #[serde(deserialize_with = "deserialize_secret")]
    pub password: String,
    /// 推送中继地址（腾讯云函数 URL，HTTPS）。
    pub relay_url: String,
    /// 本机在手机上的显示名；留空取主机名。
    pub mac_name: String,
    /// Device icon override for this machine (e.g. `mac-mini`, `macbook`); empty uses auto-detection.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mac_icon: String,
    /// 测试用：用明文 TCP 直连 `host:port`（仅允许回环地址，Debug 联调用）。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub insecure_local: bool,
    /// Push timing D in seconds: when the phone is not looking at a question and has not opened
    /// it, the push waits until the Mac's keyboard and mouse have been idle this long; `0` pushes
    /// at once. Not a connection setting: changing it never reconnects the gateway.
    /// See `docs/specs/ios-alert-timing.md`.
    pub alert_after_secs: u64,
}

/// Default of `alert_after_secs`: 15 minutes.
pub const IOS_ALERT_AFTER_SECS_DEFAULT: u64 = 900;
/// Upper bound of `alert_after_secs`: 24 hours.
pub const IOS_ALERT_AFTER_SECS_MAX: u64 = 86_400;

/// The public push relay built into this binary (docs/specs/ios-open-access.md OA9): the address
/// in effect while `IosChannelConfig::relay_url` is empty. Empty would mean this build ships no
/// public relay, so an empty setting would still mean "no relay". The production domain serves
/// the real relay since step 3c of docs/plans/ios-open-access.md.
pub const IOS_DEFAULT_RELAY_URL: &str = "https://askhuman-relay.maipo.me";

/// The relay address in effect for a configured one: an explicit address wins, an empty one means
/// the built-in public relay. Every user of the setting (pairing code, pushes, health checks)
/// goes through this, so "empty means public" cannot drift between them.
pub fn effective_relay_url(configured: &str) -> String {
    effective_relay_url_with(configured, IOS_DEFAULT_RELAY_URL)
}

fn effective_relay_url_with(configured: &str, built_in: &str) -> String {
    let configured = configured.trim();
    if configured.is_empty() {
        built_in.trim().to_string()
    } else {
        configured.to_string()
    }
}

impl IosChannelConfig {
    pub fn effective_direct_port(&self) -> u16 {
        if self.direct_port == 0 {
            IOS_DIRECT_DEFAULT_PORT
        } else {
            self.direct_port
        }
    }

    pub fn fixed_host(&self) -> Option<String> {
        let host = self.direct_host.trim();
        (!host.is_empty()).then(|| host.to_owned())
    }

    /// The push timing D in effect, clamped to `0..=IOS_ALERT_AFTER_SECS_MAX`; the file keeps
    /// whatever was written.
    pub fn effective_alert_after_secs(&self) -> u64 {
        self.alert_after_secs.min(IOS_ALERT_AFTER_SECS_MAX)
    }

    /// The push relay in effect: the configured address, else the built-in public relay (empty
    /// when this build has none). The file keeps whatever was written, so an empty setting keeps
    /// following the built-in address of newer versions.
    pub fn effective_relay_url(&self) -> String {
        effective_relay_url(&self.relay_url)
    }

    /// Effective preset icon of this machine: configured override when valid, else hardware detection.
    pub fn effective_mac_icon(&self) -> &'static str {
        crate::ios::device_icon::normalize(&self.mac_icon)
            .unwrap_or_else(crate::ios::device_icon::detect_local)
    }
}

impl Default for IosChannelConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: String::new(),
            mode: IosTransportMode::Broker,
            direct_host: String::new(),
            direct_port: 0,
            port: 8883,
            ws_port: 8084,
            username: String::new(),
            password: String::new(),
            relay_url: String::new(),
            mac_name: String::new(),
            mac_icon: String::new(),
            insecure_local: false,
            alert_after_secs: IOS_ALERT_AFTER_SECS_DEFAULT,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChannelsConfig {
    pub popup: PopupChannelConfig,
    pub telegram: TelegramChannelConfig,
    pub dingding: DingTalkChannelConfig,
    pub feishu: FeishuChannelConfig,
    pub slack: SlackChannelConfig,
    pub ios: IosChannelConfig,
    /// On-demand IM delivery switch. `None` follows the release default (`true`); explicit on-disk
    /// choices (`true`/`false`) are preserved across upgrades.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_activation: Option<bool>,
    /// 「自动结束 watch」——「按需发送」的子开关（**默认开**，仅 `auto_activation` 开时生效）。
    /// 开启后：当某真实 IM 渠道**不再是活跃槽**（活跃槽切到本地弹窗或别的 IM）时，自动结束该渠道上的
    /// 全部 watch（卡片就地定格「已切换到 XX · 自动结束关注」），省去回到电脑后手动 `/unwatch`。
    /// 见 `docs/specs/im-auto-end-watch.md`。
    pub auto_end_watch: bool,
}

impl ChannelsConfig {
    /// Effective on-demand IM delivery flag (`true` when omitted).
    pub fn auto_activation(&self) -> bool {
        self.auto_activation.unwrap_or(true)
    }

    /// Materialize sparse channel defaults for UI and CLI display boundaries.
    pub fn for_display(mut self) -> Self {
        self.auto_activation = Some(self.auto_activation());
        self
    }
}

impl Default for ChannelsConfig {
    fn default() -> Self {
        Self {
            popup: PopupChannelConfig::default(),
            telegram: TelegramChannelConfig::default(),
            dingding: DingTalkChannelConfig::default(),
            feishu: FeishuChannelConfig::default(),
            slack: SlackChannelConfig::default(),
            ios: IosChannelConfig::default(),
            auto_activation: None,
            // Sub-switch defaults to true when missing in older config files.
            auto_end_watch: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InboxMiniStyle {
    List,
    #[default]
    Card,
    Line,
}

/// 实验性高级功能（spec D15）：默认隐藏，需在「通用」Tab 底部的隐蔽开关里打开后才显示「实验」Tab。
/// macOS、Linux 与 Windows 都暴露该设置；生命周期追踪由共享 daemon 承载。
/// 各 Agent 的「追踪开启」真值以 lifecycle hook 是否已安装为准（实时查询），故此处只需保存「是否显露实验区」。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExperimentalConfig {
    /// 是否显露「实验」Tab（隐蔽开关，默认关）。
    pub enabled: bool,
    /// 多问题弹窗是否「纵向同时显示所有问题」（默认开 = 按顺序纵向平铺全部问题；关 = 旧版「一次一题 + 上/下一步」）。
    /// 只有新配置和缺该字段的旧配置走默认；已落盘的显式值（含 `false`）保持不变。
    pub vertical_questions: bool,
    /// Agent notes default to on for new configs and when the field is missing, independently
    /// of Labs visibility (`enabled`). A saved `false` disables note creation and `--no-reply`.
    /// Cursor away reports then keep their old card and queued messages wait for the next tool call.
    pub agent_notes: bool,
    /// Give new notes the same attention as questions on every receiving device.
    pub note_alert: bool,
    pub inbox_mini_style: InboxMiniStyle,
    pub inbox_raise_on_ask: bool,
    /// Post native macOS notifications when new requests arrive while the persistent inbox is in the background.
    pub inbox_system_notifications: bool,
}

impl Default for ExperimentalConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            // 老配置缺该字段时（容器级 `#[serde(default)]` 回退到此）按开处理。
            vertical_questions: true,
            agent_notes: true,
            note_alert: false,
            inbox_mini_style: InboxMiniStyle::default(),
            inbox_raise_on_ask: false,
            inbox_system_notifications: true,
        }
    }
}

impl AppConfig {
    /// Whether Agents may send notes. Read straight from the config file for the processes that
    /// have no daemon state (the CLI and the MCP server); it never touches the keychain.
    pub fn agent_notes_enabled() -> bool {
        Self::load_without_secrets().experimental.agent_notes
    }

    /// Whether Agent collaboration is enabled. Read directly from config without touching keychain.
    pub fn agent_collaboration_enabled() -> bool {
        Self::load_without_secrets().agent_collaboration.enabled()
    }

    /// Materialize all sparse defaults for UI, CLI display, and event boundaries.
    pub fn for_display(mut self) -> Self {
        self.general = self.general.for_display();
        self.channels = self.channels.for_display();
        self.session_title = self.session_title.for_display();
        self.agent_collaboration = self.agent_collaboration.sanitize().for_display();
        self
    }

    /// Include every editable field, including defaults omitted from the disk format.
    pub fn to_complete_value(&self) -> serde_json::Value {
        config_store::complete_value(self)
    }
}

/// Terminal application used for CLI Agent launches and popup "open in terminal" (macOS supports Rex).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentTaskTerminal {
    /// Platform default terminal (Terminal.app on macOS, Windows Terminal with system console fallback on Windows).
    #[default]
    #[serde(alias = "terminal-app")]
    System,
    /// Rex terminal multiplexer (macOS).
    Rex,
}

/// How AskHuman organizes Rex sessions and tabs (windows) when `terminal == Rex`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RexSessionMode {
    /// Reuse one Rex session per canonical workspace directory and open a new tab per task.
    #[default]
    ByWorkspace,
    /// Reuse a single dedicated "AskHuman" Rex session and open a new tab per task.
    Shared,
    /// Create a fresh Rex session for every task.
    PerTask,
}

/// IM-created Agent task settings. The feature is opt-in because enabling it also requires the
/// daemon to remain available while no local Agent is running.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AgentTasksConfig {
    pub enabled: bool,
    pub permission_prompt: AgentTaskPermission,
    /// Per-Agent custom CLI launch commands (machine-local; never synced across Macs).
    #[serde(
        default,
        deserialize_with = "deserialize_launch_commands",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub launch_commands: BTreeMap<AgentKind, String>,
    /// Preferred terminal for CLI Agent launches and popup "open in terminal".
    pub terminal: AgentTaskTerminal,
    /// How Rex sessions and tabs are managed when `terminal == Rex`.
    pub rex_session_mode: RexSessionMode,
    /// How Cursor's Max mode is treated when a Cursor task is started (docs/specs/cursor-max-control.md §6).
    pub cursor_max: CursorMaxConfig,
}

fn deserialize_launch_commands<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<AgentKind, String>, D::Error> {
    let commands = BTreeMap::<String, serde_json::Value>::deserialize(deserializer)?;
    Ok(commands
        .into_iter()
        .filter_map(|(key, value)| {
            let kind = AgentKind::parse(&key)?;
            let command = value.as_str()?.to_owned();
            Some((kind, command))
        })
        .collect())
}

impl AgentTasksConfig {
    pub fn launch_command(&self, kind: AgentKind) -> Option<&str> {
        self.launch_commands
            .get(&kind)
            .map(|command| command.trim())
            .filter(|command| !command.is_empty())
    }
}

impl Default for AgentTasksConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            permission_prompt: AgentTaskPermission::Ask,
            launch_commands: BTreeMap::new(),
            terminal: AgentTaskTerminal::System,
            rex_session_mode: RexSessionMode::ByWorkspace,
            cursor_max: CursorMaxConfig::default(),
        }
    }
}

/// Max-mode handling for Cursor tasks. The defaults protect a request-based plan; an account on the
/// token-based plan has no Max mode and is left alone whatever these say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CursorMaxConfig {
    pub policy: CursorMaxPolicy,
    pub plan: CursorPlanSetting,
}

/// What AskHuman does about Max when it starts a Cursor task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CursorMaxPolicy {
    /// Keep Max off unless the task allows it, and refuse models that cannot run without it.
    #[default]
    EnforceOff,
    /// Do not intervene: Cursor's current settings apply.
    Inherit,
}

/// Which plan to treat the Cursor account as being on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CursorPlanSetting {
    /// Read it from Cursor's own data; when that is not possible, assume the request-based plan.
    #[default]
    Auto,
    Legacy,
    TokenBased,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum AgentTaskPermission {
    #[default]
    Ask,
    AgentDefault,
    Yolo,
}

/// 权限确认相关全局设置（spec codex-permission-remember）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PermissionsConfig {
    /// Codex shell 宽松模式全局开关（D52）：非危险且可解析的 shell 命令自动放行，
    /// 命中危险清单 / 原生 prompt 规则 / 拆不开的脚本仍然弹窗。默认关。
    pub codex_relaxed_shell: bool,
}

/// Cross-Mac todo sync settings (docs/specs/todo-sync.md §8). Whether sync is *on* is not kept
/// here: the settings window writes the whole config back, which would race with `AskHuman
/// todo-sync enable|disable`; the `enabled` marker in the sync sidecar directory is the truth.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TodoSyncConfig {
    /// How this Mac is named in the list of synced Macs; empty = the system's computer name.
    pub device_name: String,
    /// Fallback poll of the sync helper while the system is awake (not shown in the UI).
    pub poll_minutes: u32,
}

impl Default for TodoSyncConfig {
    fn default() -> Self {
        Self {
            device_name: String::new(),
            poll_minutes: crate::todo_sync::service::DEFAULT_POLL_MINUTES,
        }
    }
}

/// Which Agents' managed protocols carry the session title rule (`SessionTitleConfig::per_agent`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionTitleAgents {
    pub cursor: bool,
    pub claude: bool,
    pub codex: bool,
    pub grok: bool,
    pub pi: bool,
    pub antigravity: bool,
    pub dsh: bool,
}

impl Default for SessionTitleAgents {
    fn default() -> Self {
        Self {
            cursor: true,
            claude: true,
            codex: true,
            grok: true,
            pi: true,
            antigravity: true,
            dsh: true,
        }
    }
}

impl SessionTitleAgents {
    pub fn get(&self, kind: crate::agents::AgentKind) -> bool {
        use crate::agents::AgentKind;
        match kind {
            AgentKind::Cursor => self.cursor,
            AgentKind::Claude => self.claude,
            AgentKind::Codex => self.codex,
            AgentKind::Grok => self.grok,
            AgentKind::Pi => self.pi,
            AgentKind::Antigravity => self.antigravity,
            AgentKind::Dsh => self.dsh,
        }
    }
}

/// Session title settings (`docs/specs/session-title-sync.md` §4.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionTitleConfig {
    /// Only a saved choice pins the switch. Other saves must keep following the release default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Which Agents' protocols carry the rule. The command itself follows `enabled` alone.
    pub per_agent: SessionTitleAgents,
    /// Rename the outer terminal or multiplexer (Rex, tmux, Zellij, the terminal tab).
    pub sync_terminal: bool,
    /// Write the title into the Agent's own interface where it has a channel for it.
    pub sync_native: bool,
    /// Keep a history of every change of a session's title (default on). Turning it off stops
    /// new records; what is already stored stays until cleared.
    pub record_history: bool,
}

impl Default for SessionTitleConfig {
    fn default() -> Self {
        Self {
            enabled: None,
            per_agent: SessionTitleAgents::default(),
            sync_terminal: true,
            sync_native: true,
            record_history: true,
        }
    }
}

impl SessionTitleConfig {
    pub fn enabled(&self) -> bool {
        self.enabled.unwrap_or(true)
    }

    /// The UI and CLI show a concrete switch even when there is no stored preference.
    pub fn for_display(mut self) -> Self {
        self.enabled = Some(self.enabled());
        self
    }

    /// Whether `kind`'s managed protocol carries the title rule.
    pub fn rule_for(&self, kind: crate::agents::AgentKind) -> bool {
        self.enabled() && self.per_agent.get(kind)
    }
}

/// Authorization stance for Agent-to-Agent collaboration (spawn / wake / adopt).
/// All 7 Agent families share the same uniform default (`Ask`) with zero per-agent special cases.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CollabPolicy {
    Allow,
    #[default]
    Ask,
    Deny,
}

impl CollabPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Ask => "ask",
            Self::Deny => "deny",
        }
    }
}

/// Default placement mode when a Rex parent spawns a child Agent (spec D11).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RexPlacementMode {
    /// 1-2 active children split right/below (parent keeps 60% left); 3+ switch to floating layers.
    #[default]
    Auto,
    Split,
    Float,
    Tab,
}

impl RexPlacementMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "split" => Some(Self::Split),
            "float" => Some(Self::Float),
            "tab" => Some(Self::Tab),
            _ => None,
        }
    }
}

fn default_collab_inherit_worktree_trust() -> bool {
    true
}

fn default_collab_max_depth() -> u8 {
    4
}

fn default_collab_max_children() -> u8 {
    24
}

fn default_collab_auto_close_grace_secs() -> u64 {
    600
}

/// Policy for an omitted spawn permission. Explicit requests bypass this choice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DefaultSpawnPermission {
    #[default]
    Inherit,
    AgentDefault,
}

/// Agent Collaboration API configuration (docs/specs/agent-collaboration-api.md D6/D7/D9/D11).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AgentCollaborationConfig {
    /// Master switch for Agent Collaboration CLI/MCP endpoints and MCP `agents` tool listing.
    /// `None` follows the release default (`true`); explicit choices persist across upgrades.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Fallback policy when neither `pairs["from->to"]` nor `targets[to]` matches. Uniformly `ask`.
    #[serde(default)]
    pub default_policy: CollabPolicy,
    /// Per-target overrides keyed by canonical AgentKind string (`claude`, `codex`, ...).
    #[serde(default)]
    pub targets: std::collections::BTreeMap<String, CollabPolicy>,
    /// Per-pair overrides keyed by `"<from>-><to>"` (canonical AgentKind strings).
    #[serde(default)]
    pub pairs: std::collections::BTreeMap<String, CollabPolicy>,
    /// Policy for dynamic supervision takeover (`agents adopt`). Defaults to `ask`.
    #[serde(default)]
    pub adopt_policy: CollabPolicy,
    /// Maximum spawn nesting depth (default 4, clamped 1..=16).
    #[serde(default = "default_collab_max_depth")]
    pub max_depth: u8,
    /// Maximum concurrent active children per parent (default 24, clamped 1..=64).
    #[serde(default = "default_collab_max_children")]
    pub max_children_per_parent: u8,
    /// Grace period before automatic close, in seconds (default 600, clamped 0..=86_400).
    #[serde(default = "default_collab_auto_close_grace_secs")]
    pub auto_close_grace_secs: u64,
    /// Automatically pre-trust a linked git worktree when its main repository checkout
    /// is already trusted for the same Agent (default `true`).
    #[serde(default = "default_collab_inherit_worktree_trust")]
    pub inherit_worktree_trust: bool,
    /// Allow Agents to request or inherit YOLO for a child.
    #[serde(default)]
    pub allow_yolo_spawn: bool,
    #[serde(default)]
    pub default_spawn_permission: DefaultSpawnPermission,
    /// Default Rex same-tab placement strategy for spawned children (default `auto`).
    #[serde(default)]
    pub rex_placement: RexPlacementMode,
}

impl Default for AgentCollaborationConfig {
    fn default() -> Self {
        Self {
            enabled: None,
            default_policy: CollabPolicy::Ask,
            targets: std::collections::BTreeMap::new(),
            pairs: std::collections::BTreeMap::new(),
            adopt_policy: CollabPolicy::Ask,
            max_depth: default_collab_max_depth(),
            max_children_per_parent: default_collab_max_children(),
            auto_close_grace_secs: default_collab_auto_close_grace_secs(),
            inherit_worktree_trust: default_collab_inherit_worktree_trust(),
            allow_yolo_spawn: false,
            default_spawn_permission: DefaultSpawnPermission::Inherit,
            rex_placement: RexPlacementMode::Auto,
        }
    }
}

impl AgentCollaborationConfig {
    /// Effective master switch (`true` when omitted).
    pub fn enabled(&self) -> bool {
        self.enabled.unwrap_or(true)
    }

    /// Materialize the sparse master switch for UI, CLI display, and event boundaries.
    pub fn for_display(mut self) -> Self {
        self.enabled = Some(self.enabled());
        self
    }

    /// Apply only the changes made in Settings to the latest configuration on disk.
    pub fn apply_settings(&mut self, previous: &Self, mut next: Self) {
        macro_rules! preserve_unchanged {
            ($field:ident) => {
                if previous.$field == next.$field {
                    next.$field = self.$field;
                }
            };
        }
        if previous.enabled() == next.enabled() {
            next.enabled = self.enabled;
        }
        preserve_unchanged!(default_policy);
        preserve_unchanged!(adopt_policy);
        preserve_unchanged!(max_depth);
        preserve_unchanged!(max_children_per_parent);
        preserve_unchanged!(auto_close_grace_secs);
        preserve_unchanged!(inherit_worktree_trust);
        preserve_unchanged!(allow_yolo_spawn);
        preserve_unchanged!(default_spawn_permission);
        preserve_unchanged!(rex_placement);

        for (disk, before, edited) in [
            (&mut self.pairs, &previous.pairs, &mut next.pairs),
            (&mut self.targets, &previous.targets, &mut next.targets),
        ] {
            // Unchanged keys follow disk, including additions and deletions on either side.
            disk.retain(|key, _| before.get(key) == edited.get(key));
            edited.retain(|key, value| before.get(key) != Some(value));
            edited.append(disk);
        }
        *self = next.sanitize();
    }

    /// Normalize keys and clamp numeric guardrails so persisted config stays valid.
    pub fn sanitize(mut self) -> Self {
        self.max_depth = self.max_depth.clamp(1, 16);
        self.max_children_per_parent = self.max_children_per_parent.clamp(1, 64);
        self.auto_close_grace_secs = self.auto_close_grace_secs.clamp(0, 86_400);
        self.targets = self
            .targets
            .into_iter()
            .filter_map(|(k, v)| {
                crate::agents::AgentKind::parse(&k).map(|kind| (kind.as_str().to_string(), v))
            })
            .collect();
        self.pairs = self
            .pairs
            .into_iter()
            .filter_map(|(k, v)| {
                let (from, to) = k.split_once("->")?;
                let from_kind = crate::agents::AgentKind::parse(from)?;
                let to_kind = crate::agents::AgentKind::parse(to)?;
                Some((format!("{}->{}", from_kind.as_str(), to_kind.as_str()), v))
            })
            .collect();
        self
    }

    /// Resolve effective policy for an action from optional `from_kind` targeting `to_kind`.
    /// Resolution order: `pairs["from->to"]` -> `targets[to]` -> `default_policy`.
    pub fn resolve_policy(
        &self,
        from_kind: Option<crate::agents::AgentKind>,
        to_kind: crate::agents::AgentKind,
    ) -> CollabPolicy {
        if let Some(from) = from_kind {
            let pair_key = format!("{}->{}", from.as_str(), to_kind.as_str());
            if let Some(policy) = self.pairs.get(&pair_key) {
                return *policy;
            }
        }
        if let Some(policy) = self.targets.get(to_kind.as_str()) {
            return *policy;
        }
        self.default_policy
    }

    pub fn resolve_adopt_policy(
        &self,
        from: crate::agents::AgentKind,
        to: crate::agents::AgentKind,
    ) -> CollabPolicy {
        self.pairs
            .get(&format!("{}->{}", from.as_str(), to.as_str()))
            .copied()
            .unwrap_or(self.adopt_policy)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppConfig {
    pub codex_desktop: crate::codex_desktop::Config,
    pub cursor_desktop: crate::cursor_desktop::Config,
    pub antigravity_desktop: crate::antigravity_desktop::Config,
    pub dsh_host: crate::dsh_host::Config,
    pub general: GeneralConfig,
    pub channels: ChannelsConfig,
    pub agent_tasks: AgentTasksConfig,
    /// 权限确认设置（宽松模式全局开关等）。
    pub permissions: PermissionsConfig,
    /// 实验性功能开关区（spec D15）。
    pub experimental: ExperimentalConfig,
    /// 跨 Mac 待办同步（iCloud，实验）。
    pub todo_sync: TodoSyncConfig,
    /// Session title history and sync.
    pub session_title: SessionTitleConfig,
    /// Agent-to-Agent collaboration policy, guardrails and placement defaults.
    pub agent_collaboration: AgentCollaborationConfig,
}

/// Diff sanitized policies without materializing omitted defaults or replacing either rule map.
pub fn diff_agent_collaboration_ops(
    before: &AgentCollaborationConfig,
    after: &AgentCollaborationConfig,
) -> Vec<ConfigPatchOp> {
    use serde_json::json;

    let mut ops = Vec::new();
    if before.enabled != after.enabled {
        let path = "agentCollaboration.enabled".to_owned();
        ops.push(match after.enabled {
            Some(enabled) => ConfigPatchOp::Set {
                path,
                value: json!(enabled),
            },
            None => ConfigPatchOp::Remove { path },
        });
    }
    macro_rules! changed {
        ($field:ident, $key:literal) => {
            if before.$field != after.$field {
                ops.push(ConfigPatchOp::Set {
                    path: concat!("agentCollaboration.", $key).into(),
                    value: json!(after.$field),
                });
            }
        };
    }
    changed!(default_policy, "defaultPolicy");
    changed!(adopt_policy, "adoptPolicy");
    changed!(max_depth, "maxDepth");
    changed!(max_children_per_parent, "maxChildrenPerParent");
    changed!(auto_close_grace_secs, "autoCloseGraceSecs");
    changed!(inherit_worktree_trust, "inheritWorktreeTrust");
    changed!(allow_yolo_spawn, "allowYoloSpawn");
    changed!(default_spawn_permission, "defaultSpawnPermission");
    changed!(rex_placement, "rexPlacement");
    for (map, old, new) in [
        ("targets", &before.targets, &after.targets),
        ("pairs", &before.pairs, &after.pairs),
    ] {
        for (key, policy) in new {
            if old.get(key) != Some(policy) {
                ops.push(ConfigPatchOp::Set {
                    path: format!("agentCollaboration.{map}.{key}"),
                    value: json!(policy),
                });
            }
        }
        for key in old.keys().filter(|k| !new.contains_key(*k)) {
            ops.push(ConfigPatchOp::Remove {
                path: format!("agentCollaboration.{map}.{key}"),
            });
        }
    }
    ops
}

impl AppConfig {
    /// Serialize collaboration edits with other config writers across the daemon and GUI.
    pub fn update_agent_collaboration(
        edit: impl FnOnce(&mut AgentCollaborationConfig),
    ) -> std::io::Result<AgentCollaborationConfig> {
        config_store::edit_raw_with(
            |cfg| {
                let before = &cfg.agent_collaboration;
                let mut after = before.clone();
                edit(&mut after);
                diff_agent_collaboration_ops(before, &after.sanitize())
            },
            &[],
            false,
            |_, _| Ok(()),
        )
        .map(|outcome| outcome.after.agent_collaboration)
        .map_err(std::io::Error::other)
    }

    /// Read from `path`, returning I/O errors (such as sandbox `PermissionDenied`) to the caller
    /// while falling back to defaults on malformed JSON.
    pub fn try_load_from(path: &Path) -> std::io::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        let mut config: Self = serde_json::from_str(&text).unwrap_or_default();
        config.agent_collaboration = config.agent_collaboration.sanitize();
        Ok(config)
    }

    /// 从指定路径读取；文件缺失或损坏时返回默认配置（容错）。
    pub fn load_from(path: &Path) -> Self {
        Self::try_load_from(path).unwrap_or_default()
    }

    /// 原子写入指定路径（临时文件 + rename）。
    /// The config holds channel secrets (DingTalk/Feishu AppSecret, Telegram bot token), so the
    /// file is restricted to owner-only (0600) and its directory to 0700 on Unix.
    #[cfg(test)]
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        config_store::write_raw_to(path, &serde_json::to_value(self)?)
    }

    /// Resolve credentials from the Keychain. Only a primary file can migrate plaintext.
    pub fn load() -> Self {
        let legacy = (!crate::dev_instance::is_dev_instance()).then(paths::legacy_config_file);
        Self::load_resolved(
            &paths::config_file(),
            legacy.as_deref(),
            (!secrets::writes_disabled()).then_some(secrets::set),
            secrets::get,
        )
    }

    fn load_resolved(
        primary: &Path,
        legacy: Option<&Path>,
        store: Option<impl Fn(&str, &str) -> Result<(), secrets::Unavailable>>,
        lookup: impl Fn(&str) -> Result<Option<String>, secrets::Unavailable>,
    ) -> Self {
        let mut cfg = if primary.exists() {
            harden_file(primary);
            if let Some(dir) = primary.parent() {
                harden_dir(dir);
            }
            let mut cfg = Self::load_from(primary);
            if let Some(store) = store {
                if SECRET_SPECS
                    .iter()
                    .any(|spec| !(spec.field)(&mut cfg).is_empty())
                {
                    match Self::migrate_plaintext(primary, store) {
                        Ok(Some(latest)) => cfg = latest,
                        Ok(None) => {}
                        Err(e) => eprintln!("could not migrate channel credentials: {e}"),
                    }
                }
            }
            cfg
        } else {
            legacy.map(Self::load_from).unwrap_or_default()
        };
        cfg.resolve_secrets_readonly(lookup);
        cfg
    }

    fn migrate_plaintext(
        primary: &Path,
        store: impl Fn(&str, &str) -> Result<(), secrets::Unavailable>,
    ) -> std::io::Result<Option<Self>> {
        // Leave plaintext migration to the next load if a writer currently holds config.lock.
        let Some(_lock) =
            crate::file_lock::FileLock::try_exclusive(&primary.with_extension("lock"))?
        else {
            return Ok(None);
        };
        let mut raw = config_store::read_raw_strict_at(primary)?;
        let mut migrated = false;
        for spec in &SECRET_SPECS {
            let Some(value) = config_store::get_path(&raw, spec.account).and_then(|v| v.as_str())
            else {
                continue;
            };
            if !value.is_empty() && store(spec.account, value).is_ok() {
                config_store::apply_patch_op(
                    &mut raw,
                    &ConfigPatchOp::Remove {
                        path: spec.account.into(),
                    },
                );
                migrated = true;
            }
        }
        if migrated {
            if let Err(e) = config_store::write_raw_to(primary, &raw) {
                eprintln!("could not remove migrated credentials from config: {e}");
            }
        }
        config_store::decode_strict(&raw)
            .map(Some)
            .map_err(std::io::Error::other)
    }

    fn resolve_secrets_readonly(
        &mut self,
        lookup: impl Fn(&str) -> Result<Option<String>, secrets::Unavailable>,
    ) {
        for spec in &SECRET_SPECS {
            let field = (spec.field)(self);
            if field.is_empty() {
                if let Ok(Some(value)) = lookup(spec.account) {
                    *field = value;
                }
            }
        }
    }

    /// Resolve formal channel identity without repairing permissions or migrating credentials.
    pub(crate) fn load_readonly() -> Self {
        let primary = paths::config_file();
        let mut config = if primary.is_file() {
            Self::load_from(&primary)
        } else {
            Self::load_from(&paths::legacy_config_file())
        };
        config.resolve_secrets_readonly(secrets::get);
        config
    }

    /// Like `load_without_secrets()`, but propagates filesystem I/O errors (such as sandbox
    /// `PermissionDenied`) instead of silently falling back to defaults. A missing config file
    /// still resolves to `Ok(Self::default())`.
    pub fn try_load_without_secrets() -> std::io::Result<Self> {
        let primary = paths::config_file();
        let legacy = (!crate::dev_instance::is_dev_instance()).then(paths::legacy_config_file);
        Self::try_load_without_secrets_from(&primary, legacy.as_deref())
    }

    fn try_load_without_secrets_from(
        primary: &Path,
        legacy: Option<&Path>,
    ) -> std::io::Result<Self> {
        match Self::try_load_from(primary) {
            Ok(cfg) => {
                harden_file(primary);
                if let Some(dir) = primary.parent() {
                    harden_dir(dir);
                }
                return Ok(cfg);
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        if let Some(legacy) = legacy {
            match Self::try_load_from(legacy) {
                Ok(cfg) => {
                    harden_file(legacy);
                    return Ok(cfg);
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
        }
        Ok(Self::default())
    }

    /// Like `load()` but skips OS-keychain secret resolution/migration entirely.
    ///
    /// Use this from paths that only need non-secret config (UI language, theme, window size,
    /// history limit). They get the on-disk values — in keychain mode the secret fields stay blank,
    /// which is fine since these callers never read them — without ever touching the keychain. This
    /// avoids needless keychain reads on functionally-unrelated commands (e.g. `--version`) and, on
    /// macOS, the password prompt an untrusted/ad-hoc-signed binary would otherwise trigger.
    /// Permissions are still hardened (self-heal), matching `load()`.
    pub fn load_without_secrets() -> Self {
        Self::try_load_without_secrets().unwrap_or_default()
    }
}

/// Restrict a file to owner read/write (0600) on Unix; no-op elsewhere. Best-effort (ignores errors).
#[cfg(unix)]
pub(crate) fn harden_file(path: &Path) {
    harden_to(path, 0o600);
}
#[cfg(not(unix))]
pub(crate) fn harden_file(_path: &Path) {}

/// Restrict a directory to owner-only (0700) on Unix; no-op elsewhere. Best-effort (ignores errors).
#[cfg(unix)]
pub(crate) fn harden_dir(path: &Path) {
    harden_to(path, 0o700);
}
#[cfg(not(unix))]
pub(crate) fn harden_dir(_path: &Path) {}

/// chmod `path` to `mode` only when it differs. Re-chmodding to the same mode still bumps the
/// inode's ctime and emits a filesystem-change event; since `load()` hardens on every read, an
/// unconditional chmod would feed the daemon's config watcher a reload→harden→reload storm.
#[cfg(unix)]
fn harden_to(path: &Path, mode: u32) {
    if crate::development::routing::legacy_system() {
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.permissions().mode() & 0o777 != mode {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn load_migrates_only_successful_plaintext_credentials_and_hydrates_empty_fields() {
        use serde_json::json;
        use std::cell::RefCell;
        let dir = tempdir().unwrap();
        let primary = dir.path().join("config.json");
        let raw = json!({
            "future":true, "general":{"quickReplies":[]},
            "channels":{"ios":{"password":"fallback"},"slack":{"botToken":"one","future":9},
                "telegram":{"botToken":"two"}}
        });
        config_store::write_raw_to(&primary, &raw).unwrap();
        let stored = RefCell::new(BTreeMap::from([(
            secrets::ACCOUNT_FEISHU_SECRET.to_owned(),
            "existing".to_owned(),
        )]));
        let cfg = AppConfig::load_resolved(
            &primary,
            None,
            Some(|account: &str, value: &str| {
                assert!(
                    crate::file_lock::FileLock::try_exclusive(&primary.with_extension("lock"))
                        .unwrap()
                        .is_none()
                );
                if account == secrets::ACCOUNT_IOS_BROKER_PASSWORD {
                    return Err(secrets::Unavailable);
                }
                stored
                    .borrow_mut()
                    .insert(account.to_owned(), value.to_owned());
                Ok(())
            }),
            |account| Ok(stored.borrow().get(account).cloned()),
        );
        assert_eq!(cfg.channels.slack.bot_token, "one");
        assert_eq!(cfg.channels.telegram.bot_token, "two");
        assert_eq!(cfg.channels.feishu.app_secret, "existing");
        assert_eq!(cfg.channels.ios.password, "fallback");
        assert_eq!(stored.borrow().len(), 3);
        assert_eq!(
            config_store::read_raw_strict_at(&primary).unwrap(),
            json!({
                "future":true, "general":{"quickReplies":[]},
                "channels":{"ios":{"password":"fallback"},"slack":{"future":9}}
            })
        );
    }

    #[test]
    fn load_leaves_legacy_and_secret_free_files_unlocked_and_read_only() {
        use std::fs;
        let home = tempdir().unwrap();
        let legacy = home.path().join(".humaninloop/config.json");
        let primary = home.path().join(".askhuman/config.json");
        fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        let text = r#"{"channels":{"ios":{"password":"original"}}}"#;
        fs::write(&legacy, text).unwrap();
        let load = || {
            AppConfig::load_resolved(
                &primary,
                Some(&legacy),
                Some(|_: &str, _: &str| panic!("unexpected Keychain write")),
                |key| Ok((key == secrets::ACCOUNT_TELEGRAM_TOKEN).then(|| "saved".to_owned())),
            )
        };
        let cfg = load();
        assert_eq!(cfg.channels.ios.password, "original");
        assert_eq!(cfg.channels.telegram.bot_token, "saved");
        assert_eq!(fs::read_to_string(&legacy).unwrap(), text);
        assert!(!primary.parent().unwrap().exists());
        assert!(!legacy.with_extension("lock").exists());

        fs::create_dir_all(primary.parent().unwrap()).unwrap();
        fs::write(&primary, "{}").unwrap();
        let cfg = load();
        assert_eq!(cfg.channels.ios.password, "");
        assert_eq!(cfg.channels.telegram.bot_token, "saved");
        assert!(!primary.with_extension("lock").exists());
        assert_eq!(fs::read_to_string(&primary).unwrap(), "{}");

        let _lock = crate::file_lock::FileLock::exclusive(&primary.with_extension("lock")).unwrap();
        fs::write(&primary, text).unwrap();
        assert_eq!(load().channels.ios.password, "original");
        assert_eq!(fs::read_to_string(&primary).unwrap(), text);
    }

    #[cfg(unix)]
    #[test]
    fn collaboration_updates_write_only_changed_overrides() {
        use crate::onboarding::testutil;
        use serde_json::json;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "collaboration_updates_write_only_changed_overrides",
            );
        }
        let path = paths::config_file();
        config_store::write_raw_to(&path, &json!({})).unwrap();
        let saved = AppConfig::update_agent_collaboration(|cfg| {
            cfg.enabled = Some(true);
            cfg.targets.insert("PI".into(), CollabPolicy::Ask);
            cfg.pairs.insert("pi->Codex".into(), CollabPolicy::Deny);
            cfg.max_depth = 100;
        })
        .unwrap();
        assert_eq!(saved.max_depth, 16);
        assert_eq!(saved.pairs["pi->codex"], CollabPolicy::Deny);
        let mut raw = config_store::read_raw_strict_at(&path).unwrap();
        assert_eq!(
            raw,
            json!({"agentCollaboration":{
                "enabled":true, "targets":{"pi":"ask"}, "pairs":{"pi->codex":"deny"}, "maxDepth":16
            }})
        );
        raw["agentCollaboration"]["future"] = json!({});
        raw["agentCollaboration"]["targets"]["future"] = json!("allow");
        config_store::write_raw_to(&path, &raw).unwrap();
        AppConfig::update_agent_collaboration(|cfg| {
            cfg.enabled = None;
            cfg.targets.remove("pi");
            cfg.pairs.remove("pi->codex");
            cfg.default_policy = CollabPolicy::Deny;
        })
        .unwrap();
        assert_eq!(
            config_store::read_raw_strict_at(&path).unwrap(),
            json!({"agentCollaboration":{
                "maxDepth":16, "targets":{"future":"allow"}, "future":{}, "defaultPolicy":"deny"
            }})
        );
    }

    #[test]
    fn collaboration_diff_covers_every_scalar_and_only_changed_rules() {
        use serde_json::json;
        let before = AgentCollaborationConfig {
            targets: [("pi".into(), CollabPolicy::Ask)].into(),
            pairs: [("codex->pi".into(), CollabPolicy::Allow)].into(),
            ..Default::default()
        };
        let after = AgentCollaborationConfig {
            enabled: Some(false),
            default_policy: CollabPolicy::Allow,
            adopt_policy: CollabPolicy::Deny,
            max_depth: 8,
            max_children_per_parent: 16,
            auto_close_grace_secs: 0,
            inherit_worktree_trust: false,
            allow_yolo_spawn: true,
            default_spawn_permission: DefaultSpawnPermission::AgentDefault,
            rex_placement: RexPlacementMode::Tab,
            ..before.clone()
        };
        let changes = diff_agent_collaboration_ops(&before, &after);
        assert_eq!(changes.len(), 10);
        let mut raw = json!({"agentCollaboration":before});
        for op in changes {
            config_store::apply_patch_op(&mut raw, &op);
        }
        assert_eq!(raw["agentCollaboration"], json!(after));
        assert!(diff_agent_collaboration_ops(&after, &after).is_empty());
    }

    #[test]
    fn launch_commands_ignore_unknown_agents_without_resetting_config() {
        let config: AppConfig = serde_json::from_value(serde_json::json!({
            "agentTasks": {
                "enabled": true,
                "launchCommands": {"pi": "pi --flag", "cursor-agent": null, "agy": 123, "codex": null}
            }
        }))
        .unwrap();
        assert!(config.agent_tasks.enabled);
        assert_eq!(
            config.agent_tasks.launch_commands,
            BTreeMap::from([(AgentKind::Pi, "pi --flag".into())])
        );
    }

    #[test]
    fn popup_mode_defaults_for_old_config_and_roundtrips_independent() {
        let old: PopupChannelConfig =
            serde_json::from_str(r#"{"enabled":true,"width":560}"#).unwrap();
        assert_eq!(old.window_mode, PopupWindowMode::Merged);
        assert!(serde_json::to_value(&old)
            .unwrap()
            .get("windowMode")
            .is_none());
        let explicit_merged: PopupChannelConfig =
            serde_json::from_str(r#"{"windowMode":"merged"}"#).unwrap();
        assert_eq!(explicit_merged.window_mode, PopupWindowMode::Merged);
        assert!(serde_json::to_value(&explicit_merged)
            .unwrap()
            .get("windowMode")
            .is_none());
        let independent: PopupChannelConfig =
            serde_json::from_str(r#"{"windowMode":"independent"}"#).unwrap();
        assert_eq!(independent.window_mode, PopupWindowMode::Independent);
        assert_eq!(
            serde_json::to_value(independent).unwrap()["windowMode"],
            "independent"
        );
    }

    #[test]
    fn session_title_defaults_on_without_changing_the_subordinate_switches() {
        let cfg = AppConfig::default().session_title;
        assert!(cfg.enabled.is_none() && cfg.enabled());
        assert!(cfg.sync_terminal && cfg.sync_native && cfg.record_history);
        for kind in crate::agents::AgentKind::ALL {
            assert!(cfg.per_agent.get(kind), "{kind:?}");
            assert!(cfg.rule_for(kind), "{kind:?}");
        }
    }

    #[test]
    fn an_old_session_title_section_keeps_following_the_release_default() {
        let old: AppConfig =
            serde_json::from_str(r#"{"sessionTitle":{"recordHistory":false}}"#).unwrap();
        assert!(!old.session_title.record_history);
        assert!(old.session_title.enabled.is_none() && old.session_title.enabled());
        assert!(serde_json::to_value(&old).unwrap()["sessionTitle"]
            .get("enabled")
            .is_none());
        assert!(old.session_title.sync_terminal && old.session_title.sync_native);
        assert!(old.session_title.per_agent.claude);

        let partial: AppConfig = serde_json::from_str(
            r#"{"sessionTitle":{"perAgent":{"codex":false},"syncNative":false}}"#,
        )
        .unwrap();
        assert!(!partial.session_title.per_agent.codex);
        assert!(partial.session_title.per_agent.cursor);
        assert!(!partial.session_title.sync_native);
        assert!(partial.session_title.sync_terminal);
    }

    #[test]
    fn session_title_round_trips_in_camel_case() {
        let mut cfg = AppConfig::default();
        cfg.session_title.enabled = Some(false);
        cfg.session_title.per_agent.pi = false;
        cfg.session_title.sync_terminal = false;
        let json = serde_json::to_value(&cfg).unwrap();
        assert_eq!(json["sessionTitle"]["enabled"], false);
        assert_eq!(json["sessionTitle"]["perAgent"]["pi"], false);
        assert_eq!(json["sessionTitle"]["syncTerminal"], false);
        assert_eq!(json["sessionTitle"]["syncNative"], true);
        let back: AppConfig = serde_json::from_value(json).unwrap();
        assert_eq!(back.session_title, cfg.session_title);
    }

    #[test]
    fn the_title_rule_needs_the_master_switch_and_the_agents_row() {
        use crate::agents::AgentKind;
        let mut cfg = SessionTitleConfig {
            enabled: Some(true),
            ..Default::default()
        };
        cfg.per_agent.grok = false;
        assert!(cfg.rule_for(AgentKind::Claude));
        assert!(!cfg.rule_for(AgentKind::Grok));
        cfg.enabled = Some(false);
        assert!(!cfg.rule_for(AgentKind::Claude));
    }

    #[test]
    fn defaults_are_correct() {
        let c = AppConfig::default();
        assert_eq!(c.general.theme, ThemeMode::System);
        assert_eq!(c.general.language, "auto");
        assert!(c.general.new_window_design);
        assert!(c.general.always_on_top);
        assert_eq!(c.general.appear_animation, PopupAnimation::Alert);
        assert_eq!(c.general.window_effect, WindowEffect::Blur);
        assert_eq!(c.general.speech_language, "auto");
        assert_eq!(c.general.speech_shortcut, "cmd+d");
        assert_eq!(c.general.history_limit, None);
        assert_eq!(c.general.history_limit(), DEFAULT_HISTORY_LIMIT);
        assert_eq!(c.general.menu_bar_icon, MenuBarIconMode::Always);
        assert!(c.general.popup_prewarm);
        assert!(c.channels.popup.enabled);
        assert_eq!(c.channels.popup.window_mode, PopupWindowMode::Merged);
        assert_eq!(c.channels.popup.width, 560.0);
        assert_eq!(c.channels.popup.height, 620.0);
        assert!(c.channels.popup.remember_size);
        assert!(!c.channels.telegram.enabled);
        assert_eq!(c.channels.telegram.api_base_url, "https://api.telegram.org");
        assert!(!c.channels.dingding.enabled);
        assert!(c.channels.dingding.client_id.is_empty());
        assert!(c.channels.dingding.card_template_id.is_empty());
        assert!(c
            .channels
            .dingding
            .permission_confirm_card_template_id
            .is_empty());
        // 文本附件预览开关默认开启。
        assert!(c.channels.dingding.inline_small_text);
        assert!(c.channels.dingding.convert_text_to_docx);
        // 飞书默认未启用、字段为空、域名为飞书国内。
        assert!(!c.channels.feishu.enabled);
        assert!(c.channels.feishu.app_id.is_empty());
        assert_eq!(c.channels.feishu.base_url, "https://open.feishu.cn");
        // Slack 默认未启用、字段为空。
        assert!(!c.channels.slack.enabled);
        assert!(c.channels.slack.bot_token.is_empty());
        assert!(c.channels.slack.app_token.is_empty());
        assert!(c.channels.slack.user_id.is_empty());
        // iOS is off by default; the ports are the usual MQTT-over-TLS and WSS ones.
        assert!(!c.channels.ios.enabled);
        assert_eq!((c.channels.ios.port, c.channels.ios.ws_port), (8883, 8084));
        assert!(c.channels.ios.host.is_empty() && c.channels.ios.password.is_empty());
        assert!(!c.channels.ios.insecure_local);
        // On-demand IM delivery defaults to true when omitted; auto_end_watch defaults to true.
        assert_eq!(c.channels.auto_activation, None);
        assert!(c.channels.auto_activation());
        assert!(c.channels.auto_end_watch);
        assert!(!c.agent_tasks.enabled);
        assert_eq!(c.agent_tasks.permission_prompt, AgentTaskPermission::Ask);
    }

    #[test]
    fn window_effect_solid_round_trips() {
        let json = serde_json::to_string(&WindowEffect::Solid).unwrap();
        assert_eq!(json, "\"solid\"");
        assert_eq!(
            serde_json::from_str::<WindowEffect>(&json).unwrap(),
            WindowEffect::Solid
        );
    }

    #[test]
    fn old_config_without_ios_section_loads_and_partial_ios_keeps_port_defaults() {
        let old: AppConfig =
            serde_json::from_str(r#"{"channels":{"autoActivation":true}}"#).unwrap();
        assert_eq!(old.channels.ios, IosChannelConfig::default());
        let partial: AppConfig = serde_json::from_str(
            r#"{"channels":{"ios":{"enabled":true,"host":"broker.example","username":"u1"}}}"#,
        )
        .unwrap();
        let ios = &partial.channels.ios;
        assert!(ios.enabled);
        assert_eq!(
            (ios.host.as_str(), ios.port, ios.ws_port),
            ("broker.example", 8883, 8084)
        );
        // The test-only flag stays out of serialized configs unless it is on.
        let json = serde_json::to_value(&partial).unwrap();
        assert!(json["channels"]["ios"].get("insecureLocal").is_none());
        assert_eq!(json["channels"]["ios"]["relayUrl"], "");
    }

    #[test]
    fn ios_direct_config_is_additive_and_needs_no_broker() {
        let mut config = AppConfig::default();
        config.channels.ios.enabled = true;
        let broker = serde_json::to_value(&config.channels.ios).unwrap();
        for key in ["mode", "directHost", "directPort"] {
            assert!(broker.get(key).is_none());
        }
        assert!(!crate::app::is_ios_active(&config));
        config.channels.ios.mode = IosTransportMode::Direct;
        assert!(crate::app::is_ios_active(&config));
        assert_eq!(config.channels.ios.effective_direct_port(), 48791);
        config.channels.ios.enabled = false;
        assert!(!crate::app::is_ios_active(&config));
        let mut direct = broker;
        direct["mode"] = "direct".into();
        direct["enabled"] = false.into();
        direct["directHost"] = "mac.example".into();
        direct["directPort"] = 1234.into();
        let cfg: IosChannelConfig = serde_json::from_value(direct.clone()).unwrap();
        assert_eq!(cfg.effective_direct_port(), 1234);
        assert_eq!(cfg.mode, IosTransportMode::Direct);
        assert_eq!(serde_json::to_value(cfg).unwrap(), direct);
    }

    #[test]
    fn ios_alert_timing_defaults_to_fifteen_minutes_and_is_clamped() {
        // Old configs (and partial iOS sections) have no `alertAfterSecs`: they get the default.
        let old: AppConfig =
            serde_json::from_str(r#"{"channels":{"ios":{"enabled":true}}}"#).unwrap();
        assert_eq!(old.channels.ios.alert_after_secs, 900);
        assert_eq!(old.channels.ios.effective_alert_after_secs(), 900);
        assert_eq!(IosChannelConfig::default().alert_after_secs, 900);

        // `0` means "push at once" and must survive a round trip as written.
        let immediate: AppConfig =
            serde_json::from_str(r#"{"channels":{"ios":{"alertAfterSecs":0}}}"#).unwrap();
        assert_eq!(immediate.channels.ios.effective_alert_after_secs(), 0);
        let json = serde_json::to_value(&immediate).unwrap();
        assert_eq!(json["channels"]["ios"]["alertAfterSecs"], 0);

        // An out-of-range value is kept in the file but never acted on.
        let wild: AppConfig =
            serde_json::from_str(r#"{"channels":{"ios":{"alertAfterSecs":999999999}}}"#).unwrap();
        assert_eq!(wild.channels.ios.alert_after_secs, 999_999_999);
        assert_eq!(wild.channels.ios.effective_alert_after_secs(), 86_400);
    }

    #[test]
    fn an_empty_relay_setting_means_the_built_in_relay_and_an_address_always_wins() {
        // An explicit address is used as written (trimmed), whatever the build ships.
        assert_eq!(
            effective_relay_url_with("  https://relay.example.com/ah  ", "https://public.example"),
            "https://relay.example.com/ah"
        );
        assert_eq!(
            effective_relay_url_with("https://relay.example.com", ""),
            "https://relay.example.com"
        );
        // Empty or blank means the built-in address, so the file keeps following newer versions.
        assert_eq!(
            effective_relay_url_with("", " https://public.example "),
            "https://public.example"
        );
        assert_eq!(
            effective_relay_url_with("   ", "https://public.example"),
            "https://public.example"
        );
        // A build without a public relay keeps the old meaning: empty is no relay.
        assert_eq!(effective_relay_url_with("", ""), "");

        // The setting itself is never rewritten by resolving it.
        let cfg = IosChannelConfig::default();
        assert_eq!(cfg.relay_url, "");
        assert_eq!(cfg.effective_relay_url(), IOS_DEFAULT_RELAY_URL);
        assert_eq!(cfg.relay_url, "");
        let own = IosChannelConfig {
            relay_url: "https://relay.example.com".into(),
            ..IosChannelConfig::default()
        };
        assert_eq!(own.effective_relay_url(), "https://relay.example.com");
    }

    #[test]
    fn away_settings_default_on_and_the_push_wait_is_clamped() {
        // Old configs have no `away` section: capsule and welcome-back on, push after a minute.
        let old: AppConfig = serde_json::from_str(r#"{"general":{"theme":"dark"}}"#).unwrap();
        assert!(old.general.away.capsule);
        assert!(old.general.away.welcome_back);
        assert_eq!(old.general.away.push_after_secs, 60);
        assert_eq!(old.general.away.effective_push_after_secs(), 60);

        // A partial section keeps the other defaults; `0` (push at once) survives a round trip.
        let partial: AppConfig =
            serde_json::from_str(r#"{"general":{"away":{"capsule":false,"pushAfterSecs":0}}}"#)
                .unwrap();
        assert!(!partial.general.away.capsule);
        assert!(partial.general.away.welcome_back);
        assert_eq!(partial.general.away.effective_push_after_secs(), 0);
        let json = serde_json::to_value(&partial).unwrap();
        assert_eq!(json["general"]["away"]["capsule"], false);
        assert_eq!(json["general"]["away"]["pushAfterSecs"], 0);

        // An out-of-range value stays in the file but is never acted on.
        let wild: AppConfig =
            serde_json::from_str(r#"{"general":{"away":{"pushAfterSecs":999999999}}}"#).unwrap();
        assert_eq!(wild.general.away.push_after_secs, 999_999_999);
        assert_eq!(wild.general.away.effective_push_after_secs(), 86_400);
    }

    #[test]
    fn away_mode_only_ever_shortens_the_phone_push_wait() {
        let away = AwayConfig::default(); // 60 s
                                          // Not away: the iOS channel's own timing, whatever it is.
        assert_eq!(away.alert_after_secs(900, false), 900);
        assert_eq!(away.alert_after_secs(0, false), 0);
        // Away: a minute, unless the channel is already quicker.
        assert_eq!(away.alert_after_secs(900, true), 60);
        assert_eq!(away.alert_after_secs(30, true), 30);
        assert_eq!(away.alert_after_secs(0, true), 0);
        // A longer away wait than the channel timing changes nothing.
        let slow = AwayConfig {
            push_after_secs: 3600,
            ..AwayConfig::default()
        };
        assert_eq!(slow.alert_after_secs(900, true), 900);
        // "At once" while away.
        let at_once = AwayConfig {
            push_after_secs: 0,
            ..AwayConfig::default()
        };
        assert_eq!(at_once.alert_after_secs(900, true), 0);
    }

    #[test]
    fn quick_replies_default_to_the_factory_list_and_an_edited_list_replaces_it() {
        use crate::i18n::Lang;
        // Old configs have no `quickReplies`: never edited, so the factory five follow the language.
        let old: AppConfig = serde_json::from_str(r#"{"general":{}}"#).unwrap();
        assert_eq!(old.general.quick_replies, None);
        let en = old.general.effective_quick_replies(Lang::En);
        assert_eq!(en.len(), 5);
        assert_eq!(en[0], "Continue");
        assert_eq!(old.general.effective_quick_replies(Lang::Zh)[0], "继续");

        // `null` in the file is the same as absent.
        let null: AppConfig = serde_json::from_str(r#"{"general":{"quickReplies":null}}"#).unwrap();
        assert_eq!(null.general.quick_replies, None);

        // An edited list is the user's, in the order they gave, whatever the language.
        let edited: AppConfig =
            serde_json::from_str(r#"{"general":{"quickReplies":["Go on","Wait"]}}"#).unwrap();
        assert_eq!(
            edited.general.effective_quick_replies(Lang::Zh),
            vec!["Go on".to_string(), "Wait".to_string()]
        );
        let json = serde_json::to_value(&edited).unwrap();
        assert_eq!(
            json["general"]["quickReplies"],
            serde_json::json!(["Go on", "Wait"])
        );

        // Deleting every reply is a choice too: it does not bring the factory ones back.
        let emptied: AppConfig =
            serde_json::from_str(r#"{"general":{"quickReplies":[]}}"#).unwrap();
        assert!(emptied.general.effective_quick_replies(Lang::En).is_empty());
    }

    #[test]
    fn quick_replies_are_kept_to_what_the_menu_can_hold() {
        let long = "x".repeat(QUICK_REPLY_MAX_CHARS + 50);
        let many: Vec<String> = (0..QUICK_REPLIES_MAX + 4)
            .map(|i| format!("reply {i}"))
            .collect();
        let cleaned = sanitize_quick_replies(
            &[
                vec!["  padded  ".to_string(), "   ".to_string(), long.clone()],
                many,
            ]
            .concat(),
        );
        assert_eq!(cleaned.len(), QUICK_REPLIES_MAX, "at most ten");
        assert_eq!(cleaned[0], "padded", "trimmed, blank ones dropped");
        assert_eq!(
            cleaned[1].chars().count(),
            QUICK_REPLY_MAX_CHARS,
            "cut by characters"
        );
        // Characters, not bytes: a cut never lands inside a character.
        let wide = "回".repeat(QUICK_REPLY_MAX_CHARS + 5);
        let cut = sanitize_quick_replies(&[wide]);
        assert_eq!(cut[0].chars().count(), QUICK_REPLY_MAX_CHARS);
        // The list in the file is cleaned the same way when the menu reads it.
        let general = GeneralConfig {
            quick_replies: Some(vec!["  one ".into(), "".into()]),
            ..Default::default()
        };
        assert_eq!(
            general.effective_quick_replies(crate::i18n::Lang::En),
            vec!["one".to_string()]
        );
    }

    #[test]
    fn every_secret_account_is_the_json_path_of_its_field() {
        // The CLI redacts `config show` output and finds plaintext fallbacks by resolving the
        // account as a dotted JSON path, so the two must never drift apart.
        for spec in SECRET_SPECS.iter() {
            let mut cfg = AppConfig::default();
            *(spec.field)(&mut cfg) = "marker".into();
            let json = serde_json::to_value(&cfg).unwrap();
            let found = spec
                .account
                .split('.')
                .try_fold(&json, |node, segment| node.get(segment));
            assert_eq!(
                found.and_then(|value| value.as_str()),
                Some("marker"),
                "{} does not lead to its config field",
                spec.account
            );
        }
    }

    #[test]
    fn broker_password_is_a_keychain_secret() {
        assert!(SECRET_SPECS
            .iter()
            .any(|spec| spec.account == secrets::ACCOUNT_IOS_BROKER_PASSWORD));
        let mut cfg = AppConfig::default();
        cfg.channels.ios.password = "pw".into();
        let spec = SECRET_SPECS
            .iter()
            .find(|spec| spec.account == secrets::ACCOUNT_IOS_BROKER_PASSWORD)
            .unwrap();
        assert_eq!((spec.field)(&mut cfg), "pw");
    }

    #[test]
    fn missing_auto_end_watch_defaults_to_true() {
        // 老配置文件缺 `autoEndWatch` 字段 → 容器级 `#[serde(default)]` 回退到 ChannelsConfig::default() 的 true。
        let json = r#"{"channels":{"autoActivation":true}}"#;
        let c: AppConfig = serde_json::from_str(json).unwrap();
        assert_eq!(c.channels.auto_activation, Some(true));
        assert!(c.channels.auto_activation());
        assert!(c.channels.auto_end_watch);
    }

    #[test]
    fn new_window_design_defaults_on_regardless_of_legacy_mode_or_labs_visibility() {
        for input in [
            "{}",
            r#"{"general":{},"experimental":{"enabled":true}}"#,
            r#"{"experimental":{"persistentInbox":false}}"#,
            r#"{"experimental":{"enabled":true,"persistentInbox":true}}"#,
        ] {
            let config: AppConfig = serde_json::from_str(input).unwrap();
            assert!(config.general.new_window_design);
            assert_eq!(config.experimental.inbox_mini_style, InboxMiniStyle::Card);
            assert!(!config.experimental.inbox_raise_on_ask);
            assert!(config.experimental.inbox_system_notifications);
            let saved = serde_json::to_value(config).unwrap();
            assert_eq!(saved["general"]["newWindowDesign"], true);
            assert!(saved["experimental"].get("persistentInbox").is_none());
        }
    }

    #[test]
    fn classic_opt_out_and_reminder_choices_survive_a_save() {
        let config: AppConfig = serde_json::from_value(serde_json::json!({
            "general": {"newWindowDesign": false},
            "experimental": {
                "enabled": true,
                "persistentInbox": true,
                "inboxMiniStyle": "line",
                "inboxRaiseOnAsk": true,
                "inboxSystemNotifications": false
            }
        }))
        .unwrap();
        let saved = serde_json::to_value(config).unwrap();
        assert_eq!(saved["general"]["newWindowDesign"], false);
        assert!(saved["experimental"].get("persistentInbox").is_none());
        let restored: AppConfig = serde_json::from_value(saved).unwrap();
        assert!(!restored.general.new_window_design);
        assert_eq!(restored.experimental.inbox_mini_style, InboxMiniStyle::Line);
        assert!(restored.experimental.inbox_raise_on_ask);
        assert!(!restored.experimental.inbox_system_notifications);
    }

    #[test]
    fn vertical_questions_default_on_but_an_explicit_choice_is_preserved() {
        // 出厂默认：多问题纵向平铺；「实验」Tab 仍默认隐藏。
        let c = AppConfig::default();
        assert!(c.experimental.vertical_questions);
        assert!(!c.experimental.enabled);

        // 缺整个 experimental 段、或只缺该字段的老配置，都跟随默认。
        let no_section: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(no_section.experimental.vertical_questions);
        let no_field: AppConfig =
            serde_json::from_str(r#"{"experimental":{"enabled":true}}"#).unwrap();
        assert!(no_field.experimental.enabled);
        assert!(no_field.experimental.vertical_questions);

        // 已落盘的显式值不被默认值覆盖（含设置页保存下来的 false）。
        let explicit_off: AppConfig =
            serde_json::from_str(r#"{"experimental":{"verticalQuestions":false}}"#).unwrap();
        assert!(!explicit_off.experimental.vertical_questions);
        let roundtrip: AppConfig =
            serde_json::from_str(&serde_json::to_string(&explicit_off).unwrap()).unwrap();
        assert!(!roundtrip.experimental.vertical_questions);
    }

    #[test]
    fn agent_notes_default_on_independently_of_labs_and_preserve_saved_choices() {
        let defaults = AppConfig::default().experimental;
        assert!(defaults.agent_notes);
        assert!(!defaults.enabled);
        assert!(!defaults.note_alert);

        let no_section: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(no_section.experimental.agent_notes);
        let no_field: AppConfig =
            serde_json::from_str(r#"{"experimental":{"enabled":true}}"#).unwrap();
        assert!(no_field.experimental.enabled && no_field.experimental.agent_notes);

        let off: AppConfig =
            serde_json::from_str(r#"{"experimental":{"agentNotes":false}}"#).unwrap();
        assert!(!off.experimental.agent_notes);
        assert!(!off.experimental.note_alert);

        let saved: AppConfig = serde_json::from_str(
            r#"{"experimental":{"enabled":true,"agentNotes":false,"noteAlert":true}}"#,
        )
        .unwrap();
        let written = serde_json::to_value(&saved).unwrap();
        assert_eq!(written["experimental"]["agentNotes"], false);
        assert_eq!(written["experimental"]["noteAlert"], true);
        let roundtrip: AppConfig = serde_json::from_value(written).unwrap();
        assert!(!roundtrip.experimental.agent_notes);
        assert!(roundtrip.experimental.note_alert);
    }

    #[test]
    fn sparse_defaults_follow_release_defaults_when_omitted_and_preserve_explicit_values() {
        let omitted: AppConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(omitted.general.history_limit, None);
        assert_eq!(omitted.general.history_limit(), 2000);
        assert_eq!(omitted.channels.auto_activation, None);
        assert!(omitted.channels.auto_activation());
        assert_eq!(omitted.session_title.enabled, None);
        assert!(omitted.session_title.enabled());
        assert_eq!(omitted.agent_collaboration.enabled, None);
        assert!(omitted.agent_collaboration.enabled());

        // Sparse disk JSON omits unset fields while display JSON materializes concrete values.
        let disk_json = serde_json::to_value(&omitted).unwrap();
        assert!(disk_json["general"].get("historyLimit").is_none());
        assert!(disk_json["channels"].get("autoActivation").is_none());
        assert!(disk_json["sessionTitle"].get("enabled").is_none());
        assert!(disk_json["agentCollaboration"].get("enabled").is_none());

        let display_json = serde_json::to_value(omitted.for_display()).unwrap();
        assert_eq!(display_json["general"]["historyLimit"], 2000);
        assert_eq!(display_json["channels"]["autoActivation"], true);
        assert_eq!(display_json["sessionTitle"]["enabled"], true);
        assert_eq!(display_json["agentCollaboration"]["enabled"], true);

        // Explicit old or new values stay persisted verbatim across round-trips.
        let explicit: AppConfig = serde_json::from_str(
            r#"{"general":{"historyLimit":200},"channels":{"autoActivation":false},"sessionTitle":{"enabled":false},"agentCollaboration":{"enabled":false}}"#,
        )
        .unwrap();
        assert_eq!(explicit.general.history_limit, Some(200));
        assert_eq!(explicit.general.history_limit(), 200);
        assert_eq!(explicit.channels.auto_activation, Some(false));
        assert!(!explicit.channels.auto_activation());
        assert_eq!(explicit.session_title.enabled, Some(false));
        assert!(!explicit.session_title.enabled());
        assert_eq!(explicit.agent_collaboration.enabled, Some(false));
        assert!(!explicit.agent_collaboration.enabled());

        let saved = serde_json::to_value(&explicit).unwrap();
        assert_eq!(saved["general"]["historyLimit"], 200);
        assert_eq!(saved["channels"]["autoActivation"], false);
        assert_eq!(saved["sessionTitle"]["enabled"], false);
        assert_eq!(saved["agentCollaboration"]["enabled"], false);
    }

    #[test]
    fn missing_file_returns_default() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("nope.json");
        let c = AppConfig::load_from(&path);
        assert!(c.general.new_window_design);
        assert!(c.general.always_on_top);
    }

    #[test]
    fn partial_json_fills_defaults() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, r#"{"general":{"theme":"dark"}}"#).unwrap();
        let c = AppConfig::load_from(&path);
        assert_eq!(c.general.theme, ThemeMode::Dark);
        // 缺失字段走默认
        assert!(c.general.new_window_design);
        assert!(c.general.always_on_top);
        assert!(c.channels.popup.enabled);
    }

    #[test]
    fn unknown_fields_ignored() {
        // 旧版 markdownRenderer 字段应被忽略而非报错
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{"general":{"markdownRenderer":"webview","theme":"light"}}"#,
        )
        .unwrap();
        let c = AppConfig::load_from(&path);
        assert_eq!(c.general.theme, ThemeMode::Light);
    }

    #[test]
    fn round_trip_save_load() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut c = AppConfig::default();
        c.general.theme = ThemeMode::Dark;
        c.channels.telegram.enabled = true;
        c.channels.telegram.chat_id = "12345".to_string();
        c.save_to(&path).unwrap();
        let loaded = AppConfig::load_from(&path);
        assert_eq!(loaded.general.theme, ThemeMode::Dark);
        assert!(loaded.channels.telegram.enabled);
        assert_eq!(loaded.channels.telegram.chat_id, "12345");
    }

    #[test]
    fn menu_bar_icon_preserves_explicit_values_and_defaults_to_always() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.json");

        std::fs::write(&path, r#"{"general":{"menuBarIcon":"off"}}"#).unwrap();
        let c = AppConfig::load_from(&path);
        assert_eq!(c.general.menu_bar_icon, MenuBarIconMode::Off);

        std::fs::write(&path, r#"{"general":{"menuBarIcon":"active"}}"#).unwrap();
        let c = AppConfig::load_from(&path);
        assert_eq!(c.general.menu_bar_icon, MenuBarIconMode::Active);

        std::fs::write(&path, r#"{"general":{"menuBarIcon":"always"}}"#).unwrap();
        let c = AppConfig::load_from(&path);
        assert_eq!(c.general.menu_bar_icon, MenuBarIconMode::Always);

        // A legacy config without the field adopts the new default.
        std::fs::write(&path, r#"{"general":{"theme":"dark"}}"#).unwrap();
        let c = AppConfig::load_from(&path);
        assert_eq!(c.general.menu_bar_icon, MenuBarIconMode::Always);

        // An invalid enum value makes the config fall back to the complete default.
        std::fs::write(&path, r#"{"general":{"menuBarIcon":"bogus"}}"#).unwrap();
        let c = AppConfig::load_from(&path);
        assert_eq!(c.general.menu_bar_icon, MenuBarIconMode::Always);
    }

    #[test]
    fn daemon_lifecycle_parses_lowercase_and_defaults() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, r#"{"general":{"daemonLifecycle":"keepalive"}}"#).unwrap();
        let c = AppConfig::load_from(&path);
        assert_eq!(c.general.daemon_lifecycle, DaemonLifecycleMode::KeepAlive);
        // 缺字段 → 默认 Activity（旧配置零影响）。
        std::fs::write(&path, r#"{"general":{"theme":"dark"}}"#).unwrap();
        let c = AppConfig::load_from(&path);
        assert_eq!(c.general.daemon_lifecycle, DaemonLifecycleMode::Activity);
    }

    #[cfg(unix)]
    #[test]
    fn saved_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.json");
        AppConfig::default().save_to(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "config file must be owner read/write only");
    }

    #[test]
    fn try_load_without_secrets_returns_defaults_when_missing() {
        let dir = tempdir().unwrap();
        let primary = dir.path().join("missing.json");
        let legacy = dir.path().join("legacy-missing.json");
        let cfg = AppConfig::try_load_without_secrets_from(&primary, Some(&legacy)).unwrap();
        assert!(cfg.session_title.enabled());
        assert!(cfg.agent_collaboration.enabled());
    }

    #[test]
    fn agent_collaboration_defaults_on_independently_of_labs_visibility() {
        assert_eq!(AppConfig::default().agent_collaboration.enabled, None);
        assert!(AppConfig::default().agent_collaboration.enabled());
        let labs_only: AppConfig =
            serde_json::from_str(r#"{"experimental":{"enabled":true}}"#).unwrap();
        assert!(labs_only.experimental.enabled);
        assert!(labs_only.agent_collaboration.enabled());
        let explicit_off: AppConfig =
            serde_json::from_str(r#"{"agentCollaboration":{"enabled":false}}"#).unwrap();
        assert_eq!(explicit_off.agent_collaboration.enabled, Some(false));
        assert!(!explicit_off.agent_collaboration.enabled());
    }

    #[test]
    fn omitted_spawn_policy_inherits_without_enabling_yolo() {
        let old: AgentCollaborationConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(
            old.default_spawn_permission,
            DefaultSpawnPermission::Inherit
        );
        assert!(!old.allow_yolo_spawn);
        let mut edited = old.clone();
        edited.default_spawn_permission = DefaultSpawnPermission::AgentDefault;
        let mut disk = old.clone();
        disk.apply_settings(&old, edited.clone());
        let value = serde_json::to_value(&disk).unwrap();
        assert_eq!(value["defaultSpawnPermission"], "agent-default");
        assert_eq!(
            serde_json::from_value::<AgentCollaborationConfig>(value).unwrap(),
            edited
        );
    }

    #[test]
    fn collaboration_limits_default_only_when_missing() {
        let defaults = AgentCollaborationConfig::default();
        assert_eq!(defaults.max_children_per_parent, 24);
        assert_eq!(defaults.auto_close_grace_secs, 600);

        let dir = tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, r#"{"agentCollaboration":{}}"#).unwrap();
        assert_eq!(AppConfig::load_from(&path).agent_collaboration, defaults);
        std::fs::write(
            &path,
            r#"{"agentCollaboration":{"maxChildrenPerParent":16}}"#,
        )
        .unwrap();
        let saved = AppConfig::load_from(&path).agent_collaboration;
        assert_eq!(saved.max_children_per_parent, 16);
        assert_eq!(saved.auto_close_grace_secs, 600);
    }

    #[test]
    fn collaboration_grace_is_clamped_on_sanitize_and_disk_load() {
        let config = AgentCollaborationConfig {
            auto_close_grace_secs: 86_401,
            ..Default::default()
        };
        assert_eq!(config.sanitize().auto_close_grace_secs, 86_400);

        let dir = tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{"agentCollaboration":{"autoCloseGraceSecs":90000}}"#,
        )
        .unwrap();
        let saved = AppConfig::try_load_from(&path).unwrap().agent_collaboration;
        assert_eq!(saved.auto_close_grace_secs, 86_400);
    }

    #[test]
    fn worktree_trust_defaults_on_and_respects_settings_edits() {
        let previous = AgentCollaborationConfig::default();
        assert!(previous.inherit_worktree_trust);
        let old: AgentCollaborationConfig = serde_json::from_str("{}").unwrap();
        assert!(old.inherit_worktree_trust);
        let mut disk: AgentCollaborationConfig =
            serde_json::from_str(r#"{"inheritWorktreeTrust":false}"#).unwrap();
        assert!(!disk.inherit_worktree_trust);
        disk.apply_settings(&previous, previous.clone());
        assert!(!disk.inherit_worktree_trust);
        let before = disk.clone();
        disk.apply_settings(&before, previous);
        assert!(disk.inherit_worktree_trust);
    }

    #[test]
    fn stale_collaboration_settings_only_replace_edited_fields() {
        let previous = AgentCollaborationConfig::default().for_display();
        let mut disk = AgentCollaborationConfig {
            default_policy: CollabPolicy::Deny,
            adopt_policy: CollabPolicy::Allow,
            max_depth: 2,
            max_children_per_parent: 16,
            auto_close_grace_secs: 120,
            allow_yolo_spawn: true,
            default_spawn_permission: DefaultSpawnPermission::AgentDefault,
            rex_placement: RexPlacementMode::Tab,
            ..Default::default()
        };
        let mut expected = disk.clone();
        // Saving an unrelated field must not pin disk's sparse `enabled: None`.
        let mut next = previous.clone();
        next.auto_close_grace_secs = 0;
        disk.apply_settings(&previous, next);
        expected.auto_close_grace_secs = 0;
        assert_eq!(disk, expected);
        assert_eq!(disk.enabled, None);

        // Explicitly toggling the master switch writes Some(false).
        let mut next = previous.clone();
        next.enabled = Some(false);
        disk.apply_settings(&previous, next);
        expected.enabled = Some(false);
        assert_eq!(disk, expected);
    }

    #[cfg(unix)]
    #[test]
    fn try_load_without_secrets_propagates_permission_denied() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempdir().unwrap();
        let locked_dir = dir.path().join("locked");
        std::fs::create_dir(&locked_dir).unwrap();
        let path = locked_dir.join("config.json");
        std::fs::write(&path, r#"{"sessionTitle":{"enabled":true}}"#).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let err = AppConfig::try_load_without_secrets_from(&path, None);
        // Restore permissions before asserting so TempDir cleanup succeeds even on failure.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        if unsafe { libc::geteuid() } != 0 {
            let err = err.expect_err("unreadable config must not silently fall back to defaults");
            assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        }
    }
}
