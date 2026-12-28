use super::types::*;
use crate::agents::{interject::InterjectStore, AgentKind};
use std::future::Future;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Transport {
    DshHost,
    PiControl,
    AntigravityLs,
    CodexCli,
    CodexDesktop,
    GrokRpc,
    CursorDesktop,
    AntigravityApp,
    Rex,
    Lossless,
    Deny,
}

use Transport::*;

const ADAPTERS: &[Transport] = &[
    DshHost,
    PiControl,
    AntigravityLs,
    CodexCli,
    CodexDesktop,
    GrokRpc,
    CursorDesktop,
    AntigravityApp,
    Rex,
    Lossless,
    Deny,
];

pub(crate) trait DeliveryAdapter: Copy {
    fn tier(self) -> DeliveryTier;
    fn name(self) -> &'static str;
    fn supports(self, target: &AgentMessenger) -> bool;
    async fn deliver<F: Future<Output = AdapterResult>>(
        self,
        hook: impl FnOnce(Self) -> DeliveryOutcome,
        immediate: &mut impl FnMut(Self) -> F,
    ) -> AdapterResult;
}

impl DeliveryAdapter for Transport {
    fn tier(self) -> DeliveryTier {
        match self {
            Rex => DeliveryTier::RexTerminal,
            Lossless => DeliveryTier::LosslessHook,
            Deny => DeliveryTier::HookDeny,
            _ => DeliveryTier::NativeProtocol,
        }
    }

    fn name(self) -> &'static str {
        match self {
            DshHost => "dshHost",
            PiControl => "piControl",
            AntigravityLs => "antigravityLs",
            CodexCli => "codexCli",
            CodexDesktop => "codexDesktop",
            GrokRpc => "grokRpc",
            CursorDesktop => "cursorDesktop",
            AntigravityApp => "antigravityApp",
            Rex => "rexTerminal",
            Lossless => "losslessHook",
            Deny => "hookDeny",
        }
    }

    fn supports(self, target: &AgentMessenger) -> bool {
        use AgentKind::*;
        let kind = target.kind;
        let wake = target.state.wakes();
        match self {
            DshHost => kind == Dsh && ((wake && target.dsh_send) || (!wake && target.dsh_steer)),
            PiControl => kind == Pi && (target.pi_host || (wake && target.pi_legacy_idle)),
            AntigravityLs => kind == Antigravity && target.antigravity_ls,
            CodexCli => {
                kind == Codex
                    && target.codex_cli
                    && !target.legacy_desktop
                    && matches!(target.state, EffectiveState::Working | EffectiveState::Idle)
            }
            CodexDesktop => kind == Codex && (target.legacy_desktop || (wake && target.native)),
            GrokRpc => {
                kind == Grok
                    && target.grok_rpc
                    && matches!(target.state, EffectiveState::Working | EffectiveState::Idle)
            }
            CursorDesktop => kind == Cursor && wake && target.native,
            AntigravityApp => kind == Antigravity && wake && target.native,
            Rex => {
                target.rex
                    && match target.state {
                        EffectiveState::Idle => true,
                        EffectiveState::Parked => kind == Antigravity,
                        EffectiveState::Working => {
                            matches!(kind, Claude | Grok | Antigravity | Codex)
                        }
                        EffectiveState::WaitingHuman | EffectiveState::Ended => false,
                    }
            }
            Lossless | Deny => !wake && !target.silent && self == Self::hook(kind),
        }
    }

    async fn deliver<F: Future<Output = AdapterResult>>(
        self,
        hook: impl FnOnce(Self) -> DeliveryOutcome,
        immediate: &mut impl FnMut(Self) -> F,
    ) -> AdapterResult {
        match self {
            Lossless | Deny => AdapterResult::Final(hook(self)),
            _ => immediate(self).await,
        }
    }
}

impl Transport {
    pub fn hook(kind: AgentKind) -> Self {
        use AgentKind::*;
        match kind {
            Claude | Codex | Grok | Antigravity => Lossless,
            Cursor | Pi | Dsh => Deny,
        }
    }

    /// Synchronous callers can commit an already selected hook before returning a receipt.
    pub fn send_hook(
        self,
        request: &MessageRequest,
        queue: &InterjectStore,
    ) -> Option<DeliveryOutcome> {
        if !matches!(self, Lossless | Deny) {
            return None;
        }
        Some(self.enqueue(request, queue))
    }

    fn enqueue(self, request: &MessageRequest, queue: &InterjectStore) -> DeliveryOutcome {
        match queue.enqueue(request) {
            Ok(pending) => DeliveryOutcome::HookQueued {
                tier: self.tier(),
                pending,
            },
            Err(crate::agents::interject::EnqueueError::QueueChanged) => {
                DeliveryOutcome::rejected("queueChanged")
            }
            Err(crate::agents::interject::EnqueueError::Io(error)) => DeliveryOutcome::Rejected {
                reason: format!("queue: {error:#}"),
            },
        }
    }
}

/// Capabilities resolved from one registry snapshot. Only the daemon probes live transports.
pub(crate) struct AgentMessenger {
    pub kind: AgentKind,
    pub state: EffectiveState,
    pub silent: bool,
    pub legacy_desktop: bool,
    /// The existing desktop chat or sidecar can start a turn.
    pub native: bool,
    pub dsh_send: bool,
    pub dsh_steer: bool,
    pub pi_host: bool,
    pub pi_legacy_idle: bool,
    pub antigravity_ls: bool,
    pub codex_cli: bool,
    pub codex_host: Option<crate::agents::codex_cli::Hosted>,
    pub grok_rpc: bool,
    pub rex: bool,
    pub pending: bool,
    pub unavailable: &'static str,
}

impl AgentMessenger {
    pub(crate) fn plan(&self, sender: &Sender) -> impl Iterator<Item = Transport> + '_ {
        let hooks_only = sender.is_notice()
            || self.state == EffectiveState::WaitingHuman
            || (self.kind == AgentKind::Cursor && !self.state.wakes());
        ADAPTERS.iter().copied().filter(move |adapter| {
            let hook = matches!(adapter, Lossless | Deny);
            (hook || !(hooks_only || self.pending)) && adapter.supports(self)
        })
    }

    pub fn can_send(&self, sender: &Sender) -> Result<Transport, &'static str> {
        self.plan(sender).next().ok_or(if self.pending {
            "controlStarting"
        } else {
            self.unavailable
        })
    }

    #[cfg(test)]
    pub async fn send<F: Future<Output = AdapterResult>>(
        &self,
        request: &MessageRequest,
        queue: &InterjectStore,
        immediate: impl FnMut(Transport) -> F,
    ) -> DeliveryOutcome {
        self.send_with_hook_guard(request, queue, || Ok(()), immediate)
            .await
    }

    /// Only a definite non-submission permits the next adapter to run.
    pub async fn send_with_hook_guard<F: Future<Output = AdapterResult>>(
        &self,
        request: &MessageRequest,
        queue: &InterjectStore,
        hook_guard: impl Fn() -> Result<(), &'static str>,
        mut immediate: impl FnMut(Transport) -> F,
    ) -> DeliveryOutcome {
        // Replacing an existing draft edits the queue in place, even if a visible
        // transport became available since the window opened. Clearing never wakes a turn.
        if request.queue_mode != QueueMode::Append && matches!(request.sender, Sender::Human { .. })
        {
            let empty = request.text.trim().is_empty() && request.attachments.is_empty();
            if empty
                || request.expected_queue_revision.is_some()
                || match request.queue_mode {
                    QueueMode::ReplaceOrdinary => queue.ordinary_count(&request.session_id) > 0,
                    QueueMode::ReplacePlainOrdinary => {
                        queue.editable_plain_count(&request.session_id) > 0
                    }
                    QueueMode::Append => false,
                }
            {
                if !empty && self.silent {
                    return DeliveryOutcome::rejected(self.unavailable);
                }
                return Transport::hook(self.kind).enqueue(request, queue);
            }
        }
        if self.state.wakes() && !request.allow_wake {
            return DeliveryOutcome::rejected("notWorking");
        }
        let hook = |adapter: Transport| match hook_guard() {
            Ok(()) => adapter.enqueue(request, queue),
            Err(reason) => DeliveryOutcome::rejected(reason),
        };
        let mut reason = None;
        for adapter in self.plan(&request.sender) {
            if !request.allow_hook && matches!(adapter, Lossless | Deny) {
                continue;
            }
            let tier = adapter.tier();
            let transport = adapter.name();
            return match adapter.deliver(hook, &mut immediate).await {
                AdapterResult::NotSent(error) => {
                    reason = Some(error);
                    continue;
                }
                AdapterResult::Leftover => DeliveryOutcome::rejected("terminalLeftover"),
                AdapterResult::Unknown => DeliveryOutcome::Unknown { tier, transport },
                AdapterResult::Final(outcome) => outcome,
            };
        }
        DeliveryOutcome::rejected(reason.as_deref().unwrap_or(if self.pending {
            "controlStarting"
        } else {
            self.unavailable
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::interject::PollOutcome;
    use std::cell::Cell;

    fn target(kind: AgentKind, state: EffectiveState) -> AgentMessenger {
        AgentMessenger {
            kind,
            state,
            silent: false,
            native: true,
            legacy_desktop: false,
            dsh_send: true,
            dsh_steer: true,
            pi_host: true,
            pi_legacy_idle: true,
            antigravity_ls: true,
            codex_cli: true,
            codex_host: None,
            grok_rpc: true,
            rex: matches!(
                kind,
                AgentKind::Claude | AgentKind::Grok | AgentKind::Antigravity | AgentKind::Codex
            ),
            pending: false,
            unavailable: "idleUnsupported",
        }
    }

    #[test]
    fn waiting_takes_priority_over_parked_and_lifecycle() {
        assert_eq!(
            EffectiveState::resolve("idle", true, true),
            EffectiveState::WaitingHuman
        );
        assert_eq!(
            EffectiveState::resolve("working", false, true),
            EffectiveState::Parked
        );
        assert_eq!(
            EffectiveState::resolve("ended", false, false),
            EffectiveState::Ended
        );
    }

    #[tokio::test]
    async fn advertised_and_executed_routes_match_for_every_family_and_state() {
        use AgentKind::*;
        use EffectiveState::*;
        for kind in AgentKind::ALL {
            let hook = match kind {
                Cursor | Pi | Dsh => Deny,
                _ => Lossless,
            };
            for state in [Working, Parked, WaitingHuman, Idle, Ended] {
                let target = target(kind, state);
                let expected = match (state, kind) {
                    (WaitingHuman, _) => Some(hook),
                    (_, Dsh) => Some(DshHost),
                    (_, Pi) => Some(PiControl),
                    (_, Antigravity) => Some(AntigravityLs),
                    (Working | Idle, Codex) => Some(CodexCli),
                    (Working | Idle, Grok) => Some(GrokRpc),
                    (Working | Idle, Claude) => Some(Rex),
                    (Working | Parked, _) => Some(hook),
                    (Ended, Codex) => Some(CodexDesktop),
                    (_, Cursor) => Some(CursorDesktop),
                    (Ended, Claude | Grok) => None,
                };
                for sender in [
                    Sender::human("console"),
                    Sender::Agent {
                        from_kind: Claude,
                        from_session_id: "abcdef123456".into(),
                        from_title: Some("Build".into()),
                    },
                    Sender::SystemNotice {
                        code: "unmute".into(),
                    },
                ] {
                    let queue = InterjectStore::new();
                    let expected = if sender.is_notice() {
                        (!state.wakes()).then_some(hook)
                    } else {
                        expected
                    };
                    assert_eq!(
                        target.can_send(&sender).ok(),
                        expected,
                        "{kind:?} {state:?} {sender:?}"
                    );
                    let request = MessageRequest::new(kind, "s", sender, "text", vec![]);
                    let result = target
                        .send(&request, &queue, |adapter| {
                            assert_eq!(Some(adapter), expected);
                            std::future::ready(AdapterResult::Final(DeliveryOutcome::Delivered {
                                woke: state.wakes(),
                                tier: adapter.tier(),
                                transport: adapter.name(),
                                started_control: None,
                            }))
                        })
                        .await;
                    match result {
                        DeliveryOutcome::HookQueued { tier, pending } => {
                            assert_eq!(pending, usize::from(!request.sender.is_notice()));
                            assert_eq!(tier, expected.unwrap().tier());
                            let PollOutcome::Message { delivery, .. } = queue.poll("s") else {
                                panic!()
                            };
                            assert_eq!(delivery.text, request.attributed_text());
                        }
                        DeliveryOutcome::Delivered { tier, .. } => {
                            assert_eq!(tier, expected.unwrap().tier())
                        }
                        DeliveryOutcome::Rejected { .. } => assert!(expected.is_none()),
                        _ => panic!("unexpected result {result:?}"),
                    }
                }
            }
        }
    }

    #[test]
    fn send_and_steer_capabilities_are_independent() {
        use AgentKind::*;
        use EffectiveState::*;
        let plan =
            |target: &AgentMessenger| target.plan(&Sender::human("console")).collect::<Vec<_>>();
        let mut dsh = target(Dsh, Working);
        dsh.dsh_steer = false;
        assert_eq!(plan(&dsh), [Deny]);
        dsh.state = Idle;
        assert_eq!(plan(&dsh), [DshHost]);
        dsh.dsh_send = false;
        dsh.dsh_steer = true;
        assert!(plan(&dsh).is_empty());
        let mut pi = target(Pi, Working);
        pi.pi_host = false;
        assert_eq!(plan(&pi), [Deny]);
        pi.state = Idle;
        assert_eq!(plan(&pi), [PiControl]);
        pi.pi_legacy_idle = false;
        assert!(plan(&pi).is_empty());
        let mut codex = target(Codex, Working);
        codex.legacy_desktop = true;
        codex.rex = false;
        assert_eq!(plan(&codex), [CodexDesktop, Lossless]);
        codex.state = Idle;
        assert_eq!(plan(&codex), [CodexDesktop]);
    }

    #[tokio::test]
    async fn native_fallback_order_stops_at_the_first_uncertain_submission() {
        use AgentKind::*;
        use EffectiveState::*;
        for (kind, state, plan) in [
            (Claude, Working, vec![Rex, Lossless]),
            (Claude, Idle, vec![Rex]),
            (Dsh, Working, vec![DshHost, Deny]),
            (Pi, Working, vec![PiControl, Deny]),
            (Antigravity, Working, vec![AntigravityLs, Rex, Lossless]),
            (Antigravity, Parked, vec![AntigravityLs, Rex, Lossless]),
            (Antigravity, Idle, vec![AntigravityLs, AntigravityApp, Rex]),
            (Antigravity, Ended, vec![AntigravityLs, AntigravityApp]),
            (Codex, Working, vec![CodexCli, Rex, Lossless]),
            (Codex, Idle, vec![CodexCli, CodexDesktop, Rex]),
            (Grok, Working, vec![GrokRpc, Rex, Lossless]),
            (Grok, Idle, vec![GrokRpc, Rex]),
        ] {
            let target = target(kind, state);
            let req = MessageRequest::new(kind, "s", Sender::human("console"), "hello", vec![]);
            assert_eq!(target.plan(&req.sender).collect::<Vec<_>>(), plan);
            for unknown in [false, true] {
                let queue = InterjectStore::new();
                let mut tried = Vec::new();
                let outcome = target
                    .send(&req, &queue, |adapter| {
                        tried.push(adapter);
                        std::future::ready(if unknown {
                            AdapterResult::Unknown
                        } else {
                            AdapterResult::NotSent("nativeUnavailable".into())
                        })
                    })
                    .await;
                if unknown {
                    assert_eq!(tried, [plan[0]]);
                    assert_eq!(
                        outcome,
                        DeliveryOutcome::Unknown {
                            tier: plan[0].tier(),
                            transport: plan[0].name(),
                        }
                    );
                    assert_eq!(queue.pending_count("s"), 0);
                } else {
                    let hook = !state.wakes();
                    assert_eq!(tried, plan[..plan.len() - usize::from(hook)]);
                    assert_eq!(queue.pending_count("s"), usize::from(hook));
                    assert_eq!(matches!(outcome, DeliveryOutcome::HookQueued { .. }), hook);
                }
            }
        }
    }

    #[tokio::test]
    async fn only_proven_non_submission_falls_back() {
        use AgentKind::*;
        use EffectiveState::*;
        for (kind, state) in [
            (Antigravity, Parked),
            (Antigravity, Working),
            (Claude, Working),
            (Codex, Working),
            (Grok, Working),
        ] {
            let target = target(kind, state);
            for result in [
                AdapterResult::NotSent("terminalDraft".into()),
                AdapterResult::Unknown,
                AdapterResult::Leftover,
            ] {
                let queue = InterjectStore::new();
                let request =
                    MessageRequest::new(target.kind, "s", Sender::human("console"), "text", vec![]);
                let fallback = matches!(result, AdapterResult::NotSent(_));
                let result = Cell::new(Some(result));
                let delivery = target
                    .send(&request, &queue, |adapter| {
                        std::future::ready(if adapter == Rex {
                            result.take().unwrap()
                        } else {
                            AdapterResult::NotSent("nativeUnavailable".into())
                        })
                    })
                    .await;
                assert_eq!(
                    matches!(
                        delivery,
                        DeliveryOutcome::HookQueued {
                            tier: DeliveryTier::LosslessHook,
                            ..
                        }
                    ),
                    fallback
                );
                assert!(result.take().is_none());
                assert_eq!(queue.pending_count("s"), usize::from(fallback));
            }
        }
    }

    #[tokio::test]
    async fn guarded_edits_never_wake_an_idle_agent_or_overwrite_a_changed_queue() {
        let target = target(AgentKind::Codex, EffectiveState::Idle);
        for mode in [QueueMode::ReplaceOrdinary, QueueMode::ReplacePlainOrdinary] {
            let queue = InterjectStore::new();
            queue.append("s", "draft", vec![], None);
            let mut edit =
                MessageRequest::new(target.kind, "s", Sender::human("console"), "edited", vec![]);
            edit.queue_mode = mode;
            edit.expected_queue_revision = Some(queue.view_with_revision("s", true).3);
            queue.poll("s");
            for text in ["", "refilled"] {
                if !text.is_empty() {
                    queue.append("s", text, vec![], None);
                }
                let outcome = target
                    .send(&edit, &queue, |_| async { panic!("unexpected wake") })
                    .await;
                assert!(
                    matches!(outcome, DeliveryOutcome::Rejected {reason} if reason == "queueChanged")
                );
                assert_eq!(queue.full_text("s"), text);
            }
            edit.expected_queue_revision = Some(queue.view_plain_editable("s").2);
            queue.append("s", "concurrent", vec![], None);
            edit.text.clear();
            let outcome = target
                .send(&edit, &queue, |_| async { panic!("unexpected wake") })
                .await;
            assert!(
                matches!(outcome, DeliveryOutcome::Rejected {reason} if reason == "queueChanged")
            );
            assert_eq!(queue.pending_count("s"), 2);
        }
    }

    #[tokio::test]
    async fn replacing_a_queue_draft_never_sends_a_second_copy_to_a_visible_transport() {
        let queue = InterjectStore::new();
        queue.append("s", "first", vec![], None);
        let target = target(AgentKind::Codex, EffectiveState::Working);
        let mut edit =
            MessageRequest::new(target.kind, "s", Sender::human("console"), "edited", vec![]);
        edit.queue_mode = QueueMode::ReplaceOrdinary;
        let outcome = target
            .send(&edit, &queue, |_| async { panic!("must edit in place") })
            .await;
        assert!(matches!(
            outcome,
            DeliveryOutcome::HookQueued { pending: 1, .. }
        ));
        assert_eq!(queue.full_text("s"), "edited");
        let mut clear = MessageRequest::new(target.kind, "s", Sender::human("console"), "", vec![]);
        clear.queue_mode = QueueMode::ReplaceOrdinary;
        target
            .send(&clear, &queue, |_| async { panic!("clearing cannot send") })
            .await;
        assert_eq!(queue.pending_count("s"), 0);
    }

    #[tokio::test]
    async fn silent_working_sessions_never_offer_or_fall_back_to_hooks() {
        use AgentKind::*;
        for (kind, visible) in [
            (Cursor, None),
            (Claude, Some(Rex)),
            (Grok, Some(GrokRpc)),
            (Antigravity, Some(AntigravityLs)),
        ] {
            let mut target = target(kind, EffectiveState::Working);
            target.silent = true;
            target.rex = false;
            target.grok_rpc = false;
            target.antigravity_ls = false;
            let request = MessageRequest::new(kind, "s", Sender::human("console"), "hello", vec![]);
            assert!(target.can_send(&request.sender).is_err());
            let Some(visible) = visible else { continue };
            target.rex = visible == Rex;
            target.grok_rpc = visible == GrokRpc;
            target.antigravity_ls = visible == AntigravityLs;
            assert_eq!(target.can_send(&request.sender), Ok(visible));
            let queue = InterjectStore::new();
            let outcome = target
                .send(&request, &queue, |adapter| {
                    assert_eq!(adapter, visible);
                    std::future::ready(AdapterResult::NotSent("nativeUnavailable".into()))
                })
                .await;
            assert_eq!(outcome, DeliveryOutcome::rejected("nativeUnavailable"));
            assert_eq!(queue.pending_count("s"), 0);
        }
        // A pre-upgrade queued draft on a silent session can still be cleared, but cannot be
        // replaced with a new hook-only message — even when a visible native adapter exists.
        let mut pi = target(Pi, EffectiveState::Working);
        pi.silent = true;
        pi.pi_host = true;
        let queue = InterjectStore::new();
        queue.submit("s", "stale draft", vec![]);
        let mut replace =
            MessageRequest::new(Pi, "s", Sender::human("interject"), "updated", vec![]);
        replace.queue_mode = QueueMode::ReplaceOrdinary;
        let refused = pi
            .send(&replace, &queue, |_| {
                panic!("silent draft replacement must not invoke native adapter");
                #[allow(unreachable_code)]
                std::future::ready(AdapterResult::Unknown)
            })
            .await;
        assert!(matches!(refused, DeliveryOutcome::Rejected { .. }));
        assert_eq!(queue.full_text("s"), "stale draft");
        let mut clear = MessageRequest::new(Pi, "s", Sender::human("interject"), "", vec![]);
        clear.queue_mode = QueueMode::ReplaceOrdinary;
        let cleared = pi
            .send(&clear, &queue, |_| {
                panic!("clearing a draft must not invoke native adapter");
                #[allow(unreachable_code)]
                std::future::ready(AdapterResult::Unknown)
            })
            .await;
        assert!(matches!(
            cleared,
            DeliveryOutcome::HookQueued { pending: 0, .. }
        ));
        assert_eq!(queue.pending_count("s"), 0);
    }

    #[test]
    fn a_working_cursor_never_uses_a_visible_transport() {
        let mut target = target(AgentKind::Cursor, EffectiveState::Working);
        target.rex = true;
        assert_eq!(
            target.plan(&Sender::human("console")).collect::<Vec<_>>(),
            [Deny]
        );
    }

    #[test]
    fn visible_messages_keep_human_text_raw_and_identify_other_agents() {
        let mut request = MessageRequest::new(
            AgentKind::Pi,
            "s",
            Sender::human("console"),
            "hello",
            vec![],
        );
        assert_eq!(request.visible_text(), "hello");
        request.sender = Sender::Agent {
            from_kind: AgentKind::Codex,
            from_session_id: "123456789".into(),
            from_title: Some("Build".into()),
        };
        assert_eq!(
            request.visible_text(),
            "[Message from Agent codex:12345678 (Build)]\nhello"
        );
        let queue = InterjectStore::new();
        queue.enqueue(&request).unwrap();
        assert_eq!(queue.full_text("s"), "");
        let PollOutcome::Message { delivery, .. } = queue.poll_for_stop("s") else {
            panic!()
        };
        assert_eq!(
            crate::prompts::interject_lossless_context(&delivery.interjections()),
            request.visible_text()
        );
    }

    #[tokio::test]
    async fn parked_immediate_wake_uses_visible_transport_and_skips_hook_fallback() {
        let mut parked = target(AgentKind::Antigravity, EffectiveState::Parked);
        let queue = InterjectStore::new();
        let mut request = MessageRequest::new(
            AgentKind::Antigravity,
            "s",
            Sender::Agent {
                from_kind: AgentKind::Codex,
                from_session_id: "child-1".into(),
                from_title: None,
            },
            "[AskHuman Inbox] 1 pending",
            vec![],
        );
        request.allow_hook = false;

        let mut tried = Vec::new();
        let outcome = parked
            .send(&request, &queue, |adapter| {
                tried.push(adapter);
                std::future::ready(AdapterResult::NotSent("nativeUnavailable".into()))
            })
            .await;
        assert_eq!(tried, [AntigravityLs, Rex]);
        assert_eq!(outcome, DeliveryOutcome::rejected("nativeUnavailable"));
        assert_eq!(queue.pending_count("s"), 0);

        parked.antigravity_ls = false;
        parked.rex = false;
        let unavailable = parked
            .send(&request, &queue, |_| {
                panic!("no immediate transport should run");
                #[allow(unreachable_code)]
                std::future::ready(AdapterResult::Unknown)
            })
            .await;
        assert_eq!(unavailable, DeliveryOutcome::rejected("idleUnsupported"));
        assert_eq!(queue.pending_count("s"), 0);
    }
}
