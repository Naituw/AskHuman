//! Inspecting an Agent's Rex terminal block and delivering messages to it.
//!
//! An Agent that runs in a Rex block can take a new message or a mid-turn steer at its
//! input box. [`engine`] checks when it is safe to type, [`adapters`] read each Agent's layout
//! and choose its submit key, [`block`] drives the terminal and [`screen`] reads its screen.
//!
//! Rex runs on macOS only: elsewhere nothing is offered, and what talks to the terminal is unused.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

mod adapters;
mod block;
mod engine;
mod screen;
#[cfg(test)]
mod testkit;

#[cfg(target_os = "macos")]
pub(crate) use block::RexBlock;
#[cfg(test)]
pub(crate) use engine::DraftFate;
pub(crate) use engine::{sanitize, DeliveryMode, Outcome, Reason};

use crate::agents::AgentKind;
use std::collections::HashSet;
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrustScreenStatus {
    /// The pane shows this Agent's workspace trust dialog.
    WaitingTrust { reason: &'static str },
    /// The screen was readable and did not match a trust dialog.
    NotWaitingTrust,
    /// Rex or the pane screen could not be read.
    Unavailable,
}

pub(crate) async fn inspect_for_trust_known(
    kind: AgentKind,
    rex: &crate::agents::registry::OwnedRexBlock,
) -> TrustScreenStatus {
    #[cfg(test)]
    if let Some(status) = fake::take_trust_inspection(kind, &rex.block_id) {
        return status;
    }
    #[cfg(target_os = "macos")]
    {
        let Ok(block) = RexBlock::from_known(
            rex.server.clone(),
            rex.session_id.clone(),
            rex.block_id.clone(),
        ) else {
            return TrustScreenStatus::Unavailable;
        };
        inspect_for_trust(kind, &block).await
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (kind, rex);
        TrustScreenStatus::Unavailable
    }
}

#[cfg(target_os = "macos")]
pub(crate) async fn inspect_for_trust(kind: AgentKind, block: &RexBlock) -> TrustScreenStatus {
    engine::inspect_for_trust_with(kind, block).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CloseScreenStatus {
    /// The foreground Agent has a complete, idle, empty prompt and no stashed draft.
    Ready,
    /// This Agent has no Rex TUI adapter. The caller still checks Rex focus.
    NoAdapter,
    /// The screen or its ownership could not be proven safe for closing.
    Defer(&'static str),
}

/// Inspect an owned block without typing. The caller checks session ownership and Rex focus.
#[cfg(target_os = "macos")]
pub(crate) async fn inspect_for_close(
    kind: AgentKind,
    pid: Option<u32>,
    block: &RexBlock,
) -> CloseScreenStatus {
    engine::inspect_for_close_with(kind, pid, block).await
}

/// Whether messages can be typed into the terminal of an Agent of this kind, once the terminal
/// is known to be a Rex block.
pub(crate) fn supports(kind: AgentKind) -> bool {
    adapters::adapter_for(kind).is_some()
}

/// Whether a message to an Agent could be typed into its terminal: it runs in a Rex block of this
/// Mac, of a kind that is supported. A cheap look at what is already known; whether the terminal
/// is ready is only found out when the message is typed.
pub(crate) fn offered(kind: AgentKind, terminal: Option<&str>, pid: Option<u32>) -> bool {
    supports(kind) && terminal == Some("rex") && pid.is_some() && rex_available()
}

/// Whether Rex can be driven on this Mac. A test never reaches a real Rex, or depends on whether
/// the machine has one: it answers for Rex with [`fake`].
fn rex_available() -> bool {
    #[cfg(test)]
    {
        fake::installed()
    }
    #[cfg(not(test))]
    {
        cfg!(any(target_os = "macos", target_os = "linux"))
            && crate::integrations::rex::is_available()
    }
}

/// The Agents a message is being typed to, by process. Two messages for one terminal would mix.
static IN_FLIGHT: Mutex<Option<HashSet<u32>>> = Mutex::new(None);

struct Claim(u32);

impl Claim {
    fn take(pid: u32) -> Option<Claim> {
        let mut slot = IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        slot.get_or_insert_with(HashSet::new)
            .insert(pid)
            .then_some(Claim(pid))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut slot = IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(set) = slot.as_mut() {
            set.remove(&self.0);
        }
    }
}

/// Types `text` into the Rex block of the Agent `pid`. The caller must authorise submission
/// immediately before the keypress (see [`engine::deliver_with`]).
pub(crate) async fn deliver(
    kind: AgentKind,
    pid: u32,
    text: &str,
    mode: DeliveryMode,
    before_enter: impl FnOnce() -> bool,
) -> Outcome {
    #[cfg(test)]
    let before_enter = match fake::take(pid, text, mode) {
        Ok(script) => return fake::play(script, before_enter),
        Err(()) => before_enter,
    };
    let Some(adapter) = adapters::adapter_for(kind) else {
        return Outcome::NotSent(Reason::Unavailable);
    };
    let Some(_claim) = Claim::take(pid) else {
        eprintln!("[rex-terminal] not sent (terminalNotReady): another message is being typed");
        return Outcome::NotSent(Reason::NotReady);
    };
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        match block::RexBlock::locate(pid).await {
            Ok(block) => {
                engine::deliver_with(
                    &block,
                    adapter,
                    pid,
                    text,
                    mode,
                    &engine::Timing::live(),
                    before_enter,
                )
                .await
            }
            Err(error) => {
                eprintln!("[rex-terminal] not sent (terminalUnavailable): {error}");
                Outcome::NotSent(Reason::Unavailable)
            }
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (adapter, text, mode, before_enter);
        Outcome::NotSent(Reason::Unavailable)
    }
}

/// A stand-in for every Rex terminal, for the tests of what sits around this module. It lives on
/// the thread that installs it, which is where an async test runs everything it awaits.
#[cfg(test)]
pub(crate) mod fake {
    use super::{AgentKind, DeliveryMode, Outcome, TrustScreenStatus};
    use std::cell::RefCell;

    /// What a message typed to the stand-in is told, and what the Agent does when Enter is pressed.
    pub(crate) struct Script {
        pub outcome: Outcome,
        /// Runs while the message is typed, before the caller is asked about Enter: what the
        /// person at the keyboard does at the same time.
        pub while_typing: Option<Box<dyn FnOnce()>>,
        /// Runs when the stand-in presses Enter: the Agent's hook announcing the turn.
        pub on_enter: Option<Box<dyn FnOnce()>>,
    }

    impl Script {
        pub(crate) fn new(outcome: Outcome) -> Self {
            Script {
                outcome,
                while_typing: None,
                on_enter: None,
            }
        }

        pub(crate) fn on_enter(mut self, hook: impl FnOnce() + 'static) -> Self {
            self.on_enter = Some(Box::new(hook));
            self
        }

        pub(crate) fn while_typing(mut self, hook: impl FnOnce() + 'static) -> Self {
            self.while_typing = Some(Box::new(hook));
            self
        }
    }

    /// One message that was typed.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) struct Typed {
        pub pid: u32,
        pub text: String,
        pub mode: DeliveryMode,
        /// Whether the caller let Enter be pressed.
        pub entered: bool,
    }

    thread_local! {
        static TRUST: RefCell<Option<(AgentKind, String, TrustScreenStatus)>> = const { RefCell::new(None) };
        static SCRIPT: RefCell<Option<Script>> = const { RefCell::new(None) };
        static INSTALLED: RefCell<bool> = const { RefCell::new(false) };
        static TYPED: RefCell<Vec<Typed>> = const { RefCell::new(Vec::new()) };
    }

    /// Override the next inspection of this Agent's block on this thread.
    pub(crate) fn set_trust_inspection(kind: AgentKind, block_id: &str, status: TrustScreenStatus) {
        TRUST.with(|slot| *slot.borrow_mut() = Some((kind, block_id.into(), status)));
    }

    pub(super) fn take_trust_inspection(
        kind: AgentKind,
        block_id: &str,
    ) -> Option<TrustScreenStatus> {
        TRUST.with(|slot| {
            let mut slot = slot.borrow_mut();
            let (expected, id, _) = slot.as_ref()?;
            if *expected == kind && id == block_id {
                slot.take().map(|(_, _, status)| status)
            } else {
                None
            }
        })
    }

    /// Removes the stand-in when it goes out of scope.
    pub(crate) struct Installed;

    /// Makes Rex available on this thread; the next message typed gets `script`.
    pub(crate) fn install(script: Option<Script>) -> Installed {
        INSTALLED.with(|installed| *installed.borrow_mut() = true);
        SCRIPT.with(|slot| *slot.borrow_mut() = script);
        TYPED.with(|typed| typed.borrow_mut().clear());
        Installed
    }

    impl Installed {
        /// Queues the answer for the next message.
        pub(crate) fn script(&self, script: Script) {
            SCRIPT.with(|slot| *slot.borrow_mut() = Some(script));
        }

        /// Every message that was typed since the stand-in was installed.
        pub(crate) fn typed(&self) -> Vec<Typed> {
            TYPED.with(|typed| typed.borrow().clone())
        }
    }

    impl Drop for Installed {
        fn drop(&mut self) {
            INSTALLED.with(|installed| *installed.borrow_mut() = false);
            SCRIPT.with(|slot| *slot.borrow_mut() = None);
        }
    }

    pub(super) fn installed() -> bool {
        INSTALLED.with(|installed| *installed.borrow())
    }

    /// The script for a message, `Err` when no stand-in is installed on this thread.
    pub(super) fn take(pid: u32, text: &str, mode: DeliveryMode) -> Result<Script, ()> {
        if !installed() {
            return Err(());
        }
        TYPED.with(|typed| {
            typed.borrow_mut().push(Typed {
                pid,
                text: text.into(),
                mode,
                entered: false,
            })
        });
        Ok(SCRIPT
            .with(|slot| slot.borrow_mut().take())
            .expect("the test queued no answer for this message"))
    }

    /// What the real protocol does: ask before Enter, and let the Agent react to it.
    pub(super) fn play(script: Script, before_enter: impl FnOnce() -> bool) -> Outcome {
        match script.outcome {
            Outcome::Submitted { .. } | Outcome::Unknown => {
                if let Some(while_typing) = script.while_typing {
                    while_typing();
                }
                if !before_enter() {
                    return Outcome::NotSent(super::Reason::NotReady);
                }
                TYPED.with(|typed| {
                    if let Some(last) = typed.borrow_mut().last_mut() {
                        last.entered = true;
                    }
                });
                if let Some(on_enter) = script.on_enter {
                    on_enter();
                }
                script.outcome
            }
            other => other,
        }
    }
}
