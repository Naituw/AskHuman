//! Interjections, new tasks and the "take over questions" button (plan §4.7).
//!
//! Slow host work (listing workspaces, starting an Agent) runs outside the actor and continues
//! through [`Cmd::Run`], so questions and answers keep flowing meanwhile.

use std::collections::HashMap;
use std::future::Future;

use serde_json::json;
use sha2::{Digest, Sha256};

use super::hostapi::{InterjectResult, QueueEdit, StagedFile, TaskLaunch};
use super::{Actor, Cmd};
use crate::agents::model_catalog::{valid_effort, valid_model_id};
use crate::agents::skill_catalog::MAX_SKILLS_PER_TASK;
use crate::ios::store::JournalLookup;
use crate::ios::wire::{self, t};

/// The workspaces of the last `task.options` stay valid this long.
const WORKSPACES_TTL_MS: i64 = 30 * 60 * 1000;
/// A started task has this long to show up as an Agent session.
const TASK_MATCH_TIMEOUT_MS: i64 = 60_000;
const MAX_TASK_CHARS: usize = 3000;
const MAX_INTERJECT_CHARS: usize = 20_000;
const MAX_SKILL_NAME_CHARS: usize = 128;
const TASK_SKILLS_BYTES: usize = 64 * 1024;

/// Workspace ids a phone may name in `task.create`.
pub(crate) struct WorkspaceMap {
    pub at: i64,
    pub paths: HashMap<String, String>,
}

/// A task that was started and is waiting for its Agent session.
pub(crate) struct TaskWait {
    pub phone_id: String,
    pub status: wire::TaskStatus,
    pub until: i64,
}

pub(super) fn body_hash(value: &serde_json::Value) -> String {
    let digest = Sha256::digest(serde_json::to_vec(value).unwrap_or_default());
    digest[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// What makes two `task.create` messages the same task: the journal replays the answer to a
/// repeat and calls anything else under the same id a conflict. Optional choices only count when
/// they were picked so older tasks keep their identity across a Mac update.
fn task_identity(create: &wire::TaskCreate) -> serde_json::Value {
    let mut identity = json!({
        "workspaceId": create.workspace_id,
        "agentKind": create.agent_kind,
        "permission": create.permission,
        "todoId": create.todo_id,
        "text": create.text,
    });
    if !create.files.is_empty() {
        identity["files"] = json!(create.files);
    }
    if !create.skills.is_empty() {
        identity["skills"] = json!(create.skills);
    }
    if let Some(speed) = create.speed {
        identity["speed"] = json!(speed);
    }
    if create.allow_max {
        identity["allowMax"] = json!(true);
    }
    if let Some(model) = &create.model {
        identity["model"] = json!(model);
    }
    if let Some(effort) = &create.effort {
        identity["effort"] = json!(effort);
    }
    if let Some(mark) = &create.mark {
        identity["mark"] = json!(mark);
    }
    identity
}

fn interject_identity(send: &wire::InterjectSend) -> serde_json::Value {
    let mut identity = json!({"agentKey": send.agent_key, "text": send.text, "files": send.files});
    if let Some(revision) = send.expected_revision {
        identity["expectedRevision"] = json!(revision);
    }
    identity
}

/// Fit the whole JSON body, including the echoed request fields and JSON-escaped catalog text.
fn fit_task_skills(mut reply: wire::TaskSkills) -> Option<wire::TaskSkills> {
    if serde_json::to_vec(&reply)
        .expect("task skills serialize")
        .len()
        <= TASK_SKILLS_BYTES
    {
        return Some(reply);
    }
    let skills = std::mem::take(&mut reply.skills);
    reply.truncated = Some(true);
    let mut bytes = serde_json::to_vec(&reply)
        .expect("task skills serialize")
        .len();
    if bytes > TASK_SKILLS_BYTES {
        return None;
    }
    for skill in skills {
        bytes += serde_json::to_vec(&skill)
            .expect("skill option serializes")
            .len()
            + usize::from(!reply.skills.is_empty());
        if bytes > TASK_SKILLS_BYTES {
            break;
        }
        reply.skills.push(skill);
    }
    Some(reply)
}

impl Actor {
    /// Runs `work` in the background and hands its result back to the actor.
    pub(super) fn spawn_then<T, Fut>(
        &self,
        work: Fut,
        then: impl FnOnce(&mut Actor, T) + Send + 'static,
    ) where
        T: Send + 'static,
        Fut: Future<Output = T> + Send + 'static,
    {
        let tx = self.cmd_tx.clone();
        tokio::spawn(async move {
            let out = work.await;
            let _ = tx.send(Cmd::Run(Box::new(move |actor| then(actor, out))));
        });
    }

    // ------------------------------------------------------------ interjections

    fn interject_ack(
        &mut self,
        phone_id: &str,
        send: &wire::InterjectSend,
        result: InterjectResult,
    ) -> wire::InterjectAck {
        let ack = wire::InterjectAck {
            notification_registered: None,
            client_msg_id: send.client_msg_id.clone(),
            agent_key: send.agent_key.clone(),
            status: result.status.to_string(),
            reason: result.reason,
            pending: result.pending,
        };
        self.send(phone_id, &ack);
        ack
    }

    pub(super) fn on_interject_send(&mut self, phone_id: &str, send: wire::InterjectSend) {
        self.interject_send_mode(phone_id, send, None);
    }

    pub(super) fn interject_send_mode(
        &mut self,
        phone_id: &str,
        send: wire::InterjectSend,
        mode: Option<QueueEdit>,
    ) {
        let mut identity = interject_identity(&send);
        if let Some(mode) = mode {
            identity["queueEdit"] = json!(mode);
        }
        let hash = body_hash(&identity);
        if let Some(lookup) =
            self.replay_or_start(phone_id, &send.client_msg_id, t::INTERJECT_SEND, &hash)
        {
            self.release_reused_uploads(phone_id, &send.files);
            match lookup {
                JournalLookup::Replay(Some(result)) => {
                    self.send_value(phone_id, &result.msg_type, result.body);
                }
                JournalLookup::Conflict => {
                    self.interject_ack(phone_id, &send, InterjectResult::rejected("conflict"));
                }
                _ if self.live.interject_inflight.contains(&send.client_msg_id) => {
                    // The original delivery will acknowledge this message. Do not submit again.
                }
                _ => {
                    self.interject_ack(phone_id, &send, InterjectResult::rejected("interrupted"));
                }
            }
            return;
        }
        let files = match self.prepare_interject(phone_id, &send, mode) {
            Ok(files) => files,
            Err(result) => {
                self.discard_agent_uploads(phone_id, &send.agent_key, &send.files);
                return self.finish_interject(phone_id, &send, result);
            }
        };
        self.live
            .interject_inflight
            .insert(send.client_msg_id.clone());
        let host = self.host.clone();
        let phone_id = phone_id.to_string();
        let destination = phone_id.clone();
        let message = send.clone();
        self.spawn_then(
            async move {
                if let Some(mode) = mode {
                    return host
                        .edit_remote_interject(
                            mode,
                            &message.client_msg_id,
                            &message.agent_key,
                            message.text.trim(),
                            files,
                            message.expected_revision,
                        )
                        .await;
                }
                host.interject(
                    &destination,
                    &message.client_msg_id,
                    &message.agent_key,
                    message.text.trim(),
                    files,
                )
                .await
            },
            move |actor, result| {
                actor.live.interject_inflight.remove(&send.client_msg_id);
                actor.finish_interject(&phone_id, &send, result);
            },
        );
    }

    fn finish_interject(
        &mut self,
        phone_id: &str,
        send: &wire::InterjectSend,
        result: InterjectResult,
    ) {
        let delivered = result.status != "rejected";
        let notification_registered = result.started_control.as_ref().map(|control| {
            self.activate_control_follow(&send.agent_key, control);
            self.store.state.phone(phone_id).is_some_and(|phone| {
                phone.follow_turns.get(&send.agent_key) == Some(&control.turn_id)
            })
        });
        let ack = wire::InterjectAck {
            client_msg_id: send.client_msg_id.clone(),
            agent_key: send.agent_key.clone(),
            status: result.status.to_string(),
            reason: result.reason,
            pending: result.pending,
            notification_registered,
        };
        self.finish_journal(&send.client_msg_id, t::INTERJECT_ACK, &ack);
        self.send(phone_id, &ack);
        if delivered {
            // The pending marker of the Agent changed: show it without waiting for the next poll.
            self.live.agents_at = 0;
        }
    }

    fn prepare_interject(
        &mut self,
        phone_id: &str,
        send: &wire::InterjectSend,
        mode: Option<QueueEdit>,
    ) -> Result<Vec<StagedFile>, InterjectResult> {
        let text = send.text.trim();
        if text.chars().count() > MAX_INTERJECT_CHARS {
            return Err(InterjectResult::rejected("tooLong"));
        }
        let replace = matches!(mode, Some(QueueEdit::Replace));
        if !replace && text.is_empty() && send.files.is_empty() {
            return Err(InterjectResult::rejected("empty"));
        }
        // The state decides whether the text can still reach the Agent: never go by the cache.
        self.refresh_agents(self.now());
        let Some(agent) = self
            .live
            .agents
            .iter()
            .find(|a| a.key == send.agent_key)
            .cloned()
        else {
            return Err(InterjectResult::rejected("notFound"));
        };
        if !replace && !agent.can_interject.ok {
            let reason = agent
                .can_interject
                .reason
                .as_deref()
                .unwrap_or("notWorking");
            return Err(InterjectResult::rejected(reason));
        }
        let files = match self.take_agent_uploads(phone_id, &send.agent_key, &send.files) {
            Ok(files) => files,
            Err(_) => return Err(InterjectResult::rejected("attachment")),
        };
        let staged: Vec<StagedFile> = files
            .into_iter()
            .map(|file| StagedFile {
                size: std::fs::metadata(&file.path).map(|m| m.len()).unwrap_or(0),
                is_image: file.mime.starts_with("image/"),
                name: file.name,
                mime: file.mime,
                path: file.path,
            })
            .collect();
        Ok(staged)
    }

    pub(super) fn on_interject_clear(&mut self, phone_id: &str, clear: wire::InterjectClear) {
        self.host.interject_clear(&clear.agent_key);
        let mut state = self.host.interject_query(&clear.agent_key, false, false);
        state.client_msg_id = Some(clear.client_msg_id);
        state.text = None;
        self.live.agents_at = 0;
        self.send(phone_id, &state);
    }

    pub(super) fn on_interject_query(&mut self, phone_id: &str, query: wire::InterjectQuery) {
        if query.take {
            let recall_id = query.client_msg_id.as_deref();
            if let Some(id) = recall_id {
                let hash = body_hash(
                    &json!({"agentKey": query.agent_key, "editable": query.editable, "take": true}),
                );
                match self.replay_or_start(phone_id, id, t::INTERJECT_QUERY, &hash) {
                    Some(JournalLookup::Replay(Some(result))) => {
                        self.send_value(phone_id, &result.msg_type, result.body);
                        return;
                    }
                    Some(_) => {
                        // Conflict or interrupted journal before commit: reply read-only without mutating.
                        let mut fallback =
                            self.host.interject_query(&query.agent_key, false, false);
                        fallback.client_msg_id = query.client_msg_id;
                        fallback.text = None;
                        fallback.recalled = None;
                        self.send(phone_id, &fallback);
                        return;
                    }
                    None => {}
                }
            }
            let client_msg_id = query.client_msg_id.clone();
            let host = self.host.clone();
            let taken = host.interject_take_editable(
                &query.agent_key,
                wire::MAX_ENVELOPE_BYTES,
                &mut |reply| {
                    let mut reply = reply.clone();
                    reply.client_msg_id = client_msg_id.clone();
                    if !self.fits_downlink(
                        phone_id,
                        t::INTERJECT_STATE,
                        wire::Msg::to_value(&reply),
                    ) {
                        return Err("tooLarge".into());
                    }
                    if let Some(id) = recall_id {
                        self.finish_journal_checked(id, t::INTERJECT_STATE, &reply)?;
                    }
                    Ok(())
                },
            );
            if let Some(mut state) = taken {
                state.client_msg_id = query.client_msg_id.clone();
                if state.recalled.is_some_and(|n| n > 0) {
                    self.live.agents_at = 0;
                }
                self.send(phone_id, &state);
            } else {
                let mut refused = self.host.interject_query(&query.agent_key, false, false);
                refused.client_msg_id = query.client_msg_id.clone();
                refused.text = None;
                refused.recalled = None;
                if let Some(id) = recall_id {
                    let _ = self.finish_journal_checked(id, t::INTERJECT_STATE, &refused);
                }
                self.send(phone_id, &refused);
            }
            return;
        }
        let mut state = self
            .host
            .interject_query(&query.agent_key, query.editable, false);
        state.client_msg_id = query.client_msg_id.clone();
        self.send(phone_id, &state);
    }

    pub(super) fn on_interject_consumed(&mut self, phone_id: &str, agent_key: &str) {
        self.live.agents_at = 0;
        if self.is_live(phone_id) {
            self.send(
                phone_id,
                &wire::InterjectConsumed {
                    agent_key: agent_key.to_string(),
                },
            );
        }
    }

    // ------------------------------------------------------------ new tasks

    pub(super) fn on_task_options_get(&mut self, phone_id: &str, get: wire::TaskOptionsGet) {
        let host = self.host.clone();
        let phone = phone_id.to_string();
        let req_id = get.req_id.clone();
        self.spawn_then(
            async move { host.task_choices(get).await },
            move |actor, mut choices| {
                choices.options.req_id = req_id;
                let now = actor.now();
                if let Some(rt) = actor.rt.get_mut(&phone) {
                    rt.workspaces = Some(WorkspaceMap {
                        at: now,
                        paths: choices.workspaces.clone(),
                    });
                }
                if actor.mac_receiver(&phone).is_some() {
                    let mut body = wire::Msg::to_value(&choices.options);
                    if let Some(workspaces) =
                        body.get_mut("workspaces").and_then(|v| v.as_array_mut())
                    {
                        for ws in workspaces {
                            if let Some(id) = ws.get("id").and_then(|v| v.as_str()) {
                                if let Some(path) = choices.workspaces.get(id) {
                                    ws["path"] = serde_json::Value::String(path.clone());
                                }
                            }
                        }
                    }
                    actor.send_value(&phone, t::TASK_OPTIONS, body);
                } else {
                    actor.send(&phone, &choices.options);
                }
            },
        );
    }

    pub(super) fn check_task_upload(
        &self,
        phone_id: &str,
        task_id: &str,
    ) -> Result<(), &'static str> {
        let valid_id = !task_id.is_empty()
            && task_id.len() <= 128
            && task_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        if !valid_id {
            return Err("invalid");
        }
        let active_workspaces = self
            .rt
            .get(phone_id)
            .and_then(|rt| rt.workspaces.as_ref())
            .is_some_and(|map| self.now() - map.at <= WORKSPACES_TTL_MS && !map.paths.is_empty());
        if !active_workspaces {
            return Err("workspaceExpired");
        }
        Ok(())
    }

    fn workspace_path(&self, phone_id: &str, workspace_id: &str) -> Option<String> {
        let map = self.rt.get(phone_id)?.workspaces.as_ref()?;
        if self.now() - map.at > WORKSPACES_TTL_MS {
            return None;
        }
        map.paths.get(workspace_id).cloned()
    }

    pub(super) fn on_task_todos_get(&mut self, phone_id: &str, workspace_id: &str) {
        let workspace_id = workspace_id.to_string();
        let Some(path) = self.workspace_path(phone_id, &workspace_id) else {
            self.send(
                phone_id,
                &wire::TaskTodos {
                    workspace_id,
                    todos: Vec::new(),
                    overflow: 0,
                },
            );
            return;
        };
        let host = self.host.clone();
        let phone = phone_id.to_string();
        self.spawn_then(
            async move { host.task_todos(&path).await },
            move |actor, choices| {
                actor.send(
                    &phone,
                    &wire::TaskTodos {
                        workspace_id,
                        todos: choices.todos,
                        overflow: choices.overflow,
                    },
                );
            },
        );
    }

    pub(super) fn on_task_skills_get(
        &mut self,
        phone_id: &str,
        reference: String,
        req: wire::TaskSkillsGet,
    ) {
        let path = self.workspace_path(phone_id, &req.workspace_id);
        let mut reply = wire::TaskSkills {
            req_id: req.req_id,
            workspace_id: req.workspace_id,
            agent_kind: req.agent_kind,
            status: "workspaceExpired".into(),
            delivery_mode: wire::SkillDeliveryMode::NativeMulti,
            truncated: None,
            skills: Vec::new(),
        };
        let Some(path) = path else {
            self.send_task_skills(phone_id, &reference, fit_task_skills(reply));
            return;
        };
        let host = self.host.clone();
        let phone = phone_id.to_string();
        self.spawn_then(
            async move {
                let choices = host
                    .task_skills(&path, &reply.agent_kind, req.force_reload.unwrap_or(false))
                    .await;
                reply.truncated = (choices.status == "ok").then_some(choices.truncated);
                reply.status = choices.status;
                reply.delivery_mode = choices.delivery_mode;
                reply.skills = choices.skills;
                fit_task_skills(reply)
            },
            move |actor, reply| actor.send_task_skills(&phone, &reference, reply),
        );
    }

    fn send_task_skills(
        &mut self,
        phone_id: &str,
        reference: &str,
        reply: Option<wire::TaskSkills>,
    ) {
        if let Some(reply) = reply {
            self.send(phone_id, &reply);
        } else {
            self.send_error(phone_id, reference, "bad_request", None);
        }
    }

    fn task_status(
        &mut self,
        phone_id: &str,
        client_msg_id: &str,
        stage: &str,
        reason: Option<&str>,
    ) -> wire::TaskStatus {
        let status = wire::TaskStatus {
            client_msg_id: client_msg_id.to_string(),
            stage: stage.to_string(),
            launch_target: None,
            reason: reason.map(str::to_string),
            agent_key: None,
        };
        self.send(phone_id, &status);
        status
    }

    /// The task did not start: tell the phone and make the journal replay that outcome.
    fn task_failed(&mut self, phone_id: &str, client_msg_id: &str, reason: &str) {
        self.discard_task_uploads(phone_id, client_msg_id);
        let status = self.task_status(
            phone_id,
            client_msg_id,
            "failed",
            (!reason.is_empty()).then_some(reason),
        );
        self.finish_journal(client_msg_id, t::TASK_STATUS, &status);
    }

    pub(super) fn on_task_create(&mut self, phone_id: &str, create: wire::TaskCreate) {
        let id = create.client_msg_id.clone();
        let hash = body_hash(&task_identity(&create));
        if let Some(lookup) = self.replay_or_start(phone_id, &id, t::TASK_CREATE, &hash) {
            match lookup {
                JournalLookup::Replay(Some(result)) => {
                    self.send_value(phone_id, &result.msg_type, result.body);
                }
                JournalLookup::Conflict => {
                    self.task_status(phone_id, &id, "failed", Some("conflict"));
                }
                _ => {
                    if let Some(status) = self.live.task_inflight.get(&id).cloned() {
                        self.send(phone_id, &status);
                    } else {
                        self.task_status(phone_id, &id, "failed", Some("interrupted"));
                    }
                }
            }
            return;
        }
        let Some(workspace) = self.workspace_path(phone_id, &create.workspace_id) else {
            return self.task_failed(phone_id, &id, "workspaceExpired");
        };
        if (create.speed.is_some() && create.agent_kind != "codex")
            || (create.allow_max && create.agent_kind != "cursor")
            || create.agent_kind.trim().is_empty()
            || !matches!(create.permission.as_str(), "default" | "yolo")
            // Whether they name something the Agent offers is the host's call; a value that
            // could not be one is refused here, before anything else looks at it.
            || create.model.as_deref().is_some_and(|m| !valid_model_id(m))
            || create.effort.as_deref().is_some_and(|e| !valid_effort(e))
            || create.skills.len() > MAX_SKILLS_PER_TASK
            || create.skills.iter().any(|name| {
                name.is_empty()
                    || name.chars().count() > MAX_SKILL_NAME_CHARS
                    || name.chars().any(char::is_control)
            })
        {
            return self.task_failed(phone_id, &id, "invalid");
        }
        let text = create.text.trim().to_string();
        if text.contains('\0') || text.chars().count() > MAX_TASK_CHARS {
            return self.task_failed(phone_id, &id, "invalid");
        }
        if text.is_empty() && create.todo_id.is_none() && create.skills.is_empty() {
            return self.task_failed(phone_id, &id, "empty");
        }
        let files = match self.take_task_uploads(phone_id, &id, &create.files) {
            Ok(files) => files
                .into_iter()
                .map(|file| StagedFile {
                    size: std::fs::metadata(&file.path).map(|m| m.len()).unwrap_or(0),
                    is_image: file.mime.starts_with("image/"),
                    name: file.name,
                    mime: file.mime,
                    path: file.path,
                })
                .collect(),
            Err(_) => return self.task_failed(phone_id, &id, "attachment"),
        };
        let status = self.task_status(phone_id, &id, "accepted", None);
        self.live.task_inflight.insert(id.clone(), status);
        let launch = TaskLaunch {
            files,
            speed: create.speed,
            allow_max: create.allow_max,
            phone_id: phone_id.to_string(),
            client_msg_id: id.clone(),
            workspace,
            agent_kind: create.agent_kind,
            permission: create.permission,
            todo_id: create.todo_id,
            text,
            skills: create.skills,
            model: create.model,
            effort: create.effort,
            mark: create.mark,
        };
        let host = self.host.clone();
        let phone = phone_id.to_string();
        self.spawn_then(
            async move { host.task_create(launch).await },
            move |actor, result| {
                let mut status = actor.live.task_inflight.remove(&id).unwrap();
                let early = actor.live.task_early.remove(&id);
                let launched = result.is_ok();
                status.stage = if launched { "launched" } else { "failed" }.into();
                status.reason = result.err().filter(|reason| !reason.is_empty());
                actor.send(&phone, &status);
                actor.finish_journal(&id, t::TASK_STATUS, &status);
                if launched {
                    let until = actor.now() + TASK_MATCH_TIMEOUT_MS;
                    actor.live.task_waits.push(TaskWait {
                        phone_id: phone.clone(),
                        status,
                        until,
                    });
                    if let Some(agent_key) = early {
                        actor.on_task_matched(&phone, &id, &agent_key);
                    }
                }
            },
        );
    }

    /// The Agent session of a task showed up: follow it for the phone when there is room.
    pub(super) fn on_task_matched(&mut self, phone_id: &str, client_msg_id: &str, agent_key: &str) {
        let Some(index) = self
            .live
            .task_waits
            .iter()
            .position(|w| w.phone_id == phone_id && w.status.client_msg_id == client_msg_id)
        else {
            if self.live.task_inflight.contains_key(client_msg_id) {
                // The session beat the launcher's return: apply the match once it returns.
                self.live
                    .task_early
                    .insert(client_msg_id.to_string(), agent_key.to_string());
            }
            return;
        };
        let mut status = self.live.task_waits.swap_remove(index).status;
        let followed = self.follow_if_room(phone_id, agent_key);
        self.live.agents_at = 0;
        status.stage = if followed { "watching" } else { "launched" }.into();
        status.reason = (!followed).then(|| "followLimit".into());
        status.agent_key = Some(agent_key.into());
        self.send(phone_id, &status);
    }

    pub(super) fn tick_tasks(&mut self, now: i64) {
        if self.live.task_waits.is_empty() {
            return;
        }
        let (expired, waiting): (Vec<TaskWait>, Vec<TaskWait>) =
            std::mem::take(&mut self.live.task_waits)
                .into_iter()
                .partition(|w| now >= w.until);
        self.live.task_waits = waiting;
        for mut wait in expired {
            wait.status.stage = "unmatched".into();
            self.send(&wait.phone_id, &wait.status);
        }
    }

    // ------------------------------------------------------------ slot

    pub(super) fn on_slot_take(&mut self, phone_id: &str, _client_msg_id: &str) {
        let host = self.host.clone();
        let phone = phone_id.to_string();
        self.spawn_then(async move { host.take_slot().await }, move |actor, ()| {
            actor.send_stream_snapshot(&phone, "slot");
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::skill_catalog::SkillScope;

    fn plain() -> wire::TaskCreate {
        wire::TaskCreate {
            files: Vec::new(),
            skills: Vec::new(),
            speed: None,
            allow_max: false,
            client_msg_id: "n1".into(),
            workspace_id: "w1".into(),
            agent_kind: "claude".into(),
            permission: "default".into(),
            todo_id: None,
            text: "build it".into(),
            model: None,
            effort: None,
            mark: None,
        }
    }

    #[test]
    fn a_free_message_keeps_the_identity_its_journal_entries_were_written_with() {
        let send = wire::InterjectSend {
            expected_revision: None,
            client_msg_id: "one".into(),
            agent_key: "cursor:s".into(),
            text: "Continue".into(),
            files: vec![],
        };
        assert_eq!(
            interject_identity(&send),
            json!({"agentKey":"cursor:s", "text":"Continue", "files":[]})
        );
    }

    #[test]
    fn a_task_that_names_no_model_keeps_the_identity_it_had_before_models_existed() {
        // Computed from the old five-field identity, outside this code: a journal written by an
        // older Mac must still recognise the phone's retry.
        assert_eq!(
            body_hash(&task_identity(&plain())),
            "6f8f72b4ab3e6cabc3b99ad75b7a3b89"
        );
        let todo = wire::TaskCreate {
            todo_id: Some("t1".into()),
            text: String::new(),
            ..plain()
        };
        assert_eq!(
            body_hash(&task_identity(&todo)),
            "d3ff0bf473a4f6a884bc7aeda12c83ad"
        );
        // The message id is not part of what a task is.
        let again = wire::TaskCreate {
            client_msg_id: "n2".into(),
            ..plain()
        };
        assert_eq!(task_identity(&again), task_identity(&plain()));
    }

    #[test]
    fn a_skill_reply_keeps_the_ordered_prefix_that_fits_the_json_budget() {
        let skills: Vec<_> = (0..200)
            .map(|index| wire::SkillOption {
                name: format!("skill-{index}"),
                display_name: Some("🧰\"\\".repeat(80)),
                description: Some("界".repeat(160)),
                scope: SkillScope::Project,
            })
            .collect();
        let reply = fit_task_skills(wire::TaskSkills {
            req_id: "req".into(),
            workspace_id: "workspace".into(),
            agent_kind: "claude".into(),
            status: "ok".into(),
            delivery_mode: wire::SkillDeliveryMode::FirstNativeRestGuided,
            truncated: Some(false),
            skills: skills.clone(),
        })
        .unwrap();
        assert_eq!(reply.truncated, Some(true));
        assert!(!reply.skills.is_empty());
        assert!(serde_json::to_vec(&reply).unwrap().len() <= TASK_SKILLS_BYTES);
        let count = reply.skills.len();
        assert_eq!(reply.skills, skills[..count]);
        let mut too_big = reply;
        too_big.skills.push(skills[count].clone());
        assert!(serde_json::to_vec(&too_big).unwrap().len() > TASK_SKILLS_BYTES);
    }

    #[test]
    fn allowing_max_makes_a_different_task_and_leaving_it_out_changes_nothing() {
        let with = |allow_max: bool| {
            task_identity(&wire::TaskCreate {
                allow_max,
                ..plain()
            })
        };
        // A task that does not allow Max keeps exactly the identity it had before the field existed.
        assert_eq!(with(false), task_identity(&plain()));
        assert!(with(false).get("allowMax").is_none());
        assert_ne!(body_hash(&with(true)), body_hash(&with(false)));
    }

    #[test]
    fn a_picked_model_or_effort_makes_a_different_task() {
        let with = |model: Option<&str>, effort: Option<&str>| {
            body_hash(&task_identity(&wire::TaskCreate {
                model: model.map(str::to_string),
                effort: effort.map(str::to_string),
                ..plain()
            }))
        };
        let all = [
            with(None, None),
            with(Some("model-a"), None),
            with(Some("model-b"), None),
            with(None, Some("high")),
            with(Some("model-a"), Some("high")),
            with(Some("model-a"), Some("low")),
        ];
        let distinct: std::collections::HashSet<_> = all.iter().collect();
        assert_eq!(distinct.len(), all.len(), "{all:?}");
        assert_eq!(all[0], body_hash(&task_identity(&plain())));
    }
}
