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
    pub summary: wire::RequestSummary,
    pub view: Option<wire::RequestView>,
    pub draft_binding: Option<crate::history::DraftKey>,
}

pub struct RemoteEntry {
    pub request: ipc::PopupRef,
    pub sequence: u64,
    pub mirror: Mutex<Mirror>,
    pub held: AtomicBool,
}
impl RemoteEntry {
    pub fn new(mirror: Mirror) -> Self {
        Self {
            request: mirror.request.clone(),
            sequence: mirror.sequence,
            mirror: Mutex::new(mirror),
            held: AtomicBool::new(false),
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
                        always_visible: i.visible_when_index.is_none(),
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
                MessagePrompt::new(ask.map_or(&s.preview, |a| &a.message.text).clone(), vec![]),
                vec![],
                ask.is_some_and(|a| a.is_markdown),
            );
            q.id = id.clone();
            if let Some(a) = ask {
                q.questions = a
                    .questions
                    .iter()
                    .map(|q| {
                        Question::new(
                            q.text.clone(),
                            q.options
                                .iter()
                                .map(|o| OptionItem::new(o.text.clone(), o.recommended))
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
            origin_request_id: s.id.clone(),
            origin_project_key: s.project.key.clone(),
            display_project: s.project.name.clone(),
            origin_sequence: v.and_then(|v| v.sequence),
            agent_key: key.clone(),
            popup_kind: kind.to_string(),
            body_state: if v.is_some() { "ready" } else { "loading" }.into(),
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
            project: String::new(),
            agent_kind: Some(s.agent.kind.clone()),
            agent_session_id: None,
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
