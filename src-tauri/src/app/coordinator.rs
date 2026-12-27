//! 抢答协调器：并行 Channel 的首个终态结果生效，其余被 `interrupt` 收尾。
//!
//! 收到首个结果后不立即交付，而是给落败渠道一个**收尾窗口**（最多 ~5s，事件驱动、提前结束）
//! 把卡片改成终态（钉钉灰显「已提交」、Telegram 编辑卡片为「已回答」等），随后把渲染好的结果
//! 回传给连接处理器（由它写 IPC `final`；Daemon 常驻，协调器本身不退出进程）。

use super::RenderOutcome;
use crate::channels::{Channel, Interruption};
use crate::daemon::recovery::NUMBERED_INTERJECTION_IDS;
use crate::i18n::{self, Lang};
use crate::models::{AskRequest, ChannelAction, ChannelResult, Interjection};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

use super::terminal_gate::FirstTerminalGate;

/// 收尾窗口上限：超过即不再等待，保证请求不会因某端收尾卡住而一直挂着。
/// 事件驱动为主（落败端收尾完成即提前结束），此上限仅为兜底；取值偏宽以容忍
/// 跨网络编辑卡片（如代理下访问 Telegram）较慢的情况。
const FINALIZE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct HistoryBinding {
    pub agent_kind: Option<String>,
    pub agent_session_id: Option<String>,
    pub mcp_instance_id: Option<String>,
}

/// The messages a human queued for the Agent session that is waiting on a request, so the answer
/// can carry them (spec agent-notes D19).
pub(crate) trait PendingInterjectionSource: Send + Sync {
    /// Claim individual entries against concurrent hooks. On recovery only saved IDs are eligible.
    fn snapshot(
        &self,
        owner: std::sync::Weak<()>,
        saved_ids: Option<&[String]>,
    ) -> crate::agents::interject::AnswerSnapshot;
    /// Keep all claimed entries recoverable until the terminal answer commits.
    fn prepare(&self, owner: &std::sync::Weak<()>, ids: &[String], request_id: &str) -> bool;
    fn abandon(&self, owner: &std::sync::Weak<()>);
    /// Drops the entries whose answer has been delivered; later arrivals stay queued.
    fn remove_delivered(&self, ids: &[String]);
}

/// The supervisor answers through the collaboration API. No external card needs finalization.
pub(crate) struct SupervisorChannel;

impl Channel for SupervisorChannel {
    fn id(&self) -> &str {
        "supervisor"
    }
    fn start(
        &self,
        _: &AskRequest,
        _: &crate::channels::ConversationOrigin,
        _: crate::channels::ResultSink,
    ) {
    }
    fn interrupt(&self, _: &Interruption) {}
}

pub struct Coordinator {
    inner: Mutex<Inner>,
    winner_device: Mutex<Option<crate::history::WinnerDevice>>,
    pub(crate) mac_winner: std::sync::atomic::AtomicBool,
    submit_lock: Mutex<()>,
    terminal: FirstTerminalGate<()>,
    /// 结果渲染 / 收尾文案使用的界面语言（调用方上送的 lang）。
    lang: Lang,
    /// 当前项目 key（用于回复历史归类；可空）。
    project: String,
    /// 调用方来源名（写入回复历史；可空）。
    source: String,
    /// 调用方 agent 家族（claude/codex/cursor/grok，写入回复历史；可空）。
    /// 内部可变：daemon 异步 walk 进程树解析完成后经 `set_agent_kind` 回填
    /// （MCP 模式 env 判不出家族，只有这条路能拿到），`finish` 落历史时取最新值。
    agent_kind: Mutex<Option<String>>,
    /// Native Agent session/conversation id used for exact history recovery.
    agent_session_id: Option<String>,
    /// Process-scoped MCP instance fallback partition.
    mcp_instance_id: Option<String>,
    /// 仍在收尾的落败「消息渠道」数（弹窗瞬时关闭，不计入）。
    pending: Arc<AtomicUsize>,
    /// Event-driven wakeup triggered when `pending` reaches zero.
    finalize_notify: tokio::sync::Notify,
    /// 已采纳的终态结果（首个 submit 写入）。
    result: Mutex<Option<AcceptedAnswer>>,
    /// Where the answer being accepted picks up the messages the human queued for its session.
    interjection_source: OnceLock<Arc<dyn PendingInterjectionSource>>,
    /// 赢家渠道 id（首个 submit 写入；与 `result` 不同，`finish` 不会取走，供作答后更新活跃槽读取）。
    winner: Mutex<Option<String>>,
    /// 终态动作（首个 submit 写入，`finish` 不取走）：只有真实作答才允许进重放缓存
    /// （spec duplicate-ask-coalescing D6）。
    winner_action: Mutex<Option<ChannelAction>>,
    /// 是否已进入收尾阶段（首个终态产生后置位）。Daemon 据此不再给它补挂渠道、合流新的调用方，
    /// 取消与换新的判定也靠它区分「还在等人」与「已出结果、正在收尾」。
    finalizing: AtomicBool,
    /// 结果是否已交付（保证只交付一次）。
    emitted: AtomicBool,
    /// Whether this request should be recorded in ordinary reply history.
    record_history_enabled: bool,
    /// Unix milliseconds when the request was originally created/asked.
    asked_at_ms: AtomicI64,
    /// Set once the request handler has finished attaching every surface it intends to use.
    /// Before that, an empty channel list only means "not attached yet", not "nobody left".
    surfaces_settled: AtomicBool,
    /// Why the most recent surface disappeared (`"<id>: <reason>"`), surfaced on stderr when the
    /// last one goes away.
    last_surface_loss: Mutex<Option<String>>,
    /// The one-shot directive (away mode on, stop using AskHuman) that came with the answer being
    /// submitted, from the popup's quick-reply menu or the phone; the daemon applies it when the
    /// winning answer's result is delivered (docs/specs/special-replies.md N3).
    directive: Mutex<Option<crate::daemon::away::Directive>>,
    /// Tests only: the order in which side effects happened, to pin down invariants that other
    /// processes rely on (the cancel entry is in the history before the popup hears of the cancel).
    #[cfg(test)]
    trace: Mutex<Option<Arc<Mutex<Vec<String>>>>>,
}

struct Inner {
    /// 渲染好的终态结果回传连接处理器（由它写 IPC `final`）。Daemon 常驻，这里不退出进程。
    outcome_tx: UnboundedSender<RenderOutcome>,
    request: AskRequest,
    channels: Vec<Arc<dyn Channel>>,
}

struct AcceptedAnswer {
    attribution: Option<String>,
    result: ChannelResult,
    interjection_ids: Vec<String>,
    interjection_guard: Arc<()>,
    note_reply: Option<crate::history::NoteReply>,
}

/// Keep hooks out until the terminal answer and its delivery evidence commit together.
pub(crate) struct RenderedInterjections {
    pub ids: Vec<String>,
    pub without_queue: RenderOutcome,
    source: Arc<dyn PendingInterjectionSource>,
    guard: Arc<()>,
}

impl RenderedInterjections {
    pub fn finish(self, delivered: bool) {
        if delivered {
            self.source.remove_delivered(&self.ids);
        } else {
            self.source.abandon(&Arc::downgrade(&self.guard));
        }
    }
}

struct SavedInterjections {
    ids: Vec<String>,
    legacy: bool,
}

impl SavedInterjections {
    fn restore(
        self,
        saved: Vec<Interjection>,
        snapshot: crate::agents::interject::AnswerSnapshot,
    ) -> (Vec<String>, Vec<Interjection>) {
        // Current decisions retain the whole batch until the terminal commit.
        // A missing ID may have been delivered by a hook during startup.
        if !self.legacy || !snapshot.numbered_ids.is_empty() {
            return snapshot.entries.into_iter().unzip();
        }
        // Older answers could remove their ordinary input before committing.
        // Keep that text and its attachments unless another reader owns it.
        let mut pending: HashMap<_, _> = snapshot.entries.into_iter().collect();
        let mut claimed = Vec::with_capacity(pending.len());
        let messages = self
            .ids
            .into_iter()
            .zip(saved)
            .filter_map(|(id, prior)| match pending.remove(&id) {
                Some(current) => {
                    claimed.push(id);
                    Some(current)
                }
                None if !snapshot.blocked_ids.contains(&id) => Some(prior),
                None => None,
            })
            .collect();
        (claimed, messages)
    }
}

impl Coordinator {
    /// Daemon 模式协调器：结果到达后渲染并经 `tx` 回传，不退出进程。
    /// `lang` 为调用方上送的界面语言（A11，使 `auto` 跟随调用方）。
    pub fn new_ipc(
        request: AskRequest,
        lang: Lang,
        tx: UnboundedSender<RenderOutcome>,
        project: String,
        source: String,
        binding: HistoryBinding,
        record_history_enabled: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                outcome_tx: tx,
                request,
                channels: Vec::new(),
            }),
            terminal: FirstTerminalGate::new(),
            winner_device: Default::default(),
            mac_winner: Default::default(),
            submit_lock: Mutex::new(()),
            lang,
            project,
            source,
            agent_kind: Mutex::new(binding.agent_kind),
            agent_session_id: binding.agent_session_id,
            mcp_instance_id: binding.mcp_instance_id,
            pending: Arc::new(AtomicUsize::new(0)),
            finalize_notify: tokio::sync::Notify::new(),
            result: Mutex::new(None),
            interjection_source: OnceLock::new(),
            winner: Mutex::new(None),
            winner_action: Mutex::new(None),
            finalizing: AtomicBool::new(false),
            emitted: AtomicBool::new(false),
            record_history_enabled,
            asked_at_ms: AtomicI64::new(crate::history::now_ms()),
            surfaces_settled: AtomicBool::new(false),
            last_surface_loss: Mutex::new(None),
            directive: Mutex::new(None),
            #[cfg(test)]
            trace: Mutex::new(None),
        })
    }

    pub(crate) fn set_interjection_source(&self, source: Arc<dyn PendingInterjectionSource>) {
        assert!(self.interjection_source.set(source).is_ok());
    }

    /// Override the original ask timestamp (e.g. when restoring a persisted request).
    pub(crate) fn set_asked_at_ms(&self, ms: i64) {
        if ms > 0 {
            self.asked_at_ms.store(ms, Ordering::Relaxed);
        }
    }

    /// The language supplied by the caller when the request was created.
    pub(crate) fn request_lang(&self) -> Lang {
        self.lang
    }

    /// Supplies a directive directly to the daemon's outcome tests.
    #[cfg(test)]
    pub fn set_directive(&self, directive: Option<crate::daemon::away::Directive>) {
        *self.directive.lock().unwrap() = directive;
    }

    /// Takes the stashed directive, if any.
    pub fn take_directive(&self) -> Option<crate::daemon::away::Directive> {
        self.directive.lock().unwrap().take()
    }

    /// 是否已进入收尾阶段：首个终态已产生，请求不再接受新的渠道或调用方。
    pub fn is_finalizing(&self) -> bool {
        self.finalizing.load(Ordering::SeqCst)
    }

    /// 回填调用方 agent 家族（daemon 异步 walk 解析完成后调用；覆盖 env 探测值或 None）。
    pub fn set_agent_kind(&self, kind: String) {
        *self.agent_kind.lock().unwrap() = Some(kind);
    }

    #[cfg(test)]
    pub(crate) fn recovery_binding(&self) -> (Option<String>, Option<String>, Option<String>) {
        (
            self.agent_kind.lock().unwrap().clone(),
            self.agent_session_id.clone(),
            self.mcp_instance_id.clone(),
        )
    }

    /// Replace the virtual surface atomically before opening delivery to external channels.
    pub(crate) fn promote_supervisor(&self, popup: Arc<dyn Channel>) {
        let mut inner = self.inner.lock().unwrap();
        self.surfaces_settled.store(false, Ordering::SeqCst);
        inner
            .channels
            .retain(|channel| channel.id() != "supervisor");
        inner.channels.push(popup);
    }

    pub fn register(&self, channel: Arc<dyn Channel>) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if inner
            .channels
            .iter()
            .any(|existing| existing.id() == channel.id() || existing.id() == "supervisor")
        {
            return false;
        }
        if !matches!(channel.id(), "popup" | "supervisor") {
            if let Some(context) = &inner.request.recovery {
                if let Err(error) = context.remember_channel(channel.id()) {
                    eprintln!("askhuman: cannot save request delivery routes: {error}");
                }
            }
        }
        inner.channels.push(channel);
        true
    }

    pub(crate) fn suspend(&self) {
        self.surfaces_settled.store(false, Ordering::SeqCst);
        let channels: Vec<_> = self
            .inner
            .lock()
            .unwrap()
            .channels
            .extract_if(.., |channel| channel.id() != "supervisor")
            .collect();
        for channel in channels {
            channel.interrupt(&Interruption::Handoff);
        }
    }

    /// 是否已登记某个渠道（按 id）。用于「补推在途」时避免对同一渠道重复挂接 / 重发卡片。
    pub fn has_channel(&self, id: &str) -> bool {
        self.inner
            .lock()
            .unwrap()
            .channels
            .iter()
            .any(|c| c.id() == id)
    }

    /// A delivery surface disappeared without a human decision: the popup helper died, an IM
    /// session could not open, the question could not be delivered, or the long connection was
    /// closed for good. This is **not** a cancel — the surface is simply dropped from the race so
    /// a later interrupt does not wait on it, `has_channel` lets the daemon re-attach it, and the
    /// request keeps waiting on whatever remains. Once every surface is gone (and the handler has
    /// finished attaching, see [`Self::mark_surfaces_settled`]) the request ends with
    /// `EXIT_NO_CHANNEL` plus a stderr explanation instead of hanging forever or pretending the
    /// user cancelled.
    pub fn surface_lost(&self, id: &str, reason: &str) {
        let remaining = {
            let mut inner = self.inner.lock().unwrap();
            let before = inner.channels.len();
            inner.channels.retain(|c| c.id() != id);
            if inner.channels.len() == before {
                // Unknown or already-removed surface: nothing changes, do not touch the reason.
                return;
            }
            inner.channels.len()
        };
        *self.last_surface_loss.lock().unwrap() = Some(format!("{id}: {reason}"));
        if remaining == 0 && self.surfaces_settled.load(Ordering::SeqCst) {
            self.fail_without_surface();
        }
    }

    /// The request handler attached every surface it is going to. From now on an empty channel
    /// list means nobody can answer, so the request fails fast rather than waiting for a reply
    /// that cannot arrive.
    pub fn mark_surfaces_settled(&self) {
        self.surfaces_settled.store(true, Ordering::SeqCst);
        let empty = self.inner.lock().unwrap().channels.is_empty();
        if empty {
            self.fail_without_surface();
        }
    }

    /// Terminate with `EXIT_NO_CHANNEL`: no surface can deliver this question anymore. No history
    /// entry is written (nothing happened on the human side) and no card is touched (the lost
    /// surfaces already left on their own).
    fn fail_without_surface(&self) {
        let _submission = self.submit_lock.lock().unwrap();
        if self
            .inner
            .lock()
            .unwrap()
            .request
            .recovery
            .as_ref()
            .is_some_and(|context| context.is_suspended() || context.is_recovering())
        {
            return;
        }
        if !self.terminal.try_set(()) {
            return;
        }
        self.finalizing.store(true, Ordering::SeqCst);
        let reason = self
            .last_surface_loss
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| "no delivery channel".to_string());
        let outcome = RenderOutcome {
            stdout: String::new(),
            stderr: Some(format!(
                "{}{}",
                i18n::err_prefix(self.lang),
                i18n::tr(self.lang, "channel.noSurfaceLeft").replace("{reason}", &reason)
            )),
            exit_code: super::EXIT_NO_CHANNEL,
        };
        self.emit(outcome);
    }

    /// 赢家渠道 id（终态结果的来源；未作答 / 系统取消时为 None）。供作答后把活跃槽更新为该渠道。
    pub fn winner_channel_id(&self) -> Option<String> {
        self.winner.lock().unwrap().clone()
    }

    /// 终态是不是「用户真的答了」。取消 / 系统收尾均为 false（spec duplicate-ask-coalescing D6）。
    pub fn answered(&self) -> bool {
        matches!(
            *self.winner_action.lock().unwrap(),
            Some(ChannelAction::Send)
        )
    }

    /// 投递终态结果：仅首个生效；随后取消其余 Channel 并启动收尾窗口，到时输出并退出。
    pub fn submit(self: &Arc<Self>, result: ChannelResult) {
        let _ = self.try_submit(result);
    }

    /// Return whether this submission won, so a shared popup can acknowledge only its own
    /// request without treating a rejected or stale answer as a new human decision.
    pub fn try_submit(self: &Arc<Self>, result: ChannelResult) -> bool {
        let directive = self.directive.lock().unwrap().clone();
        self.try_submit_inner(result, None, None, directive, None, None)
    }

    pub(crate) fn submit_attributed_answer(
        self: &Arc<Self>,
        result: ChannelResult,
        attribution: String,
    ) -> bool {
        self.try_submit_inner(result, None, None, None, None, Some(attribution))
    }

    pub(crate) fn try_submit_with_directive(
        self: &Arc<Self>,
        result: ChannelResult,
        directive: Option<crate::daemon::away::Directive>,
    ) -> bool {
        self.try_submit_inner(result, None, None, directive, None, None)
    }

    /// Records the note's routed reply with its acknowledgement in one durable decision.
    pub(crate) fn try_submit_note(
        self: &Arc<Self>,
        result: ChannelResult,
        directive: Option<crate::daemon::away::Directive>,
        reply: Option<crate::history::NoteReply>,
    ) -> bool {
        self.try_submit_inner(result, None, None, directive, reply, None)
    }

    pub(crate) fn recovery(&self) -> Option<Arc<crate::daemon::recovery::RequestContext>> {
        self.inner.lock().unwrap().request.recovery.clone()
    }

    pub(crate) fn try_submit_identified(
        self: &Arc<Self>,
        result: ChannelResult,
        receipt: &crate::daemon::recovery::Receipt,
        directive: Option<crate::daemon::away::Directive>,
        note_reply: Option<crate::history::NoteReply>,
    ) -> bool {
        self.try_submit_inner(result, None, Some(receipt), directive, note_reply, None)
    }

    /// Continue a decision that was saved before the preceding daemon could finish delivery.
    pub(crate) fn restore_answer(self: &Arc<Self>) -> anyhow::Result<bool> {
        let recovery = self.inner.lock().unwrap().request.recovery.clone();
        let Some(context) = recovery else {
            return Ok(false);
        };
        let Some(saved) = context.store.request(&context.id)? else {
            anyhow::bail!("saved request is missing");
        };
        let Some(decision) = saved.decision else {
            return Ok(false);
        };
        *self.winner_device.lock().unwrap() =
            serde_json::from_value(decision["winnerDevice"].clone())?;
        self.mac_winner
            .store(decision["macWinner"] == true, Ordering::SeqCst);
        let result: ChannelResult = serde_json::from_value(decision["answer"].clone())?;
        let directive = serde_json::from_value(decision["directive"].clone())?;
        let mut ids: Vec<String> = decision
            .get("interjection_ids")
            .map(|value| serde_json::from_value(value.clone()))
            .transpose()?
            .unwrap_or_default();
        // Do not reserve unread input during channel finalization for a dead caller.
        if !ids.is_empty() && !context.has_waiting_call() {
            ids.clear();
        }
        let note_reply = decision
            .get("note_reply")
            .map(|value| serde_json::from_value(value.clone()))
            .transpose()?
            .flatten();
        let attribution = decision["answered_by"].as_str().map(str::to_owned);
        Ok(self.try_submit_inner(
            result,
            Some(SavedInterjections {
                ids,
                // An explicit empty subset still identifies a current ordinary batch.
                legacy: decision.get(NUMBERED_INTERJECTION_IDS).is_none(),
            }),
            None,
            directive,
            note_reply,
            attribution,
        ))
    }

    fn try_submit_inner(
        self: &Arc<Self>,
        mut result: ChannelResult,
        restored: Option<SavedInterjections>,
        receipt: Option<&crate::daemon::recovery::Receipt>,
        directive: Option<crate::daemon::away::Directive>,
        note_reply: Option<crate::history::NoteReply>,
        attribution: Option<String>,
    ) -> bool {
        let _submission = self.submit_lock.lock().unwrap();
        if self.terminal.is_set() {
            return false;
        }
        let request = { self.inner.lock().unwrap().request.clone() };
        let persisted = restored.is_some();
        let operation = if let Some(context) = &request.recovery {
            let Some(operation) = context.operation() else {
                return false;
            };
            Some(operation)
        } else {
            None
        };
        if note_reply.is_some() {
            // The routed reply already owns its materialized files and cleaned annotations.
            result.answers.clear();
            result.annotations.clear();
            result.attachment_annotations.clear();
        }
        if request
            .message
            .development
            .as_ref()
            .is_some_and(|info| info.relay)
        {
            for answer in &mut result.answers {
                answer.todo_ids.clear();
            }
        }
        // Notes on the message and attachments are cleaned once here for every source (popup,
        // phone): a cancellation and a request that never offered notes carry none.
        let notes_allowed = result.action == ChannelAction::Send && request.annotatable;
        result.annotations =
            crate::annotations::sanitize(std::mem::take(&mut result.annotations), notes_allowed);
        result.attachment_annotations = crate::annotations::sanitize_attachments(
            std::mem::take(&mut result.attachment_annotations),
            notes_allowed,
            result.annotations.len(),
        );
        let saved = std::mem::take(&mut result.interjections);
        let mut interjection_ids = Vec::new();
        let mut numbered_ids = Vec::new();
        let interjection_guard = Arc::new(());
        let source = self.interjection_source.get().filter(|_| {
            request.recovery.is_some()
                && result.action == ChannelAction::Send
                && restored.as_ref().is_none_or(|batch| !batch.ids.is_empty())
        });
        if let Some(source) = source {
            let snapshot = source.snapshot(
                Arc::downgrade(&interjection_guard),
                restored.as_ref().map(|batch| batch.ids.as_slice()),
            );
            (interjection_ids, result.interjections) = match restored {
                Some(batch) => batch.restore(saved, snapshot),
                None => {
                    numbered_ids = snapshot.numbered_ids;
                    snapshot.entries.into_iter().unzip()
                }
            };
        }
        let release = || {
            if let Some(source) = source {
                source.abandon(&Arc::downgrade(&interjection_guard));
            }
        };
        let mac_winner = receipt.is_some_and(|r| r.phone_id.starts_with("mac:"));
        let winner_device = receipt.and_then(|r| r.winner_device.as_ref());
        if let Some(context) = request.recovery.as_ref().filter(|_| !persisted) {
            let mut decision = serde_json::json!({
                "answer": result,
                "directive": directive,
            });
            if let Some(label) = &attribution {
                decision["answered_by"] = label.clone().into();
            }
            if mac_winner {
                decision["macWinner"] = true.into();
            }
            if let Some(device) = winner_device {
                decision["winnerDevice"] = serde_json::json!(device);
            }
            if !interjection_ids.is_empty() {
                decision["interjection_ids"] = serde_json::json!(interjection_ids);
                // An empty subset distinguishes ordinary text from older untyped decisions.
                decision[NUMBERED_INTERJECTION_IDS] = serde_json::json!(numbered_ids);
            }
            if let Some(reply) = &note_reply {
                decision["note_reply"] = serde_json::json!(reply);
            }
            match context
                .store
                .decide_with_receipt(&context.id, &decision, receipt)
            {
                Ok(true) => {}
                Ok(false) => {
                    release();
                    return false;
                }
                Err(error) => {
                    release();
                    eprintln!("askhuman: cannot save accepted answer: {error}");
                    return false;
                }
            }
        }
        if !self.terminal.try_set(()) {
            release();
            return false;
        }
        // A question an Agent left on a todo has no caller waiting: whichever surface the answer came
        // from, it goes onto the todo's thread, in the project the card was raised for. A restored
        // decision comes by here again, and an answer that was written already (or a question that went
        // away meanwhile) is nothing to report.
        if let Some(Err(error)) = crate::todos::apply_card_answer(&self.project, &request, &result)
        {
            use crate::todos::ThreadError;
            if !matches!(
                error,
                ThreadError::AlreadyAnswered | ThreadError::NotFound | ThreadError::ItemNotFound
            ) {
                eprintln!(
                    "askhuman: cannot put the answer of a todo question on its thread: {error}"
                );
            }
        }
        if let Some(device) = winner_device {
            *self.winner_device.lock().unwrap() = Some(device.clone());
        }
        if mac_winner {
            self.mac_winner.store(true, Ordering::SeqCst);
        }
        *self.directive.lock().unwrap() = if result.action == ChannelAction::Send {
            directive
        } else {
            None
        };
        {
            let inner = self.inner.lock().unwrap();
            // 进入收尾：此后请求不再接受新的渠道或调用方。
            self.finalizing.store(true, Ordering::SeqCst);
            let source = result.source_channel_id.clone();
            let action = result.action;
            *self.winner.lock().unwrap() = Some(source.clone());
            *self.winner_action.lock().unwrap() = Some(action);
            *self.result.lock().unwrap() = Some(AcceptedAnswer {
                attribution,
                result,
                interjection_ids,
                interjection_guard,
                note_reply,
            });

            let lang = self.lang;
            let winner = display_name(&source, lang);
            // Reason for interrupting the losing channels: a real answer (Send) attributes the
            // winner ("Answered via X"); a popup Cancel means the whole request was cancelled by
            // that source ("Cancelled by Popup").
            let reason = match action {
                ChannelAction::Send => Interruption::AnsweredBy(winner.clone()),
                ChannelAction::Cancel => Interruption::Cancelled(winner.clone()),
            };

            // 逐个取消落败渠道；弹窗瞬时关闭不计入收尾等待。弹窗在独立的 GUI Helper 进程里，
            // 关窗由它自己收到 cancel / 连接断开处理。
            let losers: Vec<Arc<dyn Channel>> = inner
                .channels
                .iter()
                .filter(|c| c.id() != source)
                .cloned()
                .collect();
            let pending = losers
                .iter()
                .filter(|c| !matches!(c.id(), "popup" | "supervisor"))
                .count();
            // Store the finalizer count before interrupting channels so a fast finalizer cannot
            // decrement against zero.
            self.pending.store(pending, Ordering::SeqCst);
            for ch in &losers {
                ch.interrupt(&reason);
            }
        }

        // 收尾窗口：等落败端收尾完成（pending 归零）或 `FINALIZE_TIMEOUT` 超时后交付结果。
        let me = Arc::clone(self);
        let waiter = async move {
            let _operation = operation;
            me.wait_for_finalizers().await;
            me.finish();
        };
        tokio::spawn(waiter);
        true
    }

    /// Cancel the whole request (CLI disconnected / `daemon stop`): interrupt every channel as
    /// `Cancelled(source)` so all cards finalize to a cancelled state and the popup closes.
    /// Unlike `submit`, this does not render or deliver a result (no one is waiting), but it does
    /// preserve the original prompt in reply history. No-op if a result was already submitted.
    /// `source` is the localized cancel source; `source_channel_id` is its stable history id.
    ///
    /// Every caller is an abandonment (the asker went away or the daemon is stopping), never a
    /// person's decision, so channels are interrupted with `interrupt_abandoned`: the popup then
    /// keeps what the user had typed (spec `popup-draft-on-cancel`).
    pub fn cancel_request(&self, source: String, source_channel_id: &str) {
        let _submission = self.submit_lock.lock().unwrap();
        if !self.terminal.try_set(()) {
            return;
        }
        let inner = self.inner.lock().unwrap();
        let pending_count = inner
            .channels
            .iter()
            .filter(|channel| !matches!(channel.id(), "popup" | "supervisor"))
            .count();
        // Caller disconnect cancellation has no result waiter to keep the request handler alive.
        // Count IM finalizers before interrupting them so the daemon can retain the coordinator
        // until every card reaches a terminal state (or the bounded timeout expires).
        self.pending.store(pending_count, Ordering::SeqCst);
        // A disconnected caller still created a real request. Keep its prompt and predefined
        // options in history just like a human-initiated Cancel; only answers are empty. This
        // goes first: the popup host attaches the user's draft to this very entry when the
        // cancellation reaches it (spec `popup-draft-on-cancel` D4).
        self.record_history(
            &inner.request,
            &ChannelResult::cancel(source_channel_id),
            &[],
            Vec::new(),
            None,
        );
        let reason = Interruption::Cancelled(source);
        for ch in &inner.channels {
            ch.interrupt_abandoned(&reason);
        }
        // Like `submit` and the no-surface failure, this is a first terminal, so the request stops
        // counting as in flight: the popup host table drops it, a live update does not carry it
        // over, nothing coalesces onto it or attaches a card to it. It is set only now: the host
        // table is pruned on this flag, and the `Cancel` it then sends (without `keep_draft`)
        // must come after the popup channel's own, which keeps the draft; the host ends a card on
        // the first `Cancel` it hears.
        self.finalizing.store(true, Ordering::SeqCst);
        drop(inner);
        // A SessionEnd can arrive while the submit socket (and coalesced callers) is still open.
        if source_channel_id == "childExited" {
            self.emit(RenderOutcome {
                stdout: String::new(),
                stderr: Some("AskHuman: the supervised session ended.".into()),
                exit_code: 3,
            });
        }
    }

    /// Wait for interrupted IM channels to finish their terminal card updates.
    ///
    /// This is shared by normal first-answer finalization and caller-disconnect cancellation.
    /// The timeout keeps a broken network integration from retaining a daemon request forever.
    pub async fn wait_for_finalizers(&self) -> bool {
        let deadline = tokio::time::Instant::now() + FINALIZE_TIMEOUT;
        while self.pending.load(Ordering::SeqCst) > 0 {
            let notified = self.finalize_notify.notified();
            // Re-check after registering the waiter so a concurrent notify cannot be missed.
            if self.pending.load(Ordering::SeqCst) == 0 {
                break;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                break;
            }
        }
        self.pending.load(Ordering::SeqCst) == 0
    }

    /// 一个落败渠道完成收尾时调用：未归零则减一（用于提前结束收尾窗口）。
    pub fn notify_finalized(&self) {
        // Keep the Rust 1.82-compatible name; try_update requires a newer compiler.
        #[allow(deprecated)]
        let prev = self
            .pending
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |v| {
                if v > 0 {
                    Some(v - 1)
                } else {
                    None
                }
            });
        if prev == Ok(1) {
            self.finalize_notify.notify_waiters();
        }
    }

    /// 渲染并交付已采纳的结果（只生效一次）。没有已采纳的结果时直接返回，什么也不交付。
    pub fn finish(&self) {
        if self.emitted.swap(true, Ordering::SeqCst) {
            return;
        }
        let request = self.inner.lock().unwrap().request.clone();
        let result = self.result.lock().unwrap().take();
        let Some(AcceptedAnswer {
            attribution,
            mut result,
            interjection_ids,
            interjection_guard,
            note_reply,
        }) = result
        else {
            return;
        };
        let owner = Arc::downgrade(&interjection_guard);
        let source = self
            .interjection_source
            .get()
            .filter(|_| !interjection_ids.is_empty());
        if let Some(info) = request.message.development.as_deref() {
            if let Err(error) =
                crate::development::verification::retain_reply_files(info, &mut result)
            {
                if let Some(source) = source {
                    source.abandon(&owner);
                }
                self.deliver(RenderOutcome {
                    stdout: String::new(),
                    stderr: Some(error),
                    exit_code: 1,
                });
                return;
            }
        }
        // A caller may have left while the answer was finalizing. Keep the
        // batch queued unless a waiting caller can receive it.
        if let Some(source) = source {
            if !request.recovery.as_ref().is_some_and(|ctx| {
                ctx.has_waiting_call() && source.prepare(&owner, &interjection_ids, &ctx.id)
            }) {
                source.abandon(&owner);
                result.interjections.clear();
            }
        }
        let prepare_without_queue = source.is_some() && !result.interjections.is_empty();
        let super::RenderedReply {
            outcome,
            without_queue,
            image_paths,
            materialized_attachments,
        } = super::render_result(
            &request,
            &mut result,
            Some(&self.project),
            self.lang,
            prepare_without_queue,
            attribution.as_deref(),
        );
        // A failed attachment write renders no answer, so leave its interjections queued.
        if let Some(source) = source.filter(|_| !result.interjections.is_empty()) {
            if outcome.exit_code == 0 {
                if let (Some(context), Some(without_queue)) = (&request.recovery, without_queue) {
                    context.record_rendered_interjections(RenderedInterjections {
                        ids: interjection_ids,
                        without_queue,
                        source: source.clone(),
                        guard: interjection_guard,
                    });
                }
            } else {
                source.abandon(&owner);
            }
        }
        // Record reply history before waking the CLI so an immediate `--show-last` sees the
        // completed exchange and daemon exit cannot drop a pending write.
        self.record_history(
            &request,
            &result,
            &image_paths,
            materialized_attachments,
            note_reply,
        );
        self.deliver(outcome);
    }

    /// Deliver an already-rendered outcome exactly once (shared by `finish` and the no-surface
    /// failure path).
    fn emit(&self, outcome: RenderOutcome) {
        if self.emitted.swap(true, Ordering::SeqCst) {
            return;
        }
        self.deliver(outcome);
    }

    /// 回传连接处理器，由它写 IPC `final`；不打印、不退出（Daemon 常驻）。
    fn deliver(&self, outcome: RenderOutcome) {
        let tx = self.inner.lock().unwrap().outcome_tx.clone();
        let _ = tx.send(outcome);
    }

    /// Whether this request's terminal result goes to reply history (what the daemon chose).
    #[cfg(test)]
    pub(crate) fn records_history(&self) -> bool {
        self.record_history_enabled
    }

    /// Append a reply-history entry for this terminal result (best-effort side channel).
    ///
    /// `finish` records user-initiated terminal results; caller/system cancellation records the
    /// same request snapshot through `cancel_request`. Image/file values are stored as paths.
    fn record_history(
        &self,
        request: &AskRequest,
        result: &ChannelResult,
        image_paths: &[Vec<String>],
        attachment_annotations: Vec<crate::annotations::AttachmentAnnotationGroup>,
        note_reply: Option<crate::history::NoteReply>,
    ) {
        #[cfg(test)]
        if let Some(trace) = self.trace.lock().unwrap().as_ref() {
            trace.lock().unwrap().push("history".to_string());
        }
        if !self.record_history_enabled || !history_wanted(request, result) {
            return;
        }
        // Load only non-secret config to avoid Keychain access on every recorded reply.
        let config = crate::config::AppConfig::load_without_secrets();
        let limit = config.general.history_limit;
        if limit == 0 {
            return;
        }
        let mut entry = self.history_entry(
            request,
            result,
            image_paths,
            attachment_annotations,
            crate::history::now_ms(),
            note_reply,
        );
        entry.session_title = crate::history::snapshot_session_title(
            entry.agent_kind.as_deref(),
            entry.agent_session_id.as_deref(),
            &config.codex_desktop,
        );
        crate::history::record(entry, limit);
    }

    fn history_entry(
        &self,
        request: &AskRequest,
        result: &ChannelResult,
        image_paths: &[Vec<String>],
        attachment_annotations: Vec<crate::annotations::AttachmentAnnotationGroup>,
        timestamp_ms: i64,
        note_reply: Option<crate::history::NoteReply>,
    ) -> crate::history::HistoryEntry {
        let answers = match result.action {
            ChannelAction::Cancel => Vec::new(),
            ChannelAction::Send => result
                .answers
                .iter()
                .enumerate()
                .map(|(i, a)| crate::history::HistoryAnswer {
                    selected_options: a.selected_options.clone(),
                    user_input: a.user_input.clone(),
                    images: image_paths.get(i).cloned().unwrap_or_default(),
                    files: a.files.clone(),
                })
                .collect(),
        };
        let asked_raw = self.asked_at_ms.load(Ordering::Relaxed);
        let asked_at_ms = (asked_raw > 0).then(|| asked_raw.min(timestamp_ms));
        let winner_device = self.winner_device.lock().unwrap().clone();
        let phone = winner_device
            .as_ref()
            .filter(|device| device.kind == "phone");
        crate::history::HistoryEntry {
            device_name: phone.map(|device| device.name.clone()),
            platform: phone.and_then(|device| device.platform.clone()),
            winner_device,
            id: request.id.clone(),
            timestamp_ms,
            asked_at_ms,
            project: self.project.clone(),
            source: self.source.clone(),
            agent_kind: self.agent_kind.lock().unwrap().clone(),
            agent_session_id: self.agent_session_id.clone(),
            session_title: None,
            mcp_instance_id: self.mcp_instance_id.clone(),
            channel: result.source_channel_id.clone(),
            action: result.action,
            is_markdown: request.is_markdown,
            message: request.message.clone(),
            questions: request.questions.clone(),
            answers,
            annotations: result.annotations.clone(),
            attachment_annotations,
            draft: None,
            r#async: request.r#async,
            note_id: request.note_id.clone(),
            away_report: request.away_report,
            note_reply,
            remote: None,
        }
    }
}

/// Whether a terminal result goes to reply history. A cancelled note and a cancelled todo question
/// leave nothing: no reply was given, and the question stays open on its todo.
fn history_wanted(request: &AskRequest, result: &ChannelResult) -> bool {
    let nothing_asked = request.r#async || request.todo_question.is_some();
    !(nothing_asked && result.action == ChannelAction::Cancel)
}

/// 渠道 id → 赢家端展示名（按界面语言）。
pub(crate) fn display_name(id: &str, lang: Lang) -> String {
    match id {
        "popup" => i18n::tr(lang, "channel.sourcePopup").to_string(),
        "telegram" => i18n::tr(lang, "channel.sourceTelegram").to_string(),
        "dingding" => i18n::tr(lang, "channel.sourceDingTalk").to_string(),
        "feishu" => i18n::tr(lang, "channel.sourceFeishu").to_string(),
        "slack" => i18n::tr(lang, "channel.sourceSlack").to_string(),
        "ios" => i18n::tr(lang, "channel.sourceIos").to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channels::ConversationOrigin;
    use crate::models::{MessagePrompt, Question, QuestionAnswer};

    #[test]
    fn a_cancelled_note_or_todo_question_leaves_no_history() {
        let ordinary = AskRequest::new(MessagePrompt::default(), vec![], false);
        let mut note = ordinary.clone();
        note.r#async = true;
        let mut card = ordinary.clone();
        card.todo_question = Some(crate::models::TodoQuestionRef {
            todo_id: "todo-1".into(),
            item_id: "item-1".into(),
        });
        let cancel = ChannelResult::cancel("popup");
        let mut sent = cancel.clone();
        sent.action = ChannelAction::Send;

        assert!(
            history_wanted(&ordinary, &cancel),
            "a cancelled question is an entry too"
        );
        assert!(!history_wanted(&note, &cancel));
        assert!(!history_wanted(&card, &cancel));
        for request in [&ordinary, &note, &card] {
            assert!(history_wanted(request, &sent));
        }
    }

    struct InterruptChannel {
        id: &'static str,
        interrupted: Arc<AtomicBool>,
    }

    impl Channel for InterruptChannel {
        fn id(&self) -> &str {
            self.id
        }

        fn start(
            &self,
            _request: &AskRequest,
            _origin: &ConversationOrigin,
            _sink: Arc<Coordinator>,
        ) {
        }

        fn interrupt(&self, _reason: &Interruption) {
            self.interrupted.store(true, Ordering::SeqCst);
        }
    }

    fn coordinator() -> Arc<Coordinator> {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        Coordinator::new_ipc(
            AskRequest::new(
                MessagePrompt::new("context".into(), Vec::new()),
                vec![Question::new("question".into(), Vec::new())],
                true,
            ),
            Lang::En,
            tx,
            "/project".into(),
            "Codex".into(),
            HistoryBinding {
                agent_kind: Some("codex".into()),
                agent_session_id: Some("session-1".into()),
                mcp_instance_id: Some("instance-1".into()),
            },
            true,
        )
    }

    /// The same coordinator, but it never records reply history: a test that cancels or submits
    /// would otherwise append to the developer's real `~/.askhuman/history.jsonl`.
    fn coordinator_without_history() -> Arc<Coordinator> {
        let mut coordinator = coordinator();
        Arc::get_mut(&mut coordinator)
            .unwrap()
            .record_history_enabled = false;
        coordinator
    }

    #[tokio::test]
    async fn submission_acknowledgement_identifies_the_first_winner() {
        let mut coordinator = coordinator();
        Arc::get_mut(&mut coordinator)
            .unwrap()
            .record_history_enabled = false;
        assert!(coordinator.try_submit(ChannelResult::cancel("popup")));
        assert!(!coordinator.try_submit(ChannelResult::cancel("feishu")));
        assert_eq!(coordinator.winner_channel_id().as_deref(), Some("popup"));
    }

    #[test]
    fn history_entry_preserves_exact_agent_and_mcp_binding() {
        let coordinator = coordinator();
        let request = coordinator.inner.lock().unwrap().request.clone();
        let result = ChannelResult {
            action: ChannelAction::Send,
            answers: vec![QuestionAnswer {
                selected_options: vec!["Yes".into()],
                user_input: Some("details".into()),
                images: Vec::new(),
                files: vec!["/tmp/file.txt".into()],
                todo_ids: Vec::new(),
            }],
            source_channel_id: "popup".into(),
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            interjections: Vec::new(),
        };
        coordinator.set_asked_at_ms(100);
        let entry = coordinator.history_entry(
            &request,
            &result,
            &[vec!["/tmp/image.png".into()]],
            Vec::new(),
            123,
            None,
        );
        assert_eq!(entry.timestamp_ms, 123);
        assert_eq!(entry.asked_at_ms, Some(100));
        assert_eq!(entry.agent_kind.as_deref(), Some("codex"));
        assert_eq!(entry.agent_session_id.as_deref(), Some("session-1"));
        assert_eq!(entry.mcp_instance_id.as_deref(), Some("instance-1"));
        assert_eq!(entry.answers[0].selected_options, ["Yes"]);
        assert_eq!(entry.answers[0].images, ["/tmp/image.png"]);
        assert_eq!(entry.answers[0].files, ["/tmp/file.txt"]);

        coordinator.set_agent_kind("cursor".into());
        let updated = coordinator.history_entry(&request, &result, &[], Vec::new(), 124, None);
        assert_eq!(updated.agent_kind.as_deref(), Some("cursor"));
        assert_eq!(updated.agent_session_id.as_deref(), Some("session-1"));
    }

    #[test]
    fn cancelled_history_entry_keeps_binding_but_never_answers() {
        let coordinator = coordinator();
        let request = coordinator.inner.lock().unwrap().request.clone();
        let mut result = ChannelResult::cancel("popup");
        result.answers.push(QuestionAnswer::default());
        let entry = coordinator.history_entry(&request, &result, &[], Vec::new(), 123, None);
        assert_eq!(entry.action, ChannelAction::Cancel);
        assert!(entry.answers.is_empty());
        assert_eq!(entry.agent_session_id.as_deref(), Some("session-1"));
        assert_eq!(entry.mcp_instance_id.as_deref(), Some("instance-1"));
    }

    #[tokio::test]
    async fn caller_cancellation_waits_for_im_finalizers_but_not_popup() {
        let coordinator = coordinator_without_history();
        let popup_interrupted = Arc::new(AtomicBool::new(false));
        let im_interrupted = Arc::new(AtomicBool::new(false));
        coordinator.register(Arc::new(InterruptChannel {
            id: "popup",
            interrupted: popup_interrupted.clone(),
        }));
        coordinator.register(Arc::new(InterruptChannel {
            id: "feishu",
            interrupted: im_interrupted.clone(),
        }));

        coordinator.cancel_request("Caller".into(), "caller");

        assert!(popup_interrupted.load(Ordering::SeqCst));
        assert!(im_interrupted.load(Ordering::SeqCst));
        assert_eq!(coordinator.pending.load(Ordering::SeqCst), 1);
        coordinator.notify_finalized();
        assert!(coordinator.wait_for_finalizers().await);
    }

    /// Notes the order of what happens to it in a shared trace.
    struct TracingChannel {
        id: &'static str,
        trace: Arc<Mutex<Vec<String>>>,
    }

    impl TracingChannel {
        fn note(&self, what: &str) {
            self.trace
                .lock()
                .unwrap()
                .push(format!("{what}:{}", self.id));
        }
    }

    impl Channel for TracingChannel {
        fn id(&self) -> &str {
            self.id
        }

        fn start(
            &self,
            _request: &AskRequest,
            _origin: &ConversationOrigin,
            _sink: Arc<Coordinator>,
        ) {
        }

        fn interrupt(&self, _reason: &Interruption) {
            self.note("interrupt");
        }

        fn interrupt_abandoned(&self, _reason: &Interruption) {
            self.note("abandoned");
        }
    }

    /// Spec popup-draft-on-cancel D4: the cancel entry is in the history before any channel hears
    /// of the cancellation, because the popup host attaches the user's draft to that entry the
    /// moment the cancellation reaches it. Every channel is told it was an abandonment.
    #[tokio::test]
    async fn an_abandoned_request_is_recorded_before_its_channels_hear_of_it() {
        let coordinator = coordinator_without_history();
        let trace = Arc::new(Mutex::new(Vec::new()));
        *coordinator.trace.lock().unwrap() = Some(trace.clone());
        for id in ["popup", "feishu"] {
            coordinator.register(Arc::new(TracingChannel {
                id,
                trace: trace.clone(),
            }));
        }

        coordinator.cancel_request("Caller".into(), "caller");

        assert_eq!(
            trace.lock().unwrap().as_slice(),
            ["history", "abandoned:popup", "abandoned:feishu"]
        );
    }

    /// Notes whether the coordinator already counted as finalizing when the channel heard of an
    /// abandonment.
    struct FinalizingProbe {
        id: &'static str,
        coordinator: std::sync::Weak<Coordinator>,
        seen: Arc<Mutex<Vec<(String, bool)>>>,
    }

    impl Channel for FinalizingProbe {
        fn id(&self) -> &str {
            self.id
        }

        fn start(
            &self,
            _request: &AskRequest,
            _origin: &ConversationOrigin,
            _sink: Arc<Coordinator>,
        ) {
        }

        fn interrupt(&self, _reason: &Interruption) {}

        fn interrupt_abandoned(&self, _reason: &Interruption) {
            let finalizing = self.coordinator.upgrade().unwrap().is_finalizing();
            self.seen
                .lock()
                .unwrap()
                .push((self.id.to_string(), finalizing));
        }
    }

    /// A caller that went away ends the request like any other first terminal, so the daemon stops
    /// counting it as in flight (popup host table, coalescing, update handoff). It only does so once
    /// every channel has heard of it: the popup host table is pruned on this flag, and what the
    /// table then tells the host (`Cancel` without `keep_draft`) must not overtake the popup
    /// channel's own `Cancel` that keeps the draft (spec `popup-draft-on-cancel` D4).
    #[tokio::test]
    async fn a_caller_cancellation_is_finalizing_once_every_channel_has_heard_of_it() {
        let coordinator = coordinator_without_history();
        let seen = Arc::new(Mutex::new(Vec::new()));
        for id in ["popup", "feishu"] {
            coordinator.register(Arc::new(FinalizingProbe {
                id,
                coordinator: Arc::downgrade(&coordinator),
                seen: seen.clone(),
            }));
        }
        assert!(!coordinator.is_finalizing());

        coordinator.cancel_request("Caller".into(), "caller");

        assert_eq!(
            seen.lock().unwrap().as_slice(),
            [("popup".to_string(), false), ("feishu".to_string(), false)],
            "no channel hears of the cancellation after the request counts as ended"
        );
        assert!(coordinator.is_finalizing());
        // A second cancellation changes nothing.
        coordinator.cancel_request("Caller".into(), "caller");
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    /// A person's decision is not an abandonment: the channels that lost the race are interrupted
    /// the ordinary way, so the popup never keeps a draft for a card the user answered elsewhere.
    #[tokio::test]
    async fn a_decision_by_a_person_interrupts_the_other_channels_the_ordinary_way() {
        let coordinator = coordinator_without_history();
        let trace = Arc::new(Mutex::new(Vec::new()));
        for id in ["popup", "feishu"] {
            coordinator.register(Arc::new(TracingChannel {
                id,
                trace: trace.clone(),
            }));
        }

        assert!(coordinator.try_submit(ChannelResult::cancel("popup")));

        assert_eq!(trace.lock().unwrap().as_slice(), ["interrupt:feishu"]);
        coordinator.notify_finalized();
        assert!(coordinator.wait_for_finalizers().await);
    }

    /// Coordinator whose rendered outcomes are observable and which never touches reply history
    /// (`record_history_enabled = false`, so these tests cannot pollute `~/.askhuman`).
    fn observable_coordinator() -> (
        Arc<Coordinator>,
        tokio::sync::mpsc::UnboundedReceiver<RenderOutcome>,
    ) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let coordinator = Coordinator::new_ipc(
            AskRequest::new(
                MessagePrompt::new("context".into(), Vec::new()),
                vec![Question::new("question".into(), Vec::new())],
                true,
            ),
            Lang::En,
            tx,
            "/project".into(),
            "Codex".into(),
            HistoryBinding::default(),
            false,
        );
        (coordinator, rx)
    }

    fn surface(id: &'static str) -> (Arc<dyn Channel>, Arc<AtomicBool>) {
        let interrupted = Arc::new(AtomicBool::new(false));
        let channel: Arc<dyn Channel> = Arc::new(InterruptChannel {
            id,
            interrupted: interrupted.clone(),
        });
        (channel, interrupted)
    }

    #[test]
    fn losing_one_surface_keeps_the_request_waiting_on_the_others() {
        let (coordinator, mut rx) = observable_coordinator();
        let (popup, popup_interrupted) = surface("popup");
        let (feishu, _) = surface("feishu");
        coordinator.register(popup);
        coordinator.register(feishu);
        coordinator.mark_surfaces_settled();

        coordinator.surface_lost("popup", "popup closed unexpectedly");

        assert!(!coordinator.has_channel("popup"));
        assert!(coordinator.has_channel("feishu"));
        assert!(!coordinator.is_finalizing());
        assert!(rx.try_recv().is_err(), "no outcome while a surface remains");
        // A lost surface is not a loser to interrupt or wait for later.
        coordinator.cancel_request("Caller".into(), "caller");
        assert!(!popup_interrupted.load(Ordering::SeqCst));
        assert_eq!(coordinator.pending.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn losing_the_last_surface_fails_with_exit_3_and_a_reason_instead_of_hanging() {
        let (coordinator, mut rx) = observable_coordinator();
        let (popup, _) = surface("popup");
        let (feishu, _) = surface("feishu");
        coordinator.register(popup);
        coordinator.register(feishu);
        coordinator.mark_surfaces_settled();

        coordinator.surface_lost("feishu", "connection closed");
        assert!(rx.try_recv().is_err());
        coordinator.surface_lost(
            "popup",
            "popup closed unexpectedly before an answer was given",
        );

        let outcome = rx.try_recv().expect("last surface gone → terminal outcome");
        assert_eq!(outcome.exit_code, super::super::EXIT_NO_CHANNEL);
        assert!(outcome.stdout.is_empty());
        let stderr = outcome.stderr.expect("stderr explains the failure");
        assert!(
            stderr.contains("popup: popup closed unexpectedly"),
            "{stderr}"
        );
        assert!(stderr.contains("nobody answered"), "{stderr}");
        assert!(coordinator.is_finalizing());
        assert!(!coordinator.answered(), "never enters the replay cache");
        // Terminal: a late answer or cancel changes nothing.
        coordinator.submit(ChannelResult::cancel("popup"));
        assert!(rx.try_recv().is_err());
    }

    /// A coordinator for a request that does (or does not) offer notes on the message.
    fn coordinator_for_notes(
        annotatable: bool,
    ) -> (
        Arc<Coordinator>,
        tokio::sync::mpsc::UnboundedReceiver<RenderOutcome>,
    ) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut request = AskRequest::new(
            MessagePrompt::new("context".into(), Vec::new()),
            vec![Question::new("question".into(), Vec::new())],
            true,
        );
        request.annotatable = annotatable;
        let coordinator = Coordinator::new_ipc(
            request,
            Lang::En,
            tx,
            "/project".into(),
            "Codex".into(),
            HistoryBinding::default(),
            false,
        );
        (coordinator, rx)
    }

    fn note(quote: &str, text: &str) -> crate::annotations::UserAnnotation {
        crate::annotations::UserAnnotation {
            quote: quote.into(),
            note: text.into(),
        }
    }

    fn answer_with_notes(
        action: ChannelAction,
        annotations: Vec<crate::annotations::UserAnnotation>,
    ) -> ChannelResult {
        ChannelResult {
            action,
            answers: vec![QuestionAnswer::default()],
            source_channel_id: "popup".into(),
            annotations,
            attachment_annotations: Vec::new(),
            interjections: Vec::new(),
        }
    }

    #[test]
    fn restoring_an_ordinary_answer_never_steals_a_concurrent_claim() {
        let message = |text: &str| Interjection {
            message: text.to_owned(),
            ..Default::default()
        };
        for legacy in [false, true] {
            let restored = SavedInterjections {
                ids: vec!["busy".into(), "cleaned".into(), "live".into()],
                legacy,
            };
            let snapshot = crate::agents::interject::AnswerSnapshot {
                entries: vec![("live".into(), message("current"))],
                blocked_ids: ["busy".into()].into(),
                ..Default::default()
            };
            let (claimed, messages) = restored.restore(
                vec![message("taken"), message("legacy"), message("old")],
                snapshot,
            );
            assert_eq!(claimed, ["live"]);
            let text: Vec<_> = messages.into_iter().map(|item| item.message).collect();
            if legacy {
                assert_eq!(text, ["legacy", "current"]);
            } else {
                assert_eq!(text, ["current"]);
            }
        }
    }

    #[test]
    fn a_reply_without_the_queue_preserves_literal_markers_files_and_notes() {
        use crate::models::OutputFormat;

        for format in [OutputFormat::Text, OutputFormat::Json] {
            let mut request = AskRequest::new(
                MessagePrompt::default(),
                vec![Question::new("Continue?".into(), vec![])],
                true,
            );
            request.output_format = format;
            let mut result = answer_with_notes(ChannelAction::Send, vec![note("quote", "keep me")]);
            result.answers[0].user_input = Some("literal\n[user_interjection]\nmy answer".into());
            result.answers[0].files.push("/tmp/answer.txt".into());
            let ordinary =
                crate::app::render_result(&request, &mut result, None, Lang::En, false, None);
            assert!(ordinary.without_queue.is_none());
            for message in ["numbered", "ordinary companion"] {
                result.interjections.push(Interjection {
                    message: message.into(),
                    ..Default::default()
                });
            }
            let rendered =
                crate::app::render_result(&request, &mut result, None, Lang::En, true, None);
            assert!(rendered.outcome.stdout.contains("numbered"));
            assert!(rendered.outcome.stdout.contains("ordinary companion"));
            assert_eq!(result.interjections.len(), 2);
            let plain = rendered.without_queue.unwrap();
            assert_eq!(plain.stdout, ordinary.outcome.stdout);
            assert!(plain.stdout.contains("[user_interjection]"));
            assert!(plain.stdout.contains("keep me"));
            assert!(plain.stdout.contains("/tmp/answer.txt"));
            assert_eq!(plain.exit_code, 0);
            assert!(plain.stderr.is_none());
        }
    }

    #[test]
    fn whats_next_recomputes_end_approval_without_the_queue() {
        let mut request = AskRequest::new(
            MessagePrompt::default(),
            vec![Question::new(
                "Next?".into(),
                vec![crate::models::OptionItem::new("End", false)],
            )],
            true,
        );
        request.whats_next = true;
        let mut result = answer_with_notes(ChannelAction::Send, vec![]);
        result.answers[0].selected_options.push("End".into());
        result.interjections.push(Interjection {
            message: "numbered".into(),
            ..Default::default()
        });
        let rendered = crate::app::render_result(&request, &mut result, None, Lang::En, true, None);
        assert_eq!(rendered.outcome.stdout, "[user_interjection]\nnumbered");
        assert_eq!(
            rendered.without_queue.unwrap().stdout,
            "[selected_options]\nEnd"
        );
    }

    #[tokio::test]
    async fn notes_are_cleaned_once_where_the_answer_wins_and_reach_the_output() {
        let (coordinator, mut rx) = coordinator_for_notes(true);
        assert!(coordinator.try_submit(answer_with_notes(
            ChannelAction::Send,
            vec![
                note("  a \n b ", " why? "),
                note("", "no quote"),
                note("no note", "  "),
            ],
        )));
        let outcome = rx.recv().await.expect("the answer is rendered");
        // Only the notes: neither "unanswered" nor "cancelled", and cleaned (one line, trimmed).
        assert_eq!(outcome.stdout, "[user_annotations]\n> a b\nwhy?");
        assert_eq!(outcome.exit_code, 0);
    }

    #[tokio::test]
    async fn notes_on_a_request_that_offered_none_are_dropped_at_the_winner() {
        let (coordinator, mut rx) = coordinator_for_notes(false);
        assert!(coordinator.try_submit(answer_with_notes(
            ChannelAction::Send,
            vec![note("passage", "a note")],
        )));
        let outcome = rx.recv().await.expect("the answer is rendered");
        assert!(
            !outcome.stdout.contains("[user_annotations]"),
            "{}",
            outcome.stdout
        );
        assert!(outcome.stdout.starts_with("[status]\n"));
    }

    #[tokio::test]
    async fn a_cancellation_never_carries_notes() {
        let (coordinator, mut rx) = coordinator_for_notes(true);
        assert!(coordinator.try_submit(answer_with_notes(
            ChannelAction::Cancel,
            vec![note("passage", "a note")],
        )));
        let outcome = rx.recv().await.expect("the cancellation is rendered");
        assert!(outcome.stdout.starts_with("[status]\n"));
        assert!(!outcome.stdout.contains("[user_annotations]"));
    }

    #[test]
    fn history_entry_keeps_the_cleaned_notes_whole() {
        let coordinator = coordinator();
        let request = coordinator.inner.lock().unwrap().request.clone();
        let long = "字".repeat(500);
        let result = answer_with_notes(ChannelAction::Send, vec![note(&long, "kept")]);
        let entry = coordinator.history_entry(&request, &result, &[vec![]], Vec::new(), 1, None);
        assert_eq!(entry.annotations.len(), 1);
        // The history keeps the stored quote; only the text block and show-last shorten it.
        assert_eq!(entry.annotations[0].quote.chars().count(), 500);
        let cancelled = coordinator.history_entry(
            &request,
            &ChannelResult::cancel("popup"),
            &[],
            Vec::new(),
            2,
            None,
        );
        assert!(cancelled.annotations.is_empty());
    }

    #[test]
    fn away_report_reaches_history_from_its_request() {
        let coordinator = coordinator();
        let mut request = coordinator.inner.lock().unwrap().request.clone();
        request.r#async = true;
        let result = answer_with_notes(ChannelAction::Send, Vec::new());
        let ordinary = coordinator.history_entry(&request, &result, &[], Vec::new(), 1, None);
        assert!(!ordinary.away_report);
        request.away_report = true;
        let report = coordinator.history_entry(&request, &result, &[], Vec::new(), 1, None);
        assert!(report.away_report);
    }

    #[test]
    fn handled_note_history_preserves_acknowledgements_and_both_delivery_routes() {
        use crate::history::{NoteDelivery, NoteReply};
        let coordinator = coordinator();
        let mut request = coordinator.inner.lock().unwrap().request.clone();
        request.r#async = true;
        let result = answer_with_notes(ChannelAction::Send, Vec::new());
        let ack = coordinator.history_entry(&request, &result, &[], Vec::new(), 1, None);
        assert!(ack.r#async);
        let wire = serde_json::to_value(ack).unwrap();
        assert_eq!(wire["async"], true);
        assert!(wire.get("noteReply").is_none());

        for (delivery, wire_delivery) in [
            (NoteDelivery::Interject, "interject"),
            (NoteDelivery::Wake, "wake"),
        ] {
            let reply = NoteReply {
                delivery,
                text: "Could you explain?".into(),
                attachments: vec![crate::models::FileAttachment {
                    path: "/tmp/detail.txt".into(),
                    name: "detail.txt".into(),
                    size: 8,
                    is_image: false,
                }],
                annotations: vec![note("original passage", "why?")],
            };
            let entry = coordinator.history_entry(
                &request,
                &result,
                &[],
                Vec::new(),
                1,
                Some(reply.clone()),
            );
            let wire = serde_json::to_value(&entry).unwrap();
            assert_eq!(wire["noteReply"]["delivery"], wire_delivery);
            assert_eq!(
                wire["noteReply"]["attachments"][0]["path"],
                "/tmp/detail.txt"
            );
            assert_eq!(wire["noteReply"]["annotations"][0]["note"], "why?");
            let back: crate::history::HistoryEntry = serde_json::from_value(wire).unwrap();
            assert_eq!(back.note_reply, Some(reply));
        }
    }

    fn recoverable_pair(
        dir: &std::path::Path,
        is_note: bool,
    ) -> (Arc<Coordinator>, Arc<Coordinator>) {
        use crate::daemon::recovery::{Call, Request, RequestContext, Store, Task};

        let path = dir.join("recovery.sqlite3");
        let call = Call::new();
        let task = serde_json::from_value(serde_json::json!({
            "message": { "text": "Original note" },
            "questions": [],
            "isMarkdown": false, "source": "test", "lang": "en", "async": is_note
        }))
        .unwrap();
        let saved = Request {
            id: call.id.clone(),
            task: Task::Ask(Box::new(task)),
            show: None,
            created_at_ms: 1,
        };
        let store = Arc::new(Store::open(&path).unwrap());
        store.accept(&saved, &call, "test-hash").unwrap();
        let coordinator = coordinator_without_history();
        let restored = coordinator_without_history();
        for (holder, store, replay) in [
            (&coordinator, store, false),
            (&restored, Arc::new(Store::open(&path).unwrap()), true),
        ] {
            let mut inner = holder.inner.lock().unwrap();
            inner.request.r#async = is_note;
            inner.request.recovery = Some(RequestContext::new(store, saved.id.clone(), replay));
        }
        (coordinator, restored)
    }

    #[tokio::test]
    async fn device_attribution_survives_recovery_without_changing_request_ownership() {
        use crate::daemon::recovery::Receipt;
        use crate::history::{is_own, WinnerDevice};
        use crate::ios::store::JournalResult;

        for (id, kind, platform) in [
            ("phone-a", "phone", Some("android")),
            ("phone-b", "phone", Some("ios")),
            ("mac:peer", "mac", None),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (original, restored) = recoverable_pair(dir.path(), false);
            let receipt = Receipt {
                phone_id: id.into(),
                winner_device: Some(WinnerDevice {
                    kind: kind.into(),
                    name: "Sample device".into(),
                    platform: platform.map(str::to_owned),
                }),
                client_msg_id: "answer".into(),
                hash: "test-hash".into(),
                result: JournalResult {
                    msg_type: "answer.ack".into(),
                    body: serde_json::json!({"status": "accepted"}),
                },
                at_ms: 1,
            };
            let mut result = answer_with_notes(ChannelAction::Send, Vec::new());
            result.source_channel_id = "ios".into();
            assert!(original.try_submit_identified(result.clone(), &receipt, None, None));
            assert!(restored.restore_answer().unwrap());
            for coordinator in [original, restored] {
                let request = coordinator.inner.lock().unwrap().request.clone();
                let entry = coordinator.history_entry(&request, &result, &[], vec![], 123, None);
                assert!(is_own(&entry));
                assert_eq!(coordinator.mac_winner.load(Ordering::SeqCst), kind == "mac");
                assert_eq!(entry.winner_device, receipt.winner_device);
                assert_eq!(
                    entry.device_name.as_deref(),
                    platform.map(|_| "Sample device")
                );
                assert_eq!(entry.platform.as_deref(), platform);
            }
        }
    }

    #[tokio::test]
    async fn restoring_a_note_decision_keeps_the_routed_reply_for_history() {
        use crate::history::{NoteDelivery, NoteReply};

        let dir = tempfile::tempdir().unwrap();
        let (coordinator, restored) = recoverable_pair(dir.path(), true);
        let reply = NoteReply {
            delivery: NoteDelivery::Wake,
            text: "follow-up".into(),
            attachments: Vec::new(),
            annotations: vec![note("Original note", "why?")],
        };
        assert!(coordinator.try_submit_note(
            answer_with_notes(ChannelAction::Send, Vec::new()),
            None,
            Some(reply.clone()),
        ));
        assert!(restored.restore_answer().unwrap());
        let accepted = restored.result.lock().unwrap();
        assert_eq!(accepted.as_ref().unwrap().note_reply, Some(reply));
    }

    #[test]
    fn surfaces_lost_before_attach_finished_do_not_fail_early() {
        let (coordinator, mut rx) = observable_coordinator();
        let (popup, _) = surface("popup");
        coordinator.register(popup);
        // Popup could not be spawned while IM routers are still connecting.
        coordinator.surface_lost("popup", "failed to spawn popup");
        assert!(rx.try_recv().is_err(), "attach not settled yet");
        assert!(!coordinator.is_finalizing());

        let (slack, _) = surface("slack");
        coordinator.register(slack);
        coordinator.mark_surfaces_settled();
        assert!(rx.try_recv().is_err(), "slack keeps the request alive");
    }

    #[test]
    fn settling_with_no_surface_at_all_fails_immediately() {
        let (coordinator, mut rx) = observable_coordinator();
        let (popup, _) = surface("popup");
        coordinator.register(popup);
        coordinator.surface_lost("popup", "popup disabled or no display available");
        coordinator.mark_surfaces_settled();
        let outcome = rx.try_recv().expect("nothing attached → fail fast");
        assert_eq!(outcome.exit_code, super::super::EXIT_NO_CHANNEL);
        assert!(outcome
            .stderr
            .as_deref()
            .unwrap_or_default()
            .contains("popup disabled or no display available"));
    }

    #[test]
    fn unknown_or_repeated_surface_ids_are_ignored() {
        let (coordinator, mut rx) = observable_coordinator();
        let (popup, _) = surface("popup");
        coordinator.register(popup);
        coordinator.mark_surfaces_settled();
        coordinator.surface_lost("telegram", "never attached");
        assert!(coordinator.has_channel("popup"));
        assert!(rx.try_recv().is_err());
        coordinator.surface_lost("popup", "first");
        let first = rx.try_recv().expect("popup was the last surface");
        assert!(first.stderr.unwrap_or_default().contains("popup: first"));
        coordinator.surface_lost("popup", "second");
        assert!(
            rx.try_recv().is_err(),
            "already terminal; no second outcome"
        );
    }
    #[tokio::test]
    async fn a_losing_answer_cannot_replace_the_winning_directive() {
        let (coordinator, _rx) = observable_coordinator();
        let directive = crate::daemon::away::Directive {
            kind: crate::daemon::away::DirectiveKind::Away,
            scope: crate::daemon::away::Scope::Global,
            note: Some("the winner".into()),
        };
        assert!(coordinator.try_submit_with_directive(
            ChannelResult {
                action: ChannelAction::Send,
                source_channel_id: "ios".into(),
                answers: Vec::new(),
                annotations: Vec::new(),
                attachment_annotations: Vec::new(),
                interjections: Vec::new(),
            },
            Some(directive.clone())
        ));
        assert!(!coordinator.try_submit_with_directive(ChannelResult::cancel("popup"), None));
        assert_eq!(coordinator.take_directive(), Some(directive));
    }

    #[tokio::test]
    async fn wait_for_finalizers_wakes_immediately_on_notify() {
        let (coordinator, _rx) = observable_coordinator();
        coordinator.pending.store(1, Ordering::SeqCst);
        let c = coordinator.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(5)).await;
            c.notify_finalized();
        });
        let start = std::time::Instant::now();
        assert!(coordinator.wait_for_finalizers().await);
        // Must wake via Notify well under the previous 50ms polling step.
        assert!(
            start.elapsed() < Duration::from_millis(45),
            "elapsed={:?}",
            start.elapsed()
        );
    }
}
