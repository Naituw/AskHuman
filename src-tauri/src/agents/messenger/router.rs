use super::types::*;
use crate::agents::{interject::InterjectStore, AgentKind};
use std::future::Future;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Transport {
    CodexDesktop,
    CursorDesktop,
    AntigravityApp,
    DshHost,
    PiControl,
    Rex,
    Lossless,
    Deny,
}

use Transport::*;

const ADAPTERS: &[Transport] = &[
    CodexDesktop,
    CursorDesktop,
    AntigravityApp,
    DshHost,
    PiControl,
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
        request: &MessageRequest,
        queue: &InterjectStore,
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
            CodexDesktop => "codexDesktop",
            CursorDesktop => "cursorDesktop",
            AntigravityApp => "antigravityApp",
            DshHost => "dshHost",
            PiControl => "piControl",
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
            CodexDesktop => kind == Codex && (target.legacy_desktop || (wake && target.native)),
            CursorDesktop => kind == Cursor && wake && target.native,
            AntigravityApp => kind == Antigravity && wake && target.native,
            DshHost => kind == Dsh && wake && target.native,
            PiControl => kind == Pi && wake && target.native,
            Rex => {
                target.rex
                    && (target.state == EffectiveState::Idle
                        || (target.state == EffectiveState::Parked && kind == Antigravity))
            }
            Lossless | Deny => !wake && self == Self::hook(kind),
        }
    }

    async fn deliver<F: Future<Output = AdapterResult>>(
        self,
        request: &MessageRequest,
        queue: &InterjectStore,
        immediate: &mut impl FnMut(Self) -> F,
    ) -> AdapterResult {
        match self.send_hook(request, queue) {
            Some(outcome) => AdapterResult::Final(outcome),
            None => immediate(self).await,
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
            Err(error) => DeliveryOutcome::Rejected {
                reason: format!("queue: {error:#}"),
            },
        }
    }
}

/// Capabilities resolved from one registry snapshot. Only the daemon probes live transports.
pub(crate) struct AgentMessenger {
    pub kind: AgentKind,
    pub state: EffectiveState,
    pub legacy_desktop: bool,
    pub native: bool,
    pub rex: bool,
    pub pending: bool,
    pub unavailable: &'static str,
}

impl AgentMessenger {
    fn plan(&self, sender: &Sender) -> impl Iterator<Item = Transport> + '_ {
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

    /// Only a definite non-submission permits the next adapter to run.
    pub async fn send<F: Future<Output = AdapterResult>>(
        &self,
        request: &MessageRequest,
        queue: &InterjectStore,
        mut immediate: impl FnMut(Transport) -> F,
    ) -> DeliveryOutcome {
        // Replacing an existing draft edits the queue in place, even if a visible
        // transport became available since the window opened. Clearing never wakes a turn.
        if request.queue_mode == QueueMode::ReplaceOrdinary
            && matches!(request.sender, Sender::Human { .. })
            && ((request.text.trim().is_empty() && request.attachments.is_empty())
                || queue.ordinary_count(&request.session_id) > 0)
        {
            return Transport::hook(self.kind).enqueue(request, queue);
        }
        if self.state.wakes() && !request.allow_wake {
            return DeliveryOutcome::rejected("notWorking");
        }
        let mut reason = None;
        for adapter in self.plan(&request.sender) {
            let tier = adapter.tier();
            let transport = adapter.name();
            return match adapter.deliver(request, queue, &mut immediate).await {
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
            native: true,
            legacy_desktop: kind == AgentKind::Codex,
            rex: matches!(
                kind,
                AgentKind::Claude | AgentKind::Grok | AgentKind::Antigravity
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
                    (Parked, Antigravity) => Some(Rex),
                    (_, Codex) => Some(CodexDesktop),
                    (Working | Parked, _) => Some(hook),
                    (_, Pi) => Some(PiControl),
                    (_, Cursor) => Some(CursorDesktop),
                    (_, Dsh) => Some(DshHost),
                    (_, Antigravity) => Some(AntigravityApp),
                    (Idle, Claude | Grok) => Some(Rex),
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
                                tier: adapter.tier(),
                                transport: adapter.name(),
                                started_control: None,
                            }))
                        })
                        .await;
                    match result {
                        DeliveryOutcome::HookQueued { tier, pending } => {
                            assert_eq!(pending, 1);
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

    #[tokio::test]
    async fn only_proven_non_submission_falls_back() {
        let target = target(AgentKind::Antigravity, EffectiveState::Parked);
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
                    assert_eq!(adapter, Rex);
                    std::future::ready(result.take().unwrap())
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
            assert_eq!(queue.pending_count("s"), usize::from(fallback));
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
}
