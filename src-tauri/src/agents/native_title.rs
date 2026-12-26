//! Writing an explicit session title into the Agent's own interface: the "native" layer of the
//! title pipeline (`docs/specs/session-title-sync.md` §5.2).
//!
//! Every host has its own channel and its own latency. [`level`] is the conclusion of the
//! per-host investigation (`docs/investigations/session-title-native-write.md`), and a host
//! without a verified channel is never called:
//!
//! | host | channel | shows the title |
//! |---|---|---|
//! | Cursor Desktop (agent host) | `SetSessionTitle` on the host's socket | at once |
//! | Codex Desktop | owner tool `set_thread_title` | immediately when available |
//! | Codex CLI, Desktop without the tool | independent app-server | on the next read |
//! | Claude Code | `sessionTitle` in the answer of the next `UserPromptSubmit` / `SessionStart` hook | from the next message or start |
//! | Antigravity | language-server call the command makes itself (`title_sync`) | at once |
//! | DeepSeek Harness | the host's session controller `rename`, through the host link | at once |
//! | Grok CLI (unified, Unix) | SetSessionTitle on the session lease owner | at once |
//! | Pi | managed extension on the existing control channel | at once |
//!
//! The daemon calls [`Writer::write`] after the explicit title is stored, off the reply path, and
//! marks the title as written (`session_titles::mark_native_synced`) when the host took it.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::AgentKind;

/// When the Agent's own interface shows a title written to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Level {
    /// At once, in the session as it is open.
    Live,
    /// When the Agent next takes the title up: a list that is read again, or the next message.
    Later,
    /// The Agent offers no channel; AskHuman's windows and the terminal still follow.
    None,
}

/// How soon each Agent shows a title that was written to it.
pub fn level(kind: AgentKind) -> Level {
    match kind {
        AgentKind::Cursor | AgentKind::Antigravity | AgentKind::Codex | AgentKind::Dsh => {
            Level::Live
        }
        AgentKind::Claude => Level::Later,
        AgentKind::Grok if cfg!(unix) => Level::Live,
        AgentKind::Grok => Level::None,
        AgentKind::Pi => Level::Live,
    }
}

/// Whether the daemon writes the title for this Agent. Antigravity's is written by the command
/// itself, because its language server is reached with a token only the Agent's process has.
pub fn daemon_writes(kind: AgentKind) -> bool {
    level(kind) != Level::None && kind != AgentKind::Antigravity
}

/// One title to write into one session.
#[derive(Clone, Debug)]
pub struct Request {
    pub kind: AgentKind,
    pub session_id: String,
    pub title: String,
    pub codex: crate::codex_desktop::Config,
    /// The process that reported the session; for DeepSeek Harness, the host that is asked first.
    pub host_pid: Option<u32>,
}

/// How a write ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The Agent took the title.
    Written,
    /// The title waits for the Agent to take it up itself.
    Queued,
    /// Pi preserved a name the person chose.
    Protected(String),
    /// There was nothing to write into (the app is closed, the session is not the Agent's own).
    Skipped(String),
    Failed(String),
}

/// The native layer as the daemon sees it, so that a test can stand in for the Agents.
#[async_trait::async_trait]
pub trait Writer: Send + Sync {
    async fn write(&self, request: Request) -> Outcome;
    /// Withdraw a title that still waits for the Agent (the explicit title was cleared).
    fn withdraw(&self, kind: AgentKind, session_id: &str);
}

/// The real Agents.
pub struct SystemWriter;

/// How long Codex's runtime gets to start, take the name and exit.
const CODEX_BUDGET: Duration = Duration::from_secs(12);

#[async_trait::async_trait]
impl Writer for SystemWriter {
    async fn write(&self, request: Request) -> Outcome {
        match request.kind {
            AgentKind::Cursor => cursor(&request).await,
            AgentKind::Codex => codex(request).await,
            AgentKind::Claude => queue_for_agent(request).await,
            AgentKind::Pi => pi(crate::pi_host::manager(), request).await,
            AgentKind::Dsh => dsh(crate::dsh_host::manager(), &request).await,
            AgentKind::Antigravity => Outcome::Skipped("the command writes it itself".into()),
            AgentKind::Grok => super::grok_title::write(request).await,
        }
    }

    fn withdraw(&self, kind: AgentKind, session_id: &str) {
        discard_in(&crate::paths::native_title_outbox_dir(), kind, session_id);
    }
}

/// A writer for tests: remembers what it was asked and answers with a chosen outcome (by default
/// the Agent has nothing to write into).
#[cfg(test)]
pub(crate) struct Recording {
    pub requests: std::sync::Mutex<Vec<Request>>,
    pub withdrawn: std::sync::Mutex<Vec<(AgentKind, String)>>,
    pub outcome: std::sync::Mutex<Outcome>,
}

#[cfg(test)]
impl Default for Recording {
    fn default() -> Self {
        Self {
            requests: Default::default(),
            withdrawn: Default::default(),
            outcome: std::sync::Mutex::new(Outcome::Skipped("a test".into())),
        }
    }
}

#[cfg(test)]
#[async_trait::async_trait]
impl Writer for Recording {
    async fn write(&self, request: Request) -> Outcome {
        self.requests.lock().unwrap().push(request);
        self.outcome.lock().unwrap().clone()
    }

    fn withdraw(&self, kind: AgentKind, session_id: &str) {
        self.withdrawn
            .lock()
            .unwrap()
            .push((kind, session_id.to_string()));
    }
}

async fn cursor(request: &Request) -> Outcome {
    use crate::cursor_desktop::molten_rpc::{set_session_title, SessionTitleWrite};
    match set_session_title(&request.session_id, &request.title).await {
        Ok(SessionTitleWrite::Written) => Outcome::Written,
        Ok(SessionTitleWrite::NotHosted) => {
            Outcome::Skipped("no running Cursor agent host owns this session".into())
        }
        Err(reason) => Outcome::Failed(reason),
    }
}

/// DeepSeek Harness: a host that runs AskHuman's plugin renames the session on its own session
/// controller, which is what the person's rename in the host's screen does. The host shows the
/// title at once and keeps it with the session.
async fn dsh(manager: &crate::dsh_host::Manager, request: &Request) -> Outcome {
    use crate::dsh_host::{rename, Rename, RENAME_TIMEOUT};
    match rename(
        manager,
        &request.session_id,
        &request.title,
        request.host_pid,
        RENAME_TIMEOUT,
    )
    .await
    {
        Rename::Written => Outcome::Written,
        Rename::NoHost => {
            Outcome::Skipped("no connected DeepSeek Harness host can rename a session".into())
        }
        Rename::NotHeld => {
            Outcome::Skipped("no connected DeepSeek Harness host holds this session".into())
        }
        Rename::Failed(reason) => Outcome::Failed(reason),
    }
}

async fn codex(request: Request) -> Outcome {
    use crate::codex_desktop::actions::{rename_thread, RenameFailure, ThreadRename};
    // Codex thread IDs are UUIDs; anything else is not a thread it could have saved.
    if uuid::Uuid::parse_str(&request.session_id).is_err() {
        return Outcome::Skipped("not a Codex thread id".into());
    }
    let Request {
        session_id,
        title,
        codex,
        ..
    } = request;
    let rename = tokio::task::spawn_blocking(move || rename_thread(&codex, &session_id, &title));
    match tokio::time::timeout(CODEX_BUDGET, rename).await {
        Ok(Ok(Ok(ThreadRename::Renamed))) => Outcome::Written,
        Ok(Ok(Ok(ThreadRename::UnknownThread))) => {
            Outcome::Skipped("Codex has no saved thread with this id".into())
        }
        Ok(Ok(Err(RenameFailure::Unavailable(reason)))) => Outcome::Skipped(reason),
        Ok(Ok(Err(RenameFailure::Failed(reason)))) => Outcome::Failed(reason),
        Ok(Err(joined)) => Outcome::Failed(joined.to_string()),
        Err(_) => Outcome::Failed("Codex's runtime did not answer in time".into()),
    }
}

async fn pi(manager: &crate::pi_host::Manager, request: Request) -> Outcome {
    use crate::pi_host::{self, RenameOutcome};
    let sid = &request.session_id;
    if pi_host::can_deliver(manager, sid) {
        let Some(entry) = super::session_titles::get_entry(AgentKind::Pi, sid)
            .filter(|entry| entry.title == request.title)
        else {
            return Outcome::Skipped("the title was changed or cleared".into());
        };
        match pi_host::rename(
            manager,
            sid,
            &request.title,
            entry.native_synced_title,
            pi_host::COMMAND_TIMEOUT,
        )
        .await
        {
            RenameOutcome::Applied => return Outcome::Written,
            RenameOutcome::Protected(name) => return Outcome::Protected(name),
            RenameOutcome::Failed(reason) => return Outcome::Failed(reason),
            RenameOutcome::Skipped => {}
        }
    }
    queue_for_agent(request).await
}

async fn queue_for_agent(request: Request) -> Outcome {
    let queued = tokio::task::spawn_blocking(move || {
        let active = if request.kind == AgentKind::Pi {
            crate::pi_host::enabled(&request.session_id)
        } else {
            crate::integrations::agent_lifecycle::tracking_installed(AgentKind::Claude)
        };
        if !active {
            return Outcome::Skipped(format!(
                "{} has no active title receiver",
                request.kind.label()
            ));
        }
        match queue_in(
            &crate::paths::native_title_outbox_dir(),
            request.kind,
            &request.session_id,
            &request.title,
            now_ms(),
        ) {
            Ok(()) => Outcome::Queued,
            Err(reason) => Outcome::Failed(reason.to_string()),
        }
    })
    .await;
    queued.unwrap_or_else(|joined| Outcome::Failed(joined.to_string()))
}

// ── The outbox: titles that wait for an Agent to take them ──

/// A queued title older than this is not worth applying any more.
const OUTBOX_TTL_MS: u64 = 24 * 3600 * 1000;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Queued {
    title: String,
    queued_at_ms: u64,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// The file that holds a session's queued title; `None` for an id that is not safe as a file name.
fn outbox_file(dir: &Path, kind: AgentKind, session_id: &str) -> Option<PathBuf> {
    let id = session_id.trim();
    let safe = !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && id != "."
        && id != "..";
    safe.then(|| dir.join(format!("{}-{id}.json", kind.as_str())))
}

/// Queue a title for a session, replacing one that still waits.
fn queue_in(
    dir: &Path,
    kind: AgentKind,
    session_id: &str,
    title: &str,
    now: u64,
) -> std::io::Result<()> {
    use std::io::Write;
    let Some(file) = outbox_file(dir, kind, session_id) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the session id cannot name a file",
        ));
    };
    std::fs::create_dir_all(dir)?;
    let entry = Queued {
        title: title.to_string(),
        queued_at_ms: now,
    };
    let json = serde_json::to_vec(&entry)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let tmp = file.with_extension(format!("tmp-{}", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = options
        .open(&tmp)
        .and_then(|mut handle| handle.write_all(&json))
        .and_then(|()| std::fs::rename(&tmp, &file));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Take the queued title of a session, if one waits and is still fresh. The entry is claimed by
/// renaming it first, so a title queued while this one is read is kept for the next time.
fn take_in(dir: &Path, kind: AgentKind, session_id: &str, now: u64) -> Option<Queued> {
    let file = outbox_file(dir, kind, session_id)?;
    let claimed = file.with_extension(format!("claimed-{}", std::process::id()));
    std::fs::rename(&file, &claimed).ok()?;
    let text = std::fs::read_to_string(&claimed);
    let _ = std::fs::remove_file(&claimed);
    let entry: Queued = serde_json::from_str(&text.ok()?).ok()?;
    (now.saturating_sub(entry.queued_at_ms) <= OUTBOX_TTL_MS).then_some(entry)
}

fn discard_in(dir: &Path, kind: AgentKind, session_id: &str) {
    if let Some(file) = outbox_file(dir, kind, session_id) {
        let _ = std::fs::remove_file(file);
    }
}

/// Check-in and legacy polls claim from the same outbox.
pub(crate) fn take_pi_title(session_id: &str, enabled: bool) -> Option<super::control::PiRename> {
    let dir = crate::paths::native_title_outbox_dir();
    take_pi_title_in(&dir, session_id, enabled, now_ms())
}

fn take_pi_title_in(
    dir: &Path,
    session_id: &str,
    enabled: bool,
    now: u64,
) -> Option<super::control::PiRename> {
    let kind = AgentKind::Pi;
    // Most control messages have nothing to do with naming. Avoid a rename syscall
    // and reading the title store when there is no queued title.
    if !outbox_file(dir, kind, session_id)?.is_file() {
        return None;
    }
    let queued = take_in(dir, kind, session_id, now)?;
    if !enabled {
        return None;
    }
    let entry = super::session_titles::get_entry(kind, session_id)?;
    (queued.title == entry.title).then_some(super::control::PiRename {
        title: queued.title,
        previous: entry.native_synced_title,
    })
}

/// The Claude Code hook events whose answer can name the conversation. Claude Code applies
/// `sessionTitle` from these two only (investigated: `PreToolUse`, `PostToolUse` and `Stop` ignore
/// it), so a title written in the middle of a turn waits for the next prompt or the next start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaudeHook {
    SessionStart,
    UserPromptSubmit,
}

impl ClaudeHook {
    fn event_name(self) -> &'static str {
        match self {
            Self::SessionStart => "SessionStart",
            Self::UserPromptSubmit => "UserPromptSubmit",
        }
    }

    /// The hook that answers for a lifecycle event, if it is one that takes a title.
    pub fn answering(kind: AgentKind, event: super::LifecycleEvent) -> Option<Self> {
        use super::LifecycleEvent;
        match (kind, event) {
            (AgentKind::Claude, LifecycleEvent::SessionStart) => Some(Self::SessionStart),
            (AgentKind::Claude, LifecycleEvent::TurnStart) => Some(Self::UserPromptSubmit),
            _ => None,
        }
    }
}

/// What a Claude Code hook prints to name the conversation, when a title waits for it:
/// `hookSpecificOutput.sessionTitle`, which Claude Code applies like `/rename`. `None` when
/// nothing waits, when the conversation already carries that name, or when the person renamed it
/// after the title was queued (their name wins).
pub fn claude_hook_answer(
    hook: ClaudeHook,
    session_id: &str,
    transcript: Option<&Path>,
) -> Option<String> {
    let dir = crate::paths::native_title_outbox_dir();
    // A title queued while the switches were on is not applied once they are off.
    let cfg = crate::config::AppConfig::load_without_secrets().session_title;
    if !cfg.enabled() || !cfg.sync_native {
        discard_in(&dir, AgentKind::Claude, session_id);
        return None;
    }
    claude_hook_answer_in(&dir, hook, session_id, transcript, now_ms())
}

fn claude_hook_answer_in(
    dir: &Path,
    hook: ClaudeHook,
    session_id: &str,
    transcript: Option<&Path>,
    now: u64,
) -> Option<String> {
    use super::session_titles;
    let queued = take_in(dir, AgentKind::Claude, session_id, now)?;
    // The old outbox baseline could be a user's name. Only replace a custom title
    // the daemon recognized as ours, and only while the queued request is current.
    let entry = session_titles::get_entry(AgentKind::Claude, session_id)?;
    if entry.title != queued.title {
        return None;
    }
    let current = super::title::claude_title_before_update(session_id, transcript).ok()?;
    if current != entry.native_synced_title || current.as_deref() == Some(&queued.title) {
        return None;
    }
    Some(
        json!({"hookSpecificOutput": {
            "hookEventName": hook.event_name(),
            "sessionTitle": queued.title,
        }})
        .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: &str = "16424503-5d90-4967-83c5-d2dcf6bd3d06";

    fn transcript(dir: &Path, lines: &[&str]) -> PathBuf {
        let path = dir.join("transcript.jsonl");
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        path
    }

    #[test]
    fn the_level_table_says_when_each_agent_shows_a_title() {
        assert_eq!(level(AgentKind::Cursor), Level::Live);
        assert_eq!(level(AgentKind::Antigravity), Level::Live);
        assert_eq!(level(AgentKind::Codex), Level::Live);
        assert_eq!(level(AgentKind::Dsh), Level::Live);
        assert_eq!(level(AgentKind::Claude), Level::Later);
        assert_eq!(
            level(AgentKind::Grok),
            if cfg!(unix) { Level::Live } else { Level::None }
        );
        assert_eq!(level(AgentKind::Pi), Level::Live);
        // The daemon writes for every Agent that has a channel, except the one only the Agent's
        // own process can reach.
        let mut writes: Vec<_> = AgentKind::ALL
            .into_iter()
            .filter(|kind| daemon_writes(*kind))
            .map(AgentKind::as_str)
            .collect();
        writes.sort_unstable();
        let mut expected = vec!["claude", "codex", "cursor", "dsh"];
        if cfg!(unix) {
            expected.push("grok");
        }
        expected.push("pi");
        assert_eq!(writes, expected);
    }

    #[test]
    fn pi_rename_is_consumed_once_only_for_the_current_enabled_title() {
        use super::super::{control::PiRename, session_titles};
        let dir = tempfile::tempdir().unwrap();
        let now = 1_700_000_000_000;
        let kind = AgentKind::Pi;
        let queue = |name| queue_in(dir.path(), kind, SESSION, name, now).unwrap();
        let take = |enabled| take_pi_title_in(dir.path(), SESSION, enabled, now);
        session_titles::with_test_file(&dir.path().join("titles.json"), || {
            session_titles::set_with_baseline(kind, SESSION, "First", None).unwrap();
            session_titles::mark_native_synced(kind, SESSION, "First");
            session_titles::set_with_baseline(kind, SESSION, "Next", Some("First")).unwrap();
            queue("First");
            assert_eq!(take(true), None);
            queue("Next");
            assert_eq!(take(false), None);
            assert_eq!(take(true), None);
            queue("Next");
            assert_eq!(
                take(true),
                Some(PiRename {
                    title: "Next".into(),
                    previous: Some("First".into())
                })
            );
            assert_eq!(take(true), None);
            queue("Next");
            session_titles::clear(kind, SESSION);
            assert_eq!(take(true), None);
        });
    }

    #[test]
    fn a_queued_title_is_taken_once_and_newer_ones_replace_older_ones() {
        let dir = tempfile::tempdir().unwrap();
        let now = 1_700_000_000_000u64;
        queue_in(dir.path(), AgentKind::Claude, SESSION, "First", now).unwrap();
        queue_in(dir.path(), AgentKind::Claude, SESSION, "Second", now + 1).unwrap();
        let taken = take_in(dir.path(), AgentKind::Claude, SESSION, now + 2).unwrap();
        assert_eq!(taken.title, "Second");
        assert!(take_in(dir.path(), AgentKind::Claude, SESSION, now + 3).is_none());
        let leftovers: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn a_title_that_waited_too_long_or_belongs_elsewhere_is_not_taken() {
        let dir = tempfile::tempdir().unwrap();
        let now = 1_700_000_000_000u64;
        queue_in(dir.path(), AgentKind::Claude, SESSION, "Stale", now).unwrap();
        assert!(take_in(
            dir.path(),
            AgentKind::Claude,
            SESSION,
            now + OUTBOX_TTL_MS + 1
        )
        .is_none());

        queue_in(dir.path(), AgentKind::Claude, SESSION, "Mine", now).unwrap();
        assert!(take_in(dir.path(), AgentKind::Claude, "another-session", now).is_none());
        assert!(take_in(dir.path(), AgentKind::Codex, SESSION, now).is_none());
        discard_in(dir.path(), AgentKind::Claude, SESSION);
        assert!(take_in(dir.path(), AgentKind::Claude, SESSION, now).is_none());
    }

    #[test]
    fn a_session_id_that_cannot_be_a_file_name_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        for id in ["", "..", "a/b", "a\\b", "x y", &"a".repeat(200)] {
            assert!(
                queue_in(dir.path(), AgentKind::Claude, id, "T", 1).is_err(),
                "{id:?}"
            );
            assert!(take_in(dir.path(), AgentKind::Claude, id, 1).is_none());
        }
        assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
    }

    #[test]
    fn each_claude_hook_answers_once_in_its_own_words() {
        use super::super::session_titles;
        let dir = tempfile::tempdir().unwrap();
        let now = 1_700_000_000_000u64;
        session_titles::with_test_file(&dir.path().join("titles.json"), || {
            session_titles::set_with_baseline(AgentKind::Claude, SESSION, "Fix the build", None)
                .unwrap();
            for hook in [ClaudeHook::SessionStart, ClaudeHook::UserPromptSubmit] {
                queue_in(dir.path(), AgentKind::Claude, SESSION, "Fix the build", now).unwrap();
                let answer = || claude_hook_answer_in(dir.path(), hook, SESSION, None, now + 1);
                let value: serde_json::Value = serde_json::from_str(&answer().unwrap()).unwrap();
                assert_eq!(
                    value,
                    json!({"hookSpecificOutput": {
                        "hookEventName": hook.event_name(),
                        "sessionTitle": "Fix the build"
                    }})
                );
                assert!(answer().is_none());
            }
        });
    }

    #[test]
    fn only_claude_codes_prompt_and_start_hooks_answer_with_a_title() {
        use super::super::LifecycleEvent;
        assert_eq!(
            ClaudeHook::answering(AgentKind::Claude, LifecycleEvent::TurnStart),
            Some(ClaudeHook::UserPromptSubmit)
        );
        assert_eq!(
            ClaudeHook::answering(AgentKind::Claude, LifecycleEvent::SessionStart),
            Some(ClaudeHook::SessionStart)
        );
        // Tool calls, the end of a turn and the end of a session ignore the field.
        for event in [
            LifecycleEvent::Activity,
            LifecycleEvent::TurnEnd,
            LifecycleEvent::SessionEnd,
        ] {
            assert_eq!(ClaudeHook::answering(AgentKind::Claude, event), None);
        }
        // Another Agent's hook prints nothing that Claude Code could read as a title.
        for kind in [AgentKind::Cursor, AgentKind::Codex, AgentKind::Grok] {
            assert_eq!(ClaudeHook::answering(kind, LifecycleEvent::TurnStart), None);
        }
    }

    #[test]
    fn claude_hook_only_replaces_a_known_agent_title_for_the_current_request() {
        use super::super::session_titles;
        let dir = tempfile::tempdir().unwrap();
        let now = 1_700_000_000_000u64;
        let kind = AgentKind::Claude;
        let check = |name: &str| {
            let line = json!({"type":"custom-title","customTitle":name}).to_string();
            let path = transcript(dir.path(), &[&line]);
            claude_hook_answer_in(
                dir.path(),
                ClaudeHook::UserPromptSubmit,
                SESSION,
                Some(&path),
                now + 1,
            )
        };
        let queue = |title| queue_in(dir.path(), kind, SESSION, title, now).unwrap();
        let set = |title, current| {
            session_titles::set_with_baseline(kind, SESSION, title, current).unwrap()
        };
        session_titles::with_test_file(&dir.path().join("titles.json"), || {
            set("First", None);
            // Older versions queued pre-existing manual names as replacement candidates.
            let old = json!({"title":"First", "baseline":"My own name", "queuedAtMs":now});
            std::fs::write(
                outbox_file(dir.path(), kind, SESSION).unwrap(),
                old.to_string(),
            )
            .unwrap();
            assert!(check("My own name").is_none());
            queue("First");
            assert!(check("First").is_none());

            set("Next", Some("First"));
            queue("Next");
            assert!(check("First").is_some());
            queue("Next");
            assert!(check("Renamed since").is_none());
            queue("Next");
            set("Latest", Some("First"));
            assert!(check("First").is_none());
            queue("Latest");
            assert!(check("First").is_some());
            queue("Latest");
            session_titles::clear(kind, SESSION);
            assert!(check("First").is_none());
        });
    }

    #[tokio::test]
    async fn the_system_writer_leaves_the_agents_without_a_channel_alone() {
        let request = |kind| Request {
            kind,
            session_id: SESSION.into(),
            title: "Anything".into(),
            codex: crate::codex_desktop::Config::default(),
            host_pid: None,
        };
        for kind in [AgentKind::Grok, AgentKind::Antigravity] {
            assert!(
                matches!(SystemWriter.write(request(kind)).await, Outcome::Skipped(_)),
                "{kind:?}"
            );
        }
        // A Codex id that is no UUID never starts a runtime.
        let mut codex = request(AgentKind::Codex);
        codex.session_id = "not-a-thread".into();
        assert!(matches!(
            SystemWriter.write(codex).await,
            Outcome::Skipped(_)
        ));
    }

    /// A connected DeepSeek Harness host that answers the title command with `outcome`, and the
    /// commands it was asked.
    fn dsh_host(
        manager: &std::sync::Arc<crate::dsh_host::Manager>,
        pid: u32,
        title: bool,
        outcome: crate::dsh_host::Outcome,
    ) -> std::sync::Arc<std::sync::Mutex<Vec<crate::dsh_host::Command>>> {
        use crate::dsh_host::{Abilities, CheckIn, Down, LINK_VERSION};
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let id = format!("host-{pid}");
        let (generation, mut receiver) = manager
            .attach(
                &CheckIn {
                    id: id.clone(),
                    link_version: LINK_VERSION,
                    version: "1.0.0".into(),
                    pid,
                    bridge_pid: pid + 1,
                    profile: None,
                    dsh_version: None,
                    home: None,
                    launch_id: None,
                    abilities: Abilities {
                        title,
                        ..Abilities::default()
                    },
                },
                u64::from(pid),
            )
            .unwrap();
        let (manager, log) = (manager.clone(), asked.clone());
        tokio::spawn(async move {
            while let Some(outbound) = receiver.recv().await {
                if let Some(written) = outbound.written {
                    let _ = written.send(true);
                }
                if let Down::Run {
                    command_id,
                    command,
                } = outbound.frame
                {
                    log.lock().unwrap().push(command);
                    manager.complete(&id, generation, &command_id, outcome.clone());
                }
            }
        });
        asked
    }

    fn dsh_request(host_pid: Option<u32>) -> Request {
        Request {
            kind: AgentKind::Dsh,
            session_id: "019e0000-0000-7000-8000-000000000001".into(),
            title: "Fix the login".into(),
            codex: crate::codex_desktop::Config::default(),
            host_pid,
        }
    }

    #[tokio::test]
    async fn a_dsh_title_is_written_through_the_host_that_reported_the_session() {
        use crate::dsh_host::{Command, Manager, Outcome as Answer};
        let manager = std::sync::Arc::new(Manager::new());
        let other = dsh_host(
            &manager,
            100,
            true,
            Answer::success(serde_json::Value::Null),
        );
        let owner = dsh_host(
            &manager,
            200,
            true,
            Answer::success(serde_json::Value::Null),
        );
        assert_eq!(
            dsh(&manager, &dsh_request(Some(200))).await,
            Outcome::Written
        );
        assert!(other.lock().unwrap().is_empty());
        assert_eq!(
            owner.lock().unwrap().as_slice(),
            [Command::Title {
                session_id: "019e0000-0000-7000-8000-000000000001".into(),
                title: "Fix the login".into(),
            }]
        );
    }

    #[tokio::test]
    async fn a_dsh_title_without_a_host_that_can_take_it_is_skipped_not_failed() {
        use crate::dsh_host::{Manager, Outcome as Answer};
        let manager = std::sync::Arc::new(Manager::new());
        // Nobody is connected.
        assert!(matches!(
            dsh(&manager, &dsh_request(None)).await,
            Outcome::Skipped(_)
        ));
        // A host that cannot rename is not asked.
        let mute = dsh_host(
            &manager,
            100,
            false,
            Answer::success(serde_json::Value::Null),
        );
        assert!(matches!(
            dsh(&manager, &dsh_request(Some(100))).await,
            Outcome::Skipped(_)
        ));
        assert!(mute.lock().unwrap().is_empty());
        // A host that does not hold the session leaves the title waiting for nobody.
        let other = std::sync::Arc::new(Manager::new());
        dsh_host(
            &other,
            300,
            true,
            Answer::failure("sessionNotFound", "no such session"),
        );
        assert!(matches!(
            dsh(&other, &dsh_request(Some(300))).await,
            Outcome::Skipped(_)
        ));
    }

    #[tokio::test]
    async fn a_dsh_host_that_refuses_the_title_is_a_failure() {
        use crate::dsh_host::{Manager, Outcome as Answer};
        let manager = std::sync::Arc::new(Manager::new());
        dsh_host(
            &manager,
            100,
            true,
            Answer::failure("failed", "the log is read-only"),
        );
        assert_eq!(
            dsh(&manager, &dsh_request(Some(100))).await,
            Outcome::Failed("failed: the log is read-only".into())
        );
    }
}
