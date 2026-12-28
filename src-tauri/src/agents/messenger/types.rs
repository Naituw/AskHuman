use crate::agents::{control::StartedControl, interject::InterjectReply, AgentKind};
use crate::models::{FileAttachment, Interjection};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Sender {
    Human {
        surface: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        receipt_channel: Option<String>,
    },
    Agent {
        from_kind: AgentKind,
        from_session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_title: Option<String>,
    },
    SystemNotice {
        code: String,
    },
}

impl Sender {
    pub fn human(surface: &str) -> Self {
        Self::Human {
            surface: surface.into(),
            receipt_channel: None,
        }
    }

    pub fn surface(&self) -> &str {
        match self {
            Self::Human { surface, .. } => surface,
            Self::Agent {
                from_session_id, ..
            } => from_session_id,
            Self::SystemNotice { code } => code,
        }
    }

    pub fn is_notice(&self) -> bool {
        matches!(self, Self::SystemNotice { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EffectiveState {
    Working,
    Parked,
    WaitingHuman,
    Idle,
    Ended,
}

impl EffectiveState {
    pub fn resolve(lifecycle: &str, waiting: bool, parked: bool) -> Self {
        if waiting {
            Self::WaitingHuman
        } else if parked {
            Self::Parked
        } else {
            match lifecycle {
                "working" => Self::Working,
                "idle" => Self::Idle,
                _ => Self::Ended,
            }
        }
    }

    pub fn wakes(self) -> bool {
        matches!(self, Self::Idle | Self::Ended)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DeliveryTier {
    NativeProtocol,
    RexTerminal,
    LosslessHook,
    HookDeny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QueueMode {
    Append,
    ReplaceOrdinary,
    ReplacePlainOrdinary,
}

#[derive(Clone)]
pub(crate) struct MessageRequest {
    pub operation_id: String,
    pub kind: AgentKind,
    pub session_id: String,
    pub sender: Sender,
    pub text: String,
    pub attachments: Vec<FileAttachment>,
    pub reply_context: Option<InterjectReply>,
    pub expected_result_id: Option<String>,
    pub continuation_instruction: Option<String>,
    pub expected_queue_revision: Option<u64>,
    pub queue_mode: QueueMode,
    /// Explicit queue edits and unconfirmed replies to inactive sessions cannot start a turn.
    pub allow_wake: bool,
    /// Immediate wakes must not downgrade a coalescible inbox notice into a plain hook entry.
    pub allow_hook: bool,
}

impl MessageRequest {
    pub fn new(
        kind: AgentKind,
        sid: &str,
        sender: Sender,
        text: &str,
        attachments: Vec<FileAttachment>,
    ) -> Self {
        Self {
            operation_id: uuid::Uuid::new_v4().to_string(),
            kind,
            session_id: sid.into(),
            sender,
            text: text.into(),
            attachments,
            reply_context: None,
            expected_result_id: None,
            continuation_instruction: None,
            expected_queue_revision: None,
            queue_mode: QueueMode::Append,
            allow_wake: true,
            allow_hook: true,
        }
    }

    pub fn attributed_text(&self) -> String {
        self.attribute(self.text.clone())
    }

    fn attribute(&self, text: String) -> String {
        if let Sender::Agent {
            from_kind,
            from_session_id,
            from_title,
        } = &self.sender
        {
            let header = crate::prompts::format_agent_sender_header(
                *from_kind,
                from_session_id,
                from_title.as_deref(),
            );
            format!("{header}\n{text}")
        } else {
            text
        }
    }

    pub fn visible_text(&self) -> String {
        self.visible_text_with_files(&self.attachments)
    }

    /// A protocol with native file blocks supplies an empty list to avoid duplicate paths.
    pub fn visible_text_with_files(&self, files: &[FileAttachment]) -> String {
        match &self.reply_context {
            None => self.attributed_text(),
            Some(reply) => self.attribute(crate::prompts::interjection_entry_body(&Interjection {
                note_id: reply.canonical_note_id().map(str::to_owned),
                in_reply_to: reply.legacy_in_reply_to().map(str::to_owned),
                message: self.text.clone(),
                annotations: reply.annotations.clone(),
                attachments: files.to_vec(),
                ..Default::default()
            })),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum DeliveryOutcome {
    Delivered {
        #[serde(skip_serializing)]
        woke: bool,
        tier: DeliveryTier,
        transport: &'static str,
        started_control: Option<StartedControl>,
    },
    NativeQueued {
        #[serde(skip_serializing)]
        woke: bool,
        tier: DeliveryTier,
        transport: &'static str,
    },
    HookQueued {
        tier: DeliveryTier,
        pending: usize,
    },
    Rejected {
        reason: String,
    },
    Unknown {
        tier: DeliveryTier,
        transport: &'static str,
    },
}

impl DeliveryOutcome {
    pub fn rejected(reason: &str) -> Self {
        Self::Rejected {
            reason: reason.into(),
        }
    }
}

/// A native protocol can acknowledge submission before observing the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeDelivery {
    Delivered,
    Accepted,
    NotSent(&'static str),
    Unknown,
}

pub(crate) enum AdapterResult {
    NotSent(String),
    Leftover,
    Unknown,
    Final(DeliveryOutcome),
}
