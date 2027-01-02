//! 请求登记表：每个活动 `request_id` 一套 Coordinator + Channel 任务 + GUI 关联。
//!
//! Phase 1 仅挂 popup adapter：提交时建 Coordinator（Ipc 退出）、注册弹窗 adapter、分配一次性 token；
//! GUI Helper 连上后凭 token 找到该请求、收 `show`、回 `answer`。IM 渠道在 Phase 2 接入。

use crate::agents::{collab::supervision::Session, AgentKind};
use crate::app::confirm_coordinator::{ConfirmCoordinator, ConfirmOutcome};
use crate::app::coordinator::Coordinator;
use crate::app::RenderOutcome;
use crate::channels::popup::GuiHelperPopupChannel;
use crate::i18n::Lang;
use crate::ipc::{ConfirmTask, PendingRequestInfo, ServerMsg, ShowPayload, TaskRequest};
use crate::models::{AskRequest, ConfirmDeliveryState, ConfirmRequest, InteractionRequest};
use crate::preview_line::preview_line;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::Notify;

/// GUI 连接的发送端槽位：Helper 连上后填入，供 popup adapter 下发 `cancel`。
pub type GuiSlot = Arc<Mutex<Option<UnboundedSender<ServerMsg>>>>;
type RequestCleanup = Box<dyn Fn(&RequestEntry) + Send + Sync>;

/// 异步解析出的调用方 agent 信息（方案5/b）：daemon 从 `caller_pid` 向上 walk 进程树后填入，
/// 经 `ServerMsg::AgentResolved` 后推弹窗 badge；helper 连接时若已就绪也会随握手补发（覆盖竞态）。
#[derive(Clone, Default)]
pub struct ResolvedAgent {
    pub kind: Option<String>,
    pub pid: Option<u32>,
    pub launch_id: Option<String>,
}

/// 一个活动请求的共享状态。
pub struct RequestEntry {
    pub supervised_by: Mutex<Option<Session>>,
    pub escalation_note: Mutex<Option<String>>,
    pub human_dispatched: AtomicBool,
    human_request: std::sync::OnceLock<AskRequest>,
    pub on_remove: std::sync::OnceLock<RequestCleanup>,
    pub request_id: String,
    /// Acceptance order, including notes retained before their cards were presented.
    pub seq: u64,
    /// 一次性 token：GUI Helper 连回握手出示。
    pub token: String,
    /// 抢答协调器；它持有终态结果通道的发送端，结果经它回传给提交连接的处理器。
    pub coordinator: Arc<Coordinator>,
    /// 给 GUI Helper 的题目下发负载。
    pub show: ShowPayload,
    /// 调用方 agent 会话 ID（CLI 从 env 探测；MCP 仅在每次调用取得可信绑定时透传）。
    /// 供 daemon「在途 AskHuman 豁免」按 session_id 刷新——覆盖无 pid 的 agent
    /// （Codex 共享 app-server / Claude 被 scrub），使其等待人类回答期间不被「工作中兜底超时」降级。
    pub agent_session_id: Option<String>,
    /// 重复提问收敛用的会话键与提问指纹（spec duplicate-ask-coalescing D1/D2）：
    /// 同键同合流指纹的后续调用合流到本请求，不再弹第二张卡。会话键为 None 时不参与收敛。
    pub session_key: Option<String>,
    /// Session addressed by an away or mute directive, including on a note.
    pub away_session_key: Option<String>,
    /// Strict fingerprint of the original ask; the replay cache stores and compares this one (D5).
    pub fingerprint: String,
    /// Fingerprint a repeated call must match to attach to this card while it is still waiting
    /// (D3). Equal to `fingerprint` except for whats-next / Stop cards, which leave out the
    /// todo-queue-driven parts (see `ask_dedup::coalesce_fingerprint`).
    pub coalesce_fingerprint: String,
    /// 等待本请求结果的调用方个数（原始 CLI + 各 follower）。归零才允许取消整个请求。
    waiters: AtomicUsize,
    /// 等待者归零时唤醒提交连接去做取消收尾（最后离场的可能是 follower）。
    pub waiters_gone: Arc<Notify>,
    /// 合流上来的调用方的结果发送端；终态产生时逐个投递（spec D3/D4）。
    followers: Mutex<Vec<UnboundedSender<RenderOutcome>>>,
    /// GUI 发送端槽位（adapter 与连接处理器共享）。
    pub gui: GuiSlot,
    /// Last reply mode shown on the connected note card.
    pub gui_note_mode: Mutex<Option<crate::models::ReplyMode>>,
    /// 调用方 agent 异步解析结果（方案5/b）：daemon walk 完成后填入，helper 连接握手时若已就绪则补发。
    pub resolved_agent: Arc<Mutex<Option<ResolvedAgent>>>,
    /// GUI Helper 是否已连上（用于看门狗判定弹窗是否成功拉起）。
    pub gui_connected: AtomicBool,
    /// GUI content and its hidden native window reached the presentation handshake.
    pub gui_ready: AtomicBool,
    /// A card the daemon itself holds on the user's behalf (an Agent's final failure), not a
    /// caller waiting for an answer. It survives a daemon replacement through its own record, so a
    /// drain does not wait for it (`docs/specs/agent-failure-inbox.md` §5.1).
    pub held: bool,
    /// Includes retained reports whose original presentation predates the async flag.
    is_note: bool,
    /// Feedback for an already handled click is visible in the inbox without another push.
    pub quiet_feedback: bool,
    /// True for host-native structured question tools (Claude `AskUserQuestion`, DeepSeek Harness
    /// `ask_user_question`, Codex Desktop `requestUserInput`).
    pub ask_user_question: bool,
    /// Setup wizard self-test scope, if this request is a setup probe.
    pub probe: Option<crate::onboarding::probe::ProbeTarget>,
    /// Caller's `REX_BLOCK` captured at submission time for same-tab handoff placement.
    pub rex_block: Option<String>,
    /// Caller's `REX_SERVER` captured at submission time for same-tab handoff placement.
    pub rex_server: Option<String>,
    /// CLI 断开 / 请求结束时通知 GUI 连接处理器收尾。
    pub cancel: Arc<Notify>,
}

impl RequestEntry {
    /// Stashes (or, with `None`, drops) the directive of the answer being submitted. It lives on the
    /// coordinator, the one handle every answering surface (popup, phone) holds.
    #[cfg(test)]
    pub fn set_directive(&self, directive: Option<crate::daemon::away::Directive>) {
        self.coordinator.set_directive(directive);
    }

    /// Takes the stashed directive, if any.
    pub fn take_directive(&self) -> Option<crate::daemon::away::Directive> {
        self.coordinator.take_directive()
    }

    pub fn present_escalation(&self, note: String) {
        let mut request = self.request().clone();
        request.message.text = if request.message.text.trim().is_empty() {
            note.clone()
        } else {
            format!("{note}\n\n{}", request.message.text)
        };
        *self.escalation_note.lock().unwrap() = Some(note);
        let _ = self.human_request.set(request);
    }

    pub fn request(&self) -> &AskRequest {
        if let Some(request) = self.human_request.get() {
            return request;
        }
        self.show
            .interaction
            .ask()
            .expect("ask entry must carry an ask interaction")
    }

    /// The Agent family that asks, as far as it is known: what the daemon resolved from the
    /// process tree, else what the caller reported.
    pub fn agent_family(&self) -> Option<AgentKind> {
        let resolved = self
            .resolved_agent
            .lock()
            .ok()
            .and_then(|slot| slot.as_ref().and_then(|agent| agent.kind.clone()))
            .and_then(|kind| AgentKind::parse(&kind));
        resolved.or_else(|| self.show.agent_kind.as_deref().and_then(AgentKind::parse))
    }

    /// 当前等待者个数。
    pub fn waiter_count(&self) -> usize {
        self.waiters.load(Ordering::SeqCst)
    }

    /// 一个调用方离场（连接断开或已拿到结果）：返回剩余等待者个数。
    /// 归零意味着没人再消费结果，由提交连接走取消收尾（spec D4）——最后离场的可能是
    /// 合流上来的调用方，故这里唤醒提交连接，不在各自的任务里各做各的收尾。
    pub fn release_waiter(&self) -> usize {
        // Keep the Rust 1.82-compatible name; try_update requires a newer compiler.
        #[allow(deprecated)]
        let left = self
            .waiters
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |v| {
                Some(v.saturating_sub(1))
            })
            .map(|prev| prev.saturating_sub(1))
            .unwrap_or(0);
        if left == 0 {
            self.waiters_gone.notify_waiters();
        }
        left
    }

    /// 把终态结果投递给所有合流上来的调用方（各自写自己的 IPC `final`）。
    pub fn broadcast_outcome(&self, outcome: &RenderOutcome) {
        for tx in self.followers.lock().unwrap().drain(..) {
            let _ = tx.send(outcome.clone());
        }
    }
}

/// Classifies a human-only confirmation entry for read-only supervisor visibility.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmKind {
    Permission,
    Collab,
    WorkspaceTrust,
}

impl ConfirmKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Permission => "permission",
            Self::Collab => "collab",
            Self::WorkspaceTrust => "workspaceTrust",
        }
    }
}

/// A structured confirmation entry. Popup/IM transport fields are added independently from Ask so
/// the existing Ask output/history contract remains untouched while both live in one registry.
pub struct ConfirmEntry {
    /// Set only by the registry for a Mac pairing approval.
    pub pairing: Option<crate::ios::gateway::MacPairingRequest>,
    pub development: Option<Box<crate::development::verification::VerificationInfo>>,
    pub kind: ConfirmKind,
    pub request_id: String,
    pub seq: u64,
    pub token: String,
    pub coordinator: Arc<ConfirmCoordinator>,
    pub request: Arc<ConfirmRequest>,
    pub show: ShowPayload,
    pub source: String,
    pub lang: String,
    pub project: String,
    pub agent_kind: String,
    pub agent_session_id: String,
    pub caller_pid: u32,
    /// Monotonic authority for the fixed confirmation lifetime.
    pub deadline: tokio::time::Instant,
    pub delivery: Mutex<HashMap<String, ConfirmDeliveryState>>,
    pub gui: GuiSlot,
    pub gui_connected: AtomicBool,
    pub cancel: Arc<Notify>,
    pub pause: Arc<Notify>,
    /// Set when the winning remember choice could not be persisted and the decision was
    /// degraded to allow-once (spec codex-permission-remember D25); surfaces append a note.
    pub memory_save_failed: Arc<AtomicBool>,
}

pub use super::remote_entry::{Mirror, RemoteEntry};

#[derive(Clone)]
pub enum InteractionEntry {
    Remote(Arc<RemoteEntry>),
    Ask(Arc<RequestEntry>),
    Confirm(Arc<ConfirmEntry>),
}

impl InteractionEntry {
    pub fn request_id(&self) -> &str {
        match self {
            Self::Remote(entry) => &entry.request.ui_key,
            Self::Ask(entry) => &entry.request_id,
            Self::Confirm(entry) => &entry.request_id,
        }
    }

    pub fn token(&self) -> &str {
        match self {
            Self::Remote(_) => "",
            Self::Ask(entry) => &entry.token,
            Self::Confirm(entry) => &entry.token,
        }
    }

    pub fn seq(&self) -> u64 {
        match self {
            Self::Remote(entry) => entry.sequence,
            Self::Ask(entry) => entry.seq,
            Self::Confirm(entry) => entry.seq,
        }
    }

    pub fn show(&self) -> ShowPayload {
        match self {
            Self::Remote(entry) => entry.show(),
            Self::Ask(entry) => {
                let mut show = entry.show.clone();
                if let Some(ask) = entry.human_request.get() {
                    show.interaction = InteractionRequest::Ask(ask.clone());
                }
                show
            }
            Self::Confirm(entry) => entry.show.clone(),
        }
    }
}

impl ConfirmEntry {
    /// True when this confirmation is a live, non-pairing, non-dev-relay card blocking an Agent.
    pub fn is_visible_human_approval(&self) -> bool {
        self.pairing.is_none() && self.development.is_none() && !self.coordinator.is_terminal()
    }
    pub fn retry_delivery(&self, channel: &str) -> bool {
        let mut delivery = self.delivery.lock().unwrap();
        if matches!(
            delivery.get(channel),
            Some(ConfirmDeliveryState::Starting | ConfirmDeliveryState::Ready { .. })
        ) {
            return false;
        }
        delivery.insert(channel.into(), ConfirmDeliveryState::Starting);
        drop(delivery);
        self.start_delivery(channel);
        true
    }
    pub fn start_delivery(&self, channel_id: impl Into<String>) {
        let channel_id = channel_id.into();
        if channel_id != "popup" {
            if let Some(context) = self.coordinator.recovery() {
                if let Err(error) = context.remember_channel(&channel_id) {
                    eprintln!("askhuman: cannot save confirmation delivery routes: {error}");
                }
            }
        }
        self.declare_delivery(channel_id);
    }

    pub fn declare_delivery(&self, channel_id: impl Into<String>) {
        self.delivery
            .lock()
            .unwrap()
            .entry(channel_id.into())
            .or_insert(ConfirmDeliveryState::Starting);
    }

    /// Mark a surface ready only while it is still Starting. A success arriving after timeout is
    /// deliberately rejected so a late popup/card cannot revive a failed request.
    pub fn mark_ready(&self, channel_id: &str, message_id: String) -> bool {
        let mut delivery = self.delivery.lock().unwrap();
        let Some(state) = delivery.get_mut(channel_id) else {
            return false;
        };
        if !matches!(state, ConfirmDeliveryState::Starting) {
            return false;
        }
        *state = ConfirmDeliveryState::Ready { message_id };
        true
    }

    pub fn is_ready(&self, channel_id: &str) -> bool {
        matches!(
            self.delivery.lock().unwrap().get(channel_id),
            Some(ConfirmDeliveryState::Ready { .. })
        )
    }

    pub fn mark_starting_failed(&self, channel_id: &str, reason: impl Into<String>) -> bool {
        let mut delivery = self.delivery.lock().unwrap();
        let Some(state) = delivery.get_mut(channel_id) else {
            return false;
        };
        if !matches!(state, ConfirmDeliveryState::Starting) {
            return false;
        }
        *state = ConfirmDeliveryState::Failed {
            reason: reason.into(),
        };
        delivery
            .values()
            .all(|state| matches!(state, ConfirmDeliveryState::Failed { .. }))
    }

    /// Mark a candidate failed and return whether no Starting/Ready candidates remain.
    pub fn mark_failed(&self, channel_id: &str, reason: impl Into<String>) -> bool {
        let mut delivery = self.delivery.lock().unwrap();
        let Some(state) = delivery.get_mut(channel_id) else {
            return false;
        };
        if matches!(state, ConfirmDeliveryState::Terminal) {
            return false;
        }
        *state = ConfirmDeliveryState::Failed {
            reason: reason.into(),
        };
        !delivery.is_empty()
            && delivery
                .values()
                .all(|state| matches!(state, ConfirmDeliveryState::Failed { .. }))
    }

    pub fn mark_deliveries_terminal(&self) {
        for state in self.delivery.lock().unwrap().values_mut() {
            *state = ConfirmDeliveryState::Terminal;
        }
    }

    pub fn has_delivery(&self, channel_id: &str) -> bool {
        self.delivery.lock().unwrap().contains_key(channel_id)
    }

    pub fn has_live_delivery(&self, channel_id: &str) -> bool {
        matches!(
            self.delivery.lock().unwrap().get(channel_id),
            Some(ConfirmDeliveryState::Starting | ConfirmDeliveryState::Ready { .. })
        )
    }
}

/// Build a source-channel-only structured confirmation owned by daemon functionality rather than
/// an Agent PermissionRequest. It deliberately bypasses the permission-specific registry checks
/// and never exposes a popup token.
pub fn create_internal_confirm(
    spec: crate::models::ConfirmSpec,
    source_channel: &str,
    lang: &str,
    project: &str,
    agent_kind: &str,
    ttl: std::time::Duration,
) -> Result<(Arc<ConfirmEntry>, UnboundedReceiver<ConfirmOutcome>), String> {
    let request_id = uuid::Uuid::new_v4().to_string();
    let created_at_ms = crate::perf::now_ms() as u64;
    let expires_at_ms = created_at_ms.saturating_add(ttl.as_millis() as u64);
    let request = spec.into_request(request_id, created_at_ms, expires_at_ms)?;
    let (entry, receiver) =
        surface_confirm(request, source_channel, lang, project, agent_kind, 0, None);
    entry.start_delivery(source_channel);
    Ok((entry, receiver))
}

fn surface_confirm(
    request: ConfirmRequest,
    source_channel: &str,
    lang: &str,
    project: &str,
    agent_kind: &str,
    seq: u64,
    pairing: Option<crate::ios::gateway::MacPairingRequest>,
) -> (Arc<ConfirmEntry>, UnboundedReceiver<ConfirmOutcome>) {
    let request_id = request.id.clone();
    let created_at_ms = request.created_at_ms;
    let ttl = std::time::Duration::from_millis(
        request
            .expires_at_ms
            .saturating_sub(crate::perf::now_ms() as u64),
    );
    let request = Arc::new(request);
    let (final_tx, final_rx) = tokio::sync::mpsc::unbounded_channel();
    let coordinator = ConfirmCoordinator::new(request.clone(), final_tx);
    let show = ShowPayload {
        origin: None,
        caller_cwd: None,
        request_id: request_id.clone(),
        sequence: seq,
        kind: crate::ipc::PopupRequestKind::Permission,
        interaction: InteractionRequest::Confirm((*request).clone()),
        popup_edit: None,
        source: source_channel.to_string(),
        lang: lang.to_string(),
        project: project.to_string(),
        agent_kind: Some(agent_kind.to_string()),
        agent_session_id: None,
        agent_session_title: None,
        mcp_instance_id: None,
        agent_pid: None,
        agent_console_session_id: None,
        perf_id: String::new(),
        perf_autodismiss: false,
        created_at_ms,
        draft_key: None,
    };
    let entry = Arc::new(ConfirmEntry {
        pairing,
        development: None,
        kind: ConfirmKind::Permission,
        request_id,
        seq,
        token: String::new(),
        coordinator,
        request,
        show,
        source: source_channel.to_string(),
        lang: lang.to_string(),
        project: project.to_string(),
        agent_kind: agent_kind.to_string(),
        agent_session_id: String::new(),
        caller_pid: 0,
        deadline: tokio::time::Instant::now() + ttl,
        delivery: Mutex::new(HashMap::new()),
        gui: Arc::new(Mutex::new(None)),
        gui_connected: AtomicBool::new(false),
        cancel: Arc::new(Notify::new()),
        pause: Arc::new(Notify::new()),
        memory_save_failed: Arc::new(AtomicBool::new(false)),
    });
    (entry, final_rx)
}

/// Build the two-phase commit finalizer for a permission memory task (spec
/// codex-permission-remember §5.6/D25/D26): when the winning choice is a remember action,
/// persist its rules before any surface may render a final state; on failure degrade the
/// decision to `approve_once` and flag the entry so surfaces report the unsaved grant.
fn memory_finalizer(
    memory: Option<&crate::permission_rules::PermissionMemory>,
    session_id: &str,
    save_failed: Arc<AtomicBool>,
) -> Option<crate::app::confirm_coordinator::ConfirmFinalizer> {
    let saves = memory
        .map(|memory| memory.saves.clone())
        .filter(|saves| !saves.is_empty())?;
    let session_id = session_id.to_string();
    Some(Arc::new(move |mut result: crate::models::ConfirmResult| {
        let Some(save) = saves.iter().find(|save| save.action_id == result.action_id) else {
            return result;
        };
        // Native config write first: it is the durable promise of an "always allow"
        // choice, so its failure degrades the whole decision (D25).
        if let Some(write) = &save.native {
            if let Err(error) = crate::permission_rules::apply_native_write(write) {
                eprintln!(
                    "[askhuman-daemon] native permission write failed ({error}); degrading {} to approve_once",
                    save.action_id
                );
                save_failed.store(true, Ordering::SeqCst);
                result.action_id = "approve_once".to_string();
                return result;
            }
            eprintln!(
                "[askhuman-daemon] native permission write applied for {}",
                save.action_id
            );
        }
        if save.rules.is_empty() {
            return result;
        }
        match crate::permission_rules::save_rules(&session_id, save.namespace, &save.rules) {
            Ok(()) => {
                eprintln!(
                    "[askhuman-daemon] permission memory saved: session={} action={} rules={}",
                    session_id,
                    save.action_id,
                    save.rules.len()
                );
            }
            Err(error) if save.native.is_some() => {
                // The durable native write already succeeded; a failed session bridge only
                // means this conversation may be asked again. Keep the chosen action.
                eprintln!(
                    "[askhuman-daemon] session bridge save failed ({error:?}) after native write for {}",
                    save.action_id
                );
            }
            Err(error) => {
                eprintln!(
                    "[askhuman-daemon] permission memory save failed ({error:?}); degrading {} to approve_once",
                    save.action_id
                );
                save_failed.store(true, Ordering::SeqCst);
                result.action_id = "approve_once".to_string();
            }
        }
        result
    }))
}

/// The quick replies a question's menu offers (docs/specs/special-replies.md D18, D20, D27): the
/// configured list, but none where a free-text reply would not be taken or makes no sense: What's
/// next (the user is asked for a task, not for a nudge), strict-choice questions (they accept only
/// the listed options) and anything without the menu.
fn quick_replies_for(
    request: &AskRequest,
    general: &crate::config::GeneralConfig,
    lang: Lang,
) -> Vec<String> {
    if !request.quick_reply || request.whats_next || request.select_only {
        return Vec::new();
    }
    general.effective_quick_replies(lang)
}

#[derive(Default)]
struct Inner {
    remote_by_origin: HashMap<(String, String), String>,
    remote_by_key: HashMap<String, Arc<RemoteEntry>>,
    by_id: HashMap<String, Arc<RequestEntry>>,
    confirm_by_id: HashMap<String, Arc<ConfirmEntry>>,
    by_token: HashMap<String, String>,
}

/// 全局请求登记表（Daemon 内唯一）。
pub struct RequestRegistry {
    inner: Mutex<Inner>,
    /// The next position available to a request or a retained note.
    next_seq: AtomicU64,
}

pub(super) type ConfirmationCard = (Arc<ConfirmEntry>, UnboundedReceiver<ConfirmOutcome>);

impl RequestRegistry {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner::default()),
            next_seq: AtomicU64::new(0),
        })
    }

    pub fn pairing_approval(
        &self,
        claim: &crate::ios::gateway::MacPairingRequest,
        lang: &str,
    ) -> Result<Option<ConfirmationCard>, String> {
        use crate::models::*;
        let zh = Lang::resolve(lang) == Lang::Zh;
        let label = |en: &str, cn: &str| if zh { cn.to_owned() } else { en.to_owned() };
        let title = if zh {
            format!("批准与 {} 配对", claim.mac_name)
        } else {
            format!("Approve pairing with {}", claim.mac_name)
        };
        let risk = label(
            "Pairing lets the other device read requests and conversations, answer requests, approve Agent permissions, and start tasks on the inviting device.",
            "配对后，对方设备可以读取邀请方设备上的提问和会话、代你回答、批准 Agent 权限，并在邀请方设备上创建任务。",
        );
        let field = |id: &str, label: String, value: String| ConfirmField {
            id: id.into(),
            label,
            value,
            kind: ConfirmFieldKind::Text,
        };
        let choice = |id: &str, label: String, role| ConfirmChoice {
            id: id.into(),
            label,
            role,
            description: String::new(),
            variant: None,
        };
        let spec = ConfirmSpec {
            title: title.clone(),
            context: vec![
                field("mac", label("Device", "设备"), claim.mac_name.clone()),
                field(
                    "sas",
                    label("Verification code", "核对码"),
                    claim.sas.clone(),
                ),
            ],
            detail: ConfirmDetail {
                summary: format!("{title}\n{risk}"),
                body_md: risk,
            },
            choices: vec![
                choice(
                    "allow",
                    label("Allow", "允许"),
                    crate::confirm::ActionRole::Primary,
                ),
                choice(
                    "deny",
                    label("Deny", "拒绝"),
                    crate::confirm::ActionRole::Destructive,
                ),
            ],
            presentation: ConfirmPresentation::SingleSelectSubmit {
                input: None,
                submit_label: label("Confirm", "确认"),
                default_action_id: None,
            },
            dismiss_action_id: "deny".into(),
        };
        let id = format!("mac-pairing/{}", claim.ticket_id);
        let mut inner = self.inner.lock().unwrap();
        if inner.confirm_by_id.contains_key(&id) {
            return Ok(None);
        }
        let request = spec.into_request(
            id.clone(),
            crate::perf::now_ms() as u64,
            claim.expires_at_ms.max(0) as u64,
        )?;
        let (entry, rx) = surface_confirm(
            request,
            "AskHuman",
            lang,
            "",
            "",
            self.reserve_sequence(),
            Some(claim.clone()),
        );
        inner.confirm_by_id.insert(id, entry.clone());
        Ok(Some((entry, rx)))
    }

    pub fn remote_by_origin(&self, host: &str, id: &str) -> Option<Arc<RemoteEntry>> {
        let inner = self.inner.lock().unwrap();
        inner
            .remote_by_origin
            .get(&(host.to_owned(), id.to_owned()))
            .and_then(|key| inner.remote_by_key.get(key))
            .cloned()
    }

    pub fn mirrors(&self) -> Vec<Arc<RemoteEntry>> {
        self.inner
            .lock()
            .unwrap()
            .remote_by_key
            .values()
            .cloned()
            .collect()
    }

    pub fn insert_mirror(&self, mirror: Mirror) -> Arc<RemoteEntry> {
        let mut inner = self.inner.lock().unwrap();
        let key = (
            mirror.request.target_host.clone(),
            mirror.request.origin_request_id.clone(),
        );
        if let Some(entry) = inner
            .remote_by_origin
            .get(&key)
            .and_then(|key| inner.remote_by_key.get(key))
        {
            let mut saved = entry.mirror.lock().unwrap();
            if saved.summary.content_hash != mirror.summary.content_hash {
                saved.view = None;
                saved.draft_binding = None;
            }
            saved.summary = mirror.summary;
            return entry.clone();
        }
        self.restore_sequence(mirror.sequence);
        let entry = Arc::new(RemoteEntry::new(mirror));
        inner
            .remote_by_origin
            .insert(key, entry.request.ui_key.clone());
        inner
            .remote_by_key
            .insert(entry.request.ui_key.clone(), entry.clone());
        entry
    }

    pub fn remove_mirror(&self, host: &str, id: &str) -> Option<Arc<RemoteEntry>> {
        let mut inner = self.inner.lock().unwrap();
        let key = inner
            .remote_by_origin
            .remove(&(host.to_owned(), id.to_owned()))?;
        inner.remote_by_key.remove(&key)
    }

    pub fn reserve_sequence(&self) -> u64 {
        self.next_seq.fetch_add(1, Ordering::SeqCst)
    }

    pub(super) fn restore_sequence(&self, sequence: u64) -> u64 {
        self.next_seq
            .fetch_max(sequence.saturating_add(1), Ordering::SeqCst);
        sequence
    }

    /// 建立一个请求：分配 request_id / token，建 Coordinator（Ipc）+ popup adapter。
    /// 返回登记项与「渲染结果接收端」（连接处理器据此写 IPC `final`）。
    #[cfg(test)]
    pub fn create(
        &self,
        task: TaskRequest,
        agent_console_session_id: Option<String>,
    ) -> (Arc<RequestEntry>, UnboundedReceiver<RenderOutcome>) {
        self.create_escalated(task, agent_console_session_id, None)
    }

    /// `create` for a question that reached the user although away mode is on: the reason travels
    /// with the request so every surface can say why it came through.
    #[cfg(test)]
    pub fn create_escalated(
        &self,
        task: TaskRequest,
        agent_console_session_id: Option<String>,
        escalated: Option<crate::models::EscalationReason>,
    ) -> (Arc<RequestEntry>, UnboundedReceiver<RenderOutcome>) {
        self.create_ask(
            task,
            agent_console_session_id,
            escalated,
            None,
            (self.reserve_sequence(), None, None),
            None,
        )
    }

    #[cfg(test)]
    pub fn create_recoverable(
        &self,
        task: TaskRequest,
        agent_console_session_id: Option<String>,
        escalated: Option<crate::models::EscalationReason>,
        recovery: Arc<super::recovery::RequestContext>,
        interjection_source: Option<Arc<dyn crate::app::coordinator::PendingInterjectionSource>>,
    ) -> anyhow::Result<(Arc<RequestEntry>, UnboundedReceiver<RenderOutcome>)> {
        self.create_routed(
            task,
            agent_console_session_id,
            escalated,
            Some(recovery),
            interjection_source,
            None,
        )
    }

    pub fn create_routed(
        &self,
        task: TaskRequest,
        agent_console_session_id: Option<String>,
        escalated: Option<crate::models::EscalationReason>,
        recovery: Option<Arc<super::recovery::RequestContext>>,
        interjection_source: Option<Arc<dyn crate::app::coordinator::PendingInterjectionSource>>,
        supervisor: Option<Session>,
    ) -> anyhow::Result<(Arc<RequestEntry>, UnboundedReceiver<RenderOutcome>)> {
        let Some(recovery) = recovery else {
            return Ok(self.create_ask(
                task,
                agent_console_session_id,
                escalated,
                None,
                (self.reserve_sequence(), None, supervisor),
                interjection_source,
            ));
        };
        let mut saved = recovery
            .store
            .request(&recovery.id)?
            .ok_or_else(|| anyhow::anyhow!("saved recovery request is missing"))?
            .request;
        let restored = saved.show.take();
        let sequence = match (&restored, task.native_request_id.as_deref()) {
            (Some(show), _) => Some(show.sequence),
            (None, Some(key)) => recovery
                .store
                .owned_call(key)?
                .and_then(|record| record.sequence),
            _ => None,
        };
        let seq =
            sequence.map_or_else(|| self.reserve_sequence(), |seq| self.restore_sequence(seq));
        saved.task = super::recovery::Task::Ask(Box::new(task.clone()));
        let (entry, receiver) = self.create_ask(
            task,
            agent_console_session_id,
            escalated,
            Some(recovery.clone()),
            (seq, restored, supervisor),
            interjection_source,
        );
        saved.show = Some(entry.show.clone());
        if let Err(error) = recovery.store.present(&saved) {
            self.remove(&entry.request_id);
            return Err(error);
        }
        Ok((entry, receiver))
    }

    fn create_ask(
        &self,
        task: TaskRequest,
        agent_console_session_id: Option<String>,
        escalated: Option<crate::models::EscalationReason>,
        recovery: Option<Arc<super::recovery::RequestContext>>,
        (seq, restored, supervisor): (u64, Option<ShowPayload>, Option<Session>),
        interjection_source: Option<Arc<dyn crate::app::coordinator::PendingInterjectionSource>>,
    ) -> (Arc<RequestEntry>, UnboundedReceiver<RenderOutcome>) {
        let request_id = recovery
            .as_ref()
            .map(|context| context.id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let token = uuid::Uuid::new_v4().to_string();
        let lang = Lang::resolve(&task.lang);
        // 在 task 被逐字段 move 前取出会话 ID（供在途豁免按 session_id 刷新）。
        let agent_session_id = task
            .agent_session_id
            .clone()
            .filter(|s| !s.trim().is_empty());
        // 收敛键一并算好存下，后续合流查找不必重算（spec duplicate-ask-coalescing D1/D2）。
        let session_key = super::ask_dedup::session_key(&task);
        let away_session_key = super::away::session_key_of(&task);
        let (fingerprint, coalesce_fingerprint, draft_key) = if task.r#async {
            Default::default()
        } else {
            let fingerprint = super::ask_dedup::fingerprint(&task);
            let coalesce = super::ask_dedup::coalesce_fingerprint(&task);
            // A kept draft matches the same question through its identifier, never its content.
            let draft = crate::history::DraftKey {
                session_key: session_key.clone(),
                fingerprint: coalesce.clone(),
            };
            (fingerprint, coalesce, Some(draft))
        };
        let popup_kind = task.popup_kind();
        let quick_reply = !task.r#async && super::away::is_agent_ask(&task);
        // One of the setup wizard's own test questions (`docs/plans/onboarding.md` §4.1).
        let probe = crate::onboarding::probe::parse_probe_id(task.native_request_id.as_deref());
        let is_note = super::server_impl::notes::is_note(task.native_request_id.as_deref());
        // A question an Agent left on a todo is a card the daemon holds for the person too: no caller
        // waits for it.
        let todo_question =
            super::server_impl::todo_questions::parse(task.native_request_id.as_deref());
        let held = is_note
            || todo_question.is_some()
            || crate::agents::failure::is_card_id(task.native_request_id.as_deref());
        let quiet_feedback =
            crate::agents::failure::is_feedback_id(task.native_request_id.as_deref());

        // Daemon 分配权威 request_id（用于临时目录）。
        let mut request = AskRequest::new(task.message, task.questions, task.is_markdown);
        request.id = request_id.clone();
        request.select_only = task.select_only;
        request.single = task.single;
        request.output_format = task.output_format;
        let rex_block = task.rex_block.clone();
        let rex_server = task.rex_server.clone();
        request.whats_next = task.whats_next;
        request.whats_next_handoff = task.whats_next_handoff.clone();
        request.r#async = task.r#async;
        request.note_id = task.r#async.then(|| task.note_id.clone()).flatten();
        // A Stop confirmation of a project lists the project's live todo queue like What's next does
        // (docs/specs/todo-list-actions.md D10); with no project there is no queue to list or add to.
        request.todo_queue =
            popup_kind == crate::ipc::PopupRequestKind::Stop && !task.project.trim().is_empty();
        request.escalated = escalated;
        request.quick_reply = quick_reply;
        // A note is never marked annotatable. Its fallback form is a single-option question, and a popup or
        // phone from before notes would offer annotations on it and send them with "Received", which this side
        // routes as a reply it cannot wake an idle Agent for. Ordinary strict-choice questions still accept
        // listed options only. Development verification asks (`task.message.development.is_some()`) stay
        // excluded from `quick_reply` / away-mode interception, while still allowing annotations so features
        // can be verified end-to-end inside a Dev Instance.
        let annotatable_ask = !task.r#async
            && popup_kind == crate::ipc::PopupRequestKind::Ask
            && task.native_request_id.is_none();
        request.annotatable = annotatable_ask && !request.select_only;
        request.setup_probe = probe.is_some();
        request.todo_question = todo_question;
        let config = crate::config::AppConfig::load_without_secrets();
        request.note_alert = request.r#async && config.experimental.note_alert;
        request.quick_replies = quick_replies_for(&request, &config.general, lang);
        if let Some(original) = restored.as_ref().and_then(|show| show.interaction.ask()) {
            request = original.clone();
        }
        if task.r#async && request.note_id.is_none() {
            request.note_id = task.note_id.clone();
        }
        // Read from the identity, not from what was stored, so a report presented before the mark existed gets it.
        // With the Agent-notes switch off a report is the legacy "Unread report" card, which is not a note.
        request.away_report = task.r#async
            && super::server_impl::notes::is_away_report(task.native_request_id.as_deref());
        request.recovery = recovery;

        let (final_tx, final_rx) = tokio::sync::mpsc::unbounded_channel();
        let coordinator = Coordinator::new_ipc(
            request.clone(),
            lang,
            final_tx,
            task.project.clone(),
            task.source.clone(),
            crate::app::coordinator::HistoryBinding {
                agent_kind: task.agent_kind.clone(),
                agent_session_id: task.agent_session_id.clone(),
                mcp_instance_id: task.mcp_instance_id.clone(),
            },
            // A wizard test question never joins the reply history. The task keeps
            // `record_history` as sent: turning it off would make `popup_kind()` a Stop card.
            task.record_history && probe.is_none(),
        );
        if let Some(source) = interjection_source {
            coordinator.set_interjection_source(source);
        }

        let gui: GuiSlot = Arc::new(Mutex::new(None));
        if supervisor.is_some() {
            coordinator.register(Arc::new(crate::app::coordinator::SupervisorChannel));
        } else {
            coordinator.register(Arc::new(GuiHelperPopupChannel::new(
                request_id.clone(),
                gui.clone(),
            )));
        }

        let ask_user_question = task.ask_user_question;
        let show_agent_session_id = task.agent_session_id.clone();
        let show_mcp_instance_id = task.mcp_instance_id.clone();
        let mut show = ShowPayload {
            origin: None,
            caller_cwd: task.caller_cwd,
            request_id: request_id.clone(),
            sequence: seq,
            kind: popup_kind,
            interaction: InteractionRequest::Ask(request),
            popup_edit: None,
            source: task.source,
            lang: task.lang,
            project: task.project,
            agent_kind: task.agent_kind,
            agent_session_id: show_agent_session_id,
            agent_session_title: None,
            mcp_instance_id: show_mcp_instance_id,
            agent_pid: task.agent_pid,
            agent_console_session_id,
            // 方案6：透传 perf 上下文，热 helper 领用时据此开启埋点（无 env 也能量化热路径）。
            perf_id: task.perf_id,
            perf_autodismiss: task.perf_autodismiss,
            // 提问创建时刻：弹窗相对时间的锚点（预热弹窗领用时即为真正到达时刻）。
            created_at_ms: crate::perf::now_ms() as u64,
            draft_key: draft_key.clone(),
        };
        if let Some(original) = restored {
            let interaction = show.interaction;
            show = original;
            show.interaction = interaction;
            // A request saved by a build before the key existed still gets one.
            show.draft_key = draft_key;
        }
        if show.created_at_ms > 0 {
            coordinator.set_asked_at_ms(show.created_at_ms as i64);
        }

        let entry = Arc::new(RequestEntry {
            supervised_by: Mutex::new(supervisor),
            escalation_note: Default::default(),
            human_request: Default::default(),
            human_dispatched: AtomicBool::new(false),
            on_remove: Default::default(),
            request_id: request_id.clone(),
            seq,
            token: token.clone(),
            coordinator,
            show,
            agent_session_id,
            session_key,
            away_session_key,
            fingerprint,
            coalesce_fingerprint,
            waiters: AtomicUsize::new(1),
            waiters_gone: Arc::new(Notify::new()),
            followers: Mutex::new(Vec::new()),
            gui,
            gui_note_mode: Mutex::default(),
            resolved_agent: Arc::new(Mutex::new(None)),
            gui_connected: AtomicBool::new(false),
            gui_ready: AtomicBool::new(false),
            held,
            is_note,
            quiet_feedback,
            ask_user_question,
            probe,
            rex_block,
            rex_server,
            cancel: Arc::new(Notify::new()),
        });

        let mut inner = self.inner.lock().unwrap();
        inner.by_id.insert(request_id, entry.clone());
        inner.by_token.insert(token, entry.request_id.clone());
        (entry, final_rx)
    }

    /// Build a validated structured confirmation with daemon-owned identity and 24h deadline.
    /// 合流查找（spec duplicate-ask-coalescing D3/D9）：同会话键 + 同合流指纹
    /// （`ask_dedup::coalesce_fingerprint`）且**仍在等人回答**的在途请求存在时，
    /// 把调用方登记为 follower，返回其结果接收端。
    ///
    /// 查找、收尾判定与登记必须在同一把锁内完成：已进入收尾（终态已产生）的请求视为不在途，
    /// 否则 follower 会挂在一个永远不再投递的请求上。在途请求是个位数，直接遍历即可，不建索引。
    pub fn try_attach(
        &self,
        session_key: &str,
        coalesce_fingerprint: &str,
    ) -> Option<(Arc<RequestEntry>, UnboundedReceiver<RenderOutcome>)> {
        let inner = self.inner.lock().unwrap();
        let entry = inner.by_id.values().find(|entry| {
            entry.session_key.as_deref() == Some(session_key)
                && entry.coalesce_fingerprint == coalesce_fingerprint
                && !entry.coordinator.is_finalizing()
        })?;
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        entry.followers.lock().unwrap().push(tx);
        entry.waiters.fetch_add(1, Ordering::SeqCst);
        Some((entry.clone(), rx))
    }

    pub fn create_confirm(
        &self,
        task: ConfirmTask,
        agent_console_session_id: Option<String>,
    ) -> Result<(Arc<ConfirmEntry>, UnboundedReceiver<ConfirmOutcome>), String> {
        self.create_confirm_inner(task, agent_console_session_id, None, None)
    }

    /// Build a multi-surface structured confirmation for Agent collaboration approval.
    /// Unlike external permission hooks (restricted to claude/codex/dsh), any verified AgentKind
    /// may request collaboration approval, carrying the caller's session title and bounded TTL.
    pub fn create_collab_confirm(
        &self,
        task: ConfirmTask,
        agent_session_title: Option<String>,
        agent_console_session_id: Option<String>,
        ttl: std::time::Duration,
    ) -> Result<(Arc<ConfirmEntry>, UnboundedReceiver<ConfirmOutcome>), String> {
        const REQUIRED_CONTEXT: [&str; 6] = [
            "agent",
            "project",
            "workspace",
            "tool",
            "permission_mode",
            "created_at",
        ];
        for required in REQUIRED_CONTEXT {
            if !task.spec.context.iter().any(|field| field.id == required) {
                return Err(format!(
                    "collaboration confirmation missing context: {required}"
                ));
            }
        }
        if crate::agents::AgentKind::parse(&task.agent_kind).is_none() {
            return Err(format!(
                "unknown collaboration confirmation agent: {}",
                task.agent_kind
            ));
        }
        if task.agent_session_id.trim().is_empty() {
            return Err("collaboration confirmation requires an agent session id".to_string());
        }
        let request_id = uuid::Uuid::new_v4().to_string();
        let token = uuid::Uuid::new_v4().to_string();
        let created_at_ms = crate::perf::now_ms() as u64;
        let ttl = ttl.max(std::time::Duration::from_secs(1));
        let expires_at_ms = created_at_ms.saturating_add(ttl.as_millis() as u64);
        let request = Arc::new(task.spec.into_request(
            request_id.clone(),
            created_at_ms,
            expires_at_ms,
        )?);
        let (final_tx, final_rx) = tokio::sync::mpsc::unbounded_channel();
        let coordinator = ConfirmCoordinator::new(request.clone(), final_tx);
        let seq = self.reserve_sequence();
        let show = ShowPayload {
            origin: None,
            caller_cwd: task.caller_cwd,
            request_id: request_id.clone(),
            sequence: seq,
            kind: crate::ipc::PopupRequestKind::Permission,
            interaction: InteractionRequest::Confirm((*request).clone()),
            popup_edit: None,
            source: task.source.clone(),
            lang: task.lang.clone(),
            project: task.project.clone(),
            agent_kind: Some(task.agent_kind.clone()),
            agent_session_id: Some(task.agent_session_id.clone()),
            agent_session_title,
            mcp_instance_id: None,
            agent_pid: None,
            agent_console_session_id,
            perf_id: String::new(),
            perf_autodismiss: false,
            created_at_ms,
            draft_key: None,
        };
        let kind = if request.context.iter().any(|field| {
            field.id == "permission_mode"
                && field.value
                    == crate::integrations::workspace_trust::WORKSPACE_TRUST_PERMISSION_MODE
        }) {
            ConfirmKind::WorkspaceTrust
        } else {
            ConfirmKind::Collab
        };
        let entry = Arc::new(ConfirmEntry {
            pairing: None,
            development: None,
            kind,
            request_id: request_id.clone(),
            seq,
            token: token.clone(),
            coordinator,
            request,
            show,
            source: task.source,
            lang: task.lang,
            project: task.project,
            agent_kind: task.agent_kind,
            agent_session_id: task.agent_session_id,
            caller_pid: task.caller_pid,
            deadline: tokio::time::Instant::now() + ttl,
            delivery: Mutex::new(HashMap::new()),
            gui: Arc::new(Mutex::new(None)),
            gui_connected: AtomicBool::new(false),
            cancel: Arc::new(Notify::new()),
            memory_save_failed: Arc::new(AtomicBool::new(false)),
            pause: Arc::new(Notify::new()),
        });
        let mut inner = self.inner.lock().unwrap();
        inner.confirm_by_id.insert(request_id, entry.clone());
        inner.by_token.insert(token, entry.request_id.clone());
        Ok((entry, final_rx))
    }

    pub fn create_confirm_recoverable(
        &self,
        task: ConfirmTask,
        agent_console_session_id: Option<String>,
        recovery: Arc<super::recovery::RequestContext>,
    ) -> Result<(Arc<ConfirmEntry>, UnboundedReceiver<ConfirmOutcome>), String> {
        let mut saved = recovery
            .store
            .request(&recovery.id)
            .map_err(|error| format!("unable to save confirmation: {error}"))?
            .ok_or_else(|| "unable to save confirmation: saved request is missing".to_string())?
            .request;
        saved.task = super::recovery::Task::Confirm(Box::new(task.clone()));
        let (entry, receiver) = self.create_confirm_inner(
            task,
            agent_console_session_id,
            Some(recovery.clone()),
            saved.show.clone(),
        )?;
        let mut show = entry.show.clone();
        show.sequence = entry.seq;
        saved.show = Some(show);
        if let Err(error) = recovery.store.present(&saved) {
            self.remove_confirm(&entry.request_id);
            return Err(format!("unable to save confirmation: {error}"));
        }
        Ok((entry, receiver))
    }

    fn create_confirm_inner(
        &self,
        task: ConfirmTask,
        agent_console_session_id: Option<String>,
        recovery: Option<Arc<super::recovery::RequestContext>>,
        restored: Option<ShowPayload>,
    ) -> Result<(Arc<ConfirmEntry>, UnboundedReceiver<ConfirmOutcome>), String> {
        const REQUIRED_CONTEXT: [&str; 6] = [
            "agent",
            "project",
            "workspace",
            "tool",
            "permission_mode",
            "created_at",
        ];
        for required in REQUIRED_CONTEXT {
            if !task.spec.context.iter().any(|field| field.id == required) {
                return Err(format!(
                    "permission confirmation missing context: {required}"
                ));
            }
        }
        let is_workspace_trust_confirm = task.popup_edit.is_none()
            && task.memory.is_none()
            && task.spec.context.iter().any(|field| {
                field.id == "permission_mode"
                    && field.value
                        == crate::integrations::workspace_trust::WORKSPACE_TRUST_PERMISSION_MODE
            });
        let agent_allowed = if is_workspace_trust_confirm {
            crate::agents::AgentKind::parse(&task.agent_kind).is_some()
        } else {
            matches!(task.agent_kind.as_str(), "claude" | "codex" | "dsh")
        };
        if !agent_allowed {
            return Err("confirm agent must be claude, codex or dsh".to_string());
        }
        if task.agent_session_id.trim().is_empty() {
            return Err("confirm requires an agent session id".to_string());
        }
        if let Some(intent) = task.popup_edit.as_ref() {
            crate::permission_diff::validate_intent(intent, &task.agent_kind, &task.project)?;
        }
        if let Some(memory) = task.memory.as_ref() {
            if task.agent_kind != "codex" {
                return Err("permission memory is supported for codex only".to_string());
            }
            let choice_ids: Vec<&str> = task
                .spec
                .choices
                .iter()
                .map(|choice| choice.id.as_str())
                .collect();
            memory.validate(&choice_ids)?;
        }
        let request_id = recovery
            .as_ref()
            .map(|context| context.id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let token = uuid::Uuid::new_v4().to_string();
        let created_at_ms = crate::perf::now_ms() as u64;
        const TTL_SECS: u64 = 24 * 60 * 60;
        let expires_at_ms = created_at_ms.saturating_add(TTL_SECS * 1000);
        let mut request =
            task.spec
                .into_request(request_id.clone(), created_at_ms, expires_at_ms)?;
        if let Some(ShowPayload {
            interaction: InteractionRequest::Confirm(original),
            ..
        }) = &restored
        {
            request = original.clone();
        }
        let remaining = std::time::Duration::from_millis(
            request
                .expires_at_ms
                .saturating_sub(crate::perf::now_ms() as u64),
        );
        let request = Arc::new(request);
        let (final_tx, final_rx) = tokio::sync::mpsc::unbounded_channel();
        let memory_save_failed = Arc::new(AtomicBool::new(false));
        let finalizer = memory_finalizer(
            task.memory.as_ref(),
            &task.agent_session_id,
            memory_save_failed.clone(),
        );
        let coordinator = ConfirmCoordinator::with_finalizer(request.clone(), final_tx, finalizer);
        if let Some(context) = recovery {
            coordinator.set_recovery(context);
        }
        let show = ShowPayload {
            origin: None,
            caller_cwd: task.caller_cwd,
            request_id: request_id.clone(),
            sequence: 0,
            kind: crate::ipc::PopupRequestKind::Permission,
            interaction: InteractionRequest::Confirm((*request).clone()),
            popup_edit: task.popup_edit.clone(),
            source: task.source.clone(),
            lang: task.lang.clone(),
            project: task.project.clone(),
            agent_kind: Some(task.agent_kind.clone()),
            agent_session_id: (!task.development.as_ref().is_some_and(|info| info.relay))
                .then(|| task.agent_session_id.clone()),
            agent_session_title: None,
            mcp_instance_id: None,
            agent_pid: None,
            agent_console_session_id,
            perf_id: String::new(),
            perf_autodismiss: false,
            created_at_ms,
            draft_key: None,
        };
        let (show, seq) = if let Some(original) = restored {
            let seq = self.restore_sequence(original.sequence);
            (original, seq)
        } else {
            (show, self.reserve_sequence())
        };
        let kind = if is_workspace_trust_confirm {
            ConfirmKind::WorkspaceTrust
        } else {
            ConfirmKind::Permission
        };
        let entry = Arc::new(ConfirmEntry {
            pairing: None,
            development: task.development,
            kind,
            request_id: request_id.clone(),
            seq,
            token: token.clone(),
            coordinator,
            request,
            show,
            source: task.source,
            lang: task.lang,
            project: task.project,
            agent_kind: task.agent_kind,
            agent_session_id: task.agent_session_id,
            caller_pid: task.caller_pid,
            deadline: tokio::time::Instant::now() + remaining,
            delivery: Mutex::new(HashMap::new()),
            gui: Arc::new(Mutex::new(None)),
            gui_connected: AtomicBool::new(false),
            cancel: Arc::new(Notify::new()),
            memory_save_failed,
            pause: Arc::new(Notify::new()),
        });
        let mut inner = self.inner.lock().unwrap();
        inner.confirm_by_id.insert(request_id, entry.clone());
        inner.by_token.insert(token, entry.request_id.clone());
        Ok((entry, final_rx))
    }

    /// GUI Helper 凭 token 关联请求（token 一次性，关联后即注销）。
    pub fn attach_gui(&self, token: &str) -> Option<InteractionEntry> {
        let mut inner = self.inner.lock().unwrap();
        let request_id = inner.by_token.remove(token)?;
        inner
            .by_id
            .get(&request_id)
            .cloned()
            .map(InteractionEntry::Ask)
            .or_else(|| {
                inner
                    .confirm_by_id
                    .get(&request_id)
                    .cloned()
                    .map(InteractionEntry::Confirm)
            })
    }

    /// 移除请求（结束 / 取消）。
    pub fn remove(&self, request_id: &str) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(entry) = inner.by_id.remove(request_id) {
            inner.by_token.remove(&entry.token);
            drop(inner);
            if let Some(cleanup) = entry.on_remove.get() {
                cleanup(&entry);
            }
        }
    }

    pub fn remove_confirm(&self, request_id: &str) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(entry) = inner.confirm_by_id.remove(request_id) {
            inner.by_token.remove(&entry.token);
        }
    }

    /// 活动请求数（供 status 与排空判定）。不含 daemon 自持的卡片（`RequestEntry::held`）：
    /// 它们没有调用方在等，换新后由持久化记录恢复，排空不应为它们等上最长 24 小时。
    pub fn active_count(&self) -> usize {
        let inner = self.inner.lock().unwrap();
        inner.by_id.values().filter(|entry| !entry.held).count()
            + inner
                .confirm_by_id
                .values()
                .filter(|e| e.pairing.is_none())
                .count()
    }

    /// Looks up a live question or note by its request ID.
    pub fn ask(&self, request_id: &str) -> Option<Arc<RequestEntry>> {
        self.inner.lock().unwrap().by_id.get(request_id).cloned()
    }

    /// Looks up a live confirmation entry by its request ID.
    pub fn confirm(&self, request_id: &str) -> Option<Arc<ConfirmEntry>> {
        self.inner
            .lock()
            .unwrap()
            .confirm_by_id
            .get(request_id)
            .cloned()
    }

    /// Live human-only confirmations (excluding Mac pairing and Dev relay) currently blocking one
    /// Agent session, sorted in acceptance order.
    pub fn visible_confirms_for_session(
        &self,
        kind: AgentKind,
        id: &str,
    ) -> Vec<Arc<ConfirmEntry>> {
        let mut entries: Vec<Arc<ConfirmEntry>> = self
            .inner
            .lock()
            .unwrap()
            .confirm_by_id
            .values()
            .filter(|entry| {
                entry.is_visible_human_approval()
                    && AgentKind::parse(&entry.agent_kind) == Some(kind)
                    && entry.agent_session_id == id
            })
            .cloned()
            .collect();
        entries.sort_by_key(|entry| entry.seq);
        entries
    }

    /// Cards the daemon holds for the user (see `RequestEntry::held`).
    pub fn held_count(&self) -> usize {
        let inner = self.inner.lock().unwrap();
        inner.by_id.values().filter(|entry| entry.held).count()
    }

    /// All individual requests, including held cards, before the tray folds inbox rows.
    #[cfg(test)]
    pub fn in_flight_count(&self) -> usize {
        let inner = self.inner.lock().unwrap();
        inner.by_id.len() + inner.confirm_by_id.len()
    }

    /// Questions that reached the user as escalations from away mode and are still waiting for an
    /// answer (the counter on the desktop capsule and the phone's strip).
    pub fn escalated_waiting(&self) -> usize {
        let inner = self.inner.lock().unwrap();
        inner
            .by_id
            .values()
            .filter(|entry| !entry.held && entry.request().escalated.is_some())
            .count()
    }

    /// 当前所有在途请求项的快照（供「补推在途」把已发问题补发到新激活的渠道）。
    pub fn in_flight_entries(&self) -> Vec<Arc<RequestEntry>> {
        self.inner.lock().unwrap().by_id.values().cloned().collect()
    }

    pub fn in_flight_confirm_entries(&self) -> Vec<Arc<ConfirmEntry>> {
        self.inner
            .lock()
            .unwrap()
            .confirm_by_id
            .values()
            .cloned()
            .collect()
    }

    /// The project key of every request still waiting for an answer (asks and confirmations,
    /// held cards included), verbatim as the surfaces show it: the phone hashes this same string
    /// into the project id it writes todos under (docs/specs/todo-quick-add.md D14). It skips
    /// blanks and duplicates and lists asks first, then confirmations, each in acceptance order.
    pub fn in_flight_projects(&self) -> Vec<String> {
        let inner = self.inner.lock().unwrap();
        let mut asks: Vec<&Arc<RequestEntry>> = inner.by_id.values().collect();
        asks.sort_by_key(|entry| entry.seq);
        let mut confirms: Vec<&Arc<ConfirmEntry>> = inner.confirm_by_id.values().collect();
        confirms.sort_by_key(|entry| entry.seq);
        let keys = asks
            .into_iter()
            .map(|entry| entry.show.project.as_str())
            .chain(confirms.into_iter().map(|entry| entry.project.as_str()));
        let mut projects: Vec<String> = Vec::new();
        for key in keys {
            if !key.trim().is_empty() && !projects.iter().any(|seen| seen == key) {
                projects.push(key.to_string());
            }
        }
        projects
    }

    /// 所有在途请求关联的调用方 agent pid（去重）。供 daemon「工作中兜底超时」豁免——
    /// 凡有在途 AskHuman 请求的 agent（正等待人类回答）都持续刷新活动、不被降级为空闲。
    /// 优先用异步解析出的 `resolved_agent.pid`（最准、当次现取），否则回退 `show.agent_pid`。
    pub fn in_flight_agent_pids(&self) -> Vec<u32> {
        let inner = self.inner.lock().unwrap();
        let mut pids: Vec<u32> = Vec::new();
        for entry in inner.by_id.values().filter(|entry| !entry.held) {
            let pid = entry
                .resolved_agent
                .lock()
                .ok()
                .and_then(|g| g.as_ref().and_then(|a| a.pid))
                .or(entry.show.agent_pid);
            if let Some(pid) = pid {
                if pid != 0 && !pids.contains(&pid) {
                    pids.push(pid);
                }
            }
        }
        for entry in inner.confirm_by_id.values() {
            if entry.caller_pid != 0 && !pids.contains(&entry.caller_pid) {
                pids.push(entry.caller_pid);
            }
        }
        pids
    }

    /// 所有在途请求关联的调用方 agent 会话 ID（去重）。供 daemon「工作中兜底超时」豁免的
    /// **session_id 版**——覆盖无 pid 的 agent（Codex 共享 app-server / Claude 被 scrub），使其
    /// 等待人类回答期间不被降级为空闲（有 pid 的由 `in_flight_agent_pids` 覆盖）。
    pub fn in_flight_agent_session_ids(&self) -> Vec<String> {
        let inner = self.inner.lock().unwrap();
        let mut ids: Vec<String> = Vec::new();
        for entry in inner.by_id.values().filter(|entry| !entry.held) {
            if let Some(sid) = entry.agent_session_id.as_ref() {
                if !sid.is_empty() && !ids.contains(sid) {
                    ids.push(sid.clone());
                }
            }
        }
        for entry in inner.confirm_by_id.values() {
            if !entry.agent_session_id.is_empty() && !ids.contains(&entry.agent_session_id) {
                ids.push(entry.agent_session_id.clone());
            }
        }
        ids
    }

    /// Continuation cannot bypass an unanswered question or permission gate. Resolved cards
    /// and daemon-held cards (notes, todo questions, failure confirmations) have no blocked
    /// Agent caller waiting for an answer.
    pub fn waiting_for_session(&self, session: &str) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.by_id.values().any(|entry| {
            !entry.held
                && entry.agent_session_id.as_deref() == Some(session)
                && !entry.coordinator.is_finalizing()
        }) || inner
            .confirm_by_id
            .values()
            .any(|entry| entry.agent_session_id == session && !entry.coordinator.is_terminal())
    }

    pub fn supervised_requests_for(&self, kind: AgentKind, id: &str) -> Vec<Arc<RequestEntry>> {
        let mut entries = self.in_flight_entries();
        entries.retain(|e| {
            !e.coordinator.is_finalizing()
                && e.supervised_by
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|(k, s)| *k == kind && s == id)
        });
        entries.sort_by_key(|e| e.seq);
        entries
    }

    pub fn in_flight_for_session(&self, kind: AgentKind, id: &str) -> Vec<Arc<RequestEntry>> {
        let mut entries = self.in_flight_entries();
        entries.retain(|e| {
            // Daemon-held notes and failure cards have no waiting session to cancel.
            !e.held
                && e.agent_session_id.as_deref() == Some(id)
                && e.agent_family() == Some(kind)
                && !e.coordinator.is_finalizing()
        });
        entries.sort_by_key(|e| e.seq);
        entries
    }

    pub fn supervised_for_child(&self, kind: AgentKind, id: &str) -> Vec<Arc<RequestEntry>> {
        let mut entries = self.in_flight_for_session(kind, id);
        entries.retain(|e| e.supervised_by.lock().unwrap().is_some());
        entries
    }

    pub fn in_flight_supervised_agent_requests(
        &self,
    ) -> Vec<(String, String, String, AgentKind, String)> {
        let mut entries = self.in_flight_entries();
        entries.sort_by_key(|e| e.seq);
        entries
            .into_iter()
            .filter(|e| !e.coordinator.is_finalizing())
            .filter_map(|e| {
                let (kind, id) = e.supervised_by.lock().unwrap().clone()?;
                Some((
                    e.agent_session_id.clone()?,
                    e.request_id.clone(),
                    preview_of(e.request()),
                    kind,
                    id,
                ))
            })
            .collect()
    }

    pub fn pending_inbox_counts(&self) -> HashMap<String, usize> {
        let mut counts = HashMap::new();
        for entry in self.in_flight_entries() {
            if !entry.coordinator.is_finalizing() {
                if let Some((_, sid)) = &*entry.supervised_by.lock().unwrap() {
                    *counts.entry(sid.clone()).or_default() += 1;
                }
            }
        }
        counts
    }

    pub fn in_flight_human_agent_requests(&self) -> Vec<(String, String, String)> {
        self.agent_requests(true)
    }

    /// 在途请求的 `(agent session_id, request_id, 预览)` 映射（同 session 多请求取最早登记的）。
    /// 供状态窗口快照注入 `waitingRequestId`/`waitingPreview`（spec gui-agent-console C7/R2）：
    /// 边栏 🙋 徽标 + 等待横幅摘要 + 「去回答」精确聚焦对应弹窗。
    pub fn in_flight_agent_requests(&self) -> Vec<(String, String, String)> {
        self.agent_requests(false)
    }

    fn agent_requests(&self, human_only: bool) -> Vec<(String, String, String)> {
        let mut rows: Vec<(u64, (String, String, String))> = {
            let inner = self.inner.lock().unwrap();
            inner
                .by_id
                .values()
                .filter(|entry| {
                    !entry.is_note
                        && !entry.coordinator.is_finalizing()
                        && (!human_only || entry.supervised_by.lock().unwrap().is_none())
                })
                .filter_map(|entry| {
                    entry
                        .agent_session_id
                        .as_ref()
                        .filter(|sid| !sid.is_empty())
                        .map(|sid| {
                            (
                                entry.seq,
                                (
                                    sid.clone(),
                                    entry.request_id.clone(),
                                    preview_of(entry.request()),
                                ),
                            )
                        })
                })
                .chain(
                    inner
                        .confirm_by_id
                        .values()
                        .filter(|entry| {
                            !entry.agent_session_id.is_empty() && !entry.coordinator.is_terminal()
                        })
                        .map(|entry| {
                            (
                                entry.seq,
                                (
                                    entry.agent_session_id.clone(),
                                    entry.request_id.clone(),
                                    preview_plain(
                                        &entry.request.detail.summary,
                                        TRAY_PREVIEW_MAX_CHARS,
                                    ),
                                ),
                            )
                        }),
                )
                .collect()
        };
        rows.sort_by_key(|(seq, _)| *seq);
        let mut out: Vec<(String, String, String)> = Vec::new();
        for (_, row) in rows {
            if !out.iter().any(|(s, _, _)| s == &row.0) {
                out.push(row);
            }
        }
        out
    }

    /// Pending request previews for the tray, sorted by acceptance order.
    pub fn pending_infos(&self) -> Vec<PendingRequestInfo> {
        let mut entries: Vec<(u64, PendingRequestInfo)> = {
            let inner = self.inner.lock().unwrap();
            inner
                .by_id
                .values()
                .filter(|entry| entry.supervised_by.lock().unwrap().is_none())
                .map(|entry| {
                    (
                        entry.seq,
                        PendingRequestInfo {
                            id: entry.request_id.clone(),
                            preview: preview_of(entry.request()),
                            escalated: !entry.held && entry.request().escalated.is_some(),
                            agent_kind: entry.agent_family().map(|kind| kind.as_str().to_string()),
                            // `quick_reply` is true exactly for an Agent's own question.
                            agent_ask: entry.request().quick_reply,
                            host_id: None,
                            host_name: None,
                        },
                    )
                })
                .chain(inner.confirm_by_id.values().map(|entry| {
                    (
                        entry.seq,
                        PendingRequestInfo {
                            id: entry.request_id.clone(),
                            preview: preview_plain(
                                &entry.request.detail.summary,
                                TRAY_PREVIEW_MAX_CHARS,
                            ),
                            escalated: false,
                            agent_kind: None,
                            agent_ask: false,
                            host_id: None,
                            host_name: None,
                        },
                    )
                }))
                .collect()
        };
        entries.sort_by_key(|(seq, _)| *seq);
        entries.into_iter().map(|(_, info)| info).collect()
    }

    /// Send one message to a request's live popup helper.
    pub fn send_to_gui(&self, request_id: &str, msg: ServerMsg) -> bool {
        let inner = self.inner.lock().unwrap();
        let gui = if let Some(entry) = inner.by_id.get(request_id) {
            &entry.gui
        } else if let Some(entry) = inner.confirm_by_id.get(request_id) {
            &entry.gui
        } else {
            return false;
        };
        let Ok(slot) = gui.lock() else {
            return false;
        };
        match slot.as_ref() {
            Some(tx) => tx.send(msg).is_ok(),
            None => false,
        }
    }

    /// Cancel every active request (daemon shutdown): interrupt all their channels as a generic
    /// `Cancelled` (no source) so IM cards finalize and popups close, and wake their GUI handlers.
    /// Returns the number of requests affected, so the caller can decide whether to wait for the
    /// IM finalize HTTP calls to land before the runtime exits.
    pub fn cancel_all_requests(&self) -> usize {
        let inner = self.inner.lock().unwrap();
        for entry in inner.by_id.values() {
            entry.coordinator.cancel_request(String::new(), "system");
            entry.cancel.notify_waiters();
        }
        for entry in inner.confirm_by_id.values() {
            entry.coordinator.daemon_stopped();
            entry.cancel.notify_waiters();
        }
        inner.by_id.len() + inner.confirm_by_id.len()
    }

    /// 向所有已连上的活动 GUI Helper 广播一条消息（如 `ConfigChanged` 实时切主题/语言，A12）。
    /// `excluded` 是不需要收到这条消息的发送端（例如发起变更的那个 GUI 连接）。
    pub fn broadcast_to_guis_except(
        &self,
        msg: ServerMsg,
        excluded: Option<&tokio::sync::mpsc::UnboundedSender<ServerMsg>>,
    ) {
        let inner = self.inner.lock().unwrap();
        let mut senders: Vec<tokio::sync::mpsc::UnboundedSender<ServerMsg>> = Vec::new();
        let entries = inner
            .by_id
            .values()
            .map(|e| &e.gui)
            .chain(inner.confirm_by_id.values().map(|e| &e.gui));
        for gui in entries {
            if let Ok(slot) = gui.lock() {
                if let Some(tx) = slot.as_ref() {
                    if !excluded.is_some_and(|sender| sender.same_channel(tx))
                        && !senders.iter().any(|sender| sender.same_channel(tx))
                    {
                        senders.push(tx.clone());
                    }
                }
            }
        }
        for sender in senders {
            let _ = sender.send(msg.clone());
        }
    }
}

/// 看门狗等待时长：GUI Helper 在此时长内未连上即判定弹窗拉起失败。
pub const GUI_CONNECT_TIMEOUT_SECS: u64 = 10;

/// The longest preview the menu bar's pending submenu and the Agents console's "waiting for an answer" banner
/// carry. A native menu is as wide as its widest item, so it is cut shorter than the `MAX_CHARS` of a list row.
pub const TRAY_PREVIEW_MAX_CHARS: usize = 40;

/// Flatten inline `todo-ref` and `agent-ref` links before computing a one-line preview so
/// empty-label (`[]`) or escaped-bracket (`[a \] b]`) links never leak `askhuman://` URLs.
fn preview_plain(source: &str, max: usize) -> String {
    let todo_plain = crate::todo_refs::flatten(source);
    let plain = crate::agent_refs::flatten(&todo_plain);
    preview_line(&plain, max)
}

/// The preview of a request, in the tray's pending submenu and on the Agents console's "waiting for an answer"
/// banner: its message, else its first question that says anything, as one plain line cut after
/// `TRAY_PREVIEW_MAX_CHARS` characters. It is not the first line: see `preview_line`.
pub fn preview_of(req: &AskRequest) -> String {
    std::iter::once(req.message.text.as_str())
        .chain(req.questions.iter().map(|q| q.message.as_str()))
        .map(|source| preview_plain(source, TRAY_PREVIEW_MAX_CHARS))
        .find(|preview| !preview.is_empty())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::confirm::ActionRole;
    use crate::models::{
        ConfirmChoice, ConfirmDetail, ConfirmField, ConfirmFieldKind, ConfirmPresentation,
        ConfirmSpec,
    };
    use crate::permission_diff::adapters::{normalize_permission_edit, AdapterOutcome};
    use serde_json::json;

    fn confirm_task() -> ConfirmTask {
        let context = [
            "agent",
            "project",
            "workspace",
            "tool",
            "permission_mode",
            "created_at",
        ]
        .into_iter()
        .map(|id| ConfirmField {
            id: id.into(),
            label: id.into(),
            value: "value".into(),
            kind: ConfirmFieldKind::Text,
        })
        .collect();
        ConfirmTask {
            development: None,
            caller_cwd: None,
            spec: ConfirmSpec {
                title: "Permission request".into(),
                context,
                detail: ConfirmDetail {
                    summary: "Run command".into(),
                    body_md: String::new(),
                },
                choices: vec![
                    ConfirmChoice {
                        id: "approve_once".into(),
                        label: "Approve once".into(),
                        description: String::new(),
                        role: ActionRole::Primary,
                        variant: None,
                    },
                    ConfirmChoice {
                        id: "deny".into(),
                        label: "Deny".into(),
                        description: String::new(),
                        role: ActionRole::Destructive,
                        variant: None,
                    },
                ],
                presentation: ConfirmPresentation::SingleSelectSubmit {
                    input: None,
                    submit_label: "Submit".into(),
                    default_action_id: None,
                },
                dismiss_action_id: "deny".into(),
            },
            popup_edit: None,
            source: "Claude Code".into(),
            lang: "en".into(),
            project: "/tmp/project".into(),
            agent_kind: "claude".into(),
            agent_session_id: "session-1".into(),
            caller_pid: 42,
            memory: None,
        }
    }

    #[test]
    fn ask_registry_propagates_exact_recovery_binding_into_coordinator() {
        let task: TaskRequest = serde_json::from_value(json!({
            "message": {"text": "context", "files": []},
            "questions": [{"message": "continue?", "predefinedOptions": []}],
            "isMarkdown": true,
            "source": "Cursor",
            "lang": "en",
            "project": "/tmp/project",
            "agentKind": "cursor",
            "agentSessionId": "conversation-1",
            "mcpInstanceId": "instance-1",
            "fromMcp": true
        }))
        .unwrap();
        let registry = RequestRegistry::new();
        let (entry, _rx) = registry.create(task, Some("conversation-1".into()));
        assert_eq!(
            entry.coordinator.recovery_binding(),
            (
                Some("cursor".into()),
                Some("conversation-1".into()),
                Some("instance-1".into())
            )
        );
        assert_eq!(entry.agent_session_id.as_deref(), Some("conversation-1"));
        assert_eq!(
            entry.show.agent_session_id.as_deref(),
            Some("conversation-1")
        );
        assert_eq!(entry.show.mcp_instance_id.as_deref(), Some("instance-1"));
        assert_eq!(
            entry.show.agent_console_session_id.as_deref(),
            Some("conversation-1")
        );
    }

    #[test]
    fn only_an_agents_own_questions_offer_the_quick_reply_menu() {
        let registry = RequestRegistry::new();

        let (entry, _rx) = registry.create(ask_task(Some("s1"), "continue?"), None);
        assert!(entry.request().quick_reply);

        // A question the host application owns (a native Codex request, a failure card …).
        let mut native = ask_task(Some("s1"), "native?");
        native.native_request_id = Some("codex:thread:turn:item".into());
        let (entry, _rx) = registry.create(native, None);
        assert!(!entry.request().quick_reply);

        // The Stop-hook confirmation is not a question the Agent asked.
        let mut stop = ask_task(Some("s1"), "stop?");
        stop.stop_confirmation = true;
        let (entry, _rx) = registry.create(stop, None);
        assert!(!entry.request().quick_reply);
    }

    /// Notes on the message (spec message-annotations N2/E2) go with an Agent's own questions
    /// that are not strict-choice; What's next is one of them, everything else is not.
    #[test]
    fn notes_are_offered_with_an_agents_own_non_strict_questions() {
        let registry = RequestRegistry::new();
        let annotatable = |task: TaskRequest| {
            let (entry, _rx) = registry.create(task, None);
            entry.request().annotatable
        };

        assert!(annotatable(ask_task(Some("s1"), "continue?")));

        let mut whats_next = ask_task(Some("s1"), "next?");
        whats_next.whats_next = true;
        assert!(annotatable(whats_next));

        let mut strict = ask_task(Some("s1"), "pick?");
        strict.select_only = true;
        assert!(!annotatable(strict));

        let mut native = ask_task(Some("s1"), "native?");
        native.native_request_id = Some("codex:thread:turn:item".into());
        assert!(!annotatable(native));

        let mut failure_card = ask_task(Some("s1"), "failed?");
        failure_card.native_request_id = Some("failure:card:1".into());
        assert!(!annotatable(failure_card));

        let mut stop = ask_task(Some("s1"), "stop?");
        stop.stop_confirmation = true;
        assert!(!annotatable(stop));

        // A development verification request stays excluded from `quick_reply` / away-mode interception
        // while remaining annotatable so message and attachment annotations can be verified in Dev Instances.
        let mut dev = ask_task(Some("s1"), "dev?");
        dev.message.development = Some(Box::new(
            serde_json::from_value(json!({
                "id": "v1",
                "worktree": "/tmp/wt",
                "delivery": "remote",
                "relay": true,
                "build": {
                    "version": 1,
                    "worktree": "/tmp/wt",
                    "binary": "/tmp/wt/AskHuman",
                    "sourceFingerprint": "s",
                    "binaryFingerprint": "b",
                    "gitCommit": null,
                    "createdAtMs": 0
                }
            }))
            .unwrap(),
        ));
        let (dev_entry, _dev_rx) = registry.create(dev, None);
        assert!(!dev_entry.request().quick_reply);
        assert!(dev_entry.request().annotatable);
    }

    fn plain_ask() -> AskRequest {
        AskRequest::new(Default::default(), Vec::new(), true)
    }

    fn ask_saying(message: &str, questions: &[&str]) -> AskRequest {
        let mut ask = plain_ask();
        ask.message.text = message.into();
        ask.questions = questions
            .iter()
            .map(|question| crate::models::Question::new((*question).into(), Vec::new()))
            .collect();
        ask
    }

    /// A report that opens with a title of two words is previewed by what it says, not by that title.
    #[test]
    fn the_preview_of_a_request_reads_past_a_short_first_line() {
        let report = ask_saying(
            "## 结论\n1. 标注过（已在 dev）：\n   在 SampleApp 的 dev 分支新增了入口",
            &["Anything else?"],
        );
        assert_eq!(
            preview_of(&report),
            "结论 1. 标注过（已在 dev）： 在 SampleApp 的 dev 分支新…"
        );
    }

    #[test]
    fn the_preview_of_a_long_report_is_cut_after_the_limit_of_the_menu() {
        let preview = preview_of(&ask_saying(&"0123456789\n".repeat(30), &[]));
        assert_eq!(preview.chars().count(), TRAY_PREVIEW_MAX_CHARS + 1);
        assert!(preview.starts_with("0123456789 0123456789 "), "{preview}");
        assert!(preview.ends_with('…'), "{preview}");
    }

    #[test]
    fn a_message_without_words_is_previewed_by_the_first_question_that_has_some() {
        let ask = ask_saying("---\n```\n```", &["", "  ", "**Which** one?", "Another?"]);
        assert_eq!(preview_of(&ask), "Which one?");
        assert_eq!(preview_of(&ask_saying("", &[])), "");
    }

    #[test]
    fn the_menu_gets_the_factory_replies_in_the_language_until_the_user_edits_them() {
        let general = crate::config::GeneralConfig::default();
        let en = quick_replies_for(&plain_ask(), &general, Lang::En);
        assert_eq!(en.len(), 5);
        assert_eq!(en[0], "Continue");
        let zh = quick_replies_for(&plain_ask(), &general, Lang::Zh);
        assert_eq!(zh[0], "继续");
        assert_eq!(zh.len(), 5);

        let mut edited = crate::config::GeneralConfig {
            quick_replies: Some(vec!["  Ship it ".into(), "".into(), "Hold on".into()]),
            ..Default::default()
        };
        assert_eq!(
            quick_replies_for(&plain_ask(), &edited, Lang::Zh),
            vec!["Ship it".to_string(), "Hold on".to_string()]
        );
        // A list the user emptied means no replies, not the factory ones again.
        edited.quick_replies = Some(Vec::new());
        assert!(quick_replies_for(&plain_ask(), &edited, Lang::En).is_empty());
    }

    #[test]
    fn what_next_strict_choice_and_menuless_questions_get_no_replies() {
        let general = crate::config::GeneralConfig::default();
        let mut whats_next = plain_ask();
        whats_next.whats_next = true;
        assert!(quick_replies_for(&whats_next, &general, Lang::En).is_empty());
        let mut select_only = plain_ask();
        select_only.select_only = true;
        assert!(quick_replies_for(&select_only, &general, Lang::En).is_empty());
        let mut no_menu = plain_ask();
        no_menu.quick_reply = false;
        assert!(quick_replies_for(&no_menu, &general, Lang::En).is_empty());
    }

    fn ask_task(session: Option<&str>, question: &str) -> TaskRequest {
        serde_json::from_value(json!({
            "message": {"text": "context", "files": []},
            "questions": [{"message": question, "predefinedOptions": []}],
            "isMarkdown": true,
            "source": "Cursor",
            "lang": "en",
            "project": "/tmp/project",
            "agentKind": "cursor",
            "agentSessionId": session,
        }))
        .unwrap()
    }

    #[test]
    fn notes_are_held_and_visible_without_marking_the_agent_as_waiting() {
        let registry = RequestRegistry::new();
        let mut note = ask_task(Some("session"), "");
        note.r#async = true;
        assert!(super::super::ask_dedup::session_key(&note).is_none());
        note.native_request_id = Some("note/original".into());
        note.agent_pid = Some(47);
        note.select_only = true;
        note.single = true;
        let (entry, _rx) = registry.create(note, Some("session".into()));
        assert!(entry.held);
        assert!(entry.request().r#async);
        assert!(!entry.request().quick_reply);
        assert!(entry.request().quick_replies.is_empty());
        // A client from before notes would offer annotations on the fallback form (see `create`).
        assert!(!entry.request().annotatable);
        assert!(entry.coordinator.records_history());
        assert!(entry.show.draft_key.is_none());
        assert!(entry.session_key.is_none());
        assert_eq!(registry.active_count(), 0);
        assert_eq!(registry.in_flight_count(), 1);
        assert_eq!(registry.escalated_waiting(), 0);
        assert!(registry.in_flight_agent_pids().is_empty());
        assert!(registry.in_flight_agent_session_ids().is_empty());
        assert!(registry.in_flight_agent_requests().is_empty());
        assert!(!registry.waiting_for_session("session"));
        let (ask, _ask_rx) = registry.create(ask_task(Some("session"), "Question"), None);
        assert!(registry.waiting_for_session("session"));
        assert_eq!(registry.in_flight_agent_requests()[0].1, ask.request_id);
        let mut failure = ask_task(Some("ended-session"), "Retry?");
        failure.native_request_id = Some("failure:claude:ended-session:r1".into());
        let (card, _card_rx) = registry.create(failure, None);
        assert!(card.held);
        assert!(!registry.waiting_for_session("ended-session"));
    }

    #[test]
    fn stop_popup_identity_survives_history_recording_and_legacy_clients() {
        for (stop_confirmation, record_history, expected) in [
            (false, true, crate::ipc::PopupRequestKind::Ask),
            (true, true, crate::ipc::PopupRequestKind::Stop),
            (false, false, crate::ipc::PopupRequestKind::Stop),
        ] {
            let mut task = ask_task(Some("s1"), "continue?");
            task.stop_confirmation = stop_confirmation;
            task.record_history = record_history;
            let registry = RequestRegistry::new();
            let (entry, _rx) = registry.create(task, None);
            assert_eq!(entry.show.kind, expected);
        }
    }

    #[test]
    fn only_a_stop_confirmation_of_a_project_lists_the_live_todo_queue() {
        let registry = RequestRegistry::new();
        // (stop_confirmation, project, whats_next) → the request's `todo_queue`.
        for (stop_confirmation, project, whats_next, expected) in [
            (true, "/tmp/project", false, true),
            (true, "  ", false, false),
            (true, "", false, false),
            (false, "/tmp/project", false, false),
            (false, "/tmp/project", true, false),
        ] {
            let mut task = ask_task(Some("s1"), "continue?");
            task.stop_confirmation = stop_confirmation;
            task.project = project.into();
            task.whats_next = whats_next;
            let (entry, _rx) = registry.create(task, None);
            let request = entry.request();
            assert_eq!(
                request.todo_queue, expected,
                "stop={stop_confirmation} project={project:?} whats_next={whats_next}"
            );
            // What's next is a live queue by its own flag; the helper covers both.
            assert_eq!(request.lists_todo_queue(), expected || whats_next);
        }
        // A client that predates `stop_confirmation` marks a Stop card by turning history off.
        let mut legacy = ask_task(Some("s1"), "continue?");
        legacy.record_history = false;
        let (entry, _rx) = registry.create(legacy, None);
        assert!(entry.request().todo_queue);
    }

    #[test]
    fn the_live_queue_mark_is_additive_on_the_wire() {
        let mut task = ask_task(Some("s1"), "continue?");
        task.stop_confirmation = true;
        let registry = RequestRegistry::new();
        let (entry, _rx) = registry.create(task, None);
        let live = serde_json::to_value(entry.request()).unwrap();
        assert_eq!(live["todoQueue"], true);
        // Omitted when false, so a peer that predates the field sees the same JSON as before.
        let (plain, _rx) = registry.create(ask_task(Some("s2"), "continue?"), None);
        assert!(serde_json::to_value(plain.request())
            .unwrap()
            .get("todoQueue")
            .is_none());
        // And a request from a sender that predates it reads as not live.
        let mut old = serde_json::to_value(plain.request()).unwrap();
        old.as_object_mut().unwrap().remove("todoQueue");
        let parsed: crate::models::AskRequest = serde_json::from_value(old).unwrap();
        assert!(!parsed.todo_queue);
    }

    /// Spec popup-draft-on-cancel D6: an ask card is named for the draft it may keep, by the asking
    /// session plus the coalescing fingerprint (so a Stop card whose todo queue changed is still the
    /// same question). The key is an identifier only and is additive on the wire.
    #[test]
    fn an_ask_card_is_named_for_the_draft_it_may_keep() {
        use super::super::ask_dedup::{coalesce_fingerprint, session_key};
        let registry = RequestRegistry::new();
        let (entry, _rx) = registry.create(ask_task(Some("s1"), "continue?"), None);
        let task = ask_task(Some("s1"), "continue?");
        let key = entry.show.draft_key.clone().expect("an ask card has a key");
        assert_eq!(key.session_key, session_key(&task));
        assert_eq!(key.session_key.as_deref(), Some("sid:s1"));
        assert_eq!(key.fingerprint, coalesce_fingerprint(&task));

        // The same ask again has the same key; another session or another question does not.
        let (again, _rx) = registry.create(ask_task(Some("s1"), "continue?"), None);
        assert_eq!(again.show.draft_key.as_ref(), Some(&key));
        let (other_session, _rx) = registry.create(ask_task(Some("s2"), "continue?"), None);
        assert_ne!(other_session.show.draft_key.as_ref(), Some(&key));
        let (other_question, _rx) = registry.create(ask_task(Some("s1"), "stop?"), None);
        assert_ne!(other_question.show.draft_key.as_ref(), Some(&key));

        // A Stop card is keyed by the coalescing form, which leaves the todo queue out.
        let mut stop = ask_task(Some("s1"), "all done");
        stop.stop_confirmation = true;
        let expected = coalesce_fingerprint(&stop);
        let (stop_entry, _rx) = registry.create(stop, None);
        assert_eq!(
            stop_entry.show.draft_key.clone().unwrap().fingerprint,
            expected
        );

        // Only on the wire when present, and a Show from before the field reads as no key.
        let json = serde_json::to_value(&entry.show).unwrap();
        assert_eq!(json["draftKey"]["sessionKey"], "sid:s1");
        let mut old = json;
        old.as_object_mut().unwrap().remove("draftKey");
        let parsed: ShowPayload = serde_json::from_value(old).unwrap();
        assert!(parsed.draft_key.is_none());
    }

    /// A card with no session still has a fingerprint but no session in its key, so a draft it
    /// leaves can be read in the history window and is never handed to another card.
    #[test]
    fn an_ask_card_without_a_session_has_no_session_in_its_key() {
        let registry = RequestRegistry::new();
        let (entry, _rx) = registry.create(ask_task(None, "continue?"), None);
        let key = entry.show.draft_key.clone().expect("an ask card has a key");
        assert_eq!(key.session_key, None);
        assert!(!key.fingerprint.is_empty());
        let json = serde_json::to_value(&entry.show).unwrap();
        assert!(json["draftKey"].get("sessionKey").is_none());
    }

    /// A permission card has no free input, so it carries no key.
    #[test]
    fn a_permission_card_carries_no_draft_key() {
        let registry = RequestRegistry::new();
        let (entry, _rx) = registry.create_confirm(confirm_task(), None).unwrap();
        assert!(entry.show.draft_key.is_none());
        let json = serde_json::to_value(&entry.show).unwrap();
        assert!(json.get("draftKey").is_none());
    }

    fn setup_probe_task(target: crate::onboarding::probe::ProbeTarget) -> TaskRequest {
        let mut task = ask_task(None, "Did it appear?");
        task.agent_kind = None;
        task.native_request_id = Some(crate::onboarding::probe::native_id(target, "n1"));
        task
    }

    #[test]
    fn a_setup_test_question_is_an_ordinary_card_that_leaves_no_trace() {
        use crate::onboarding::probe::ProbeTarget;
        let registry = RequestRegistry::new();
        for target in [
            ProbeTarget::Popup,
            ProbeTarget::Channel("slack"),
            ProbeTarget::Channel("ios"),
        ] {
            let (entry, _rx) = registry.create(setup_probe_task(target), None);
            let request = entry.request();
            assert!(request.setup_probe, "{target:?}");
            // It is not an Agent's question: no quick replies, no notes on the message.
            assert!(!request.quick_reply && !request.annotatable, "{target:?}");
            // `record_history` stays on the task, so the popup is still the ask card; the
            // coordinator is what keeps it out of the reply history.
            assert_eq!(entry.show.kind, crate::ipc::PopupRequestKind::Ask);
            assert!(!entry.coordinator.records_history(), "{target:?}");
        }
    }

    #[test]
    fn an_ordinary_question_is_recorded_and_is_not_a_setup_test() {
        let registry = RequestRegistry::new();
        let (entry, _rx) = registry.create(ask_task(Some("s1"), "continue?"), None);
        assert!(!entry.request().setup_probe);
        assert!(entry.coordinator.records_history());

        // Only the exact marker counts: a lookalike native id is an ordinary request.
        for native_id in [
            "setup-probe:popup:",
            "setup-probe:IOS:n1",
            "setup-probe:n1",
            "x",
        ] {
            let mut task = ask_task(None, "continue?");
            task.native_request_id = Some(native_id.into());
            let (entry, _rx) = registry.create(task, None);
            assert!(!entry.request().setup_probe, "{native_id}");
            assert!(entry.coordinator.records_history(), "{native_id}");
        }
    }

    #[test]
    fn the_menu_bar_list_says_which_requests_are_an_agents_own_questions() {
        use crate::onboarding::probe::ProbeTarget;
        let registry = RequestRegistry::new();
        let (ask, _ask_rx) = registry.create(ask_task(Some("s1"), "continue?"), None);
        let (probe, _probe_rx) = registry.create(setup_probe_task(ProbeTarget::Popup), None);
        let mut stop = ask_task(Some("s2"), "all done");
        stop.stop_confirmation = true;
        let (stop, _stop_rx) = registry.create(stop, None);

        let infos = registry.pending_infos();
        let info = |id: &str| infos.iter().find(|info| info.id == id).unwrap().clone();

        let ask = info(&ask.request_id);
        assert!(ask.agent_ask);
        assert_eq!(ask.agent_kind.as_deref(), Some("cursor"));
        // The wizard's own question has no Agent behind it, and neither does a Stop card.
        let probe = info(&probe.request_id);
        assert!(!probe.agent_ask);
        assert_eq!(probe.agent_kind, None);
        assert!(!info(&stop.request_id).agent_ask);
    }

    #[test]
    fn an_agent_card_counts_as_an_agents_question_only_when_the_agent_asked() {
        use crate::agents::{failure, AgentKind};
        let registry = RequestRegistry::new();
        let mut card = ask_task(Some("s1"), "What now?");
        card.native_request_id = Some(failure::card_id(AgentKind::Cursor, "s1", "r1"));
        let (card, _rx) = registry.create(card, None);
        // The daemon holds this card for an Agent that already failed: not a question it asked.
        let infos = registry.pending_infos();
        let info = infos.iter().find(|i| i.id == card.request_id).unwrap();
        assert!(!info.agent_ask);
    }

    #[test]
    fn the_agent_family_prefers_what_the_daemon_resolved() {
        let registry = RequestRegistry::new();
        let (entry, _rx) = registry.create(ask_task(Some("s1"), "continue?"), None);
        // Only what the caller reported.
        assert_eq!(entry.agent_family(), Some(AgentKind::Cursor));
        // The process-tree walk found out better.
        *entry.resolved_agent.lock().unwrap() = Some(ResolvedAgent {
            kind: Some("claude".into()),
            ..ResolvedAgent::default()
        });
        assert_eq!(entry.agent_family(), Some(AgentKind::Claude));
        // A resolution without a family falls back to the reported one.
        *entry.resolved_agent.lock().unwrap() = Some(ResolvedAgent::default());
        assert_eq!(entry.agent_family(), Some(AgentKind::Cursor));
        // Nothing is known.
        let mut unknown = ask_task(Some("s2"), "continue?");
        unknown.agent_kind = None;
        let (entry, _rx) = registry.create(unknown, None);
        assert_eq!(entry.agent_family(), None);
    }

    #[test]
    fn identical_ask_from_same_session_attaches_to_the_live_request() {
        let registry = RequestRegistry::new();
        let (entry, _rx) = registry.create(ask_task(Some("s1"), "continue?"), None);
        let key = entry.session_key.clone().unwrap();
        assert_eq!(key, "sid:s1");
        assert_eq!(entry.waiter_count(), 1);

        // 不同会话 / 不同指纹都不合流。
        assert!(registry
            .try_attach("sid:other", &entry.coalesce_fingerprint)
            .is_none());
        let different =
            super::super::ask_dedup::coalesce_fingerprint(&ask_task(Some("s1"), "something else"));
        assert!(registry.try_attach(&key, &different).is_none());

        let (same, mut rx) = registry
            .try_attach(&key, &entry.coalesce_fingerprint)
            .expect("identical ask coalesces");
        assert_eq!(same.request_id, entry.request_id);
        assert_eq!(entry.waiter_count(), 2);

        let outcome = RenderOutcome {
            stdout: "[user_input]\nyes".into(),
            stderr: None,
            exit_code: 0,
            whats_next_handoff_approved: false,
        };
        entry.broadcast_outcome(&outcome);
        assert_eq!(rx.try_recv().unwrap().stdout, "[user_input]\nyes");

        assert_eq!(entry.release_waiter(), 1);
        assert_eq!(entry.release_waiter(), 0);
    }

    #[test]
    fn ask_without_session_never_coalesces() {
        let registry = RequestRegistry::new();
        let (entry, _rx) = registry.create(ask_task(None, "continue?"), None);
        assert!(entry.session_key.is_none());
        assert!(registry
            .try_attach("sid:s1", &entry.coalesce_fingerprint)
            .is_none());
    }

    #[tokio::test]
    async fn finalizing_request_is_not_attachable() {
        let registry = RequestRegistry::new();
        let (entry, _rx) = registry.create(ask_task(Some("s1"), "continue?"), None);
        let key = entry.session_key.clone().unwrap();
        entry
            .coordinator
            .submit(crate::models::ChannelResult::cancel("popup"));
        // 终态已产生：再挂上去就永远等不到结果了（spec duplicate-ask-coalescing D9）。
        assert!(registry
            .try_attach(&key, &entry.coalesce_fingerprint)
            .is_none());
    }

    #[tokio::test]
    async fn cards_the_daemon_holds_do_not_count_as_requests_to_drain() {
        use crate::agents::{failure, AgentKind};
        let registry = RequestRegistry::new();
        let mut card = ask_task(Some("s1"), "What now?");
        card.native_request_id = Some(failure::card_id(AgentKind::Cursor, "s1", "r1"));
        let (card, _card_rx) = registry.create(card, None);
        let mut feedback = ask_task(Some("s1"), "Could not confirm");
        feedback.native_request_id = Some(failure::feedback_id("r1"));
        let (feedback, _feedback_rx) = registry.create(feedback, None);
        assert!(card.held && feedback.held);
        assert_eq!((registry.active_count(), registry.held_count()), (0, 2));
        // The menu bar still counts them: they wait for an answer like any other card.
        assert_eq!(registry.in_flight_count(), 2);
        // Another daemon-owned ask and an Agent's own question are real requests to wait for.
        let mut native = ask_task(Some("s2"), "From the desktop");
        native.native_request_id = Some("Desktop:42".into());
        let (native, _native_rx) = registry.create(native, None);
        let (ask, _ask_rx) = registry.create(ask_task(Some("s3"), "Continue?"), None);
        assert!(!native.held && !ask.held);
        assert_eq!((registry.active_count(), registry.held_count()), (2, 2));
        // The held cards still answer to everything else: they are listed, cancellable requests,
        // and the count behind the menu-bar list matches the list itself.
        assert_eq!(registry.in_flight_entries().len(), 4);
        assert_eq!(registry.in_flight_count(), registry.pending_infos().len());
        assert_eq!(registry.in_flight_count(), 4);
    }

    fn queue_entry(index: usize) -> crate::todos::TodoEntry {
        crate::todos::TodoEntry {
            id: format!("todo-{index}"),
            text: format!("todo {index}"),
            created_at_ms: index as u64,
            agent_kind: None,
            attachments: Vec::new(),
            ..Default::default()
        }
    }

    /// A whats-next ask the way the CLI composes it: suggestions, the live queue's chips, the
    /// built-in end option, and the overflow note once the queue is longer than the card holds.
    fn whats_next_task(
        session: &str,
        report: &str,
        suggestions: &[&str],
        queue: &[usize],
    ) -> TaskRequest {
        let mut task = ask_task(Some(session), "placeholder");
        task.message.text = report.into();
        task.whats_next = true;
        let suggestions: Vec<crate::cli::args::OptArg> = suggestions
            .iter()
            .map(|text| crate::cli::args::OptArg {
                text: (*text).into(),
                recommended: false,
            })
            .collect();
        let entries = queue.iter().map(|&i| queue_entry(i)).collect();
        task.questions = vec![crate::cli::whats_next_question_from_entries(
            &suggestions,
            entries,
            Lang::En,
        )];
        task
    }

    #[test]
    fn repeated_whats_next_attaches_to_the_live_card_when_the_todo_queue_changed() {
        let registry = RequestRegistry::new();
        let original = whats_next_task("s1", "done A", &["Write docs"], &[1, 2, 3]);
        let (entry, _rx) = registry.create(original, None);
        let key = entry.session_key.clone().unwrap();

        // The same command re-sent after the queue changed: other chips, and a queue long enough
        // to add the "N more not listed" note to the question text.
        let resent = whats_next_task(
            "s1",
            "done A",
            &["Write docs"],
            &(2..=15).collect::<Vec<_>>(),
        );
        assert_ne!(
            super::super::ask_dedup::fingerprint(&resent),
            entry.fingerprint,
            "the strict fingerprint (replay cache) still sees a different ask"
        );
        let (same, _follower) = registry
            .try_attach(
                &key,
                &super::super::ask_dedup::coalesce_fingerprint(&resent),
            )
            .expect("same whats-next coalesces onto the card still waiting");
        assert_eq!(same.request_id, entry.request_id);
        assert_eq!(entry.waiter_count(), 2);

        // What the agent supplied stays part of the identity.
        for other in [
            whats_next_task("s1", "done B", &["Write docs"], &[1, 2, 3]),
            whats_next_task("s1", "done A", &["Write tests"], &[1, 2, 3]),
            whats_next_task("s1", "done A", &[], &[1, 2, 3]),
        ] {
            assert!(registry
                .try_attach(&key, &super::super::ask_dedup::coalesce_fingerprint(&other))
                .is_none());
        }
    }

    #[test]
    fn repeated_stop_card_attaches_to_the_live_card_when_the_todo_queue_changed() {
        use crate::agents::AgentKind;
        let stop = |last: &str, queue: &[usize], total: usize| {
            let entries: Vec<_> = queue.iter().map(|&i| queue_entry(i)).collect();
            crate::agents::stop::build_task(
                AgentKind::Cursor,
                "s1",
                "/tmp/project",
                &entries,
                total,
                Some(last),
                Lang::En,
            )
        };
        let registry = RequestRegistry::new();
        let (entry, _rx) = registry.create(stop("all done", &[1, 2], 2), None);
        let key = entry.session_key.clone().unwrap();

        let resent = stop("all done", &[2, 3, 4], 14);
        assert!(registry
            .try_attach(
                &key,
                &super::super::ask_dedup::coalesce_fingerprint(&resent)
            )
            .is_some());

        let other_turn = stop("something else", &[1, 2], 2);
        assert!(registry
            .try_attach(
                &key,
                &super::super::ask_dedup::coalesce_fingerprint(&other_turn)
            )
            .is_none());
    }

    #[test]
    fn permission_context_is_required_before_daemon_identity_is_allocated() {
        let registry = RequestRegistry::new();
        let mut task = confirm_task();
        task.spec.context.retain(|field| field.id != "tool");
        let error = registry.create_confirm(task, None).err().unwrap();
        assert!(error.contains("missing context: tool"));
        assert_eq!(registry.active_count(), 0);
    }

    #[test]
    fn standalone_workspace_trust_registers_on_both_confirm_paths() {
        use crate::agents::AgentKind;
        use crate::i18n::Lang;

        let registry = RequestRegistry::new();
        for kind in [
            AgentKind::Antigravity,
            AgentKind::Claude,
            AgentKind::Codex,
            AgentKind::Grok,
            AgentKind::Pi,
        ] {
            for lang in [Lang::En, Lang::Zh] {
                let task = || {
                    crate::client::new_task_trust_confirm(
                        lang,
                        kind,
                        "/Users/me/SampleApp",
                        &crate::integrations::workspace_trust::TrustAssessment::Untrusted,
                    )
                };
                let (collab, _collab_rx) = registry
                    .create_collab_confirm(task(), None, None, std::time::Duration::from_secs(60))
                    .unwrap();
                let (local, _local_rx) = registry.create_confirm(task(), None).unwrap();
                assert_ne!(collab.show.agent_session_id, local.show.agent_session_id);
            }
        }
    }

    #[test]
    fn a_dsh_permission_confirmation_is_accepted_and_other_agents_are_refused() {
        let registry = RequestRegistry::new();

        let mut dsh = confirm_task();
        dsh.agent_kind = "dsh".into();
        let (entry, _rx) = registry.create_confirm(dsh, None).unwrap();
        assert_eq!(entry.show.agent_kind.as_deref(), Some("dsh"));

        for agent in ["cursor", "grok", "pi", "antigravity"] {
            let mut task = confirm_task();
            task.agent_kind = agent.into();
            let error = registry.create_confirm(task, None).err().unwrap();
            assert!(
                error.contains("confirm agent must be"),
                "{agent} must not raise a permission confirmation: {error}"
            );
        }
    }

    #[test]
    fn permission_confirmation_leaves_interjections_queued() {
        let registry = RequestRegistry::new();
        let queue = crate::agents::interject::InterjectStore::new();
        queue.append("session-1", "queued text", Vec::new(), None);
        let (entry, mut rx) = registry.create_confirm(confirm_task(), None).unwrap();
        assert_eq!(entry.agent_session_id, "session-1");
        assert!(entry.coordinator.submit_wire(0, None, "popup").unwrap());
        assert!(matches!(
            rx.try_recv().unwrap(),
            crate::app::confirm_coordinator::ConfirmOutcome::Final(_)
        ));
        assert_eq!(queue.queued_text("session-1"), "queued text");
    }

    #[test]
    fn confirm_registry_owns_identity_deadline_and_typed_gui_token() {
        let registry = RequestRegistry::new();
        let before = tokio::time::Instant::now();
        let (entry, _rx) = registry
            .create_confirm(confirm_task(), Some("session-1".into()))
            .unwrap();
        assert_eq!(entry.request.id, entry.request_id);
        assert_eq!(
            entry.request.expires_at_ms - entry.request.created_at_ms,
            86_400_000
        );
        assert!(entry.deadline >= before + std::time::Duration::from_secs(86_399));
        assert_eq!(registry.in_flight_agent_pids(), vec![42]);
        assert_eq!(registry.in_flight_agent_session_ids(), vec!["session-1"]);
        assert_eq!(
            entry.show.agent_console_session_id.as_deref(),
            Some("session-1")
        );
        assert!(matches!(
            registry.attach_gui(&entry.token),
            Some(InteractionEntry::Confirm(_))
        ));
    }

    #[test]
    fn popup_edit_is_forwarded_only_in_show_payload() {
        let mut task = confirm_task();
        let AdapterOutcome::Intent(intent) = normalize_permission_edit(
            "claude",
            "Edit",
            &json!({
                "file_path": "/tmp/project/a.txt",
                "old_string": "old",
                "new_string": "new"
            }),
            "/tmp/project",
        ) else {
            panic!("expected intent");
        };
        task.popup_edit = Some(intent);
        let registry = RequestRegistry::new();
        let (entry, _rx) = registry.create_confirm(task, None).unwrap();
        assert!(entry.show.popup_edit.is_some());
        let request_json = serde_json::to_string(&entry.request).unwrap();
        assert!(!request_json.contains("popupEdit"));
        assert!(!request_json.contains("oldText"));
    }

    #[test]
    fn mismatched_popup_edit_is_rejected() {
        let mut task = confirm_task();
        let AdapterOutcome::Intent(mut intent) = normalize_permission_edit(
            "claude",
            "Edit",
            &json!({
                "file_path": "/tmp/project/a.txt",
                "old_string": "old",
                "new_string": "new"
            }),
            "/tmp/project",
        ) else {
            panic!("expected intent");
        };
        intent.agent_kind = "codex".into();
        task.popup_edit = Some(intent);
        let registry = RequestRegistry::new();
        assert!(registry.create_confirm(task, None).is_err());
    }

    #[test]
    fn late_ready_cannot_revive_a_failed_delivery() {
        let registry = RequestRegistry::new();
        let (entry, _rx) = registry.create_confirm(confirm_task(), None).unwrap();
        entry.start_delivery("popup");
        assert!(entry.mark_starting_failed("popup", "timeout"));
        assert!(!entry.mark_ready("popup", String::new()));
        assert!(!entry.is_ready("popup"));
    }

    /// `in_flight_agent_requests`（spec gui-agent-console C7/R2）：session → request_id 映射，
    /// 按登记顺序、同 session 去重取最早，ask 与 confirm 都计入。
    #[test]
    fn in_flight_agent_requests_maps_sessions_in_seq_order() {
        let ask = |sid: &str| -> TaskRequest {
            serde_json::from_value(json!({
                "message": {"text": "q", "files": []},
                "questions": [{"message": "continue?", "predefinedOptions": []}],
                "isMarkdown": true,
                "source": "Cursor",
                "lang": "en",
                "project": "/tmp/project",
                "agentKind": "cursor",
                "agentSessionId": sid,
            }))
            .unwrap()
        };
        let registry = RequestRegistry::new();
        let (a1, _rx1) = registry.create(ask("s-ask"), None);
        let (a2, _rx2) = registry.create(ask("s-ask"), None); // 同 session 第二条：应被去重忽略
        let (c1, _rx3) = registry.create_confirm(confirm_task(), None).unwrap(); // session-1
        let rows = registry.in_flight_agent_requests();
        assert!(registry.waiting_for_session("s-ask"));
        assert!(registry.waiting_for_session("session-1"));
        assert!(!registry.waiting_for_session("another-session"));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "s-ask");
        assert_eq!(rows[0].1, a1.request_id);
        assert!(!rows[0].2.is_empty(), "ask preview should be non-empty");
        assert_eq!(rows[1].0, "session-1");
        assert_eq!(rows[1].1, c1.request_id);
        assert_ne!(rows[0].1, a2.request_id);
        // 完结后消失。
        registry.remove(&a1.request_id);
        registry.remove(&a2.request_id);
        registry.remove_confirm(&c1.request_id);
        assert!(registry.in_flight_agent_requests().is_empty());
        assert!(!registry.waiting_for_session("s-ask"));
        assert!(!registry.waiting_for_session("session-1"));
    }

    /// The tray's pending submenu and the Agents console say a request in the same words: what it says, flattened.
    #[test]
    fn the_tray_and_the_agents_console_preview_a_request_by_what_it_says() {
        let registry = RequestRegistry::new();
        let mut ask = ask_task(Some("s-ask"), "continue?");
        ask.message.text = "## Summary\nAll **done**".into();
        let (_ask_entry, _rx1) = registry.create(ask, None);
        let mut confirm = confirm_task();
        confirm.spec.detail.summary = "## Run\n`git status` in `/tmp`".into();
        let (_confirm_entry, _rx2) = registry.create_confirm(confirm, None).unwrap();

        let tray: Vec<String> = registry
            .pending_infos()
            .into_iter()
            .map(|info| info.preview)
            .collect();
        assert_eq!(tray, ["Summary All done", "Run git status in /tmp"]);
        let console: Vec<String> = registry
            .in_flight_agent_requests()
            .into_iter()
            .map(|(_, _, preview)| preview)
            .collect();
        assert_eq!(console, ["Summary All done", "Run git status in /tmp"]);
    }

    /// `in_flight_projects` (docs/specs/todo-quick-add.md D14): the project key of every request
    /// still waiting, verbatim, asks before confirmations, blanks skipped, duplicates collapsed.
    #[test]
    fn in_flight_projects_lists_waiting_requests_in_order_without_blanks_or_duplicates() {
        let in_project = |project: &str| -> TaskRequest {
            let mut task = ask_task(None, "continue?");
            task.project = project.to_string();
            task
        };
        let registry = RequestRegistry::new();
        assert!(registry.in_flight_projects().is_empty());

        let mut confirm = confirm_task();
        confirm.project = "/w/gate".into();
        let (c1, _rx1) = registry.create_confirm(confirm, None).unwrap();
        let (a1, _rx2) = registry.create(in_project("/w/app"), None);
        let (a2, _rx3) = registry.create(in_project("/w/app"), None); // same project again
        let (a3, _rx4) = registry.create(in_project(""), None); // no project: nothing to write to
        let (a4, _rx5) = registry.create(in_project("   "), None);
        let (a5, _rx6) = registry.create(in_project("/w/blog"), None);
        let mut gate_again = confirm_task();
        gate_again.project = "/w/gate".into();
        let (c2, _rx7) = registry.create_confirm(gate_again, None).unwrap();
        assert_eq!(
            registry.in_flight_projects(),
            ["/w/app", "/w/blog", "/w/gate"],
            "asks first (creation order), then confirmations; blanks and repeats dropped"
        );

        // A request that ended no longer counts.
        registry.remove(&a1.request_id);
        registry.remove(&a2.request_id);
        registry.remove(&a3.request_id);
        registry.remove(&a4.request_id);
        assert_eq!(registry.in_flight_projects(), ["/w/blog", "/w/gate"]);
        registry.remove(&a5.request_id);
        registry.remove_confirm(&c1.request_id);
        registry.remove_confirm(&c2.request_id);
        assert!(registry.in_flight_projects().is_empty());
    }

    #[test]
    fn tray_preview_flattens_empty_and_escaped_inline_refs_without_leaking_urls() {
        let mut ask = AskRequest::new(
            crate::models::MessagePrompt::new(
                "Check [](askhuman://agent/codex:abcd1234) and [a \\] b](askhuman://agent/pi:1234)"
                    .into(),
                Vec::new(),
            ),
            Vec::new(),
            true,
        );
        let preview = preview_of(&ask);
        assert!(!preview.contains("askhuman://"), "{preview}");
        assert!(preview.contains("[Codex]"), "{preview}");

        ask.message.text = "[](askhuman://todo/a1b2c3d4)".into();
        let todo_preview = preview_of(&ask);
        assert!(!todo_preview.contains("askhuman://"), "{todo_preview}");
        assert!(
            todo_preview.contains("📌 todo (#a1b2c3d4)"),
            "{todo_preview}"
        );

        let confirm_preview =
            preview_plain("Approve [a \\] b](askhuman://agent/claude:abcd1234)", 60);
        assert!(
            !confirm_preview.contains("askhuman://"),
            "{confirm_preview}"
        );
        assert!(
            confirm_preview.contains("[Claude Code] a ] b"),
            "{confirm_preview}"
        );
    }

    #[test]
    fn present_escalation_omits_trailing_blank_lines_when_message_body_is_empty() {
        let registry = RequestRegistry::new();
        let mut empty = ask_task(Some("child-1"), "Which option?");
        empty.message.text = "   ".into();
        let (entry, _rx) = registry.create(empty, None);
        entry.present_escalation("[AskHuman · supervisor claude:sup] Needs human check".into());
        assert_eq!(
            entry.request().message.text,
            "[AskHuman · supervisor claude:sup] Needs human check"
        );

        let mut with_body = ask_task(Some("child-2"), "Continue?");
        with_body.message.text = "Detailed context".into();
        let (entry2, _rx2) = registry.create(with_body, None);
        entry2.present_escalation("[AskHuman · supervisor claude:sup] Escalated".into());
        assert_eq!(
            entry2.request().message.text,
            "[AskHuman · supervisor claude:sup] Escalated\n\nDetailed context"
        );
    }

    #[test]
    fn visible_confirms_classify_kinds_and_exclude_pairing_and_dev_relay() {
        let registry = RequestRegistry::new();
        let mut perm = confirm_task();
        perm.agent_kind = "claude".into();
        perm.agent_session_id = "child-1".into();
        let (perm_entry, _rx1) = registry.create_confirm(perm, None).unwrap();
        assert_eq!(perm_entry.kind, ConfirmKind::Permission);

        let mut collab = confirm_task();
        collab.agent_kind = "claude".into();
        collab.agent_session_id = "child-1".into();
        let (collab_entry, _rx2) = registry
            .create_collab_confirm(collab, None, None, std::time::Duration::from_secs(60))
            .unwrap();
        assert_eq!(collab_entry.kind, ConfirmKind::Collab);

        let mut trust = confirm_task();
        trust.agent_kind = "claude".into();
        trust.agent_session_id = "child-1".into();
        for field in &mut trust.spec.context {
            if field.id == "permission_mode" {
                field.value =
                    crate::integrations::workspace_trust::WORKSPACE_TRUST_PERMISSION_MODE.into();
            }
        }
        let (trust_entry, _rx3) = registry
            .create_collab_confirm(trust, None, None, std::time::Duration::from_secs(60))
            .unwrap();
        assert_eq!(trust_entry.kind, ConfirmKind::WorkspaceTrust);

        let mut dev = confirm_task();
        dev.agent_kind = "claude".into();
        dev.agent_session_id = "child-1".into();
        dev.development = Some(Box::new(
            crate::development::verification::VerificationInfo {
                id: "dev-1".into(),
                worktree: std::path::PathBuf::from("/tmp/wt"),
                build: crate::development::build::BuildInfo {
                    version: 1,
                    worktree: std::path::PathBuf::from("/tmp/wt"),
                    binary: std::path::PathBuf::from("/tmp/wt/AskHuman"),
                    source_fingerprint: "src".into(),
                    binary_fingerprint: "bin".into(),
                    git_commit: None,
                    created_at_ms: 0,
                },
                delivery: crate::development::verification::Delivery::Local,
                relay: true,
                local_popup: false,
                test_profile: None,
                diagnostics: None,
            },
        ));
        let (dev_entry, _rx4) = registry.create_confirm(dev, None).unwrap();
        assert!(!dev_entry.is_visible_human_approval());

        let claim = crate::ios::gateway::MacPairingRequest {
            ticket_id: "t-1".into(),
            claim_id: "c-1".into(),
            mac_id: "m-1".into(),
            mac_name: "TestMac".into(),
            sas: "123456".into(),
            expires_at_ms: (crate::perf::now_ms() as i64) + 60_000,
        };
        let (pair_entry, _rx5) = registry.pairing_approval(&claim, "en").unwrap().unwrap();
        assert!(!pair_entry.is_visible_human_approval());

        let visible = registry.visible_confirms_for_session(AgentKind::Claude, "child-1");
        let ids: Vec<&str> = visible.iter().map(|e| e.request_id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                perm_entry.request_id.as_str(),
                collab_entry.request_id.as_str(),
                trust_entry.request_id.as_str(),
            ]
        );
    }
}
