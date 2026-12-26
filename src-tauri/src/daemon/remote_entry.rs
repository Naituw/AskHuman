//! A popup owned by another Mac has no local coordinator or caller.
use crate::{ios::wire, ipc, models::*};
use serde::{Deserialize, Serialize};
use std::sync::{atomic::AtomicBool, Mutex};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mirror {
    pub request: ipc::PopupRef,
    pub sequence: u64,
    pub host_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_icon: Option<String>,
    pub summary: wire::RequestSummary,
    pub view: Option<wire::RequestView>,
    #[serde(default)]
    pub from_snapshot: bool,
    pub draft_binding: Option<crate::history::DraftKey>,
}

pub struct RemoteEntry {
    pub request: ipc::PopupRef,
    pub sequence: u64,
    pub mirror: Mutex<Mirror>,
    pub held: AtomicBool,
    /// Set once the request was handed to the popup UI of this Mac. Closing its form clears `held`, so only this
    /// tells a request the user was shown from one that never got in front of them; the latter leaves no history.
    pub shown: AtomicBool,
}
impl RemoteEntry {
    pub fn new(mirror: Mirror) -> Self {
        Self {
            request: mirror.request.clone(),
            sequence: mirror.sequence,
            mirror: Mutex::new(mirror),
            held: AtomicBool::new(false),
            shown: AtomicBool::new(false),
        }
    }
    pub fn show(&self) -> ipc::ShowPayload {
        let m = self.mirror.lock().unwrap();
        let v = m.view.as_ref();
        let s = &m.summary;
        let ask = v.and_then(|v| v.ask.as_ref());
        let confirm = v.and_then(|v| v.confirm.as_ref());
        let id = &self.request.ui_key;
        let kind = v
            .and_then(|v| v.popup_kind.as_deref())
            .or(s.popup_kind.as_deref())
            .unwrap_or(&s.kind);
        let key = v.and_then(|v| v.agent_key.clone());
        let parsed_key = key.as_deref().and_then(|k| k.split_once(':'));
        let agent_kind = parsed_key
            .map(|(k, _)| k.to_string())
            .filter(|k| !k.is_empty())
            .or_else(|| (!s.agent.kind.is_empty()).then(|| s.agent.kind.clone()));
        let agent_session_id = parsed_key
            .map(|(_, sid)| sid.to_string())
            .filter(|sid| !sid.is_empty());
        let project = if s.project.key.is_empty() {
            String::new()
        } else {
            format!("mac:{}:{}", self.request.target_host, s.project.key)
        };
        let files = ask
            .map(|a| {
                a.message
                    .files
                    .iter()
                    .map(|f| FileAttachment {
                        path: format!("remote:{}:{}", self.request.target_host, f.asset_id),
                        name: f.name.clone(),
                        size: f.size,
                        is_image: f.is_image,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let interaction = if let Some(c) = confirm {
            let action = |idx: usize| idx.to_string();
            InteractionRequest::Confirm(ConfirmRequest {
                id: id.clone(),
                title: c.title.clone(),
                context: c
                    .context
                    .iter()
                    .map(|f| ConfirmField {
                        id: f.id.clone(),
                        label: f.label.clone(),
                        value: f.value.clone(),
                        kind: ConfirmFieldKind::Text,
                    })
                    .collect(),
                detail: ConfirmDetail {
                    summary: c.detail.summary.clone(),
                    body_md: c.detail.body_md.clone(),
                },
                choices: c
                    .choices
                    .iter()
                    .map(|x| ConfirmChoice {
                        id: action(x.wire_index),
                        label: x.label.clone(),
                        description: x.description.clone(),
                        role: match x.role.as_str() {
                            "primary" => crate::confirm::ActionRole::Primary,
                            "destructive" => crate::confirm::ActionRole::Destructive,
                            _ => crate::confirm::ActionRole::Default,
                        },
                        variant: None,
                    })
                    .collect(),
                presentation: ConfirmPresentation::SingleSelectSubmit {
                    submit_label: c.submit_label.clone(),
                    default_action_id: c.default_index.map(action),
                    input: c.input.as_ref().map(|i| ConfirmInput {
                        id: i.id.clone(),
                        visible_when_action_id: i
                            .visible_when_index
                            .map(action)
                            .unwrap_or_default(),
                        visible_when_action_ids: i
                            .visible_when_indices
                            .iter()
                            .copied()
                            .map(action)
                            .collect(),
                        always_visible: i.visible_when_index.is_none()
                            && i.visible_when_indices.is_empty(),
                        required: i.required,
                        prefix_chars_by_action_id: Default::default(),
                        label: i.label.clone(),
                        placeholder: i.placeholder.clone(),
                        max_chars: i.max_chars,
                    }),
                },
                dismiss_action_id: c.dismiss_index.map(action).unwrap_or_default(),
                created_at_ms: s.created_at.max(0) as u64,
                expires_at_ms: c.expires_at.max(0) as u64,
            })
        } else {
            let mut q = AskRequest::new(
                MessagePrompt::new(ask.map_or(&s.preview, |a| &a.message.text).clone(), files),
                vec![],
                ask.is_some_and(|a| a.is_markdown),
            );
            q.id = id.clone();
            q.r#async = kind == "note";
            q.note_alert = s.note_alert;
            if let Some(a) = ask {
                q.questions = a
                    .questions
                    .iter()
                    .map(|q| {
                        Question::new(
                            q.text.clone(),
                            q.options
                                .iter()
                                .enumerate()
                                .map(|(idx, o)| {
                                    let mut item = OptionItem::new(o.text.clone(), o.recommended);
                                    if o.todo {
                                        item.todo_id = Some(format!("wire:{idx}"));
                                    }
                                    item
                                })
                                .collect(),
                        )
                    })
                    .collect();
                q.select_only = a.select_only;
                q.single = a.single;
                q.r#async = a.r#async;
                q.away_report = a.away_report;
                q.reply_mode = a.reply_mode;
                q.whats_next = a.whats_next;
                q.todo_queue = a.todo_queue;
                q.quick_reply = a.quick_reply.unwrap_or(true);
                q.escalated = s.escalated.then_some(EscalationReason::Asked);
                q.quick_replies = a.quick_replies.clone();
                q.annotatable = a.annotatable;
            }
            InteractionRequest::Ask(q)
        };
        let origin = ipc::RemoteOrigin {
            host_id: self.request.target_host.clone(),
            host_name: m.host_name.clone(),
            host_icon: m.host_icon.clone(),
            origin_request_id: s.id.clone(),
            origin_project_key: s.project.key.clone(),
            origin_repo: s
                .project
                .repo
                .clone()
                .or_else(|| v.and_then(|v| v.project.repo.clone())),
            display_project: s.project.name.clone(),
            origin_sequence: v.and_then(|v| v.sequence),
            agent_key: key.clone(),
            popup_kind: kind.to_string(),
            body_state: if v.is_some() { "ready" } else { "loading" }.into(),
            from_snapshot: m.from_snapshot,
            draft_fingerprint: m
                .draft_binding
                .as_ref()
                .map(|k| k.fingerprint.clone())
                .unwrap_or_default(),
            attachments: ask.map(|a| a.message.files.clone()).unwrap_or_default(),
            view: v.cloned(),
        };
        ipc::ShowPayload {
            origin: Some(ipc::PopupOrigin::Remote(Box::new(origin))),
            request_id: id.clone(),
            sequence: m.sequence,
            kind: match kind {
                "stop" => ipc::PopupRequestKind::Stop,
                "permission" | "confirm" => ipc::PopupRequestKind::Permission,
                _ => ipc::PopupRequestKind::Ask,
            },
            interaction,
            caller_cwd: None,
            popup_edit: None,
            source: s.agent.label.clone(),
            lang: String::new(),
            project,
            agent_kind,
            agent_session_id,
            agent_session_title: s.session_title.clone(),
            mcp_instance_id: None,
            agent_pid: None,
            agent_console_session_id: None,
            perf_id: String::new(),
            perf_autodismiss: false,
            created_at_ms: s.created_at.max(0) as u64,
            draft_key: m.draft_binding.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn show_namespaces_project_splits_colon_session_and_maps_remote_files() {
        let summary: wire::RequestSummary = serde_json::from_value(serde_json::json!({
            "id": "r1",
            "kind": "ask",
            "popupKind": "stop",
            "project": { "key": "/Users/me/app", "name": "app" },
            "agent": { "kind": "claude", "label": "Claude Code" },
            "source": "Claude Code",
            "createdAt": 1700000000000i64,
            "contentHash": "abc",
            "preview": "hello",
            "contentHash": "abc",
            "size": 10
        }))
        .unwrap();
        let view: wire::RequestView = serde_json::from_value(serde_json::json!({
            "id": "r1",
            "kind": "ask",
            "popupKind": "stop",
            "sequence": 0,
            "agentKey": "claude:ns:sess:42",
            "project": { "key": "/Users/me/app", "name": "app" },
            "agent": { "kind": "claude", "label": "Claude Code" },
            "source": "Claude Code",
            "createdAt": 1700000000000i64,
            "contentHash": "abc",
            "ask": {
                "message": {
                    "text": "body",
                    "files": [{
                        "assetId": "a1",
                        "name": "spec.pdf",
                        "size": 2048,
                        "mime": "application/pdf",
                        "isImage": false
                    }]
                },
                "questions": [],
                "isMarkdown": true,
                "selectOnly": false,
                "single": false
            }
        }))
        .unwrap();
        let entry = RemoteEntry::new(Mirror {
            request: ipc::PopupRef {
                ui_key: "remote/u1".into(),
                target_host: "mac-a".into(),
                origin_request_id: "r1".into(),
            },
            sequence: 7,
            host_name: "Studio Mac".into(),
            host_icon: None,
            summary,
            view: Some(view),
            from_snapshot: false,
            draft_binding: None,
        });
        let show = entry.show();
        assert_eq!(show.project, "mac:mac-a:/Users/me/app");
        assert_eq!(show.agent_kind.as_deref(), Some("claude"));
        assert_eq!(show.agent_session_id.as_deref(), Some("ns:sess:42"));
        assert_eq!(show.kind, ipc::PopupRequestKind::Stop);
        let ask = show.interaction.ask().expect("ask");
        assert_eq!(ask.message.files.len(), 1);
        assert_eq!(ask.message.files[0].path, "remote:mac-a:a1");
        assert_eq!(ask.message.files[0].name, "spec.pdf");
    }

    fn repo_entry(summary_repo: Option<&str>, view_repo: Option<&str>) -> RemoteEntry {
        let project = |repo: Option<&str>| serde_json::json!({ "key": "/Users/me/app", "name": "app", "repo": repo });
        let summary: wire::RequestSummary = serde_json::from_value(serde_json::json!({
            "id": "r1", "kind": "ask", "project": project(summary_repo),
            "agent": { "kind": "claude", "label": "Claude Code" }, "source": "Claude Code",
            "createdAt": 1700000000000i64, "contentHash": "abc", "preview": "hello", "size": 10
        }))
        .unwrap();
        let view: wire::RequestView = serde_json::from_value(serde_json::json!({
            "id": "r1", "kind": "ask", "project": project(view_repo),
            "agent": { "kind": "claude", "label": "Claude Code" }, "source": "Claude Code",
            "createdAt": 1700000000000i64, "contentHash": "abc",
            "ask": { "message": { "text": "body", "files": [] }, "questions": [],
                     "isMarkdown": true, "selectOnly": false, "single": false }
        }))
        .unwrap();
        RemoteEntry::new(Mirror {
            request: ipc::PopupRef {
                ui_key: "remote/u1".into(),
                target_host: "mac-a".into(),
                origin_request_id: "r1".into(),
            },
            sequence: 1,
            host_name: "Studio Mac".into(),
            host_icon: None,
            summary,
            view: Some(view),
            from_snapshot: false,
            draft_binding: None,
        })
    }

    fn origin_repo_of(entry: &RemoteEntry) -> Option<String> {
        match entry.show().origin {
            Some(ipc::PopupOrigin::Remote(origin)) => origin.origin_repo,
            _ => panic!("not a remote popup"),
        }
    }

    #[test]
    fn show_carries_the_repository_the_origin_named_for_the_project() {
        // The summary comes first (the inbox snapshot), the body later; either may be the one that names it.
        assert_eq!(
            origin_repo_of(&repo_entry(Some("github.com/acme/app"), None)).as_deref(),
            Some("github.com/acme/app")
        );
        assert_eq!(
            origin_repo_of(&repo_entry(None, Some("github.com/acme/app"))).as_deref(),
            Some("github.com/acme/app")
        );
        // An origin whose todo sync is off, or whose project has no git remote, names none.
        assert_eq!(origin_repo_of(&repo_entry(None, None)), None);
    }
}
