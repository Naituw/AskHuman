//! `AskHuman channel ios --agent-guide`: what an Agent reads to set the mobile app channel up with
//! the user (`docs/specs/ios-setup-experience.md` §7).
//!
//! The text is compiled in, so it follows the version. The state it reports is built from what
//! the computer knows without a credential: [`GuideState`] has no field a password, token or pairing
//! code could travel in.

use crate::config::{AppConfig, DaemonLifecycleMode, IosTransportMode};
use crate::i18n::Lang;
use crate::ios::gateway::GatewayState;

/// The page that gets a phone into the TestFlight beta; the settings card shows it as a QR code
/// (`src/views/settings/iosLinks.ts`), and the terminal setup flow prints it before pairing.
pub(crate) const JOIN_URL: &str = "https://naituw.github.io/AskHuman/";
pub(crate) const ANDROID_APK_URL: &str = "https://github.com/Naituw/AskHuman/releases";

/// The wiki page that carries the facts about the brokers, and the sections the self-hosted
/// notes point at (`src/views/settings/iosBrokers.ts` links the same ones).
const WIKI: &str = "https://github.com/Naituw/AskHuman/blob/main/docs/wiki";
const WIKI_CLOUDFLARE: (&str, &str) = ("路径四cloudflare-workers", "path-4-cloudflare-workers");
const WIKI_MOSQUITTO: (&str, &str) = ("路径三自建-mosquitto", "path-3-self-hosted-mosquitto");
const WIKI_VERIFY: (&str, &str) = ("怎样自己验证", "verify-a-broker-yourself");
const CLOUDFLARE_DEPLOY_URL: &str =
    "https://deploy.workers.cloudflare.com/?url=https://github.com/Naituw/AskHuman/tree/main/ios/Tools/cloudflare-broker";

/// The setup guide of the mobile app channel in the reader's language (`docs/wiki/ios-setup*.md`);
/// the same address as `iosSetupGuideUrl` in `src/views/settings/iosLinks.ts`.
pub(crate) fn setup_guide_url(lang: Lang) -> String {
    match lang {
        Lang::Zh => format!("{WIKI}/ios-setup.md"),
        Lang::En => format!("{WIKI}/ios-setup.en.md"),
    }
}

/// What a person gives their Agent to have it set the channel up: it starts from this command's
/// guide. Word for word the settings card's `settings.channels.ios.agentPrompt`
/// (`src/i18n`), which the setup wizard's tile shows too.
pub(crate) fn agent_prompt(lang: Lang) -> &'static str {
    match lang {
        Lang::Zh => {
            "请帮我配置 AskHuman 的多设备互联（iOS / Android / 关联电脑）。先运行以下命令。\nAskHuman channel ios --agent-guide\n然后按输出的步骤做。"
        }
        Lang::En => {
            "Please set up AskHuman's Multi-Device Interconnect (iOS / Android / linked computers). Run this command first.\nAskHuman channel ios --agent-guide\nThen follow the steps it prints."
        }
    }
}

// ——— what is known ———

/// The hosted service a broker host belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Emqx,
    Flespi,
    Cloudflare,
    /// Self-hosted, or a service the settings form has no steps for.
    Other,
}

/// The service a host name belongs to, by the same suffixes as the settings form
/// (`src/views/settings/iosBrokers.ts`); `None` while no host is set.
pub fn provider_of(host: &str) -> Option<Provider> {
    let name = host.trim().to_lowercase();
    let name = name.strip_suffix('.').unwrap_or(&name);
    if name.is_empty() {
        return None;
    }
    Some(
        if name.ends_with(".emqxsl.cn") || name.ends_with(".emqxsl.com") {
            Provider::Emqx
        } else if name.ends_with(".flespi.io") {
            Provider::Flespi
        } else if name.ends_with(".workers.dev") {
            Provider::Cloudflare
        } else {
            Provider::Other
        },
    )
}

/// What the gateway of the running daemon reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gateway {
    pub connected: bool,
    /// The transport in use (`tls`, `wss`, `tcp` or `direct`).
    pub via: Option<String>,
    pub last_error: Option<String>,
    /// Phones whose pairing is complete.
    pub paired: usize,
    /// Of those, the ones that are online now.
    pub online: usize,
    /// Computers whose pairing is complete.
    pub mac_peers: usize,
    /// Of those, the ones that are online now.
    pub mac_online: usize,
    /// Pending 24h computer invitations (waiting, requested, or approved).
    pub mac_invites: usize,
    /// Pending computer join requests awaiting completion.
    pub mac_joins: usize,
}

impl Gateway {
    pub fn from_state(state: &GatewayState) -> Self {
        let paired: Vec<_> = state
            .phones
            .iter()
            .filter(|p| p.state == "active")
            .collect();
        let macs: Vec<_> = state
            .mac_peers
            .iter()
            .filter(|m| m.peer.state == crate::ios::multiplex::store::PeerState::Active)
            .collect();
        Self {
            connected: state.connected,
            via: state.via.clone(),
            last_error: state.last_error.clone(),
            paired: paired.len(),
            online: paired.iter().filter(|p| p.online).count(),
            mac_peers: macs.len(),
            mac_online: macs.iter().filter(|m| m.hello_ready).count(),
            mac_invites: state
                .mac_invites
                .iter()
                .filter(|i| i.stage.pending())
                .count(),
            mac_joins: state.mac_joins.iter().filter(|j| j.stage.pending()).count(),
        }
    }
}

/// What a read of the daemon found. The read never starts one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonView {
    NotRunning,
    /// A daemon is there but could not be read (why).
    Unreadable(String),
    /// A daemon answered. `None` while the channel is disabled or its settings are incomplete:
    /// no gateway runs then.
    Running(Option<Gateway>),
}

/// "Keep this computer reachable": the global daemon lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepAlive {
    Off,
    On,
    /// On because "Allow creating Agent tasks from phone or IM" is.
    PinnedByTasks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Clipboard {
    copy: &'static str,
    paste: &'static str,
    clear: &'static str,
}

const APPLE: Clipboard = Clipboard {
    copy: "pbcopy",
    paste: "pbpaste",
    clear: "printf '' | pbcopy",
};
const POWERSHELL: Clipboard = Clipboard {
    copy: "Set-Clipboard",
    paste: "Get-Clipboard -Raw",
    clear: "Set-Clipboard -Value ''",
};
const WAYLAND: Clipboard = Clipboard {
    copy: "wl-copy",
    paste: "wl-paste --no-newline",
    clear: "wl-copy --clear",
};
const X11: Clipboard = Clipboard {
    copy: "xclip -selection clipboard",
    paste: "xclip -selection clipboard -o",
    clear: "printf '' | xclip -selection clipboard",
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GuideContext {
    os: &'static str,
    has_display: bool,
    clipboard: Option<Clipboard>,
    mode: IosTransportMode,
}

impl GuideContext {
    fn current(mode: IosTransportMode) -> Self {
        let os = std::env::consts::OS;
        // A CLI in an SSH session must not borrow a graphical login's clipboard.
        let has_display = std::env::var_os("SSH_CONNECTION").is_none() && crate::display::local();
        let available = |name: &str| {
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                .any(|dir| crate::integrations::agent_launch::is_executable(&dir.join(name)))
        };
        let display = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
        let clipboard = match os {
            _ if !has_display => None,
            "macos" => Some(APPLE),
            "windows" => Some(POWERSHELL),
            "linux"
                if display("WAYLAND_DISPLAY") && available("wl-copy") && available("wl-paste") =>
            {
                Some(WAYLAND)
            }
            "linux" if display("DISPLAY") && available("xclip") => Some(X11),
            _ => None,
        };
        Self {
            os,
            has_display,
            clipboard,
            mode,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuideState {
    context: GuideContext,
    pub enabled: bool,
    pub host: String,
    pub username: String,
    pub daemon: DaemonView,
    pub keep_alive: KeepAlive,
}

impl GuideState {
    /// From the settings (read without the keychain) and what the daemon said.
    pub fn collect(config: &AppConfig, daemon: DaemonView) -> Self {
        let ios = &config.channels.ios;
        Self {
            context: GuideContext::current(ios.mode),
            enabled: ios.enabled,
            host: ios.host.trim().to_string(),
            username: ios.username.trim().to_string(),
            daemon,
            keep_alive: if config.agent_tasks.enabled {
                KeepAlive::PinnedByTasks
            } else if config.general.daemon_lifecycle == DaemonLifecycleMode::KeepAlive {
                KeepAlive::On
            } else {
                KeepAlive::Off
            },
        }
    }

    fn step_titles(&self, lang: Lang) -> [&'static str; 3] {
        let mut titles = words(lang).step_titles;
        if self.context.mode.is_direct() {
            titles[0] = match lang {
                Lang::Zh => "启动直连监听",
                Lang::En => "Start the Direct listener",
            };
        }
        titles
    }

    fn gateway(&self) -> Option<&Gateway> {
        match &self.daemon {
            DaemonView::Running(gateway) => gateway.as_ref(),
            _ => None,
        }
    }
}

/// Which of the card's three steps are done, as far as the computer can tell. Installing the app
/// cannot be seen from here: a paired phone proves it, nothing else does.
fn progress(state: &GuideState) -> [bool; 3] {
    let gateway = state.gateway();
    let connected = gateway.is_some_and(|g| g.connected);
    let paired = gateway.is_some_and(|g| g.paired > 0);
    [connected, paired, paired]
}

/// The first step not done.
fn current_step(done: &[bool; 3]) -> Option<usize> {
    done.iter().position(|done| !done)
}

// ——— the text ———

/// The words of one language that do not depend on the state.
struct Words {
    title: &'static str,
    rules: &'static str,
    state_title: &'static str,
    steps_title: &'static str,
    step_titles: [&'static str; 3],
    /// The body of each step, shown for every step that is not done (the Agent needs the later
    /// steps early: to tell the user what is coming, and to start the app install while it sets
    /// the broker up). Pairing adapts to whether this session has a clipboard.
    step_bodies: [&'static str; 3],
    /// Ends the third step, and closes the guide when every step is done.
    test_question: &'static str,
    /// The code stays on a private terminal when there is no local clipboard.
    pair_terminal: &'static str,
    desktop_qr: &'static str,
    /// Clipboard transfer without SSH, shown only on a graphical desktop with the tools.
    reuse_clipboard: &'static str,
    peer_clipboard: &'static str,
    /// Platform-specific phone instructions.
    install_android: &'static str,
    direct_step: &'static str,
    /// Said to the user at the end, while keep-alive is off.
    keep_alive_hint: &'static str,
    /// Linking computers works with or without a paired phone.
    peer_section: &'static str,
    providers: &'static str,
    troubleshooting: &'static str,
    commands_title: &'static str,
    tiers: [&'static str; 2],
}

const ZH: Words = Words {
    title: r#"# AskHuman 多设备互联配置指南

你在帮用户连接手机、关联多台电脑（无需手机），也可以同时配置两者。`AskHuman channel mobile` 是 `AskHuman channel ios` 的别名。消息端到端加密，Broker 只能看到密文。直连模式仅支持 iOS，Android 和关联电脑均需使用 Broker。"#,
    rules: r#"## 规则

1. 由用户完成登录验证、同意条款、在手机上安装 App、核对确认码和点测试问题的「收到」。没有 SSH 时，请用户在设备之间私下传递连接串。其余由你完成。有浏览器或电脑操作工具时，你也负责在控制台里创建部署、用户和访问规则，读取主机和 token。
2. 第一次提问就一次说清用户要做的事，包括配对后在手机上点测试问题的「收到」。之后，能决定的（电脑名称、端口、配对方式）不要问，能查到的（连接状态、配对结果）也不要问。创建账号和保存密码本来就是配置，不用再征求同意。
3. 由你生成并保存 Broker 密码，flespi 的 token 同理。用 `--password-stdin` 传入，避免出现在日志、文件、命令参数或聊天里。连接串、配对码、二维码和邀请码（`ahmac1.…`）同样要保密。连接串和邀请码只经管道传输，切勿直接运行 `peer invite` 或 `peer invite --json` 让邀请码出现在工具输出中。
4. 在服务商控制台里只新增，不修改、不删除已有的部署、用户和访问规则。遇到付款、充值、提高消费限额或绑定银行卡的页面，停下来问用户，不要点。
5. 用户选 EMQX 之前，先把「服务商」一节里 EMQX 的提示原样转告。
6. 没有浏览器或电脑操作工具时，逐步指导用户操作控制台，通过安全的本地输入传递密码，只让用户把主机地址回给你。
7. 手机的 6 位确认码与 `status --json` 里的 `pairing.sas` 相同才运行 `allow`，不同就运行 `deny`。关联电脑时同样必须核对两端的 6 位安全码，相同才批准。
8. 除非用户要求，不要修改全局设置 `general.daemonLifecycle`。"#,
    state_title: "## 当前状态",
    steps_title: "## 步骤",
    step_titles: ["连接 Broker", "安装手机 App", "配对手机"],
    step_bodies: [
        r#"Broker 在设备之间转发消息，账号由用户自备。

1. 用 AskHuman 问用户选择 EMQX Cloud（国内节点，限量免费额度）、flespi（欧洲节点，免费测试套餐）、Cloudflare Workers（海外或稳定国际路由，一键免费部署，无月流量上限）还是自建或其它服务（如 Mosquitto）。另加一项「这部手机已经配对过另一台电脑」。同一次提问说清用户要做的事（规则 2），选择 EMQX 前先转告它的提示（规则 5）。
2. 打开服务商控制台。需要登录时，请用户登录并等他答复。按「服务商」一节创建用户和访问规则。生成仅含字母和数字的用户名和随机密码，将密码保存在本次会话的变量 `$password` 中。
3. 运行 `{password} | AskHuman channel set ios --host <主机> --username <用户名> --password-stdin --enable`。默认 TLS 8883，WSS 8084。flespi 的 WSS 端口是 443，加 `--ws-port 443`。Cloudflare Workers 仅支持 WSS 443，加 `--port 0 --ws-port 443`。
4. 运行 `AskHuman channel test ios`，再运行 `AskHuman channel ios status`。Broker 显示已连接才算完成。失败时见「故障对照」。

可以先让用户安装 App（第 2 步），同时配置 Broker。

选择「这部手机已经配对过另一台电脑」时，一部手机只能使用一个 Broker 账号，跳过第 2、3 行和安装 App 的步骤。沿用原账号，连接串含有密码，不能发进聊天。
- 有 SSH 时，运行 `ssh HOST 'AskHuman channel ios export' | AskHuman channel ios import -`，其中 `HOST` 是已配置的电脑。{reuse}
- 运行 `AskHuman channel enable ios`，照第 4 行验证。"#,
        r#"手机已经配对过另一台电脑时，App 已经装好，直接做第 3 步。

用 AskHuman 把对应平台的安装链接发给用户。
- iOS 17 及以上，安装 TestFlight，用手机打开 {join}，接受邀请并安装 AskHuman。{android}
请用户打开 AskHuman，允许通知，装好后在 AskHuman 里答复你。这台电脑无法检测手机是否已安装 App。"#,
        r#"安装 App 后再开始。配对码 5 分钟内有效。仅在用户可以私下把配对码传给手机时使用下列命令，Android 请直接扫码。

1. 运行 `AskHuman channel ios pair --no-wait | {copy}`。配对码只进入本机剪贴板。
2. 请用户在手机上打开 AskHuman →「电脑」→「添加电脑」→「粘贴」→「配对」，把手机上的 6 位确认码输入回答。同一条里告诉他，回复后手机上会弹出一条测试问题，点「收到」即可。
3. 运行 `AskHuman channel ios status --json`，在 `pairing.stage` 为 `pending` 时核对 `pairing.sas`，忽略空格。数字相同才运行 `AskHuman channel ios allow`。不同则运行 `AskHuman channel ios deny`，重新配对。
4. 用 `AskHuman channel ios devices` 核对手机状态为 `active`。仅在本次使用过剪贴板时，运行 `{clear}` 清空。"#,
    ],
    direct_step: "请让 iOS 设备与这台电脑使用同一 Wi-Fi 或可互通的专用网络。运行 `AskHuman channel enable ios` 和 `AskHuman channel test ios`，用 `AskHuman channel ios status` 确认直连端口已监听。直连无需 Broker 账号。",
    install_android: "- Android 10 及以上，从 GitHub Releases {apk} 安装 direct 版 APK。它使用 Broker，可开启后台 MQTT，无需 Google Play 服务或推送中继。",
    pair_terminal: "请用户在自己的交互式终端运行 `AskHuman channel ios pair`。二维码和配对码只应出现在用户终端，不能进入工具输出。在手机的「电脑」→「添加电脑」里扫描终端二维码（5 分钟有效），核对两端的 6 位确认码，仅在一致时输入 `y`，否则拒绝。用 `AskHuman channel ios devices` 核对手机状态为 `active`，提前提醒用户点测试问题的「收到」。",
    desktop_qr: "也可以请用户运行 `AskHuman --settings remote/ios` 进入「多设备互联」，点「配对新手机」，用手机扫码，核对确认码后允许。",
    reuse_clipboard: "没有 SSH 时，在已配置的电脑上打开「多设备互联」→「连接设置」→「复制连接串」，或用 `AskHuman channel ios export | {copy}`。私下传到目标电脑后，运行 `{paste} | AskHuman channel ios import -`，用 `{clear}` 清空刚用过的剪贴板。",
    peer_clipboard: "没有 SSH 时，可在邀请方运行 `AskHuman channel mobile peer invite | {copy}`，私下传到另一台电脑，用 `{paste} | AskHuman channel mobile peer join -` 加入。请用户只回传 6 位安全码。仅在用过剪贴板时执行 `{clear}`。",
    test_question: "运行 `AskHuman channel ios test-question`，等待手机用户点「收到」（最多 120 秒）。确认命令返回的结果，不要再用 AskHuman 问他点了没有。只需要关联电脑时，跳过此步，直接看「关联另一台电脑」。",
    keep_alive_hint: "告诉用户可以开启「保持此电脑随时可连接」，让后台服务保持运行。不要替他开（规则 8）。",
    peer_section: r#"## 关联另一台电脑

无需手机。两台电脑须使用同一个 Broker 账号，直连模式不能关联电脑。两台电脑可在 24 小时内交替上线完成配对。先确定邀请方和加入方。下文的 `HOST` 是加入方，在远端使用该机安装的 AskHuman 命令。跨系统时按各自的 `AskHuman channel ios --agent-guide` 选择传输命令。

1. 在两端运行 `AskHuman channel ios status --json`，核对 `brokerHost` 和 `brokerUsername`。如需复用邀请方的账号，有 SSH 时运行 `AskHuman channel ios export | ssh HOST 'AskHuman channel ios import -'`。导入连接串会切换为 Broker 模式，若原来使用直连，需要重新配对手机。导入后在加入方运行 `AskHuman channel enable ios`。{reuse}
2. 运行 `AskHuman channel mobile peer invite | ssh HOST 'AskHuman channel mobile peer join -'`。`stderr` 显示票据编号，`stdout` 仅输出一次性邀请码，直接送给加入方。记下加入方显示的 6 位安全码。{peer_clipboard}
3. 在邀请方运行 `AskHuman channel mobile peer status --json`，按票据前缀找到 `invites` 中 `stage` 为 `requested` 的记录。核对 `claims.<claimId>.sas` 与加入方的安全码，忽略空格。仅在完全一致时运行 `AskHuman channel mobile peer approve <claimId>`，否则运行 `AskHuman channel mobile peer deny <claimId>`。
4. 在两端用 `AskHuman channel ios devices --json` 核对对端的类型为 `mac`、状态为 `active`。"#,
    providers: "\
## 服务商

### EMQX Cloud（https://cloud.emqx.com/）

需要注意：如果免费额度（每月 100 万连接分钟、1 GB 流量）用完，最低充值金额可能需要 ¥100。建议关注流量使用，尽量保持在免费额度内。

1. 登录后先看部署列表。没有部署：新建 **Serverless** 部署，消费限额保持 0。已有部署：用 AskHuman 把名称列给用户，问他用哪个、还是新建一个（已有的不一定是给 AskHuman 用的），不要自己选；用已有的，只新增账号和规则。
2. 部署概览里的「连接地址」就是主机。
3. 「访问控制 → 客户端认证」：添加用户名和密码（用户名只用字母和数字）。
4. 「访问控制 → 客户端授权」默认放行所有话题，必须设置：「全部用户」标签：话题 `#`，发布 & 订阅，**不允许**；「用户名」标签：话题 `ah/<用户名>/#`，发布 & 订阅，**允许**。已有部署里「全部用户」的拒绝规则如果已经有，就不用再加；没有的话，先用 AskHuman 告诉用户这条规则会挡住这个部署上其他客户端对 `ah/` 以外话题的访问，他同意再加。

端口：TLS 8883，WSS 8084。

### flespi（https://flespi.io/）

需要注意：免费套餐面向测试与开发；服务器在欧洲，大陆访问可能有延迟；账号 60 天没有活动会被删除。

1. 登录后保持 **Free** 套餐。
2. 「Tokens」新建 token：类型 **ACL**，有效期（TTL）填最大值 8760 小时；ACL 只留一条：`mqtt` 模块，publish 和 subscribe，主题 `ah/#`。
3. 记下 token 左上角 `#` 后面的**编号**，打开这个 token，把 ACL 主题改成 `ah/<编号>/#`。
4. 用户名填**编号**，密码填**完整的 token**（只有新建时能看到，读到后马上保存）。

主机 `mqtt.flespi.io`，TLS 8883，WSS 443。

### Cloudflare Workers（{cf_deploy}）

需要注意：部署到你自己的 Cloudflare Free 账号，无月流量上限（每日 10 万次请求），仅支持 WSS（443）。适合海外网络或已配置稳定国际网络路由的环境；中国大陆直连 *.workers.dev 通常不可达。

1. 打开上方一键部署链接，请用户登录 Cloudflare 与 GitHub 账号；按提示填写 `BROKER_USER`（仅字母和数字）与 `BROKER_PASS` 后完成部署。
2. 部署完成后记下生成的 `*.workers.dev` 主机名（不含 `https://`）。
3. 用户名填 `BROKER_USER`，密码填 `BROKER_PASS`；账号隔离 `ah/<用户名>/#` 已内置，无需额外配置 ACL。

端口：TLS 0（仅 WSS），WSS 443。部署说明与多人配置（`USERS` JSON）：{cloudflare}

### 自建或其它（如 Mosquitto）

- MQTT 3.1.1，QoS 1，保留消息和遗嘱，单条消息至少约 1 MB；用户名只含字母和数字。
- TLS 证书由公共 CA 签发（App 不接受自签），默认端口 8883；WSS 可选，路径 `/mqtt`，默认 8084。
- 每个账号只能读写 `ah/<用户名>/#`（Mosquitto 的 ACL 文件里加一行 `pattern readwrite ah/%u/#`）。
- 参考配置：{mosquitto}；兼容套件：{verify}",
    troubleshooting: "\
## 故障对照

`AskHuman channel test ios` 的结果或手机上的现象 → 可能的原因 → 做法：

- 「Broker 拒绝了凭据」：用户名或密码不对。EMQX：要用部署里「客户端认证」添加的那一对，不是 EMQX 账号的登录信息；flespi：用户名是 token 的编号（只有数字），密码是完整的 token，token 过期或被删除也会被拒；Cloudflare Workers：要用部署时设置的 `BROKER_USER` 和 `BROKER_PASS`（或 `USERS` JSON），不是 Cloudflare 账号的登录信息；用户名只能含字母和数字。用户名可以对照控制台核对；密码对不上（或无法确认）时，在控制台里重设一个新密码，再用 `--password-stdin` 保存同一个。
- 「未收到测试消息的回传」：已登录，但访问规则拦下了测试消息。检查这个账号是否被允许发布和订阅 `ah/<用户名>/#`：EMQX 在「用户名」标签下，flespi 看 token 的 ACL 主题，Cloudflare Workers 已内置 `ah/<用户名>/#` 隔离（检查部署的 Worker 是否与仓库模板一致），Mosquitto 看 ACL 文件。
- 「超时」：主机或端口不对（EMQX 用部署概览里的「连接地址」和 8883；flespi 是 `mqtt.flespi.io`、8883、WSS 443；Cloudflare Workers 填完整 `*.workers.dev` 主机名且不含 `https://`，TLS 端口 `0`，WSS 端口 `443`）；证书不是公共 CA 签发的（自签不被接受）；EMQX 部署可能已经停止（免费额度用完，或连续 30 天没有活跃客户端，要到控制台手动启动）；flespi 在大陆偶尔超时，先再试一次；Cloudflare Workers 在中国大陆直连 `*.workers.dev` 通常不可达，需在海外或稳定国际路由环境下重试。
- 警告「Broker 允许该账号在其自有话题…之外发布和订阅」：不挡保存和配对，一个人自用也能工作；多人共用同一个 Broker 时必须修好，按「服务商」一节把每个账号限制在 `ah/<用户名>/#`。
- 配对码过期（5 分钟有效）或无法粘贴时，重新配对并扫码。
- 手机提示「这个配对码使用的 Broker 账号与已配对电脑的账号不同。」请按第 1 步里「这部手机已经配对过另一台电脑」的做法，导入那台电脑的连接串，再重新配对。不要建议用户「忘记所有配对」，这会断开其他已配对的电脑。
- 确认码不一致时先拒绝，再重新配对。
- 手机收不到通知时，请确认手机已允许通知并打开过 AskHuman。查看 `AskHuman channel ios devices --json` 中的 `pushTransport`。Android 可使用后台 MQTT 或在手机上验证 FCM。APNs 登记失效（`push` 为 `gone`）时请重新打开 App。默认在本机空闲满 15 分钟后发送通知。
- 手机或关联电脑显示离线时，确认该电脑没有休眠或断网，并检查「保持此电脑随时可连接」。
- 关联电脑时若 Broker 或账号不一致，先用 `export` / `import -` 同步连接串再重新邀请。
- 邀请状态变为 `contested` 表示多台电脑尝试用同一个邀请码加入。用 `channel mobile peer cancel <票据>` 取消该邀请后重新生成。",
    commands_title: "## 命令",
    tiers: ["可以直接运行：", "只在用户要求时运行："],
};

const EN: Words = Words {
    title: r#"# AskHuman Multi-Device Interconnect setup guide

Help the user connect a phone, link computers without a phone, or do both. `AskHuman channel mobile` is an alias for `AskHuman channel ios`. Messages are encrypted end to end. The broker only sees ciphertext. Direct mode supports iOS only. Android and linked computers require a broker."#,
    rules: r#"## Rules

1. The user signs in, accepts terms, installs the app, checks codes and taps "Received" on the test question. Without SSH, ask them to transfer the connection string privately between devices. Do the rest yourself. With a browser or computer-use tool, create the deployment, users and access rules in the provider console and read the host and token.
2. In your first question, explain what the user will do, including tapping "Received" on the test question after pairing. Do not ask what you can decide (computer name, ports, pairing method) or look up (connection state, pairing result). Creating the account and saving the password are part of setup, so do not ask for permission again.
3. Generate and save the broker password or flespi token. Use `--password-stdin` and keep it out of logs, files, command arguments and chat. The connection string, pairing code, QR code and invite code (`ahmac1.…`) are also secrets. Pipe connection strings and invites directly. Never let `peer invite` or `peer invite --json` expose a code in tool output.
4. Only add to the provider console. Leave existing deployments, users and access rules alone. Stop and ask the user before any payment, top-up, spending-limit increase or card entry.
5. Before the user chooses EMQX, relay its note in "Providers" verbatim.
6. Without a browser or computer-use tool, guide the user through the provider console. Use a secure local input for the password and have the user return only the host.
7. Only run `allow` when the phone’s 6-digit code matches `pairing.sas` in `status --json`. Otherwise run `deny`. Likewise, approve a computer link only after comparing the 6-digit security codes on both computers.
8. Leave the global `general.daemonLifecycle` setting unchanged unless the user asks."#,
    state_title: "## Current state",
    steps_title: "## Steps",
    step_titles: ["Connect a broker", "Install the mobile app", "Pair a phone"],
    step_bodies: [
        r#"A broker relays messages between devices using the user's own account.

1. Ask the user with AskHuman to choose EMQX Cloud (China region, limited free tier), flespi (EU region, free dev plan), Cloudflare Workers (global edge, one-click free deploy, no monthly traffic cap), or self-hosted / other (e.g. Mosquitto). Include the choice "This phone is already paired with another computer". Explain what the user will do (rule 2) and give the EMQX notice first (rule 5).
2. Open the provider console. Wait for the user to sign in if needed. Follow "Providers" to create a user and access rules. Generate a username using only letters and digits, and keep a random password in the session variable `$password`.
3. Run `{password} | AskHuman channel set ios --host <host> --username <username> --password-stdin --enable`. The defaults are TLS 8883 and WSS 8084. For flespi, add `--ws-port 443`. Cloudflare Workers supports only WSS on 443, so add `--port 0 --ws-port 443`.
4. Run `AskHuman channel test ios`, then `AskHuman channel ios status`. Check that the broker is connected. See "Troubleshooting" if it fails.

The user can install the app (step 2) while you set up the broker.

If the user chooses "This phone is already paired with another computer", skip lines 2 and 3 and the app install. A phone uses one broker account at a time. Reuse that account and keep the connection string out of chat because it contains the password.
- With SSH, run `ssh HOST 'AskHuman channel ios export' | AskHuman channel ios import -`. Replace `HOST` with the configured computer.{reuse}
- Run `AskHuman channel enable ios` and verify as in line 4."#,
        r#"If the phone already paired with another computer, the app is installed. You can go straight to step 3.

Send the user the link for their platform with AskHuman.
- On iOS 17 or later, install TestFlight, open {join} on the phone, accept the invitation and install AskHuman.{android}
Ask the user to open AskHuman, allow notifications and reply when ready. This computer cannot detect whether the app is installed."#,
        r#"Start after installing the app. Pairing codes expire in 5 minutes. Use these commands only if the user can transfer the code privately to the phone. On Android, scan a QR code instead.

1. Run `AskHuman channel ios pair --no-wait | {copy}`. The code goes straight to the local clipboard.
2. Ask the user to open AskHuman → Computers → Add a computer → Paste → Pair on the phone and type the 6-digit check code into their answer. Tell them that after they reply a test question will pop up on the phone and to tap "Received".
3. Run `AskHuman channel ios status --json`. When `pairing.stage` is `pending`, compare `pairing.sas` with the user's digits, ignoring spaces. If they match, run `AskHuman channel ios allow`. Otherwise run `AskHuman channel ios deny` and start pairing over.
4. Check that the phone is `active` in `AskHuman channel ios devices`. Clear the clipboard with `{clear}` only if you used it."#,
    ],
    direct_step: "Put the iOS device and this computer on the same Wi-Fi or a private network where they can reach each other. Run `AskHuman channel enable ios` and `AskHuman channel test ios`, then check the listening port with `AskHuman channel ios status`. Direct mode needs no broker account.",
    install_android: "- On Android 10 or later, install the direct APK from GitHub Releases {apk}. It uses a broker. Background MQTT works without Google Play services or a push relay.",
    pair_terminal: r#"Have the user run `AskHuman channel ios pair` in their own interactive terminal. Keep the QR code and pairing code out of tool output. On the phone, open Computers → Add a computer and scan the terminal QR code within 5 minutes. Compare the 6-digit codes, answering `y` only for a match. Check for an `active` phone with `AskHuman channel ios devices`. Tell the user to tap "Received" on the test question."#,
    desktop_qr: r#"The user can also open Multi-Device with `AskHuman --settings remote/ios`, click "Pair a new phone", scan the QR code, compare codes and click "Allow" for a match."#,
    reuse_clipboard: r#"Without SSH, open Multi-Device → "Connection" → "Copy connection string" on the configured computer, or run `AskHuman channel ios export | {copy}` there. Transfer it privately to the target computer and run `{paste} | AskHuman channel ios import -`. Clear the clipboard you used with `{clear}`."#,
    peer_clipboard: "Without SSH, run `AskHuman channel mobile peer invite | {copy}` on the inviting computer, transfer the code privately and run `{paste} | AskHuman channel mobile peer join -` on the other computer. Have the user return only the 6-digit security code. Use `{clear}` only if you used the clipboard.",
    test_question: r#"Run `AskHuman channel ios test-question` and wait up to 120 seconds for the user to tap "Received" on the phone. The command reports the result, so do not ask them with AskHuman whether they did. If the user only wants to link computers, skip this step and go to "Link another computer"."#,
    keep_alive_hint: r#"Tell the user that "Keep this computer reachable" keeps the background service running. Leave the choice to the user (rule 8)."#,
    peer_section: r#"## Link another computer

No phone is needed. Both computers must use the same broker account. Direct mode cannot link computers. They can take turns coming online within 24 hours to finish pairing. Identify which computer is inviting and which is joining. Replace `HOST` below with the joining computer and use its installed AskHuman command. For different operating systems, use the transfer commands in each computer’s `AskHuman channel ios --agent-guide`.

1. Compare `brokerHost` and `brokerUsername` in `AskHuman channel ios status --json` on both computers. To reuse the inviter's account over SSH, run `AskHuman channel ios export | ssh HOST 'AskHuman channel ios import -'`. Importing a connection string selects Broker mode. After importing, run `AskHuman channel enable ios` on the joining computer. Pair the phone again if switching from Direct.{reuse}
2. Run `AskHuman channel mobile peer invite | ssh HOST 'AskHuman channel mobile peer join -'`. The ticket ID goes to `stderr` and only the one-time code goes to `stdout`, directly to the joining computer. Note the 6-digit security code it returns.{peer_clipboard}
3. On the inviting computer, run `AskHuman channel mobile peer status --json`. Match the ticket prefix in `invites` and check `claims.<claimId>.sas` once `stage` is `requested`. Ignore spaces. Only if the codes match, run `AskHuman channel mobile peer approve <claimId>`. Otherwise run `AskHuman channel mobile peer deny <claimId>`.
4. On each computer, check that `AskHuman channel ios devices --json` shows the other with type `mac` and state `active`."#,
    providers: "\
## Providers

### EMQX Cloud (https://cloud.emqx.com/)

Note: if the free allowance (1 million connection minutes and 1 GB of traffic per month) runs out, the minimum top-up may be ¥100. Keep an eye on traffic and try to stay within the free allowance.

1. After signing in, look at the deployment list first. None: create a **Serverless** deployment and keep the spending limit at 0. Some: list their names for the user with AskHuman and ask which to use, or whether to create a new one (an existing one is not necessarily meant for AskHuman); do not choose yourself. In an existing deployment, only add the account and the rules.
2. The \"connection address\" in the deployment overview is the host.
3. \"Access Control → Authentication\": add a username and password (letters and digits only).
4. \"Access Control → Authorization\" allows everything by default, so it must be set up: \"All users\" tab: topic `#`, Publish & Subscribe, **Deny**; \"Username\" tab: topic `ah/<username>/#`, Publish & Subscribe, **Allow**. If an existing deployment already has the \"All users\" deny rule, do not add it again; if it does not, first tell the user with AskHuman that this rule will block the other clients of that deployment from topics outside `ah/`, and add it only when they agree.

Ports: TLS 8883, WSS 8084.

### flespi (https://flespi.io/)

Note: the free plan is meant for testing and development; the servers are in Europe, so access from mainland China may be slow; an account with no activity for 60 days is deleted.

1. After signing in, keep the **Free** plan.
2. \"Tokens\" → create a token: type **ACL**, validity (TTL) at the maximum of 8760 hours; keep one ACL entry: the `mqtt` module, publish and subscribe, topic `ah/#`.
3. Note the **number** after `#` at the top left of the token, open the token and change the ACL topic to `ah/<number>/#`.
4. Username: the **number**. Password: the **full token** (it can only be seen when it is created; read it and save it right away).

Host `mqtt.flespi.io`, TLS 8883, WSS 443.

### Cloudflare Workers ({cf_deploy})

Note: deploys to your own Cloudflare Free account with no monthly traffic cap (100k requests/day), WSS (443) only. Best for overseas networks or environments with reliable international routing; direct access to *.workers.dev from mainland China is generally unreachable.

1. Open the Deploy to Cloudflare link above, have the user sign in with Cloudflare and GitHub, and set `BROKER_USER` (letters and digits only) and `BROKER_PASS` when prompted.
2. Note the generated `*.workers.dev` hostname (without `https://`).
3. Username: `BROKER_USER`. Password: `BROKER_PASS`; account isolation (`ah/<username>/#`) is built in, so no ACL setup is needed.

Ports: TLS 0 (WSS only), WSS 443. Deployment guide & multi-user setup (`USERS` JSON): {cloudflare}

### Self-hosted or other (e.g. Mosquitto)

- MQTT 3.1.1, QoS 1, retained messages and last will, messages of at least about 1 MB; the username contains letters and digits only.
- The TLS certificate must come from a public CA (the app does not accept self-signed ones), default port 8883; WSS is optional, path `/mqtt`, default 8084.
- Each account may only read and write `ah/<username>/#` (Mosquitto: add the line `pattern readwrite ah/%u/#` to the ACL file).
- Reference config: {mosquitto}; compatibility suite: {verify}",
    troubleshooting: "\
## Troubleshooting

The result of `AskHuman channel test ios`, or what happens on the phone → likely cause → what to do:

- \"The broker rejected the credentials\": wrong username or password. EMQX: use the pair added under \"Authentication\" in the deployment, not the EMQX account login; flespi: the username is the token's number (digits only) and the password the full token, and an expired or deleted token is rejected too; Cloudflare Workers: use the `BROKER_USER` and `BROKER_PASS` (or `USERS` JSON) secrets configured on the Worker, not your Cloudflare account login; the username may only contain letters and digits. Compare the username with the console; if the password does not match (or cannot be confirmed), set a new one in the console and save the same one with `--password-stdin`.
- \"a test message did not come back\": logged in, but the access rules swallowed the test message. Check that the account may publish and subscribe to `ah/<username>/#`: for EMQX under the \"Username\" tab, for flespi in the token's ACL topic, for Cloudflare Workers isolation is built in (check that the deployed Worker matches the repository template), for Mosquitto in the ACL file.
- \"Timed out\": wrong host or port (EMQX: the \"connection address\" from the deployment overview and 8883; flespi: `mqtt.flespi.io`, 8883, WSS 443; Cloudflare Workers: full `*.workers.dev` hostname without `https://`, TLS port `0`, WSS port `443`); a certificate that is not from a public CA (self-signed is not accepted); an EMQX deployment that may have stopped (the free allowance ran out, or 30 days without an active client; it has to be started by hand in the console); flespi sometimes times out from mainland China, so try once more; direct access to `*.workers.dev` from mainland China is generally unreachable, so retry on an overseas network or reliable international route.
- Warning \"The broker let this account publish to and read from a topic outside its own\": it does not block saving or pairing and works for one person; on a broker shared by several people it must be fixed: limit each account to `ah/<username>/#` as in \"Providers\".
- If the pairing code expired after 5 minutes or cannot be pasted, restart pairing and scan the QR code.
- \"This code uses a different broker account from your paired computers.\" Follow the instructions for \"This phone is already paired with another computer\" in step 1. Import that computer's connection string, then pair again. Avoid recommending \"Forget all pairings\" because it disconnects the other paired computers.
- Deny a mismatched code and pair again.
- If notifications do not arrive, check notification permissions and `pushTransport` in `AskHuman channel ios devices --json`. On Android, enable Background MQTT or verify FCM on the phone. If APNs registration expired (`push` is `gone`), reopen the app. By default, notifications are sent after 15 minutes of inactivity on this computer.
- If a phone or linked computer shows a computer as offline, check that it is awake and connected and review \"Keep this computer reachable\".
- If the broker account differs between computers, sync the connection string with `export` / `import -` before creating a new invite.
- An invite becomes `contested` if several computers use it. Cancel it with `channel mobile peer cancel <ticketId>` and create a new one.",
    commands_title: "## Commands",
    tiers: ["You may run:", "Only when the user asks:"],
};

fn words(lang: Lang) -> &'static Words {
    match lang {
        Lang::Zh => &ZH,
        Lang::En => &EN,
    }
}

/// One command of the cheat-sheet and what to say about it.
struct Command {
    line: &'static str,
    en: &'static str,
    zh: &'static str,
}

const fn cmd(line: &'static str, en: &'static str, zh: &'static str) -> Command {
    Command { line, en, zh }
}

/// What the Agent runs to set the channel up.
const AGENT_RUNS: [Command; 16] = [
    cmd("AskHuman channel ios status [--json]", "", ""),
    cmd("AskHuman channel ios devices [--json]", "", ""),
    cmd(
        "AskHuman channel set ios --host <host> --username <username> [--port N] [--ws-port N] [--computer-name <name>] [--password-stdin] --enable",
        "supply passwords only through stdin",
        "密码只通过标准输入传入",
    ),
    cmd(
        "AskHuman channel ios import -",
        "pipe in the connection string to select Broker mode",
        "通过管道导入连接串并切换到 Broker 模式",
    ),
    cmd("AskHuman channel enable ios", "", ""),
    cmd("AskHuman channel disable ios", "", ""),
    cmd("AskHuman channel test ios", "test the selected transport", "测试当前连接方式"),
    cmd("AskHuman channel ios allow", "only as rule 7 says", "只按规则 7"),
    cmd("AskHuman channel ios deny", "", ""),
    cmd(
        "AskHuman channel ios test-question",
        "wait up to 120 seconds for the phone's answer",
        "最多等 120 秒接收手机的回答",
    ),
    cmd(
        "AskHuman channel mobile peer invite | ssh HOST 'AskHuman channel mobile peer join -'",
        "keep the ahmac1. code in the pipe",
        "ahmac1. 邀请码仅通过管道传递",
    ),
    cmd("AskHuman channel mobile peer join -", "read the invite from stdin", "从标准输入读取邀请码"),
    cmd("AskHuman channel mobile peer list [--json]", "", ""),
    cmd(
        "AskHuman channel mobile peer status [--json]",
        "view pending invites, joins and security codes",
        "查看进行中的邀请、加入与安全码",
    ),
    cmd(
        "AskHuman channel mobile peer approve <claimId>",
        "only if the 6-digit codes match (rule 7)",
        "仅当 6 位安全码一致才批准（规则 7）",
    ),
    cmd("AskHuman channel mobile peer deny <claimId>", "", ""),
];

/// Settings that are the user's, actions on their devices, and what carries the whole credential.
const ON_REQUEST: [Command; 10] = [
    cmd(
        "AskHuman config set general.daemonLifecycle keepalive",
        "global setting for keeping the service running",
        "保持后台服务运行的全局设置",
    ),
    cmd("AskHuman channel ios rename <device> <name>", "", ""),
    cmd("AskHuman channel ios revoke <device>", "", ""),
    cmd(
        "AskHuman channel ios export",
        "pipe the connection string directly to the other computer",
        "连接串只通过管道传给另一台电脑",
    ),
    cmd(
        "AskHuman channel ios pair",
        "only in the user's private interactive terminal, never in tool output",
        "仅在用户自己的交互式终端运行，切勿让配对码出现在工具输出中",
    ),
    cmd("AskHuman channel mobile peer cancel <ticketId>", "", ""),
    cmd(
        "AskHuman channel mobile peer pause <computer>",
        "pause remote popups from that computer",
        "暂停接收该电脑的远端弹窗",
    ),
    cmd("AskHuman channel mobile peer resume <computer>", "", ""),
    cmd(
        "AskHuman channel mobile peer rename <computer> <alias>",
        "",
        "",
    ),
    cmd("AskHuman channel mobile peer revoke <computer>", "", ""),
];

fn wiki_link(lang: Lang, anchors: (&str, &str)) -> String {
    match lang {
        Lang::Zh => format!("{WIKI}/ios-broker.md#{}", anchors.0),
        Lang::En => format!("{WIKI}/ios-broker.en.md#{}", anchors.1),
    }
}

fn provider_name(provider: Provider, lang: Lang) -> &'static str {
    match (provider, lang) {
        (Provider::Emqx, _) => "EMQX Cloud",
        (Provider::Flespi, _) => "flespi",
        (Provider::Cloudflare, _) => "Cloudflare Workers",
        (Provider::Other, Lang::Zh) => "自建或其它",
        (Provider::Other, Lang::En) => "self-hosted or other",
    }
}

/// The state block: one fact per line.
fn state_lines(state: &GuideState, lang: Lang, done: &[bool; 3]) -> Vec<String> {
    let zh = lang == Lang::Zh;
    let pick = |en: &str, zh_text: &str| (if zh { zh_text } else { en }).to_string();
    let mut lines = Vec::new();

    lines.push(if zh {
        format!(
            "- 渠道：{}",
            if state.enabled {
                "已启用"
            } else {
                "未启用"
            }
        )
    } else {
        format!(
            "- Channel: {}",
            if state.enabled {
                "enabled"
            } else {
                "not enabled"
            }
        )
    });

    if state.context.mode.is_direct() {
        lines.push(pick(
            "- Transport: Direct (iOS only, no broker password required)",
            "- 连接方式：直连（仅支持 iOS，无需 Broker 密码）",
        ));
    } else {
        lines.push(pick("- Transport: Broker", "- 连接方式：Broker"));
        let broker = match provider_of(&state.host) {
            None => pick("not set", "未填"),
            Some(provider) if zh => format!("{}（{}）", state.host, provider_name(provider, lang)),
            Some(provider) => format!("{} ({})", state.host, provider_name(provider, lang)),
        };
        let username = if state.username.is_empty() {
            pick("not set", "未填")
        } else {
            state.username.clone()
        };
        lines.push(if zh {
            format!("- Broker：{broker}，用户名：{username}")
        } else {
            format!("- Broker: {broker}, username: {username}")
        });

        // Only a broker gateway requires credentials. The guide never reads them.
        lines.push(if state.gateway().is_some() {
            pick("- Password: set", "- 密码：已填")
        } else {
            pick(
                "- Password: unknown (the gateway is not running, so it is not read)",
                "- 密码：未知（网关没有运行，不读取）",
            )
        });
    }

    let connection = match &state.daemon {
        DaemonView::NotRunning => pick(
            "the daemon is not running, so the gateway state is unknown",
            "守护进程没有运行，网关状态未知",
        ),
        DaemonView::Unreadable(why) => {
            if zh {
                format!("读取守护进程状态失败：{why}")
            } else {
                format!("the daemon state could not be read: {why}")
            }
        }
        DaemonView::Running(None) if state.context.mode.is_direct() => {
            pick("Direct listener not running", "直连端口未监听")
        }
        DaemonView::Running(None) => pick(
            "not running (the channel is not enabled, or its broker settings are incomplete)",
            "未运行（渠道未启用，或 Broker 设置不完整）",
        ),
        DaemonView::Running(Some(gateway))
            if gateway.connected && state.context.mode.is_direct() =>
        {
            pick("listening for Direct connections", "正在监听直连请求")
        }
        DaemonView::Running(Some(gateway)) if gateway.connected => {
            let via = gateway.via.as_deref().unwrap_or("?");
            if zh {
                format!("已连接（{via}）")
            } else {
                format!("connected ({via})")
            }
        }
        DaemonView::Running(Some(gateway)) => {
            let why = gateway.last_error.as_deref().filter(|e| !e.is_empty());
            match (zh, why) {
                (true, Some(why)) => format!("未连接（{why}）"),
                (true, None) => "未连接".to_string(),
                (false, Some(why)) => format!("not connected ({why})"),
                (false, None) => "not connected".to_string(),
            }
        }
    };
    lines.push(if zh {
        format!("- 连接：{connection}")
    } else {
        format!("- Connection: {connection}")
    });

    let phones = match state.gateway() {
        None => pick(
            "unknown (the gateway is not running)",
            "未知（网关没有运行）",
        ),
        Some(gateway) if gateway.paired == 0 => pick("none paired yet", "还没有配对的手机"),
        Some(gateway) if zh => format!("已配对 {} 台，{} 台在线", gateway.paired, gateway.online),
        Some(gateway) => format!("{} paired, {} online", gateway.paired, gateway.online),
    };
    lines.push(if zh {
        format!("- 手机：{phones}")
    } else {
        format!("- Phones: {phones}")
    });

    let macs = match state.gateway() {
        None => pick(
            "unknown (the gateway is not running)",
            "未知（网关没有运行）",
        ),
        Some(g) if g.mac_peers == 0 && g.mac_invites == 0 && g.mac_joins == 0 => {
            pick("none linked yet", "还没有关联的电脑")
        }
        Some(g) if zh => format!(
            "已关联 {} 台（{} 台在线），进行中邀请 {} 条、加入 {} 条",
            g.mac_peers, g.mac_online, g.mac_invites, g.mac_joins
        ),
        Some(g) => format!(
            "{} linked ({} online), {} active invites, {} pending joins",
            g.mac_peers, g.mac_online, g.mac_invites, g.mac_joins
        ),
    };
    lines.push(if zh {
        format!("- 关联电脑：{macs}")
    } else {
        format!("- Linked computers: {macs}")
    });

    let keep = match state.keep_alive {
        KeepAlive::Off => pick("off", "未开启"),
        KeepAlive::On => pick("on", "已开启"),
        KeepAlive::PinnedByTasks => pick(
            "on (pinned by \"Allow creating Agent tasks from phone or IM\")",
            "已开启（被「允许从手机 / IM 创建 Agent 任务」固定为常驻）",
        ),
    };
    lines.push(if zh {
        format!("- 保持此电脑随时可连接：{keep}")
    } else {
        format!("- Keep this computer reachable: {keep}")
    });

    let titles = state.step_titles(lang);
    lines.push(String::new());
    lines.push(match (current_step(done), zh) {
        (Some(step), true) => format!("下一步：第 {} 步（{}）。", step + 1, titles[step]),
        (Some(step), false) => {
            format!("Next: step {} ({}).", step + 1, titles[step])
        }
        (None, true) => "三步都已完成。".to_string(),
        (None, false) => "All three steps are done.".to_string(),
    });
    lines
}

/// The steps: a finished one in a line, every other one in full, the first of those marked as the
/// current one. The later steps are shown too: the Agent tells the user what is coming, and
/// starts the app install while it sets the broker up. (Step 3 would never be shown otherwise: the
/// computer cannot see the app being installed, so only a paired phone completes steps 2 and 3.)
fn step_lines(state: &GuideState, lang: Lang, done: &[bool; 3]) -> Vec<String> {
    let zh = lang == Lang::Zh;
    let words = words(lang);
    let current = current_step(done);
    let mut lines = Vec::new();
    for (index, title) in state.step_titles(lang).iter().enumerate() {
        let heading = if zh {
            format!("第 {} 步：{title}", index + 1)
        } else {
            format!("Step {}: {title}", index + 1)
        };
        if done[index] {
            lines.push(format!("✓ {heading}"));
        } else {
            let now = match (current == Some(index), zh) {
                (true, true) => "（当前）",
                (true, false) => " (current)",
                (false, _) => "",
            };
            lines.push(format!("### {heading}{now}"));
            lines.push(String::new());
            let body = match index {
                0 if state.context.mode.is_direct() => words.direct_step,
                2 if state.context.clipboard.is_none() => words.pair_terminal,
                _ => words.step_bodies[index],
            };
            lines.push(body.to_string());
            if index == 2 {
                if state.context.has_display {
                    lines.push(String::new());
                    lines.push(words.desktop_qr.to_string());
                }
                lines.push(String::new());
                lines.push(words.test_question.to_string());
            }
        }
        lines.push(String::new());
    }
    if current.is_none() {
        lines.push(words.test_question.to_string());
        if state.keep_alive == KeepAlive::Off {
            lines.push(String::new());
            lines.push(words.keep_alive_hint.to_string());
        }
    } else {
        lines.pop(); // the blank line after the last step
    }
    lines
}

fn command_lines(lang: Lang) -> Vec<String> {
    let words = words(lang);
    let mut lines = vec![words.commands_title.to_string()];
    for (tier, commands) in [
        (words.tiers[0], &AGENT_RUNS[..]),
        (words.tiers[1], &ON_REQUEST[..]),
    ] {
        lines.push(String::new());
        lines.push(tier.to_string());
        lines.push(String::new());
        lines.push("```".to_string());
        for command in commands {
            let note = if lang == Lang::Zh {
                command.zh
            } else {
                command.en
            };
            lines.push(if note.is_empty() {
                command.line.to_string()
            } else {
                format!("{}   # {note}", command.line)
            });
        }
        lines.push("```".to_string());
    }
    lines
}

/// Clipboard commands are local to the session that prints the guide.
fn clipboard_note(context: GuideContext, lang: Lang) -> Option<&'static str> {
    match (context.clipboard?, lang) {
        (APPLE, Lang::En) => Some("Universal Clipboard can share codes between Apple devices signed in to the same Apple Account. macOS may ask for keychain access during setup."),
        (APPLE, Lang::Zh) => Some("登录同一 Apple 账户的设备可用通用剪贴板传递配对码。配置时 macOS 可能请求访问钥匙串。"),
        (POWERSHELL, Lang::En) => Some("Use PowerShell for these commands. If `Set-Clipboard` is unavailable, pipe the code to `clip.exe`."),
        (POWERSHELL, Lang::Zh) => Some("以下命令使用 PowerShell。若无法使用 `Set-Clipboard`，可把配对码通过管道送入 `clip.exe`。"),
        _ => None,
    }
}

/// The whole guide.
pub fn render(state: &GuideState, lang: Lang) -> String {
    let words = words(lang);
    let done = progress(state);
    let context = state.context;
    let password = if context.os == "windows" {
        "$password"
    } else {
        "printf '%s' \"$password\""
    };
    let android = if context.mode.is_broker() {
        format!("\n{}", words.install_android)
    } else {
        String::new()
    };
    // Only fill templates from the compiled text. A user's host name is never a template.
    let fill = |text: &str| {
        let optional = |body: &str| {
            context
                .clipboard
                .map_or_else(String::new, |_| format!("\n- {body}"))
        };
        let mut text = text
            .replace("{reuse}", &optional(words.reuse_clipboard))
            .replace("{peer_clipboard}", &optional(words.peer_clipboard))
            .replace("{password}", password)
            .replace("{android}", &android)
            .replace("{join}", JOIN_URL)
            .replace("{apk}", ANDROID_APK_URL)
            .replace("{cf_deploy}", CLOUDFLARE_DEPLOY_URL)
            .replace("{cloudflare}", &wiki_link(lang, WIKI_CLOUDFLARE))
            .replace("{mosquitto}", &wiki_link(lang, WIKI_MOSQUITTO))
            .replace("{verify}", &wiki_link(lang, WIKI_VERIFY));
        if let Some(clipboard) = context.clipboard {
            text = text
                .replace("{copy}", clipboard.copy)
                .replace("{paste}", clipboard.paste)
                .replace("{clear}", clipboard.clear);
        }
        text
    };

    let mut sections = vec![words.title.to_string(), words.rules.to_string()];
    if let Some(note) = clipboard_note(context, lang) {
        sections.push(note.to_string());
    }
    sections.push(format!(
        "{}\n\n{}",
        words.state_title,
        state_lines(state, lang, &done).join("\n")
    ));
    sections.push(format!(
        "{}\n\n{}",
        words.steps_title,
        fill(&step_lines(state, lang, &done).join("\n"))
    ));
    if context.mode.is_direct() {
        sections.push(match lang {
            Lang::Zh => "仅当需要 Android 或关联电脑时，再改用 Broker。可通过管道向 `AskHuman channel ios import -` 导入连接串，或运行 `AskHuman config set channels.ios.mode broker` 后重新查看本指南。切换连接方式后需重新配对手机。",
            Lang::En => "Switch to a broker if the user needs Android or computer linking. Pipe a connection string to `AskHuman channel ios import -`, or run `AskHuman config set channels.ios.mode broker` and read this guide again. Pair the phone again after switching.",
        }.into());
    }
    sections.push(fill(words.peer_section));
    sections.push(fill(words.providers));
    sections.push(words.troubleshooting.to_string());
    sections.push(command_lines(lang).join("\n"));
    let mut text = sections.join("\n\n");
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ios::gateway::PhoneView;
    use crate::ios::store::Traffic;

    const SENTINEL_PASSWORD: &str = "SENTINEL-broker-password-7f3a";
    const SENTINEL_CODE: &str = "SENTINEL-pairing-code-91c2";

    fn gateway(connected: bool, paired: usize, online: usize) -> Gateway {
        Gateway {
            connected,
            via: connected.then(|| "tls".to_string()),
            last_error: None,
            paired,
            online,
            mac_peers: 0,
            mac_online: 0,
            mac_invites: 0,
            mac_joins: 0,
        }
    }

    fn state(enabled: bool, host: &str, daemon: DaemonView) -> GuideState {
        GuideState {
            context: GuideContext {
                os: "macos",
                has_display: true,
                clipboard: Some(APPLE),
                mode: IosTransportMode::Broker,
            },
            enabled,
            host: host.into(),
            username: if host.is_empty() { "" } else { "abc123" }.into(),
            daemon,
            keep_alive: KeepAlive::Off,
        }
    }

    /// The six states the spec asks for, in the order a setup goes through them.
    fn states() -> Vec<(&'static str, GuideState)> {
        let mut disconnected = gateway(false, 0, 0);
        disconnected.last_error = Some("authentication failed".into());
        vec![
            ("not enabled", state(false, "", DaemonView::Running(None))),
            (
                "enabled, incomplete",
                state(true, "x.emqxsl.cn", DaemonView::Running(None)),
            ),
            (
                "connected, no phone",
                state(
                    true,
                    "x.emqxsl.cn",
                    DaemonView::Running(Some(gateway(true, 0, 0))),
                ),
            ),
            (
                "phone paired",
                state(
                    true,
                    "x.emqxsl.cn",
                    DaemonView::Running(Some(gateway(true, 1, 1))),
                ),
            ),
            (
                "daemon not running",
                state(true, "mqtt.flespi.io", DaemonView::NotRunning),
            ),
            (
                "disconnected with an error",
                state(
                    true,
                    "broker.example.com",
                    DaemonView::Running(Some(disconnected)),
                ),
            ),
        ]
    }

    fn all(lang: Lang) -> Vec<(&'static str, String)> {
        states()
            .into_iter()
            .map(|(name, state)| (name, render(&state, lang)))
            .collect()
    }

    /// The text between a heading and the next `## ` heading.
    fn section<'a>(text: &'a str, heading: &str) -> &'a str {
        let start = text.find(heading).unwrap_or_else(|| panic!("no {heading}"));
        let rest = &text[start + heading.len()..];
        &rest[..rest.find("\n## ").unwrap_or(rest.len())]
    }

    #[test]
    fn a_host_is_recognized_by_the_same_suffixes_as_the_form() {
        assert_eq!(
            provider_of("x.ala.cn-hangzhou.emqxsl.cn"),
            Some(Provider::Emqx)
        );
        assert_eq!(provider_of(" X.emqxsl.com. "), Some(Provider::Emqx));
        assert_eq!(provider_of("mqtt.flespi.io"), Some(Provider::Flespi));
        assert_eq!(
            provider_of("askhuman-mqtt-broker.example.workers.dev"),
            Some(Provider::Cloudflare)
        );
        assert_eq!(provider_of("notworkers.dev"), Some(Provider::Other));
        assert_eq!(provider_of("broker.example.com"), Some(Provider::Other));
        assert_eq!(provider_of("notemqxsl.cn"), Some(Provider::Other));
        assert_eq!(provider_of("  "), None);
        // The suffixes are the ones the settings form uses.
        let form = include_str!("../../../src/views/settings/iosBrokers.ts");
        for suffix in [".emqxsl.cn", ".emqxsl.com", ".flespi.io", ".workers.dev"] {
            assert!(form.contains(&format!("\"{suffix}\"")), "{suffix}");
        }
    }

    #[test]
    fn the_steps_follow_what_the_computer_can_see() {
        let step = |daemon: DaemonView| current_step(&progress(&state(true, "h", daemon)));
        assert_eq!(step(DaemonView::NotRunning), Some(0));
        assert_eq!(step(DaemonView::Running(None)), Some(0));
        assert_eq!(step(DaemonView::Unreadable("x".into())), Some(0));
        assert_eq!(
            step(DaemonView::Running(Some(gateway(false, 0, 0)))),
            Some(0)
        );
        // Connected: the app cannot be seen from here, so the next step is installing it.
        assert_eq!(
            step(DaemonView::Running(Some(gateway(true, 0, 0)))),
            Some(1)
        );
        // A paired phone proves the app is installed and paired.
        assert_eq!(step(DaemonView::Running(Some(gateway(true, 1, 0)))), None);
        // The broker went away again: step 1 is current once more, the phone stays paired.
        assert_eq!(
            step(DaemonView::Running(Some(gateway(false, 1, 0)))),
            Some(0)
        );
    }

    #[test]
    fn each_state_says_where_the_setup_stands() {
        let zh = all(Lang::Zh);
        let en = all(Lang::En);
        let find = |texts: &[(&str, String)], name: &str| {
            texts.iter().find(|(n, _)| *n == name).unwrap().1.clone()
        };

        let text = find(&zh, "not enabled");
        assert!(text.contains("- 渠道：未启用"));
        assert!(text.contains("- Broker：未填，用户名：未填"));
        assert!(text.contains("下一步：第 1 步（连接 Broker）。"));
        assert!(text.contains("### 第 1 步：连接 Broker（当前）"));
        // Every step that is not done is shown in full, only the first one as the current one.
        assert!(text.contains("### 第 2 步：安装手机 App\n"));
        assert!(text.contains("### 第 3 步：配对手机\n"));
        assert!(!text.contains("### 第 2 步：安装手机 App（当前）"));
        assert!(text.contains("channel ios pair --no-wait | pbcopy"));

        let text = find(&zh, "enabled, incomplete");
        assert!(text.contains("- 渠道：已启用"));
        assert!(text.contains("x.emqxsl.cn（EMQX Cloud），用户名：abc123"));
        assert!(text.contains("- 密码：未知（网关没有运行，不读取）"));
        assert!(text.contains("- 连接：未运行（渠道未启用，或 Broker 设置不完整）"));

        let text = find(&zh, "connected, no phone");
        assert!(text.contains("- 密码：已填"));
        assert!(text.contains("- 连接：已连接（tls）"));
        assert!(text.contains("- 手机：还没有配对的手机"));
        assert!(text.contains("✓ 第 1 步：连接 Broker"));
        assert!(text.contains("下一步：第 2 步（安装手机 App）。"));
        assert!(text.contains("### 第 2 步：安装手机 App（当前）"));
        assert!(
            text.contains("### 第 3 步：配对手机\n"),
            "the pairing is shown"
        );
        assert!(!text.contains("### 第 1 步"), "a finished step is one line");

        let text = find(&zh, "phone paired");
        assert!(text.contains("- 手机：已配对 1 台，1 台在线"));
        assert!(text.contains("三步都已完成。"));
        assert!(!text.contains("（当前）"));
        assert!(text.contains("channel ios test-question"));
        assert!(
            text.contains("不要替他开（规则 8）"),
            "keep-alive off is mentioned at the end, as something to tell, not to ask"
        );

        let text = find(&zh, "daemon not running");
        assert!(text.contains("- 连接：守护进程没有运行，网关状态未知"));
        assert!(text.contains("mqtt.flespi.io（flespi）"));

        let text = find(&zh, "disconnected with an error");
        assert!(text.contains("- 连接：未连接（authentication failed）"));
        assert!(text.contains("broker.example.com（自建或其它）"));
        assert!(text.contains("下一步：第 1 步"));

        let text = find(&en, "connected, no phone");
        assert!(text.contains("- Connection: connected (tls)"));
        assert!(text.contains("- Phones: none paired yet"));
        assert!(text.contains("Next: step 2 (Install the mobile app)."));
        assert!(text.contains("### Step 2: Install the mobile app (current)"));
        let text = find(&en, "phone paired");
        assert!(text.contains("- Phones: 1 paired, 1 online"));
        assert!(text.contains("All three steps are done."));
        let text = find(&en, "disconnected with an error");
        assert!(text.contains("- Connection: not connected (authentication failed)"));
        assert!(text.contains("broker.example.com (self-hosted or other)"));
        let text = find(&en, "daemon not running");
        assert!(text.contains("mqtt.flespi.io (flespi)"));
        assert!(text.contains("the daemon is not running, so the gateway state is unknown"));
    }

    #[test]
    fn each_desktop_uses_its_own_clipboard_and_shell() {
        let mut state = state(false, "", DaemonView::NotRunning);
        for (os, clipboard, note) in [
            ("macos", APPLE, "Universal Clipboard"),
            ("windows", POWERSHELL, "clip.exe"),
            ("linux", WAYLAND, "wl-paste --no-newline"),
            ("linux", X11, "xclip -selection clipboard -o"),
        ] {
            state.context.os = os;
            state.context.clipboard = Some(clipboard);
            let en = render(&state, Lang::En);
            assert!(en.contains(note), "{os}: {note}");
            for lang in [Lang::En, Lang::Zh] {
                let text = render(&state, lang);
                for cmd in [
                    format!("channel ios pair --no-wait | {}", clipboard.copy),
                    format!("channel mobile peer invite | {}", clipboard.copy),
                    format!("{} | AskHuman channel mobile peer join -", clipboard.paste),
                    format!("{} | AskHuman channel ios import -", clipboard.paste),
                ] {
                    assert!(text.contains(&cmd), "{os} {lang:?}: {cmd}");
                }
                assert!(text.contains(clipboard.clear));
                assert_eq!(text.contains("pbcopy"), os == "macos");
                assert_eq!(text.contains("printf"), os != "windows");
                assert!(!text.contains("~/.local/bin"));
            }
        }
    }

    #[test]
    fn headless_sessions_use_ssh_and_the_users_interactive_terminal() {
        let mut state = state(false, "", DaemonView::NotRunning);
        state.context.clipboard = None;
        state.context.os = "linux";
        state.context.has_display = false;
        for lang in [Lang::En, Lang::Zh] {
            let text = render(&state, lang);
            assert!(text.contains("AskHuman channel mobile peer invite | ssh HOST 'AskHuman channel mobile peer join -'"));
            assert!(text.contains(
                "ssh HOST 'AskHuman channel ios export' | AskHuman channel ios import -"
            ));
            let steps = section(&text, words(lang).steps_title);
            assert!(steps.contains("`AskHuman channel ios pair`"));
            assert!(steps.contains(if lang == Lang::Zh {
                "终端二维码"
            } else {
                "terminal QR code"
            }));
            for unsupported in [
                "--settings",
                "--no-wait",
                "pbcopy",
                "pbpaste",
                "wl-copy",
                "xclip",
                "clipboard",
                "剪贴板",
            ] {
                assert!(!text.contains(unsupported), "{lang:?}: {unsupported}");
            }
        }
        state.context.has_display = true;
        let desktop = render(&state, Lang::En);
        assert!(desktop.contains("AskHuman --settings remote/ios"));
        assert!(!desktop.contains("--no-wait"));
    }

    #[test]
    fn direct_uses_the_listener_and_never_claims_broker_credentials() {
        let mut config = AppConfig::default();
        config.channels.ios.mode = IosTransportMode::Direct;
        config.channels.ios.host = "old.example.invalid".into();
        let mut state = GuideState::collect(&config, DaemonView::Running(None));
        let stopped = render(&state, Lang::En);
        assert!(stopped.contains("Next: step 1 (Start the Direct listener)"));
        assert!(stopped.contains("Direct listener not running"));
        assert!(!stopped.contains("Connect a broker"));
        let mut listener = gateway(true, 0, 0);
        listener.via = Some("direct".into());
        state.daemon = DaemonView::Running(Some(listener));
        for (lang, status, password, limitation) in [
            (
                Lang::Zh,
                "正在监听直连请求",
                "密码：已填",
                "Android 和关联电脑均需使用 Broker",
            ),
            (
                Lang::En,
                "listening for Direct connections",
                "Password: set",
                "Android and linked computers require a broker",
            ),
        ] {
            let text = render(&state, lang);
            assert!(text.contains(status));
            assert!(text.contains(limitation));
            assert!(text.contains(JOIN_URL));
            assert!(!text.contains(ANDROID_APK_URL));
            assert!(!text.contains(password));
            assert!(!text.contains("old.example.invalid"));
        }
    }

    #[test]
    fn keep_alive_is_reported_as_the_setting_says() {
        let mut s = state(true, "h.emqxsl.cn", DaemonView::NotRunning);
        for (keep, zh, en) in [
            (
                KeepAlive::Off,
                "- 保持此电脑随时可连接：未开启",
                "- Keep this computer reachable: off",
            ),
            (
                KeepAlive::On,
                "- 保持此电脑随时可连接：已开启",
                "- Keep this computer reachable: on",
            ),
            (
                KeepAlive::PinnedByTasks,
                "已开启（被「允许从手机 / IM 创建 Agent 任务」固定为常驻）",
                "on (pinned by \"Allow creating Agent tasks from phone or IM\")",
            ),
        ] {
            s.keep_alive = keep;
            assert!(render(&s, Lang::Zh).contains(zh), "{keep:?}");
            assert!(render(&s, Lang::En).contains(en), "{keep:?}");
        }
        // Collected from the settings: pinned wins over the lifecycle mode.
        let mut config = AppConfig::default();
        assert_eq!(
            GuideState::collect(&config, DaemonView::NotRunning).keep_alive,
            KeepAlive::Off
        );
        config.general.daemon_lifecycle = DaemonLifecycleMode::KeepAlive;
        assert_eq!(
            GuideState::collect(&config, DaemonView::NotRunning).keep_alive,
            KeepAlive::On
        );
        config.agent_tasks.enabled = true;
        config.general.daemon_lifecycle = DaemonLifecycleMode::Activity;
        assert_eq!(
            GuideState::collect(&config, DaemonView::NotRunning).keep_alive,
            KeepAlive::PinnedByTasks
        );
    }

    #[test]
    fn every_state_carries_the_rules_and_the_emqx_note() {
        // The note the card shows, word for word (`settings.channels.ios.guide.emqx.notice`).
        let cards = [
            (Lang::Zh, include_str!("../../../src/i18n/zh.secondary.ts")),
            (Lang::En, include_str!("../../../src/i18n/en.secondary.ts")),
        ];
        for (lang, card) in cards {
            let words = if lang == Lang::Zh { &ZH } else { &EN };
            let note = words
                .providers
                .lines()
                .find(|line| {
                    line.starts_with("需要注意：如果免费额度")
                        || line.starts_with("Note: if the free allowance")
                })
                .expect("the EMQX note");
            assert!(
                card.contains(note),
                "{lang:?}: the card words the EMQX note differently"
            );
            let cf_note = words
                .providers
                .lines()
                .find(|line| {
                    line.starts_with("需要注意：部署到你自己的 Cloudflare Free")
                        || line.starts_with("Note: deploys to your own Cloudflare Free")
                })
                .expect("the Cloudflare note");
            assert!(
                card.contains(cf_note),
                "{lang:?}: the card words the Cloudflare note differently"
            );

            for (name, text) in all(lang) {
                for rule in words
                    .rules
                    .lines()
                    .filter(|l| l.starts_with(|c: char| c.is_ascii_digit()))
                {
                    assert!(text.contains(rule), "{lang:?} {name}: {rule}");
                }
                assert!(text.contains(note), "{lang:?} {name}");
                // The rules come first; the note is only reached through them.
                let rules_at = text.find(words.rules.lines().next().unwrap()).unwrap();
                assert!(rules_at < text.find(note).unwrap(), "{lang:?} {name}");
                assert!(text.ends_with('\n') && !text.ends_with("\n\n"));
            }
        }
    }

    #[test]
    fn the_sections_come_in_the_promised_order() {
        for (lang, headings) in [
            (
                Lang::Zh,
                [
                    "## 规则",
                    "## 当前状态",
                    "## 步骤",
                    "## 服务商",
                    "## 故障对照",
                    "## 命令",
                ],
            ),
            (
                Lang::En,
                [
                    "## Rules",
                    "## Current state",
                    "## Steps",
                    "## Providers",
                    "## Troubleshooting",
                    "## Commands",
                ],
            ),
        ] {
            for (name, text) in all(lang) {
                let at: Vec<usize> = headings
                    .iter()
                    .map(|h| {
                        text.find(h)
                            .unwrap_or_else(|| panic!("{lang:?} {name}: {h}"))
                    })
                    .collect();
                assert!(at.windows(2).all(|w| w[0] < w[1]), "{lang:?} {name}");
            }
        }
    }

    #[test]
    fn the_cheat_sheet_has_two_tiers_and_only_commands_that_exist() {
        for lang in [Lang::Zh, Lang::En] {
            let text = command_lines(lang).join("\n");
            let words = words(lang);
            let (run, on_request) = text.split_once(words.tiers[1]).unwrap();
            assert!(run.contains(words.tiers[0]), "{lang:?}");
            for command in &AGENT_RUNS {
                assert!(run.contains(command.line), "{lang:?}: {}", command.line);
            }
            for command in &ON_REQUEST {
                assert!(
                    on_request.contains(command.line),
                    "{lang:?}: {}",
                    command.line
                );
                assert!(!run.contains(command.line), "{lang:?}: {}", command.line);
            }
            // Handing the whole credential out, and the user's own settings, wait for the user to
            // ask. Importing a connection string is part of setup.
            for word in ["export", "daemonLifecycle"] {
                assert!(!run.contains(word), "{lang:?}: {word}");
                assert!(on_request.contains(word), "{lang:?}: {word}");
            }
            assert!(run.contains("channel ios import"), "{lang:?}");
            assert!(!on_request.contains("import"), "{lang:?}");
            // A `channel ios …` line names a subcommand the CLI has.
            let help = super::super::ios_cmd::help(Lang::En);
            for command in AGENT_RUNS.iter().chain(&ON_REQUEST) {
                if let Some(rest) = command.line.strip_prefix("AskHuman channel ios ") {
                    let sub = rest.split_whitespace().next().unwrap();
                    // `allow | deny` share a line in the help.
                    assert!(
                        help.contains(&format!("channel ios {sub}"))
                            || help.contains(&format!("| {sub}")),
                        "{lang:?}: {}",
                        command.line
                    );
                }
            }
        }
    }

    #[test]
    fn the_agent_owns_the_credentials_and_the_person_checks_the_pairing() {
        for lang in [Lang::Zh, Lang::En] {
            let words = words(lang);
            let rules: Vec<&str> = words
                .rules
                .lines()
                .filter(|l| l.starts_with(|c: char| c.is_ascii_digit()))
                .collect();
            let rule = |n: usize| rules[n - 1];
            // The steps point at rules by number; the numbers must still mean what they say.
            assert!(
                rule(2).contains(if lang == Lang::Zh {
                    "电脑名称"
                } else {
                    "computer name"
                }),
                "{lang:?}: rule 2 is about questions"
            );
            assert!(
                rule(5).contains("EMQX"),
                "{lang:?}: rule 5 is the EMQX note"
            );
            assert!(
                rule(7).contains("pairing.sas"),
                "{lang:?}: rule 7 is the check"
            );
            assert!(rule(8).contains("daemonLifecycle"), "{lang:?}: rule 8");
            let (two, five) = if lang == Lang::Zh {
                ("规则 2", "规则 5")
            } else {
                ("rule 2", "rule 5")
            };
            assert!(words.step_bodies[0].contains(two), "{lang:?}");
            assert!(words.step_bodies[0].contains(five), "{lang:?}");
            // Credentials: the Agent generates them and saves the password through stdin.
            assert!(rule(3).contains("--password-stdin"), "{lang:?}");
            assert!(words.step_bodies[0].contains("| AskHuman channel set ios"));
            assert!(words.step_bodies[0].contains("--password-stdin"));
            // Pairing: the code goes to the clipboard, the person types the check code, the
            // Agent compares it with the local code and decides.
            let text = render(&state(false, "", DaemonView::NotRunning), lang);
            let pairing = section(&text, words.steps_title);
            for part in [
                "channel ios pair --no-wait | pbcopy",
                "status --json",
                "pairing.sas",
                "channel ios allow",
                "channel ios deny",
                "channel ios devices",
            ] {
                assert!(pairing.contains(part), "{lang:?}: {part}");
            }
            assert!(words.test_question.contains("channel ios test-question"));
            assert!(pairing.contains("AskHuman --settings"));
        }
    }

    /// The first walkthrough with a real Agent asked the person two things it did not need to:
    /// whether it may create the account, and, after the tap on "Received", to come back and say
    /// so. The guide must name the test question up front and let the command wait for the answer.
    #[test]
    fn the_person_is_asked_nothing_the_agent_can_decide_or_look_up() {
        for lang in [Lang::Zh, Lang::En] {
            let words = words(lang);
            let rule_two = words
                .rules
                .lines()
                .find(|l| l.starts_with("2. "))
                .expect("rule 2");
            let (permission, test_question, announced, never_ask) = match lang {
                Lang::Zh => (
                    "不用再征求同意",
                    "测试问题",
                    "回复后手机上会弹出一条测试问题",
                    "不要再用 AskHuman 问他点了没有",
                ),
                Lang::En => (
                    "do not ask for permission again",
                    "test question",
                    "after they reply a test question will pop up on the phone",
                    "do not ask them with AskHuman whether they did",
                ),
            };
            assert!(rule_two.contains(permission), "{lang:?}: rule 2 permission");
            assert!(
                rule_two.contains(test_question),
                "{lang:?}: rule 2 names the test question"
            );
            assert!(
                words.step_bodies[2].contains(announced),
                "{lang:?}: the pairing message announces the test question"
            );
            assert!(
                words.test_question.contains(never_ask),
                "{lang:?}: the command waits, the person is not asked again"
            );
        }
    }

    /// Which deployment an existing EMQX account should use is not for the Agent to decide: the
    /// deployments it finds are not necessarily meant for AskHuman, and the deny-all rule changes
    /// what every other client of a deployment may do.
    #[test]
    fn an_existing_deployment_is_the_persons_choice() {
        for lang in [Lang::Zh, Lang::En] {
            let providers = words(lang).providers;
            let (list_and_ask, only_add, deny_rule_warning) = match lang {
                Lang::Zh => (
                    "用 AskHuman 把名称列给用户，问他用哪个、还是新建一个",
                    "只新增账号和规则",
                    "会挡住这个部署上其他客户端",
                ),
                Lang::En => (
                    "list their names for the user with AskHuman and ask which to use",
                    "only add the account and the rules",
                    "will block the other clients of that deployment",
                ),
            };
            for part in [list_and_ask, only_add, deny_rule_warning] {
                assert!(providers.contains(part), "{lang:?}: {part}");
            }
        }
    }

    /// A phone uses one broker account at a time and refuses a pairing code from another one; the
    /// first walkthrough only found that out on the phone, after the Agent had made a new account.
    /// A second computer has to reuse the settings of the first, and the guide says how.
    #[test]
    fn a_second_computer_reuses_the_broker_account_of_the_first() {
        let catalog = include_str!("../../../ios/AskHuman/Resources/Localizable.xcstrings");
        for (lang, card) in [
            (Lang::Zh, include_str!("../../../src/i18n/zh.secondary.ts")),
            (Lang::En, include_str!("../../../src/i18n/en.secondary.ts")),
        ] {
            let words = words(lang);
            let (choice, card_title, card_button, skip_install, refusal, forget_all, secret) =
                match lang {
                    Lang::Zh => (
                        "这部手机已经配对过另一台电脑",
                        "连接设置",
                        "复制连接串",
                        "直接做第 3 步",
                        "这个配对码使用的 Broker 账号与已配对电脑的账号不同。",
                        "忘记所有配对",
                        "连接串",
                    ),
                    Lang::En => (
                        "This phone is already paired with another computer",
                        "Connection",
                        "Copy connection string",
                        "go straight to step 3",
                        "This code uses a different broker account from your paired computers.",
                        "Forget all pairings",
                        "connection string",
                    ),
                };
            let text = render(&state(false, "", DaemonView::NotRunning), lang);
            let first_step = section(&text, words.steps_title);

            // The first question offers it, and the troubleshooting sends the Agent back to it.
            assert!(first_step.contains(choice), "{lang:?}: the choice");
            assert!(
                words.troubleshooting.contains(choice),
                "{lang:?}: sent back"
            );
            // The user copies on the other computer, the Agent imports through the pipe, and the app
            // that is already on the phone is not installed again.
            for part in [
                "channel ios export | pbcopy",
                "pbpaste | AskHuman channel ios import -",
                "AskHuman channel enable ios",
            ] {
                assert!(first_step.contains(part), "{lang:?}: {part}");
            }
            assert!(words.step_bodies[1].contains(skip_install), "{lang:?}");
            // The way to the button on the other computer is the card's own wording.
            let quoted = |label: &str| match lang {
                Lang::Zh => format!("「{label}」"),
                Lang::En => format!("\"{label}\""),
            };
            assert!(
                first_step.contains(&quoted(card_button)),
                "{lang:?}: button"
            );
            assert!(first_step.contains(&quoted(card_title)), "{lang:?}: title");
            assert!(
                card.contains(&format!("connectionTitle: \"{card_title}\"")),
                "{lang:?}: card title"
            );
            assert!(
                card.contains(&format!("exportButton: \"{card_button}\"")),
                "{lang:?}: card button"
            );
            // The connection string carries the password: the rules cover it.
            let rules: Vec<&str> = words
                .rules
                .lines()
                .filter(|l| l.starts_with(|c: char| c.is_ascii_digit()))
                .collect();
            assert!(rules[0].contains(secret), "{lang:?}: rule 1");
            assert!(rules[2].contains(secret), "{lang:?}: rule 3");
            // Forgetting every pairing would disconnect the other paired computers too.
            assert!(
                words.troubleshooting.contains(refusal),
                "{lang:?}: {refusal}"
            );
            assert!(
                words.troubleshooting.contains(forget_all),
                "{lang:?}: {forget_all}"
            );
            let catalog_refusal = match lang {
                Lang::Zh => "这个配对码所属的 Broker 账号与你已配对的 Mac 不同。",
                Lang::En => "This code belongs to a different broker account than the Macs you already paired.",
            };
            assert!(
                catalog.contains(catalog_refusal),
                "{lang:?}: the app no longer says {catalog_refusal}"
            );
            assert!(
                catalog.contains(forget_all),
                "{lang:?}: the app no longer says {forget_all}"
            );
        }
    }

    #[test]
    fn nothing_secret_can_reach_the_guide() {
        // Everything the guide reads goes through `collect`; a configuration that holds a
        // password, and a gateway state that holds a pairing code, leave no trace.
        let mut config = AppConfig::default();
        config.channels.ios.enabled = true;
        config.channels.ios.host = "x.emqxsl.cn".into();
        config.channels.ios.username = "abc123".into();
        config.channels.ios.password = SENTINEL_PASSWORD.into();
        let mut gateway_state = GatewayState {
            last_paired_ticket: None,
            last_paired_phone_name: None,
            direct_port: None,
            direct_hosts: vec![],
            bonjour: false,
            failed_subscriptions: Default::default(),
            mac_peers: Vec::new(),
            mac_invites: Vec::new(),
            mac_joins: Vec::new(),
            connected: true,
            via: Some("tls".into()),
            last_error: None,
            mac_id: "mac".into(),
            mac_name: "Computer".into(),
            mac_icon: None,
            detected_mac_icon: None,
            phones: vec![PhoneView {
                platform: None,
                push_transport: None,
                phone_id: "aaaa1111".into(),
                name: "iPhone".into(),
                alias_name: None,
                icon: None,
                icon_override: None,
                state: "active".into(),
                online: true,
                foreground: false,
                direct: false,
                created_at: 0,
                last_seen_at: 0,
                push: Some("ok".into()),
                key_backend: None,
            }],
            pairing: Some(crate::ios::gateway::PairingView {
                ticket_id: "ticket".into(),
                code: SENTINEL_CODE.into(),
                expires_at_ms: 0,
                stage: "waiting".into(),
                phone_name: None,
                sas: None,
            }),
            traffic: Traffic::default(),
            traffic_breakdown: Default::default(),
            traffic_records: Vec::new(),
            traffic_storage_issue: false,
            traffic_synced_at: Default::default(),
            usage_records: Vec::new(),
            pending_requests: 0,
            mac_idle_secs: None,
        };
        let view = Gateway::from_state(&gateway_state);
        assert_eq!(
            view,
            Gateway {
                connected: true,
                via: Some("tls".into()),
                last_error: None,
                paired: 1,
                online: 1,
                mac_peers: 0,
                mac_online: 0,
                mac_invites: 0,
                mac_joins: 0,
            }
        );
        let state = GuideState::collect(&config, DaemonView::Running(Some(view)));
        for lang in [Lang::Zh, Lang::En] {
            let text = render(&state, lang);
            assert!(!text.contains(SENTINEL_PASSWORD), "{lang:?}");
            assert!(!text.contains(SENTINEL_CODE), "{lang:?}");
            assert!(text.contains("abc123"), "the user name is not a secret");
        }

        // Only phones whose pairing is complete count.
        gateway_state.phones[0].state = "pendingConfirm".into();
        assert_eq!(Gateway::from_state(&gateway_state).paired, 0);
    }

    #[test]
    fn the_figures_are_the_ones_the_wiki_and_the_card_carry() {
        let wiki = [
            (Lang::Zh, include_str!("../../../docs/wiki/ios-broker.md")),
            (
                Lang::En,
                include_str!("../../../docs/wiki/ios-broker.en.md"),
            ),
        ];
        let figures = [
            (
                Lang::Zh,
                vec![
                    "100 万连接分钟",
                    "1 GB",
                    "¥100",
                    "8760 小时",
                    "60 天",
                    "10 万次请求",
                    "8883",
                    "8084",
                    "443",
                    "ah/<用户名>/#",
                    "ah/<编号>/#",
                    "pattern readwrite ah/%u/#",
                ],
            ),
            (
                Lang::En,
                vec![
                    "1 million connection minutes",
                    "1 GB",
                    "¥100",
                    "8760 hours",
                    "60 days",
                    "100k requests/day",
                    "8883",
                    "8084",
                    "443",
                    "ah/<username>/#",
                    "ah/<number>/#",
                    "pattern readwrite ah/%u/#",
                ],
            ),
        ];
        for ((lang, wiki), (_, figures)) in wiki.iter().zip(&figures) {
            let words = if *lang == Lang::Zh { &ZH } else { &EN };
            for figure in figures {
                assert!(wiki.contains(figure), "{lang:?} wiki: {figure}");
                assert!(words.providers.contains(figure), "{lang:?} guide: {figure}");
            }
        }
        // What the guide sends the phone to is what the card shows.
        let links = include_str!("../../../src/views/settings/iosLinks.ts");
        assert!(links.contains(JOIN_URL));
        assert!(links.contains(ANDROID_APK_URL));
        let brokers = include_str!("../../../src/views/settings/iosBrokers.ts");
        assert!(brokers.contains(CLOUDFLARE_DEPLOY_URL));
        for anchor in [WIKI_CLOUDFLARE, WIKI_MOSQUITTO, WIKI_VERIFY] {
            assert!(
                brokers.contains(anchor.0) && brokers.contains(anchor.1),
                "{anchor:?}"
            );
        }
        let installing = state(
            true,
            "x.emqxsl.cn",
            DaemonView::Running(Some(gateway(true, 0, 0))),
        );
        for lang in [Lang::Zh, Lang::En] {
            let guide = render(&installing, lang);
            assert!(guide.contains(JOIN_URL), "{lang:?}");
            assert!(guide.contains(ANDROID_APK_URL), "{lang:?}");
        }
        // The links to the wiki resolve to sections that exist.
        for (lang, text) in wiki {
            let cloudflare = if lang == Lang::Zh {
                WIKI_CLOUDFLARE.0
            } else {
                WIKI_CLOUDFLARE.1
            };
            let anchor = if lang == Lang::Zh {
                WIKI_MOSQUITTO.0
            } else {
                WIKI_MOSQUITTO.1
            };
            let verify = if lang == Lang::Zh {
                WIKI_VERIFY.0
            } else {
                WIKI_VERIFY.1
            };
            let headings: Vec<String> = text
                .lines()
                .filter(|l| l.starts_with("## "))
                .map(|l| github_anchor(&l[3..]))
                .collect();
            assert!(
                headings.contains(&cloudflare.to_string()),
                "{lang:?}: {cloudflare}"
            );
            assert!(headings.contains(&anchor.to_string()), "{lang:?}: {anchor}");
            assert!(headings.contains(&verify.to_string()), "{lang:?}: {verify}");
        }
    }

    /// GitHub's anchor for a heading: lower case, punctuation dropped, spaces to hyphens.
    fn github_anchor(heading: &str) -> String {
        heading
            .trim()
            .to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric() || c.is_whitespace() || *c == '-' || *c == '_')
            .map(|c| if c.is_whitespace() { '-' } else { c })
            .collect()
    }

    #[test]
    fn the_troubleshooting_quotes_what_the_test_command_prints() {
        // The message key of `channel test ios`, and the words of it the guide keys on, per language.
        let quoted: [(&str, &[&str], &[&str]); 4] = [
            (
                "cmd.iosProbeRejected",
                &["Broker 拒绝了凭据"],
                &["The broker rejected the credentials"],
            ),
            (
                "cmd.iosProbeNoEcho",
                &["未收到测试消息的回传"],
                &["a test message did not come back"],
            ),
            ("cmd.iosProbeTimedOut", &["超时"], &["Timed out"]),
            (
                "cmd.iosIsolationLeak",
                &["Broker 允许该账号在其自有话题", "之外发布和订阅"],
                &["The broker let this account publish to and read from a topic outside its own"],
            ),
        ];
        for (lang, guide) in [
            (Lang::Zh, ZH.troubleshooting),
            (Lang::En, EN.troubleshooting),
        ] {
            for (key, zh, en) in quoted {
                let message = crate::i18n::tr(lang, key);
                for words in if lang == Lang::Zh { zh } else { en } {
                    assert!(message.contains(words), "{lang:?} {key}: {words}");
                    assert!(guide.contains(words), "{lang:?} guide: {words}");
                }
            }
        }
    }

    #[test]
    fn every_link_placeholder_is_filled() {
        for lang in [Lang::Zh, Lang::En] {
            for (name, text) in all(lang) {
                for placeholder in [
                    "{join}",
                    "{apk}",
                    "{cf_deploy}",
                    "{cloudflare}",
                    "{mosquitto}",
                    "{verify}",
                    "{password}",
                    "{android}",
                    "{reuse}",
                    "{copy}",
                    "{paste}",
                    "{clear}",
                    "{peer_clipboard}",
                ] {
                    assert!(
                        !text.contains(placeholder),
                        "{lang:?} {name}: {placeholder}"
                    );
                }
            }
        }
    }

    /// The terminal setup flow hands out what the settings card and the wizard's tile hand out:
    /// the same prompt for an Agent, the same guide address.
    #[test]
    fn the_setup_flow_shares_the_cards_prompt_and_guide_address() {
        for (lang, i18n) in [
            (Lang::Zh, include_str!("../../../src/i18n/zh.secondary.ts")),
            (Lang::En, include_str!("../../../src/i18n/en.secondary.ts")),
        ] {
            // A line break is the two characters `\n` in the source of the message.
            let prompt = agent_prompt(lang).replace('\n', "\\n");
            assert!(
                i18n.contains(&format!("agentPrompt: \"{prompt}\",")),
                "{lang:?}: the card words the Agent prompt differently"
            );
            assert!(agent_prompt(lang).contains("AskHuman channel ios --agent-guide"));
        }

        let links = include_str!("../../../src/views/settings/iosLinks.ts");
        assert!(links.contains(WIKI), "the same wiki directory");
        assert!(links.contains("\"ios-setup.md\""), "the Chinese page");
        assert!(links.contains("\"ios-setup.en.md\""), "the English page");
        assert_eq!(
            setup_guide_url(Lang::Zh),
            "https://github.com/Naituw/AskHuman/blob/main/docs/wiki/ios-setup.md"
        );
        assert_eq!(
            setup_guide_url(Lang::En),
            "https://github.com/Naituw/AskHuman/blob/main/docs/wiki/ios-setup.en.md"
        );
        // Both pages exist, so the address resolves.
        for page in [
            include_str!("../../../docs/wiki/ios-setup.md"),
            include_str!("../../../docs/wiki/ios-setup.en.md"),
        ] {
            assert!(!page.trim().is_empty());
        }
    }

    #[test]
    fn the_language_follows_the_caller() {
        let s = state(
            true,
            "x.emqxsl.cn",
            DaemonView::Running(Some(gateway(true, 0, 0))),
        );
        let zh = render(&s, Lang::Zh);
        let en = render(&s, Lang::En);
        assert!(zh.contains("配置指南") && !zh.contains("setup guide"));
        assert!(en.contains("setup guide") && !en.contains("配置指南"));
        // Troubleshooting keys off the messages `channel test ios` prints in the same language.
        assert!(zh.contains("Broker 拒绝了凭据") && zh.contains("未收到测试消息的回传"));
        assert!(
            en.contains("The broker rejected the credentials")
                && en.contains("a test message did not come back")
        );
        assert!(section(&zh, "## 故障对照").contains("push"));
    }

    #[test]
    fn includes_computer_link_state_steps_troubleshooting_and_commands() {
        let mut gw = gateway(true, 1, 1);
        gw.mac_peers = 2;
        gw.mac_online = 1;
        gw.mac_invites = 1;
        gw.mac_joins = 0;
        let s = state(true, "x.emqxsl.cn", DaemonView::Running(Some(gw)));

        let zh = render(&s, Lang::Zh);
        assert!(section(&zh, "## 当前状态")
            .contains("已关联 2 台（1 台在线），进行中邀请 1 条、加入 0 条"));
        assert!(section(&zh, "## 关联另一台电脑").contains("peer join -"));
        assert!(section(&zh, "## 关联另一台电脑").contains("peer approve"));
        assert!(section(&zh, "## 故障对照").contains("contested"));
        assert!(section(&zh, "## 命令").contains("AskHuman channel mobile peer invite"));
        assert!(section(&zh, "## 命令").contains("AskHuman channel mobile peer pause <computer>"));
        assert!(section(&zh, "## 关联另一台电脑").contains("brokerHost"));

        let en = render(&s, Lang::En);
        assert!(section(&en, "## Current state")
            .contains("2 linked (1 online), 1 active invites, 0 pending joins"));
        assert!(section(&en, "## Link another computer").contains("peer join -"));
        assert!(section(&en, "## Link another computer").contains("peer approve"));
        assert!(section(&en, "## Link another computer").contains("brokerHost"));
        assert!(section(&en, "## Troubleshooting").contains("contested"));
        assert!(section(&en, "## Commands").contains("AskHuman channel mobile peer invite"));
    }
}
