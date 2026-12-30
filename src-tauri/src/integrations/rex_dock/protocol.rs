//! Wire protocol between the resident `AskHuman __rex-child-dock` pane and the AskHuman daemon.
//! Only a dock process spawned by this build ever sends `ClientMsg::RexDock`, and only that
//! connection ever receives `ServerMsg::RexDock`, preserving IPC v7 compatibility.

use serde::{Deserialize, Serialize};

/// Identification sent once when a dock pane connects to the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockCheckIn {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    pub session_id: String,
    pub window_id: String,
    pub dock_block_id: String,
    pub master_block_id: String,
    pub instance_id: String,
    pub pid: u32,
}

/// Frames sent from the dock pane up to the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Up {
    #[serde(rename_all = "camelCase")]
    CheckIn(DockCheckIn),
    /// User clicked or selected a child row. Idempotent when already active and expanded (never
    /// collapses); otherwise daemon expands or atomically swaps this block into the detail slot.
    #[serde(rename_all = "camelCase")]
    Select { block_id: String },
    /// Explicit user collapse (header button, Esc, or Space/Enter while expanded): detaches the
    /// detail slot and widens Master to 72%.
    Collapse,
    /// Ask the daemon to reconcile live Rex state and push a fresh snapshot.
    Reconcile,
}

/// Frames sent from the daemon down to the dock pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Down {
    Welcome,
    #[serde(rename_all = "camelCase")]
    State(DockSnapshot),
    /// Intentional daemon-ordered teardown (e.g. <= 1 child remains); dock exits 0 cleanly so Rex
    /// removes the pane natively without triggering unexpected-disconnect fallback.
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DockStatus {
    Working,
    WaitingSupervisor,
    WaitingHuman,
    Done,
    Error,
    Idle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockItem {
    pub block_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_block_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    pub agent: String,
    pub label: String,
    pub status: DockStatus,
    #[serde(default)]
    pub detached_supervision: bool,
    #[serde(default)]
    pub depth: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockSnapshot {
    #[serde(default)]
    pub items: Vec<DockItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_block_id: Option<String>,
    #[serde(default)]
    pub detail_open: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toast: Option<String>,
    /// Final state from a committed replacement. Older panes ignore this field and exit on EOF.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub handoff: bool,
}
