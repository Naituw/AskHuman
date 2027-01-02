//! A task that waits for the `dsh web` AskHuman is starting for it
//! (docs/specs/deepseek-harness-integration.md §6.8, D15).
//!
//! `dsh web` takes no prompt, so a task started in a terminal is created on the host once the host
//! is up and has checked in. Whoever creates the launch record (the phone, IM or the New Task
//! window, each in its own process) writes the task here under the launch id; the daemon claims it
//! when the host that carries that id connects. A file is used because the process that opens the
//! terminal is not always the daemon, and because it must survive a daemon that restarts while
//! `dsh web` is still starting.

use super::NewTask;
use crate::integrations::agent_launch::{LaunchPermission, LaunchRecord, LaunchSource};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The permission preset a "YOLO" task asks for: the host's full-access preset.
pub const YOLO_PRESET: &str = "danger-full-access";

/// How long a staged task waits for its host. The terminal and `dsh web` start well within it; a
/// launch record is valid for as long.
const STAGED_TTL_SECS: u64 = 10 * 60;

/// A task and who asked for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Staged {
    pub launch_id: String,
    pub expires_at: u64,
    /// Who asked: the reply to a failure goes there.
    pub source: StagedSource,
    pub task: NewTask,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedSource {
    pub channel: String,
    pub target: String,
}

impl From<&LaunchSource> for StagedSource {
    fn from(source: &LaunchSource) -> Self {
        Self {
            channel: source.channel.clone(),
            target: source.target.clone(),
        }
    }
}

/// The task a launch record asks for, in the words of a host command.
pub fn task_of(record: &LaunchRecord) -> NewTask {
    NewTask {
        operation_id: record.id.clone(),
        directory: record.cwd.clone(),
        prompt: crate::integrations::agent_launch::task_with_attachments(
            &record.task,
            &record.files,
            &record.warnings,
        ),
        title: None,
        model: record.model.clone(),
        reasoning_effort: record.effort.clone(),
        permission: (record.permission == LaunchPermission::Yolo).then(|| YOLO_PRESET.to_string()),
    }
}

/// Writes the task of a record that is about to open `dsh web`. Called when the record is
/// created, so the task is on disk before the terminal exists.
pub fn stage(record: &LaunchRecord) -> anyhow::Result<()> {
    stage_in(&crate::paths::dsh_launches_dir(), record, now_secs())
}

/// Takes the task staged for `launch_id`, once: whoever claims it first owns it. `None` when
/// there is none, it was claimed already or it has expired.
pub fn claim(launch_id: &str) -> Option<Staged> {
    claim_in(&crate::paths::dsh_launches_dir(), launch_id, now_secs())
}

/// Drops what was staged for `launch_id`, when the terminal could not be opened.
pub fn unstage(launch_id: &str) {
    if let Some(path) = file_in(&crate::paths::dsh_launches_dir(), launch_id) {
        let _ = std::fs::remove_file(path);
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// The file of `launch_id`; `None` for anything that is not a UUID, so an id can never name a path
/// outside the directory.
fn file_in(directory: &Path, launch_id: &str) -> Option<PathBuf> {
    uuid::Uuid::parse_str(launch_id).ok()?;
    Some(directory.join(format!("{launch_id}.json")))
}

fn stage_in(directory: &Path, record: &LaunchRecord, now: u64) -> anyhow::Result<()> {
    let path = file_in(directory, &record.id)
        .ok_or_else(|| anyhow::anyhow!("a launch id must be a UUID"))?;
    drop_expired(directory, now);
    let staged = Staged {
        launch_id: record.id.clone(),
        expires_at: now + STAGED_TTL_SECS,
        source: StagedSource::from(&record.source),
        task: task_of(record),
    };
    crate::integrations::hook_edit::atomic_write_private(&path, &serde_json::to_vec(&staged)?)
}

fn claim_in(directory: &Path, launch_id: &str, now: u64) -> Option<Staged> {
    let path = file_in(directory, launch_id)?;
    // Renaming is what makes the claim exclusive: of two claimers only one finds the file.
    let claimed = path.with_extension(format!("claimed-{}", uuid::Uuid::new_v4()));
    std::fs::rename(&path, &claimed).ok()?;
    let staged = std::fs::read(&claimed)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Staged>(&bytes).ok());
    let _ = std::fs::remove_file(&claimed);
    staged.filter(|staged| staged.launch_id == launch_id && staged.expires_at > now)
}

/// Removes what nobody came for, so a launch whose terminal never opened leaves nothing behind.
fn drop_expired(directory: &Path, now: u64) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // Another process may be in the middle of writing or claiming one: only a finished file
        // is looked at.
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let expired = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Staged>(&bytes).ok())
            .is_none_or(|staged| staged.expires_at <= now);
        if expired {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::AgentKind;

    fn record(id: &str) -> LaunchRecord {
        LaunchRecord {
            id: id.to_string(),
            created_at: 0,
            expires_at: 0,
            source: LaunchSource {
                channel: "ios".into(),
                target: "phone-1".into(),
            },
            task: "Fix the build".into(),
            task_sha256: String::new(),
            files: Vec::new(),
            warnings: Vec::new(),
            payload_sha256: String::new(),
            cwd: crate::dsh_host::TEST_PROJECT_DIR.into(),
            kind: AgentKind::Dsh,
            permission: LaunchPermission::AgentDefault,
            executable: "/usr/local/bin/dsh".into(),
            prefix_args: Vec::new(),
            launch_env: Default::default(),
            custom_launch: false,
            powershell_executable: None,
            askhuman_executable: "/usr/local/bin/AskHuman".into(),
            launch_mode: Default::default(),
            model: None,
            effort: None,
            speed: None,
            allow_max: None,
            approve_workspace: false,
            raw_command: false,
            read_only: false,
            keep_open_on_error: false,
            control_token: None,
            ctrl_socket_path: None,
        }
    }

    const ID: &str = "0b7f2c1e-aaaa-4bbb-8ccc-ddddeeeeffff";

    #[test]
    fn the_task_of_a_record_is_what_the_host_is_asked_to_create() {
        let mut yolo = record(ID);
        yolo.permission = LaunchPermission::Yolo;
        yolo.model = Some("deepseek/deepseek-chat".into());
        yolo.effort = Some("high".into());
        let task = task_of(&yolo);
        assert_eq!(task.operation_id, ID);
        assert_eq!(task.directory, crate::dsh_host::TEST_PROJECT_DIR);
        assert_eq!(task.prompt, "Fix the build");
        assert_eq!(task.model.as_deref(), Some("deepseek/deepseek-chat"));
        assert_eq!(task.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(task.permission.as_deref(), Some(YOLO_PRESET));
        // The host's own default stays the host's.
        assert_eq!(task_of(&record(ID)).permission, None);
    }

    #[test]
    fn attachments_travel_in_the_prompt_as_they_do_on_the_command_line() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("notes.txt");
        std::fs::write(&file, "hello").unwrap();
        let mut with_file = record(ID);
        with_file.files = vec![file.to_string_lossy().into_owned()];
        let prompt = task_of(&with_file).prompt;
        assert!(
            prompt.starts_with("Fix the build\n\nAttachments (local file paths):"),
            "{prompt}"
        );
        assert!(prompt.contains("notes.txt"), "{prompt}");
    }

    #[test]
    fn a_staged_task_is_claimed_once_by_the_host_that_carries_its_id() {
        let directory = tempfile::tempdir().unwrap();
        let launches = directory.path().join("launches");
        stage_in(&launches, &record(ID), 1_000).unwrap();
        let staged = claim_in(&launches, ID, 1_001).expect("staged");
        assert_eq!(staged.launch_id, ID);
        assert_eq!(staged.source.channel, "ios");
        assert_eq!(staged.task.prompt, "Fix the build");
        // The second claim finds nothing: a task is created on one host, once.
        assert_eq!(claim_in(&launches, ID, 1_002), None);
    }

    #[test]
    fn what_nobody_came_for_expires() {
        let directory = tempfile::tempdir().unwrap();
        let launches = directory.path().join("launches");
        stage_in(&launches, &record(ID), 1_000).unwrap();
        assert_eq!(claim_in(&launches, ID, 1_000 + STAGED_TTL_SECS), None);
        // Staging another launch clears the expired file of an earlier one.
        let old = "11111111-2222-4333-8444-555555555555";
        stage_in(&launches, &record(old), 1_000).unwrap();
        stage_in(&launches, &record(ID), 1_000 + STAGED_TTL_SECS + 1).unwrap();
        assert!(!launches.join(format!("{old}.json")).exists());
        assert!(claim_in(&launches, ID, 1_000 + STAGED_TTL_SECS + 2).is_some());
    }

    #[test]
    fn an_id_that_is_not_a_uuid_names_no_file() {
        let directory = tempfile::tempdir().unwrap();
        for id in ["../outside", "a/b", "", "not-a-uuid"] {
            assert_eq!(claim_in(directory.path(), id, 1), None, "{id:?}");
            assert!(
                stage_in(directory.path(), &record(id), 1).is_err(),
                "{id:?}"
            );
        }
    }

    #[test]
    fn a_file_written_for_another_launch_is_not_taken() {
        let directory = tempfile::tempdir().unwrap();
        let launches = directory.path().join("launches");
        stage_in(&launches, &record(ID), 1_000).unwrap();
        let other = "11111111-2222-4333-8444-555555555555";
        std::fs::rename(
            launches.join(format!("{ID}.json")),
            launches.join(format!("{other}.json")),
        )
        .unwrap();
        assert_eq!(claim_in(&launches, other, 1_001), None);
    }
}
