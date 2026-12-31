//! Typing a message into an Agent that runs in a Rex block, and submitting it.
//!
//! The terminal belongs to the person at the keyboard, and what is typed into it cannot be taken
//! back, so everything here fails closed: each step has to be seen on the screen before the next
//! is taken, and a step that cannot be confirmed ends the delivery with the terminal as it was.
//! The protocol:
//!
//! 1. The text is cleaned and checked before the terminal is touched at all.
//! 2. The program in the foreground must be the Agent the message is for, in raw input mode with
//!    bracketed paste on, and its reported status must allow this delivery mode.
//! 3. The screen must settle on an input box that the Agent's adapter reads, with no modal.
//! 4. A draft in the box is never typed over: it is put aside with the Agent's own stash, or the
//!    delivery stops.
//! 5. The message is pasted in one piece and must show up in the box exactly. Anything else is
//!    taken back, if it is exactly ours, or left alone.
//! 6. The final read verifies the paste and selects the submit key. Submission is never retried.
//! 7. A draft that was put aside is brought back.

use super::adapters::{
    self, adapter_for, is_folded_paste, Adapter, Busy, Drafts, NotReady, Prompt, Reading,
};
use super::block::{Block, IoError, ProcessInfo, Status};
use super::screen::Screen;
use super::{CloseScreenStatus, TrustScreenStatus};
use crate::agents::AgentKind;
use std::time::Duration;
use tokio::time::Instant;

/// The longest message that is typed. Longer ones fold into a placeholder in some Agents and
/// scroll out of sight in others, and a message that cannot be seen cannot be checked.
pub(crate) const MAX_CHARS: usize = 8_000;

/// Text of more than this is not taken back with Backspace: it may have been folded, and the
/// number of presses that removes a fold is not known.
const MAX_TAKE_BACK_CHARS: usize = 2_000;

/// A text this short is never accepted as the folded form of a paste.
const MIN_FOLDED_CHARS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeliveryMode {
    Idle,
    Parked,
    WorkingSteer,
    WorkingSteerNoWake,
}

impl DeliveryMode {
    pub(crate) fn steering(self) -> bool {
        matches!(self, Self::WorkingSteer | Self::WorkingSteerNoWake)
    }
}

/// Why nothing was typed. The code goes to the sender; the person at the keyboard sees nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reason {
    /// The terminal could not be reached or is not the Agent's.
    Unavailable,
    /// The Agent is not waiting for a message right now.
    NotReady,
    NotWorking,
    /// There is a draft in the box that must not be touched.
    Draft,
    /// The message itself cannot be typed safely.
    RefusedText,
}

impl Reason {
    pub fn code(self) -> &'static str {
        match self {
            Reason::Unavailable => "terminalUnavailable",
            Reason::NotReady => "terminalNotReady",
            Reason::NotWorking => "notWorking",
            Reason::Draft => "terminalDraft",
            Reason::RefusedText => "terminalRefusedText",
        }
    }
}

/// What became of a draft that was put aside to make room for the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DraftFate {
    /// There was no draft.
    None,
    /// It is back in the box.
    Restored,
    /// It is still in the Agent's stash, where the person can bring it back.
    Parked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The submit key was pressed with exactly the message in the box.
    Submitted { draft: DraftFate },
    /// Nothing of ours is in the terminal.
    NotSent(Reason),
    /// The message is in the box and the submit key was not pressed.
    Left,
    /// The submit key may or may not have been pressed.
    Unknown,
}

/// How long each wait may take.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Timing {
    /// Between two looks at the screen.
    pub step: Duration,
    /// The screen has to stop changing within this.
    pub settle: Duration,
    /// Typed text has to show up within this.
    pub show: Duration,
    /// A draft that was put aside has this long to come back after submission.
    pub restore: Duration,
}

impl Timing {
    pub fn live() -> Self {
        Timing {
            step: Duration::from_millis(120),
            settle: Duration::from_millis(2500),
            show: Duration::from_millis(3000),
            restore: Duration::from_millis(3000),
        }
    }

    #[cfg(test)]
    pub fn fast() -> Self {
        Timing {
            step: Duration::from_millis(1),
            settle: Duration::from_millis(80),
            show: Duration::from_millis(80),
            restore: Duration::from_millis(80),
        }
    }
}

/// The message as it will be typed: line ends are `\n`, control characters (an Escape could end
/// the paste early) are gone, and so is the blank space around it.
pub(crate) fn sanitize(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\n' | '\u{2028}' | '\u{2029}' => out.push('\n'),
            '\t' => out.push_str("    "),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    let out = out.trim().to_string();
    (!out.is_empty()).then_some(out)
}

/// Text without any blank: the Agent wraps and re-flows what is pasted, and only the characters
/// have to be the same.
fn squash(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Whether the box shows the message that was pasted.
fn shows(ours: &str, prompt: &Prompt) -> bool {
    let want = squash(ours);
    let got = squash(&prompt.text);
    if got == want {
        return true;
    }
    // A long paste is held by the Agent and shown as one placeholder.
    if is_folded_paste(&prompt.text) {
        return ours.chars().count() >= MIN_FOLDED_CHARS || ours.lines().count() >= 3;
    }
    // A box that scrolls shows the end of the text.
    !prompt.complete && got.chars().count() >= want.chars().count().min(40) && want.ends_with(&got)
}

fn veto(statuses: &[Status], pid: u32, mode: DeliveryMode) -> Option<&'static str> {
    statuses
        .iter()
        .filter(|status| status.owner_pid == Some(pid))
        .find_map(|status| match status.state.as_str() {
            "blocked" => Some("the Agent reports that it waits for an answer"),
            "working" if mode == DeliveryMode::Idle => Some("the Agent reports that it is working"),
            _ => None,
        })
}

fn stop(reason: Reason, why: impl std::fmt::Display) -> Outcome {
    // Never the message: only what was found.
    eprintln!("[rex-terminal] not sent ({}): {why}", reason.code());
    Outcome::NotSent(reason)
}

fn io(error: IoError) -> Outcome {
    stop(Reason::Unavailable, error)
}

/// What the adapter made of a settled screen.
enum Seen {
    Reading(Reading),
    NotReady(NotReady),
}

async fn read_screen<B: Block>(block: &B) -> Result<Screen, IoError> {
    let rows = block.rows().await?;
    let vt = block.dump().await?;
    Screen::parse(&vt, rows).map_err(|e| IoError::new(e.to_string()))
}

/// Inspect one snapshot without waiting for the prompt to settle.
pub(super) async fn inspect_for_trust_with<B: Block>(
    kind: AgentKind,
    block: &B,
) -> TrustScreenStatus {
    let Ok(screen) = read_screen(block).await else {
        return TrustScreenStatus::Unavailable;
    };
    match adapters::detect_trust_dialog(kind, &screen) {
        Some(matched) => TrustScreenStatus::WaitingTrust {
            reason: matched.reason,
        },
        None => TrustScreenStatus::NotWaitingTrust,
    }
}

/// Looks at the terminal until what matters of the screen (the input box, the footer and the
/// cursor) is the same in two looks in a row. Anything else on the screen may keep moving.
async fn observe<B: Block>(
    block: &B,
    adapter: &dyn Adapter,
    timing: &Timing,
) -> Result<Seen, IoError> {
    let deadline = Instant::now() + timing.settle;
    let mut previous = None;
    loop {
        let screen = read_screen(block).await?;
        let read = adapter.read(&screen);
        let key = (read.clone(), screen.cursor);
        if previous.as_ref() == Some(&key) {
            return Ok(match read {
                Ok(reading) => Seen::Reading(reading),
                Err(not_ready) => Seen::NotReady(not_ready),
            });
        }
        previous = Some(key);
        if Instant::now() >= deadline {
            return Ok(Seen::NotReady(NotReady("the screen does not settle")));
        }
        tokio::time::sleep(timing.step).await;
    }
}

type Refusal = (Reason, &'static str);

/// A steer can use an active input box. A wake needs a quiet one, even when parked.
async fn ready_box<B: Block>(
    block: &B,
    adapter: &dyn Adapter,
    mode: DeliveryMode,
    timing: &Timing,
) -> Result<Result<(Prompt, Option<Busy>), Refusal>, IoError> {
    Ok(match observe(block, adapter, timing).await? {
        Seen::Reading(Reading { prompt, busy }) => match busy {
            Some(Busy::Modal(why)) => Err((Reason::NotReady, why)),
            Some(Busy::Working(why)) if !mode.steering() => Err((Reason::NotReady, why)),
            None if mode == DeliveryMode::WorkingSteerNoWake => {
                Err((Reason::NotWorking, "the input box is idle"))
            }
            _ => Ok((prompt, busy)),
        },
        Seen::NotReady(NotReady(why)) => Err((Reason::NotReady, why)),
    })
}

/// Resolve the effective foreground program for close inspection.
///
/// Default collaboration spawns run the Agent as a child of `AskHuman __agent-launch` in the same
/// PTY process group, so Rex reports the wrapper as the foreground leader while the registry
/// tracks the live Agent descendant.
fn resolve_close_foreground(process: ProcessInfo, expected_pid: u32) -> Option<ProcessInfo> {
    if process.pid == expected_pid {
        return Some(process);
    }
    #[cfg(unix)]
    {
        let wrapper = crate::agents::detect::inspect_process(process.pid)?;
        let is_wrapper = wrapper
            .command_line
            .as_deref()
            .is_some_and(|cl| cl.split_whitespace().any(|tok| tok == "__agent-launch"));
        if !is_wrapper || !crate::agents::detect::pid_alive(expected_pid) {
            return None;
        }
        let mut cur = expected_pid;
        let mut descendant = false;
        for _ in 0..16 {
            let Some(parent) = crate::agents::detect::parent_pid(cur) else {
                break;
            };
            if parent == process.pid {
                descendant = true;
                break;
            }
            if parent <= 1 || parent == cur {
                break;
            }
            cur = parent;
        }
        if !descendant {
            return None;
        }
        let target = crate::agents::detect::inspect_process(expected_pid)?;
        let path = target.executable.unwrap_or_default();
        let argv0 = target
            .command_line
            .as_deref()
            .and_then(|cl| cl.split_whitespace().next())
            .unwrap_or(path.as_str())
            .to_owned();
        let name = std::path::Path::new(&path)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                std::path::Path::new(&argv0)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_default()
            .to_owned();
        Some(ProcessInfo {
            pid: expected_pid,
            name,
            path: path.clone(),
            invoked_path: path,
            argv0,
        })
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// Use the same settled, idle reading as a wake, but leave even a stashable draft untouched.
pub(super) async fn inspect_for_close_with<B: Block>(
    kind: AgentKind,
    pid: Option<u32>,
    block: &B,
) -> CloseScreenStatus {
    use CloseScreenStatus::{Defer, NoAdapter, Ready};

    let Ok(process) = block.process().await else {
        return Defer("cannot read the foreground program");
    };
    let process = match pid {
        None => process,
        Some(expected) if expected == process.pid => process,
        Some(expected) => {
            let resolved =
                tokio::task::spawn_blocking(move || resolve_close_foreground(process, expected))
                    .await;
            match resolved {
                Ok(Some(resolved)) => resolved,
                _ => return Defer("foregroundMismatch"),
            }
        }
    };
    let Some(adapter) = adapter_for(kind) else {
        return if pid.is_some() {
            NoAdapter
        } else {
            Defer("foregroundMismatch")
        };
    };
    if !adapter.owns(&process) {
        return Defer("the foreground program is not the Agent");
    }
    let Ok(statuses) = block.statuses().await else {
        return Defer("cannot read the Agent status");
    };
    if let Some(why) = veto(&statuses, process.pid, DeliveryMode::Idle) {
        return Defer(why);
    }
    let prompt = match ready_box(block, adapter, DeliveryMode::Idle, &Timing::live()).await {
        Ok(Ok((prompt, _))) => prompt,
        Ok(Err((_, why))) => return Defer(why),
        Err(_) => return Defer("cannot read the terminal screen"),
    };
    if !prompt.complete {
        return Defer("the input box is truncated");
    }
    if !prompt.is_empty() {
        return Defer("there is a draft in the box");
    }
    if prompt.stashed {
        return Defer("there is a stashed draft");
    }
    Ready
}

/// Stop immediately if a no-wake steer loses its active turn.
async fn wait_for_text<B: Block>(
    block: &B,
    adapter: &dyn Adapter,
    mode: DeliveryMode,
    ours: &str,
    timing: &Timing,
) -> Result<(), Refusal> {
    let deadline = Instant::now() + timing.show;
    loop {
        match ready_box(block, adapter, mode, timing).await {
            Ok(Ok((prompt, _))) if shows(ours, &prompt) => return Ok(()),
            Ok(Err(error @ (Reason::NotWorking, _))) => return Err(error),
            _ => {}
        }
        if Instant::now() >= deadline {
            return Err((Reason::NotReady, "the message did not show up in the box"));
        }
        tokio::time::sleep(timing.step).await;
    }
}

/// Removes what was typed, if the box holds exactly that. `true` when the box is empty after.
async fn take_back<B: Block>(
    block: &B,
    adapter: &dyn Adapter,
    ours: &str,
    timing: &Timing,
) -> bool {
    let Ok(Seen::Reading(Reading {
        prompt,
        busy: None | Some(Busy::Working(_)),
    })) = observe(block, adapter, timing).await
    else {
        return false;
    };
    if prompt.is_empty() {
        return true;
    }
    let count = ours.chars().count();
    if !prompt.complete
        || is_folded_paste(&prompt.text)
        || count > MAX_TAKE_BACK_CHARS
        || squash(&prompt.text) != squash(ours)
    {
        return false;
    }
    // One press per character; a press too many on an empty box does nothing.
    if block.type_raw(&"\u{7f}".repeat(count)).await.is_err() {
        return false;
    }
    matches!(
        observe(block, adapter, timing).await,
        Ok(Seen::Reading(Reading { prompt, .. })) if prompt.is_empty()
    )
}

/// A draft that was put aside in the Agent's stash.
struct Stashed {
    key: &'static str,
    /// The Agent also brings it back when a message is sent.
    restores_itself: bool,
    text: String,
}

/// Puts a draft that was stashed back in the box, and checks that it is the same draft.
async fn bring_back<B: Block>(
    block: &B,
    adapter: &dyn Adapter,
    stashed: &Stashed,
    ask: bool,
    timing: &Timing,
) -> DraftFate {
    let deadline = Instant::now() + timing.restore;
    let mut pressed = false;
    while Instant::now() < deadline {
        if let Ok(Seen::Reading(Reading {
            prompt,
            busy: None | Some(Busy::Working(_)),
        })) = observe(block, adapter, timing).await
        {
            if !prompt.stashed && squash(&prompt.text) == squash(&stashed.text) {
                return DraftFate::Restored;
            }
            // An Agent that does not bring the draft back itself is asked to, once, when the box
            // is empty and the stash still holds it.
            let wait_for_the_agent = stashed.restores_itself && ask;
            if prompt.is_empty() && prompt.stashed && !wait_for_the_agent && !pressed {
                pressed = true;
                let _ = block.key(stashed.key).await;
            }
        }
        tokio::time::sleep(timing.step).await;
    }
    eprintln!("[rex-terminal] the draft is still in the stash");
    DraftFate::Parked
}

/// Takes the message out of the box again and gives the draft back. `Left` when the box holds
/// anything but the message.
async fn withdraw<B: Block>(
    block: &B,
    adapter: &dyn Adapter,
    text: &str,
    stashed: Option<&Stashed>,
    timing: &Timing,
    (reason, why): Refusal,
) -> Outcome {
    if !take_back(block, adapter, text, timing).await {
        eprintln!("[rex-terminal] left: the box does not hold the message and nothing else");
        return Outcome::Left;
    }
    if let Some(stashed) = stashed {
        // Nothing was sent, so the Agent does not bring the draft back by itself.
        let fate = bring_back(block, adapter, stashed, false, timing).await;
        eprintln!("[rex-terminal] the draft after a message that was taken back: {fate:?}");
    }
    stop(reason, why)
}

/// Types `text` into the Agent of `pid`. The caller records the submission boundary in
/// `before_enter` and can still cancel if the session changed while typing.
pub(crate) async fn deliver_with<B: Block>(
    block: &B,
    adapter: &dyn Adapter,
    pid: u32,
    text: &str,
    mode: DeliveryMode,
    timing: &Timing,
    before_enter: impl FnOnce() -> bool,
) -> Outcome {
    // 1. The message.
    let Some(text) = sanitize(text) else {
        return stop(Reason::RefusedText, "nothing to type");
    };
    if text.chars().count() > MAX_CHARS {
        return stop(Reason::RefusedText, "too long");
    }
    if text
        .chars()
        .next()
        .is_some_and(|first| adapter.risky_start(first))
    {
        return stop(
            Reason::RefusedText,
            "it starts with a character the Agent acts on",
        );
    }

    // 2. The program.
    let process = match block.process().await {
        Ok(process) => process,
        Err(error) => return io(error),
    };
    if process.pid != pid || !adapter.owns(&process) {
        return stop(
            Reason::Unavailable,
            "the foreground program is not the Agent",
        );
    }
    match block.modes().await {
        Ok(modes) if modes.bracketed_paste => {}
        Ok(_) => return stop(Reason::NotReady, "bracketed paste is off"),
        Err(error) => return io(error),
    }
    match block.input_mode().await {
        Ok(mode) if !mode.echo && !mode.canonical => {}
        Ok(_) => return stop(Reason::NotReady, "the terminal is in line mode"),
        Err(error) => return io(error),
    }
    match block.statuses().await {
        Ok(statuses) => {
            if let Some(why) = veto(&statuses, pid, mode) {
                return stop(Reason::NotReady, why);
            }
        }
        Err(error) => return io(error),
    }

    // 3. The box.
    let before = match ready_box(block, adapter, mode, timing).await {
        Ok(Ok((prompt, _))) => prompt,
        Ok(Err((reason, why))) => return stop(reason, why),
        Err(error) => return io(error),
    };

    // 4. A draft.
    let mut stashed: Option<Stashed> = None;
    if !before.is_empty() {
        let Drafts::Stash { key, restores } = adapter.drafts() else {
            return stop(Reason::Draft, "there is a draft in the box");
        };
        if before.stashed {
            return stop(Reason::Draft, "there is a draft and the stash is taken");
        }
        if !before.complete {
            return stop(Reason::Draft, "the draft is longer than the box shows");
        }
        if let Err(error) = block.key(key).await {
            eprintln!("[rex-terminal] the stash key failed: {error}");
        }
        match ready_box(block, adapter, mode, timing).await {
            Ok(Ok((after, _))) if after.is_empty() && after.stashed => {
                stashed = Some(Stashed {
                    key,
                    restores_itself: restores,
                    text: before.text.clone(),
                });
            }
            Ok(Ok(_)) => return stop(Reason::Draft, "the draft was not stashed"),
            Ok(Err((Reason::NotWorking, why))) => {
                let draft = Stashed {
                    key,
                    restores_itself: restores,
                    text: before.text,
                };
                bring_back(block, adapter, &draft, false, timing).await;
                return stop(Reason::NotWorking, why);
            }
            Ok(Err((_, why))) => return stop(Reason::Draft, why),
            Err(error) => return stop(Reason::Draft, error),
        }
    }

    // 5. Type, and look.
    if let Err(error) = block.paste(&text).await {
        eprintln!("[rex-terminal] the paste failed: {error}");
    }
    let shown = wait_for_text(block, adapter, mode, &text, timing).await;
    // 6. Both the draft and the submit key can change while the paste settles.
    let latest = match shown {
        Err(error) => Err(error),
        Ok(()) => match ready_box(block, adapter, mode, timing).await {
            Ok(Ok((prompt, busy))) if shows(&text, &prompt) => Ok(busy),
            Ok(Err(error)) => Err(error),
            _ => Err((Reason::NotReady, "the message changed before submission")),
        },
    };
    let busy = match latest {
        Ok(busy) if before_enter() => busy,
        result => {
            let refusal = result.err().unwrap_or((
                Reason::NotReady,
                "the message was cancelled before submission",
            ));
            return withdraw(block, adapter, &text, stashed.as_ref(), timing, refusal).await;
        }
    };
    if let Err(error) = block.key(adapter.submit_key(mode, busy)).await {
        eprintln!("[rex-terminal] submit key failed: {error}");
        return Outcome::Unknown;
    }

    // 7. The draft.
    let draft = match &stashed {
        None => DraftFate::None,
        Some(stashed) => bring_back(block, adapter, stashed, true, timing).await,
    };
    Outcome::Submitted { draft }
}

#[cfg(test)]
mod tests {
    use super::super::block::Status;
    use super::super::testkit::{process, FakeBlock, Look, Sim};
    use super::*;
    use DeliveryMode::*;

    const PID: u32 = 4242;

    fn kind(look: Look) -> AgentKind {
        match look {
            Look::Agy => AgentKind::Antigravity,
            Look::Claude => AgentKind::Claude,
            Look::Grok => AgentKind::Grok,
            Look::Codex => AgentKind::Codex,
        }
    }

    fn block(look: Look) -> FakeBlock {
        FakeBlock::new(Sim::new(look, PID))
    }

    async fn send_to(block: &FakeBlock, look: Look, text: &str) -> Outcome {
        send_in_mode(block, look, text, Idle).await
    }

    async fn send_in_mode(
        block: &FakeBlock,
        look: Look,
        text: &str,
        mode: DeliveryMode,
    ) -> Outcome {
        let adapter = adapter_for(kind(look)).expect("an adapter");
        deliver_with(block, adapter, PID, text, mode, &Timing::fast(), || true).await
    }

    async fn send_unless_cancelled(block: &FakeBlock, look: Look, text: &str) -> Outcome {
        let adapter = adapter_for(kind(look)).expect("an adapter");
        deliver_with(block, adapter, PID, text, Idle, &Timing::fast(), || false).await
    }

    fn log(block: &FakeBlock) -> Vec<String> {
        block.sim(|sim| sim.log.clone())
    }

    const ALL: [Look; 4] = [Look::Agy, Look::Claude, Look::Grok, Look::Codex];

    async fn inspect(kind: AgentKind, pid: Option<u32>, block: &FakeBlock) -> CloseScreenStatus {
        let result = inspect_for_close_with(kind, pid, block).await;
        assert!(log(block).is_empty(), "inspection typed into {kind:?}");
        result
    }

    #[tokio::test]
    async fn trust_inspection_reads_dialogs_without_typing() {
        use super::super::adapters::fixtures::*;
        use TrustScreenStatus::*;
        for (look, vt, reason) in [
            (Look::Claude, CLAUDE_TRUST, Some("claude_trust_dialog")),
            (Look::Grok, GROK_TRUST, Some("grok_trust_dialog")),
            (Look::Grok, GROK_UNIFIED_TRUST, Some("grok_trust_dialog")),
            (Look::Agy, AGY_TRUST, Some("agy_trust_dialog")),
            (Look::Codex, CODEX_TRUST, Some("codex_trust_dialog")),
            (Look::Claude, CLAUDE_IDLE_EMPTY, None),
            (Look::Grok, GROK_UNIFIED_QUIT_CONFIRM, None),
            (Look::Agy, AGY_IDLE_EMPTY, None),
            (Look::Agy, AGY_167_IDLE_EMPTY, None),
            (Look::Codex, CODEX_IDLE_EMPTY, None),
        ] {
            let block = block(look);
            block.sim(|sim| sim.capture = Some(vt));
            assert_eq!(
                inspect_for_trust_with(kind(look), &block).await,
                reason.map_or(NotWaitingTrust, |reason| WaitingTrust { reason }),
                "{look:?}"
            );
            assert!(log(&block).is_empty());
        }
    }

    #[tokio::test]
    async fn trust_inspection_reports_failed_or_short_dumps_as_unavailable() {
        let block = block(Look::Codex);
        for fail in [Some("dump"), None] {
            block.sim(|sim| {
                sim.fail = fail;
                sim.capture = Some("only one row");
            });
            assert_eq!(
                inspect_for_trust_with(AgentKind::Codex, &block).await,
                TrustScreenStatus::Unavailable
            );
            assert!(log(&block).is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn close_inspection_accepts_idle_and_parked_empty_captures() {
        use super::super::adapters::fixtures::*;
        for (look, vt) in [
            (Look::Agy, AGY_IDLE_EMPTY),
            (Look::Agy, AGY_16_PARKED_EMPTY),
            (Look::Agy, AGY_167_IDLE_EMPTY),
            (Look::Agy, AGY_167_IDLE_EMPTY_POST_TURN),
            (Look::Agy, AGY_167_IDLE_EMPTY_PLAN),
            (Look::Agy, AGY_167_IDLE_EMPTY_NARROW),
            (Look::Claude, CLAUDE_IDLE_EMPTY),
            (Look::Grok, GROK_UNIFIED_IDLE_EMPTY),
            (Look::Codex, CODEX_IDLE_EMPTY),
            (Look::Codex, CODEX_SHADED_IDLE_EMPTY),
        ] {
            let block = block(look);
            block.sim(|sim| sim.capture = Some(vt));
            for pid in [Some(PID), None] {
                assert_eq!(
                    inspect(kind(look), pid, &block).await,
                    CloseScreenStatus::Ready,
                    "{look:?} {pid:?}"
                );
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn close_inspection_leaves_drafts_stashes_busy_boxes_and_modals_untouched() {
        use super::super::adapters::fixtures::*;
        for vt in [AGY_167_DRAFT_SINGLE, AGY_167_DRAFT_FOLDED] {
            let block = block(Look::Agy);
            block.sim(|sim| sim.capture = Some(vt));
            assert_eq!(
                inspect(AgentKind::Antigravity, Some(PID), &block).await,
                CloseScreenStatus::Defer("there is a draft in the box")
            );
        }
        for (look, label, vt) in [
            (Look::Agy, "trust", AGY_TRUST),
            (Look::Agy, "draft", AGY_DRAFT_SINGLE),
            (Look::Agy, "menu", AGY_POPUP_SLASH),
            (Look::Agy, "working", AGY_16_WORKING_EMPTY),
            (Look::Agy, "working draft", AGY_16_WORKING_DRAFT),
            (Look::Agy, "working with hint", AGY_167_WORKING_EMPTY),
            (Look::Agy, "working draft", AGY_167_WORKING_DRAFT),
            (Look::Claude, "draft", CLAUDE_DRAFT_SINGLE),
            (Look::Claude, "stash", CLAUDE_STASHED_EMPTY),
            (Look::Claude, "working", CLAUDE_WORKING_EMPTY),
            (Look::Claude, "working draft", CLAUDE_WORKING_DRAFT),
            (Look::Claude, "trust", CLAUDE_TRUST),
            (Look::Grok, "draft", GROK_UNIFIED_DRAFT_SINGLE),
            (Look::Grok, "stash", GROK_UNIFIED_STASHED_EMPTY),
            (Look::Grok, "scrolled", GROK_UNIFIED_DRAFT_LONG),
            (Look::Grok, "working", GROK_WORKING_EMPTY),
            (Look::Grok, "working draft", GROK_WORKING_DRAFT),
            (Look::Grok, "quit", GROK_UNIFIED_QUIT_CONFIRM),
            (Look::Grok, "menu", GROK_UNIFIED_POPUP_SLASH),
            (Look::Codex, "trust", CODEX_TRUST),
            (Look::Codex, "draft", CODEX_DRAFT_SINGLE),
            (Look::Codex, "working", CODEX_WORKING_EMPTY),
            (Look::Codex, "working draft", CODEX_WORKING_DRAFT),
            (Look::Codex, "shaded draft", CODEX_SHADED_DRAFT_SINGLE),
            (Look::Codex, "shaded working", CODEX_SHADED_WORKING_EMPTY),
            (
                Look::Codex,
                "shaded working draft",
                CODEX_SHADED_WORKING_DRAFT,
            ),
            (Look::Codex, "short capture", "only one row"),
        ] {
            let block = block(look);
            block.sim(|sim| sim.capture = Some(vt));
            let status = inspect(kind(look), Some(PID), &block).await;
            assert!(
                matches!(status, CloseScreenStatus::Defer(_)),
                "{look:?} {label}: {status:?}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn close_inspection_rejects_an_empty_visible_tail_of_a_scrolled_draft() {
        let sim = Sim::new(Look::Grok, PID).with_draft("hidden draft\n\n\n\n\n\n\n\n");
        let block = FakeBlock::new(sim);
        assert_eq!(
            inspect(AgentKind::Grok, Some(PID), &block).await,
            CloseScreenStatus::Defer("the input box is truncated")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn close_inspection_requires_the_agent_and_any_known_pid_in_the_foreground() {
        for look in ALL {
            let block = block(look);
            assert!(matches!(
                inspect(kind(look), Some(PID + 1), &block).await,
                CloseScreenStatus::Defer(_)
            ));
            block.sim(|sim| sim.foreground = process(PID, "zsh", "/bin/zsh"));
            for pid in [Some(PID), None] {
                assert!(matches!(
                    inspect(kind(look), pid, &block).await,
                    CloseScreenStatus::Defer(_)
                ));
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn close_inspection_defers_on_status_vetoes_unreadable_or_unsettled_screens() {
        for state in ["working", "blocked"] {
            let block = block(Look::Claude);
            block.sim(|sim| sim.statuses[0].state = state.into());
            assert!(matches!(
                inspect(AgentKind::Claude, None, &block).await,
                CloseScreenStatus::Defer(_)
            ));
        }
        for failure in [Some("process"), Some("statuses"), Some("dump"), None] {
            let block = block(Look::Claude);
            block.sim(|sim| {
                sim.fail = failure;
                sim.restless = failure.is_none();
            });
            assert!(matches!(
                inspect(AgentKind::Claude, Some(PID), &block).await,
                CloseScreenStatus::Defer(_)
            ));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn close_inspection_requires_a_matching_foreground_pid_without_an_adapter() {
        for kind in [AgentKind::Cursor, AgentKind::Pi] {
            let block = block(Look::Agy);
            block.sim(|sim| sim.foreground = process(PID, kind.as_str(), kind.as_str()));
            assert_eq!(
                inspect(kind, Some(PID), &block).await,
                CloseScreenStatus::NoAdapter
            );
            block.sim(|sim| sim.foreground = process(PID + 1, "zsh", "/bin/zsh"));
            for pid in [Some(PID), None] {
                assert_eq!(
                    inspect(kind, pid, &block).await,
                    CloseScreenStatus::Defer("foregroundMismatch")
                );
            }
            block.sim(|sim| sim.fail = Some("process"));
            assert!(matches!(
                inspect(kind, Some(PID), &block).await,
                CloseScreenStatus::Defer(_)
            ));
        }
    }

    #[test]
    fn text_is_cleaned_before_it_is_typed() {
        assert_eq!(sanitize("  hello  ").as_deref(), Some("hello"));
        assert_eq!(sanitize("a\r\nb\rc").as_deref(), Some("a\nb\nc"));
        // An Escape could end the paste early and run what follows as keys.
        assert_eq!(sanitize("a\u{1b}[201~b").as_deref(), Some("a[201~b"));
        assert_eq!(sanitize("a\tb").as_deref(), Some("a    b"));
        assert_eq!(sanitize("a\u{7}\u{7f}b").as_deref(), Some("ab"));
        assert_eq!(sanitize(" \n\t "), None);
        assert_eq!(sanitize(""), None);
    }

    #[test]
    fn a_message_shows_when_it_is_the_same_characters() {
        let prompt = |text: &str, complete: bool| Prompt {
            input: 0..1,
            text: text.into(),
            complete,
            stashed: false,
        };
        assert!(shows("hello world", &prompt("hello\nworld", true)));
        assert!(!shows("hello world", &prompt("hello", true)));
        assert!(!shows("hello world", &prompt("hello worlD", true)));
        // A fold stands for a long text only.
        let long = "x".repeat(300);
        assert!(shows(&long, &prompt("[Pasted text #1 300 chars]", true)));
        assert!(!shows("short", &prompt("[Pasted text #1 5 chars]", true)));
        // A box that scrolls shows the end.
        let tail = "tail words of the message that is long and goes on";
        let text = format!("{} {tail}", "head ".repeat(100));
        assert!(shows(&text, &prompt(tail, false)));
        assert!(!shows(&text, &prompt(tail, true)));
        assert!(!shows(
            &text,
            &prompt("other words of the message that is long and goes on", false)
        ));
        // A few characters of the end prove nothing.
        assert!(!shows(&text, &prompt("goes on", false)));
    }

    #[test]
    fn only_a_blocked_or_working_agent_vetoes() {
        let status = |state: &str, pid: Option<u32>| Status {
            state: state.into(),
            owner_pid: pid,
        };
        for mode in [Idle, Parked, WorkingSteer, WorkingSteerNoWake] {
            for state in ["idle", "error", "done"] {
                assert!(veto(&[status(state, Some(1))], 1, mode).is_none());
            }
            assert!(veto(&[status("blocked", Some(1))], 1, mode).is_some());
            assert_eq!(
                veto(&[status("working", Some(1))], 1, mode).is_some(),
                mode == Idle
            );
        }
        // Somebody else's status says nothing about this Agent.
        assert!(veto(
            &[status("working", Some(2)), status("working", None)],
            1,
            Idle
        )
        .is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn agy_167_idle_delivery_accepts_mode_hints_and_refuses_real_drafts() {
        use super::super::adapters::fixtures::*;
        let agy = adapter_for(AgentKind::Antigravity).unwrap();
        for vt in AGY_167_IDLE_CAPTURES {
            let block = block(Look::Agy);
            block.sim(|sim| sim.capture = Some(vt));
            let (prompt, busy) = ready_box(&block, agy, Idle, &Timing::fast())
                .await
                .unwrap()
                .unwrap();
            assert!(prompt.is_empty() && busy.is_none(), "{prompt:?}");
            assert!(log(&block).is_empty());
        }
        for vt in [AGY_167_DRAFT_SINGLE, AGY_167_DRAFT_FOLDED] {
            let block = block(Look::Agy);
            block.sim(|sim| sim.capture = Some(vt));
            assert_eq!(
                send_to(&block, Look::Agy, "hello").await,
                Outcome::NotSent(Reason::Draft)
            );
            assert!(log(&block).is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_agent_gets_the_message_pasted_and_entered() {
        for look in ALL {
            let block = block(look);
            let outcome = send_to(&block, look, "please look at the failing test").await;
            assert_eq!(
                outcome,
                Outcome::Submitted {
                    draft: DraftFate::None
                },
                "{look:?}"
            );
            assert_eq!(log(&block), ["paste", "enter"], "{look:?}");
            assert_eq!(
                block.sim(|sim| sim.submitted.clone()),
                ["please look at the failing test"],
                "{look:?}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_multi_line_message_arrives_whole() {
        for look in ALL {
            let block = block(look);
            let text = "first line\n\nthird line after a blank one";
            assert!(matches!(
                send_to(&block, look, text).await,
                Outcome::Submitted { .. }
            ));
            assert_eq!(block.sim(|sim| sim.submitted.clone()), [text], "{look:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_long_message_is_checked_as_a_fold_or_as_its_visible_end() {
        // Folded by agy, Claude and Codex, scrolled by Grok.
        let text = format!("{} end of it", "some words ".repeat(130));
        for look in ALL {
            let block = block(look);
            let outcome = send_to(&block, look, &text).await;
            assert!(
                matches!(outcome, Outcome::Submitted { .. }),
                "{look:?}: {outcome:?}"
            );
            assert_eq!(block.sim(|sim| sim.submitted.len()), 1, "{look:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_message_that_cannot_be_typed_safely_is_refused_before_the_terminal_is_touched() {
        let refused = [
            (Look::Agy, "/clear"),
            (Look::Agy, "  @file.rs look"),
            (Look::Claude, "!rm -rf x"),
            (Look::Claude, "#remember this"),
            (Look::Claude, "/compact"),
            (Look::Grok, "/plugins"),
            (Look::Codex, "/compact"),
            (Look::Codex, "@file"),
            (Look::Codex, "!command"),
            (Look::Codex, "$skill"),
        ];
        for (look, text) in refused {
            let block = block(look);
            assert_eq!(
                send_to(&block, look, text).await,
                Outcome::NotSent(Reason::RefusedText),
                "{look:?} {text:?}"
            );
            assert!(log(&block).is_empty());
        }
        for look in ALL {
            let block = block(look);
            assert_eq!(
                send_to(&block, look, "   ").await,
                Outcome::NotSent(Reason::RefusedText)
            );
            let huge = "a".repeat(MAX_CHARS + 1);
            assert_eq!(
                send_to(&block, look, &huge).await,
                Outcome::NotSent(Reason::RefusedText)
            );
            assert!(log(&block).is_empty());
        }
        // Where it is harmless, the same character is just text.
        let block = block(Look::Grok);
        assert!(matches!(
            send_to(&block, Look::Grok, "!important: fix it").await,
            Outcome::Submitted { .. }
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn the_foreground_program_has_to_be_the_agent() {
        for look in ALL {
            let block = block(look);
            block.sim(|sim| sim.foreground.pid = PID + 1);
            assert_eq!(
                send_to(&block, look, "hello").await,
                Outcome::NotSent(Reason::Unavailable)
            );
            let block = self::block(look);
            block.sim(|sim| sim.foreground = process(PID, "zsh", "/bin/zsh"));
            assert_eq!(
                send_to(&block, look, "hello").await,
                Outcome::NotSent(Reason::Unavailable)
            );
            assert!(log(&block).is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_is_typed_without_bracketed_paste_or_in_line_mode() {
        for look in ALL {
            let block = block(look);
            block.sim(|sim| sim.bracketed = false);
            assert_eq!(
                send_to(&block, look, "hi").await,
                Outcome::NotSent(Reason::NotReady)
            );
            let block = self::block(look);
            block.sim(|sim| sim.canonical = true);
            assert_eq!(
                send_to(&block, look, "hi").await,
                Outcome::NotSent(Reason::NotReady)
            );
            assert!(log(&block).is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_agent_that_reports_working_or_blocked_is_left_alone() {
        for look in ALL {
            for state in ["working", "blocked"] {
                let block = block(look);
                block.sim(|sim| sim.statuses[0].state = state.into());
                assert_eq!(
                    send_to(&block, look, "hi").await,
                    Outcome::NotSent(Reason::NotReady),
                    "{look:?} {state}"
                );
                assert!(log(&block).is_empty());
            }
            // The error of a failed turn lasts, and does not make the box unusable.
            let block = block(look);
            block.sim(|sim| sim.statuses[0].state = "error".into());
            assert!(matches!(
                send_to(&block, look, "hi").await,
                Outcome::Submitted { .. }
            ));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_parked_agent_may_report_working() {
        let block = block(Look::Agy);
        block.sim(|sim| sim.statuses[0].state = "working".into());
        assert!(matches!(
            send_in_mode(&block, Look::Agy, "the task is done", Parked).await,
            Outcome::Submitted { .. }
        ));
        let block = self::block(Look::Agy);
        block.sim(|sim| sim.statuses[0].state = "blocked".into());
        assert_eq!(
            send_in_mode(&block, Look::Agy, "the task is done", Parked).await,
            Outcome::NotSent(Reason::NotReady)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn real_working_boxes_are_only_ready_to_steer_and_modals_never_are() {
        use super::super::adapters::fixtures::*;
        for (look, vt) in [
            (Look::Agy, AGY_16_WORKING_EMPTY),
            (Look::Agy, AGY_167_WORKING_EMPTY),
            (Look::Agy, AGY_16_KEYBOARD_PREVIEW),
            (Look::Claude, CLAUDE_WORKING_EMPTY),
            (Look::Grok, GROK_WORKING_EMPTY),
            (Look::Codex, CODEX_WORKING_EMPTY),
            (Look::Codex, CODEX_SHADED_WORKING_EMPTY),
        ] {
            let block = block(look);
            block.sim(|sim| sim.capture = Some(vt));
            let adapter = adapter_for(kind(look)).unwrap();
            for mode in [Idle, Parked] {
                assert!(ready_box(&block, adapter, mode, &Timing::fast())
                    .await
                    .unwrap()
                    .is_err());
            }
            let (prompt, busy) = ready_box(&block, adapter, WorkingSteer, &Timing::fast())
                .await
                .unwrap()
                .unwrap();
            assert!(prompt.is_empty(), "{look:?}: {prompt:?}");
            assert!(matches!(busy, Some(Busy::Working(_))));
        }
        let parked = block(Look::Agy);
        parked.sim(|sim| sim.capture = Some(AGY_16_PARKED_EMPTY));
        let agy = adapter_for(AgentKind::Antigravity).unwrap();
        let (prompt, busy) = ready_box(&parked, agy, Parked, &Timing::fast())
            .await
            .unwrap()
            .unwrap();
        assert!(prompt.is_empty() && busy.is_none());
        for (look, vt) in [
            (Look::Grok, GROK_UNIFIED_QUIT_CONFIRM),
            (Look::Grok, GROK_UNIFIED_TRUST),
            (Look::Claude, CLAUDE_TRUST),
            (Look::Agy, AGY_TRUST),
            (Look::Codex, CODEX_TRUST),
            (Look::Agy, AGY_POPUP_SLASH),
            (Look::Agy, AGY_POPUP_AT),
            (Look::Agy, AGY_SURVEY),
        ] {
            let block = block(look);
            block.sim(|sim| sim.capture = Some(vt));
            assert_eq!(
                send_in_mode(&block, look, "hi", WorkingSteer).await,
                Outcome::NotSent(Reason::NotReady)
            );
            assert!(log(&block).is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_working_steer_requires_an_unblocked_box_and_submits_once() {
        for look in ALL {
            let block = block(look);
            block.sim(|sim| {
                sim.busy = true;
                sim.statuses[0].state = "blocked".into();
            });
            assert_eq!(
                send_in_mode(&block, look, "hi", WorkingSteer).await,
                Outcome::NotSent(Reason::NotReady)
            );
            block.sim(|sim| {
                sim.statuses[0].state = "working".into();
                sim.quit_confirm = true;
            });
            assert_eq!(
                send_in_mode(&block, look, "hi", WorkingSteer).await,
                Outcome::NotSent(Reason::NotReady)
            );
            assert!(log(&block).is_empty());
            block.sim(|sim| sim.quit_confirm = false);
            assert_eq!(
                send_in_mode(&block, look, "hi", WorkingSteer).await,
                Outcome::Submitted {
                    draft: DraftFate::None
                }
            );
            let key = if look == Look::Agy {
                super::super::adapters::agy_submit_key_from_settings(
                    &crate::paths::home().join(".gemini/antigravity-cli/settings.json"),
                )
            } else {
                "enter"
            };
            assert_eq!(log(&block), ["paste", key]);
            assert_eq!(block.sim(|sim| sim.submitted.clone()), ["hi"]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn no_wake_steers_require_a_working_screen_before_paste_and_before_enter() {
        for look in ALL {
            for initially_busy in [false, true] {
                let block = block(look);
                block.sim(|sim| {
                    sim.statuses[0].state = "working".into();
                    sim.busy = initially_busy;
                    sim.busy_before_submit = Some(false);
                });
                assert_eq!(
                    send_in_mode(&block, look, "hi", WorkingSteerNoWake).await,
                    Outcome::NotSent(Reason::NotWorking),
                    "{look:?}"
                );
                assert_eq!(log(&block).contains(&"paste".into()), initially_busy);
                assert!(block.sim(|sim| sim.submitted.is_empty() && sim.draft.is_empty()));
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_final_read_decides_the_steer_key_and_catches_a_late_edit() {
        let block = block(Look::Agy);
        block.sim(|sim| {
            sim.busy = true;
            sim.busy_before_submit = Some(false);
        });
        assert!(matches!(
            send_in_mode(&block, Look::Agy, "hi", WorkingSteer).await,
            Outcome::Submitted { .. }
        ));
        assert_eq!(log(&block), ["paste", "enter"]);
        for look in ALL {
            let block = self::block(look);
            block.sim(|sim| {
                sim.busy = true;
                sim.person_types = Some((3, " extra".into()));
            });
            assert_eq!(
                send_in_mode(&block, look, "hi", WorkingSteer).await,
                Outcome::Left
            );
            assert_eq!(log(&block), ["paste"]);
            assert_eq!(block.sim(|sim| sim.draft.clone()), "hi extra");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn working_drafts_are_restored_or_left_untouched() {
        for look in ALL {
            let block = FakeBlock::new(Sim::new(look, PID).with_draft("personal draft"));
            block.sim(|sim| sim.busy = true);
            let outcome = send_in_mode(&block, look, "hi", WorkingSteer).await;
            match look {
                Look::Claude | Look::Grok => {
                    assert_eq!(
                        outcome,
                        Outcome::Submitted {
                            draft: DraftFate::Restored
                        }
                    );
                    assert_eq!(log(&block), ["ctrl+s", "paste", "enter"]);
                }
                Look::Agy | Look::Codex => {
                    assert_eq!(outcome, Outcome::NotSent(Reason::Draft));
                    assert!(log(&block).is_empty());
                }
            }
            assert_eq!(block.sim(|sim| sim.draft.clone()), "personal draft");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn legacy_grok_can_leave_the_draft_parked_without_a_second_keystroke() {
        let block = FakeBlock::new(Sim::new(Look::Grok, PID).with_draft("personal draft"));
        block.sim(|sim| {
            sim.busy = true;
            sim.auto_restore = false;
        });
        assert_eq!(
            send_in_mode(&block, Look::Grok, "hi", WorkingSteer).await,
            Outcome::Submitted {
                draft: DraftFate::Parked
            }
        );
        assert_eq!(log(&block), ["ctrl+s", "paste", "enter"]);
        assert_eq!(
            block.sim(|sim| sim.stash.clone()).as_deref(),
            Some("personal draft")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_working_submit_is_unknown_and_is_never_retried() {
        for look in ALL {
            let block = block(look);
            block.sim(|sim| {
                sim.busy = true;
                sim.fail = Some("submit");
            });
            assert_eq!(
                send_in_mode(&block, look, "hi", WorkingSteer).await,
                Outcome::Unknown
            );
            assert_eq!(log(&block).len(), 2);
            assert!(block.sim(|sim| sim.submitted.is_empty()));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_busy_agent_a_dialog_and_a_restless_screen_are_not_a_prompt() {
        for look in ALL {
            let block = block(look);
            block.sim(|sim| sim.busy = true);
            assert_eq!(
                send_to(&block, look, "hi").await,
                Outcome::NotSent(Reason::NotReady)
            );
            let block = self::block(look);
            block.sim(|sim| sim.dialog = true);
            assert_eq!(
                send_to(&block, look, "hi").await,
                Outcome::NotSent(Reason::NotReady)
            );
            let block = self::block(look);
            block.sim(|sim| sim.restless = true);
            assert_eq!(
                send_to(&block, look, "hi").await,
                Outcome::NotSent(Reason::NotReady)
            );
            assert!(log(&block).is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_terminal_that_cannot_be_read_is_unavailable() {
        for method in ["process", "modes", "input_mode", "statuses", "dump"] {
            let block = block(Look::Agy);
            block.sim(|sim| sim.fail = Some(method));
            assert_eq!(
                send_to(&block, Look::Agy, "hi").await,
                Outcome::NotSent(Reason::Unavailable),
                "{method}"
            );
            assert!(log(&block).is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn agy_never_types_next_to_a_draft() {
        let block = FakeBlock::new(Sim::new(Look::Agy, PID).with_draft("my own words"));
        assert_eq!(
            send_to(&block, Look::Agy, "hello").await,
            Outcome::NotSent(Reason::Draft)
        );
        assert!(log(&block).is_empty());
        assert_eq!(block.sim(|sim| sim.draft.clone()), "my own words");
    }

    #[tokio::test(start_paused = true)]
    async fn claude_puts_a_draft_aside_and_gets_it_back_by_itself() {
        let block = FakeBlock::new(Sim::new(Look::Claude, PID).with_draft("my own words"));
        assert_eq!(
            send_to(&block, Look::Claude, "hello").await,
            Outcome::Submitted {
                draft: DraftFate::Restored
            }
        );
        assert_eq!(log(&block), ["ctrl+s", "paste", "enter"]);
        assert_eq!(block.sim(|sim| sim.submitted.clone()), ["hello"]);
        assert_eq!(block.sim(|sim| sim.draft.clone()), "my own words");
        assert_eq!(block.sim(|sim| sim.stash.clone()), None);
    }

    #[tokio::test(start_paused = true)]
    async fn grok_restores_its_draft_without_a_second_stash_key() {
        let block = FakeBlock::new(Sim::new(Look::Grok, PID).with_draft("line a\nline b"));
        assert_eq!(
            send_to(&block, Look::Grok, "hello").await,
            Outcome::Submitted {
                draft: DraftFate::Restored
            }
        );
        assert_eq!(log(&block), ["ctrl+s", "paste", "enter"]);
        assert_eq!(block.sim(|sim| sim.submitted.clone()), ["hello"]);
        assert_eq!(block.sim(|sim| sim.draft.clone()), "line a\nline b");
        assert_eq!(block.sim(|sim| sim.stash.clone()), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stash_that_is_taken_is_never_overwritten() {
        for look in [Look::Claude, Look::Grok] {
            let block = FakeBlock::new(
                Sim::new(look, PID)
                    .with_draft("new draft")
                    .with_stash("older draft"),
            );
            assert_eq!(
                send_to(&block, look, "hello").await,
                Outcome::NotSent(Reason::Draft)
            );
            assert!(log(&block).is_empty());
            assert_eq!(
                block.sim(|sim| sim.stash.clone()).as_deref(),
                Some("older draft")
            );
            assert_eq!(block.sim(|sim| sim.draft.clone()), "new draft");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_draft_that_is_longer_than_the_box_shows_is_never_stashed_blind() {
        let long = "word ".repeat(200);
        let block = FakeBlock::new(Sim::new(Look::Grok, PID).with_draft(&long));
        assert_eq!(
            send_to(&block, Look::Grok, "hello").await,
            Outcome::NotSent(Reason::Draft)
        );
        assert!(log(&block).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_preexisting_stash_is_restored_by_grok_without_a_stash_key() {
        let block = FakeBlock::new(Sim::new(Look::Grok, PID).with_stash("parked words"));
        assert_eq!(
            send_to(&block, Look::Grok, "hello").await,
            Outcome::Submitted {
                draft: DraftFate::None
            }
        );
        assert_eq!(log(&block), ["paste", "enter"]);
        assert_eq!(block.sim(|sim| sim.draft.clone()), "parked words");
        assert!(block.sim(|sim| sim.stash.is_none()));
    }

    #[tokio::test(start_paused = true)]
    async fn a_stash_key_that_does_nothing_stops_the_delivery() {
        for look in [Look::Claude, Look::Grok] {
            let block = FakeBlock::new(Sim::new(look, PID).with_draft("my own words"));
            block.sim(|sim| sim.stash_key_dead = true);
            assert_eq!(
                send_to(&block, look, "hello").await,
                Outcome::NotSent(Reason::Draft)
            );
            assert_eq!(log(&block), ["ctrl+s"]);
            assert_eq!(block.sim(|sim| sim.draft.clone()), "my own words");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_paste_that_never_arrives_leaves_the_terminal_as_it_was() {
        for look in ALL {
            let block = block(look);
            block.sim(|sim| sim.ignore_paste = true);
            assert_eq!(
                send_to(&block, look, "hello").await,
                Outcome::NotSent(Reason::NotReady)
            );
            assert_eq!(log(&block), ["paste"]);
            assert!(block.sim(|sim| sim.submitted.is_empty()));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_draft_comes_back_when_the_message_never_arrives() {
        for look in [Look::Claude, Look::Grok] {
            let block = FakeBlock::new(Sim::new(look, PID).with_draft("my own words"));
            block.sim(|sim| sim.ignore_paste = true);
            assert_eq!(
                send_to(&block, look, "hello").await,
                Outcome::NotSent(Reason::NotReady)
            );
            assert_eq!(log(&block), ["ctrl+s", "paste", "ctrl+s"], "{look:?}");
            assert_eq!(block.sim(|sim| sim.draft.clone()), "my own words");
            assert_eq!(block.sim(|sim| sim.stash.clone()), None);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_paste_that_arrives_damaged_is_never_entered_and_never_deleted() {
        for look in ALL {
            let block = block(look);
            block.sim(|sim| sim.drop_char = Some(3));
            assert_eq!(send_to(&block, look, "hello there").await, Outcome::Left);
            assert_eq!(log(&block), ["paste"], "{look:?}");
            assert!(block.sim(|sim| sim.submitted.is_empty()));
            assert!(!block.sim(|sim| sim.draft.clone()).is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_person_typing_at_the_same_time_is_never_entered_over() {
        for look in ALL {
            let block = block(look);
            block.sim(|sim| sim.person_types = Some((1, " and also this".into())));
            let outcome = send_to(&block, look, "hello there").await;
            assert_eq!(outcome, Outcome::Left, "{look:?}");
            assert!(!log(&block).contains(&"enter".to_string()), "{look:?}");
            assert!(block.sim(|sim| sim.submitted.is_empty()));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_failing_enter_is_unknown_and_never_repeated() {
        let block = block(Look::Agy);
        block.sim(|sim| sim.fail = Some("submit"));
        assert_eq!(send_to(&block, Look::Agy, "hello").await, Outcome::Unknown);
        assert_eq!(log(&block), ["paste", "enter"]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_caller_is_asked_right_before_enter_and_may_stop_the_message() {
        for look in ALL {
            let block = block(look);
            assert_eq!(
                send_unless_cancelled(&block, look, "hello there").await,
                Outcome::NotSent(Reason::NotReady),
                "{look:?}"
            );
            // Typed, then taken back; never entered.
            assert_eq!(log(&block), ["paste", "bs:11"], "{look:?}");
            assert!(block.sim(|sim| sim.submitted.is_empty()));
            assert_eq!(block.sim(|sim| sim.draft.clone()), "");
        }
        // The draft that was put aside comes back as well.
        for look in [Look::Claude, Look::Grok] {
            let block = FakeBlock::new(Sim::new(look, PID).with_draft("my own words"));
            assert_eq!(
                send_unless_cancelled(&block, look, "hello there").await,
                Outcome::NotSent(Reason::NotReady)
            );
            assert_eq!(
                log(&block),
                ["ctrl+s", "paste", "bs:11", "ctrl+s"],
                "{look:?}"
            );
            assert_eq!(block.sim(|sim| sim.draft.clone()), "my own words");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_caller_is_asked_once_and_only_after_the_message_showed_up() {
        let block = block(Look::Agy);
        block.sim(|sim| sim.ignore_paste = true);
        let adapter = adapter_for(AgentKind::Antigravity).unwrap();
        let mut asked = 0;
        let outcome = deliver_with(&block, adapter, PID, "hi", Idle, &Timing::fast(), || {
            asked += 1;
            true
        })
        .await;
        assert_eq!(outcome, Outcome::NotSent(Reason::NotReady));
        assert_eq!(asked, 0);

        let block = self::block(Look::Agy);
        let mut asked = 0;
        let outcome = deliver_with(&block, adapter, PID, "hi", Idle, &Timing::fast(), || {
            asked += 1;
            true
        })
        .await;
        assert!(matches!(outcome, Outcome::Submitted { .. }));
        assert_eq!(asked, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn what_was_typed_is_taken_back_only_when_it_is_exactly_ours() {
        let adapter = adapter_for(AgentKind::Antigravity).unwrap();
        let timing = Timing::fast();

        let block = FakeBlock::new(Sim::new(Look::Agy, PID).with_draft("hello there"));
        assert!(take_back(&block, adapter, "hello there", &timing).await);
        assert_eq!(log(&block), ["bs:11"]);
        assert_eq!(block.sim(|sim| sim.draft.clone()), "");

        // Somebody else's words are never deleted.
        let block = FakeBlock::new(Sim::new(Look::Agy, PID).with_draft("hello there, and more"));
        assert!(!take_back(&block, adapter, "hello there", &timing).await);
        assert!(log(&block).is_empty());

        // Nothing to take back.
        let block = self::block(Look::Agy);
        assert!(take_back(&block, adapter, "hello there", &timing).await);
        assert!(log(&block).is_empty());

        // A fold is not deleted blind.
        let long = "x".repeat(1200);
        let block = FakeBlock::new(Sim::new(Look::Agy, PID));
        block.sim(|sim| {
            sim.fold_at = 1000;
        });
        block.paste(&long).await.unwrap();
        assert!(!take_back(&block, adapter, &long, &timing).await);
    }

    #[tokio::test(start_paused = true)]
    async fn shaded_codex_supports_idle_wake_working_steer_and_refuses_drafts() {
        let block = block(Look::Codex);
        block.sim(|sim| sim.codex_shaded = true);
        assert_eq!(
            inspect(AgentKind::Codex, Some(PID), &block).await,
            CloseScreenStatus::Ready
        );
        assert_eq!(
            send_to(&block, Look::Codex, "first line\n\nthird line").await,
            Outcome::Submitted {
                draft: DraftFate::None
            }
        );
        assert_eq!(
            block.sim(|sim| sim.submitted.clone()),
            ["first line\n\nthird line"]
        );

        let working = self::block(Look::Codex);
        working.sim(|sim| {
            sim.codex_shaded = true;
            sim.busy = true;
            sim.statuses[0].state = "working".into();
        });
        assert_eq!(
            send_in_mode(&working, Look::Codex, "steer note", WorkingSteer).await,
            Outcome::Submitted {
                draft: DraftFate::None
            }
        );
        assert_eq!(working.sim(|sim| sim.submitted.clone()), ["steer note"]);

        let drafted = FakeBlock::new(Sim::new(Look::Codex, PID).with_draft("keep my draft"));
        drafted.sim(|sim| sim.codex_shaded = true);
        assert_eq!(
            inspect(AgentKind::Codex, Some(PID), &drafted).await,
            CloseScreenStatus::Defer("there is a draft in the box")
        );
        assert_eq!(
            send_to(&drafted, Look::Codex, "hi").await,
            Outcome::NotSent(Reason::Draft)
        );
        assert_eq!(drafted.sim(|sim| sim.draft.clone()), "keep my draft");
    }
}
