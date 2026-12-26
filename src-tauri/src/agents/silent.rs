use super::AgentKind;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

pub const SILENT_ENV: &str = "ASKHUMAN_SILENT";
pub const PARENT_SESSION_ID_ENV: &str = "ASKHUMAN_PARENT_SESSION_ID";
pub const SUB_LABEL_ENV: &str = "ASKHUMAN_SUB_LABEL";
pub const REASON_ENV_SILENT: &str = "askhuman_silent_env";
pub const REASON_MARKER_SILENT: &str = "askhuman_silent_marker";
pub const SILENT_MESSAGE: &str = "AskHuman is disabled in this silent session (`ASKHUMAN_SILENT`).\nDo not retry or contact the human; complete the task and return your result directly.";
const TTL_MS: u64 = 14 * 24 * 60 * 60 * 1000;

pub fn parse_env_flag(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

pub fn env_is_silent() -> bool {
    std::env::var(SILENT_ENV).is_ok_and(|s| parse_env_flag(&s))
}

pub fn env_silent_reason() -> Option<&'static str> {
    env_is_silent().then_some(REASON_ENV_SILENT)
}

pub fn parent_session_id_in(env: &HashMap<String, String>) -> Option<String> {
    let id = env.get(PARENT_SESSION_ID_ENV)?.trim();
    (!id.is_empty() && id.chars().count() <= 128 && !id.chars().any(char::is_control))
        .then(|| id.to_owned())
}

pub fn sub_label_in(env: &HashMap<String, String>) -> Option<String> {
    super::title_sync::clean_title(env.get(SUB_LABEL_ENV)?).map(|t| t.text)
}

pub(super) fn lineage(
    silent: bool,
    env: &HashMap<String, String>,
) -> (Option<String>, Option<String>) {
    if silent {
        (parent_session_id_in(env), sub_label_in(env))
    } else {
        (None, None)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Marker {
    v: u8,
    agent: String,
    session_id: String,
    ts_ms: u64,
}

fn marker_file(dir: &Path, kind: AgentKind, sid: &str) -> PathBuf {
    let hash = Sha256::digest(format!("{}:{}", kind.as_str(), sid));
    dir.join(format!("{hash:x}.json"))
}

fn write_marker(dir: &Path, kind: AgentKind, sid: &str, now: u64) {
    let marker = Marker {
        v: 1,
        agent: kind.as_str().into(),
        session_id: sid.into(),
        ts_ms: now,
    };
    let bytes = serde_json::to_vec(&marker).expect("serializable silent marker");
    if crate::integrations::hook_edit::atomic_write(&marker_file(dir, kind, sid), &bytes).is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.take(200).flatten() {
        if entry.path().extension().is_some_and(|ext| ext == "json")
            && entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > Duration::from_millis(TTL_MS))
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn read_marker(dir: &Path, kind: AgentKind, sid: &str, now: u64) -> Option<&'static str> {
    let bytes = fs::read(marker_file(dir, kind, sid)).ok()?;
    let marker: Marker = serde_json::from_slice(&bytes).ok()?;
    (marker.v == 1
        && marker.agent == kind.as_str()
        && marker.session_id == sid
        && now.saturating_sub(marker.ts_ms) < TTL_MS)
        .then_some(REASON_MARKER_SILENT)
}

pub fn marker_silenced(kind: AgentKind, session_id: &str) -> Option<&'static str> {
    let sid = session_id.trim();
    if sid.is_empty() {
        return None;
    }
    read_marker(
        &crate::paths::silent_session_marker_dir(),
        kind,
        sid,
        crate::history::now_ms() as u64,
    )
}

pub fn sync_session_start(
    kind: AgentKind,
    session_id: &str,
    is_compact: bool,
) -> Option<&'static str> {
    classify_in(
        &crate::paths::silent_session_marker_dir(),
        kind,
        session_id.trim(),
        env_is_silent(),
        !is_compact,
    )
}

pub fn classify_hook(kind: AgentKind, session_id: &str) -> Option<&'static str> {
    classify_in(
        &crate::paths::silent_session_marker_dir(),
        kind,
        session_id.trim(),
        env_is_silent(),
        false,
    )
}

fn classify_in(
    dir: &Path,
    kind: AgentKind,
    sid: &str,
    silent: bool,
    interactive_start: bool,
) -> Option<&'static str> {
    if sid.is_empty() {
        return silent.then_some(REASON_ENV_SILENT);
    }
    let now = crate::history::now_ms() as u64;
    if silent {
        write_marker(dir, kind, sid, now);
        return Some(REASON_ENV_SILENT);
    }
    if !interactive_start {
        return read_marker(dir, kind, sid, now);
    }
    let _ = fs::remove_file(marker_file(dir, kind, sid));
    None
}

pub fn log_suppressed(
    component: &'static str,
    agent: Option<&str>,
    session_id: Option<&str>,
    tool: Option<&str>,
    reason: &str,
) {
    crate::daemon::lifecycle::log_guard_audit(crate::daemon::lifecycle::GuardAudit {
        component,
        action: "suppressed",
        reason,
        tool,
        agent,
        thread_source: Some("silent_env"),
        session_id,
        thread_id: None,
        turn_id: None,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flags_and_lineage() {
        let mut env = HashMap::new();
        for raw in ["1", " True ", "YES", "on"] {
            assert!(parse_env_flag(raw));
        }
        for raw in ["0", "off", "no", "unknown", ""] {
            assert!(!parse_env_flag(raw));
        }
        for raw in [" ", "a\0b", "a\nb", &"a".repeat(129)] {
            env.insert(PARENT_SESSION_ID_ENV.into(), raw.into());
            assert_eq!(parent_session_id_in(&env), None);
        }
        env.insert(PARENT_SESSION_ID_ENV.into(), " parent ".into());
        env.insert(SUB_LABEL_ENV.into(), " label ".into());
        assert_eq!(parent_session_id_in(&env).as_deref(), Some("parent"));
        assert_eq!(sub_label_in(&env).as_deref(), Some("label"));
        assert_eq!(lineage(false, &env), (None, None));
        assert_eq!(
            lineage(true, &env),
            (Some("parent".into()), Some("label".into()))
        );
    }

    #[test]
    fn compact_keeps_the_marker_and_interactive_resume_clears_it() {
        let dir = tempfile::tempdir().unwrap();
        let classify =
            |silent, start| classify_in(dir.path(), AgentKind::Codex, "sid", silent, start);
        assert_eq!(classify(true, true), Some(REASON_ENV_SILENT));
        assert_eq!(classify(false, false), Some(REASON_MARKER_SILENT));
        assert_eq!(classify(false, true), None);
        assert_eq!(classify(false, false), None);
        assert_eq!(classify(true, false), Some(REASON_ENV_SILENT));
        assert_eq!(classify(false, false), Some(REASON_MARKER_SILENT));
    }

    #[test]
    fn markers_are_scoped_and_expire() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let kind = AgentKind::Codex;
        write_marker(path, kind, "sid", 100);
        assert_eq!(
            read_marker(path, kind, "sid", 101),
            Some(REASON_MARKER_SILENT)
        );
        assert_eq!(read_marker(path, AgentKind::Claude, "sid", 101), None);
        assert_eq!(read_marker(path, kind, "other", 101), None);
        assert_eq!(read_marker(path, kind, "sid", 100 + TTL_MS), None);
        fs::write(marker_file(path, kind, "sid"), "broken").unwrap();
        assert_eq!(read_marker(path, kind, "sid", 101), None);
    }
}
