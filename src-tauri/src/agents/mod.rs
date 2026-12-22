//! Agent lifecycle tracking.
//!
//! Claude Code / Codex / Cursor / Grok 通过用户级 lifecycle hook，Pi 通过受管 Extension，
//! Antigravity 通过受管插件里的 hooks（见 `antigravity_hook`），把
//! `session-start` / `turn-start` / `turn-end` / `session-end` 事件经隐藏子命令
//! `AskHuman __agent-hook <agent> <event>` 上报给常驻 daemon；daemon 维护一张
//! agent 注册表（进程存活轮询 + TTL 兜底推导「工作中 / 空闲 / 已结束」），并把
//! 全量快照推送给 `AskHuman agents monitor` 打开的 GUI 状态窗口。
//!
//! DeepSeek Harness reports the same events through its AskHuman-managed plugin (see
//! `integrations::dsh_plugin`) instead of hook files.
//!
//! 设计与决策见 `docs/specs/agent-lifecycle-tracking.md`，调研见
//! `demo/agent-lifecycle/FINDINGS.md`。

pub mod activity;
pub mod antigravity_hook;
pub(crate) mod antigravity_presence;
pub mod antigravity_workspaces;
pub mod codex_cli;
pub mod codex_heartbeat;
pub mod collab;
pub mod context_recovery;
pub mod control;
pub mod cursor_log;
pub mod cursor_max;
pub mod cursor_molten;
pub mod cursor_vscdb;
pub mod delegated;
pub mod detect;
pub mod external_host;
pub mod failure;
pub(crate) mod grok_rpc;
pub(crate) mod grok_title;
pub mod interject;
pub(crate) mod messenger;
pub mod model_catalog;
pub mod native_title;
pub mod observation;
pub mod registry;
pub mod report;
pub mod result;
pub mod session_edit;
pub mod session_info;
pub mod session_marks;
pub mod session_paths;
pub mod session_titles;
pub mod silent;
pub mod skill_catalog;
pub mod stop;
pub mod task_options;
pub mod title;
pub mod title_history;
pub mod title_sync;
pub mod transcript_full;
pub mod workspaces;

use serde::{Deserialize, Serialize};

/// 被追踪的 Agent 家族。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentKind {
    Claude,
    Codex,
    Cursor,
    Grok,
    Pi,
    Antigravity,
    /// DeepSeek Harness (`dsh`), driven through the AskHuman-managed Cordis plugin.
    Dsh,
}

impl AgentKind {
    /// 线上协议 / 命令行使用的小写标识。
    pub fn as_str(self) -> &'static str {
        match self {
            AgentKind::Claude => "claude",
            AgentKind::Codex => "codex",
            AgentKind::Cursor => "cursor",
            AgentKind::Grok => "grok",
            AgentKind::Pi => "pi",
            AgentKind::Antigravity => "antigravity",
            AgentKind::Dsh => "dsh",
        }
    }

    /// 展示名（窗口分组标题）。
    pub fn label(self) -> &'static str {
        match self {
            AgentKind::Claude => "Claude Code",
            AgentKind::Codex => "Codex",
            AgentKind::Cursor => "Cursor",
            AgentKind::Grok => "Grok",
            AgentKind::Pi => "Pi",
            AgentKind::Antigravity => "Antigravity",
            AgentKind::Dsh => "DeepSeek Harness",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "claude" => Some(AgentKind::Claude),
            "codex" => Some(AgentKind::Codex),
            "cursor" => Some(AgentKind::Cursor),
            "grok" => Some(AgentKind::Grok),
            "pi" => Some(AgentKind::Pi),
            "antigravity" => Some(AgentKind::Antigravity),
            "dsh" => Some(AgentKind::Dsh),
            _ => None,
        }
    }

    /// All supported agent families (for iteration).
    pub const ALL: [AgentKind; 7] = [
        AgentKind::Claude,
        AgentKind::Codex,
        AgentKind::Cursor,
        AgentKind::Grok,
        AgentKind::Pi,
        AgentKind::Antigravity,
        AgentKind::Dsh,
    ];

    /// Whether `session_id` names a draft the agent's UI keeps for a message that has not been
    /// sent, not a conversation. Cursor fires lifecycle hooks for such a composer, but it has no
    /// turns, no transcript and nobody who could be messaged, so it is never a session.
    pub fn is_draft_session(self, session_id: &str) -> bool {
        match self {
            AgentKind::Cursor => is_cursor_draft_id(session_id),
            _ => false,
        }
    }
}

/// Cursor's own definition of a draft composer id (`draftIds.js` of its workbench): the shared
/// `empty-state-draft`, a `tile-draft-` id, or `draft-` followed by a hyphenated UUID.
fn is_cursor_draft_id(id: &str) -> bool {
    id == "empty-state-draft"
        || id.starts_with("tile-draft-")
        || id
            .strip_prefix("draft-")
            .is_some_and(|rest| rest.len() == 36 && uuid::Uuid::parse_str(rest).is_ok())
}

/// 归一化后的生命周期事件（线上 `<event>` 取值）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LifecycleEvent {
    SessionStart,
    TurnStart,
    TurnEnd,
    SessionEnd,
    /// 「仍在活动」：回合进行中的工具调用（Pre/PostToolUse）。刷新活动时间 + 保持/置为「工作中」，
    /// **不**结束回合。用于喂「Working 兜底超时」的活动心跳，避免长回合被误判空闲。
    Activity,
}

impl LifecycleEvent {
    pub fn as_str(self) -> &'static str {
        match self {
            LifecycleEvent::SessionStart => "session-start",
            LifecycleEvent::TurnStart => "turn-start",
            LifecycleEvent::TurnEnd => "turn-end",
            LifecycleEvent::SessionEnd => "session-end",
            LifecycleEvent::Activity => "activity",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "session-start" => Some(LifecycleEvent::SessionStart),
            "turn-start" => Some(LifecycleEvent::TurnStart),
            "turn-end" => Some(LifecycleEvent::TurnEnd),
            "session-end" => Some(LifecycleEvent::SessionEnd),
            "activity" => Some(LifecycleEvent::Activity),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_roundtrip() {
        for k in AgentKind::ALL {
            assert_eq!(AgentKind::parse(k.as_str()), Some(k));
        }
        assert_eq!(AgentKind::parse("CURSOR"), Some(AgentKind::Cursor));
        assert_eq!(AgentKind::parse("nope"), None);
    }

    #[test]
    fn event_roundtrip() {
        for e in [
            LifecycleEvent::SessionStart,
            LifecycleEvent::TurnStart,
            LifecycleEvent::TurnEnd,
            LifecycleEvent::SessionEnd,
            LifecycleEvent::Activity,
        ] {
            assert_eq!(LifecycleEvent::parse(e.as_str()), Some(e));
        }
        assert_eq!(LifecycleEvent::parse("bogus"), None);
    }

    #[test]
    fn cursor_draft_composer_ids_follow_cursors_own_definition() {
        let cursor = AgentKind::Cursor;
        for draft in [
            "empty-state-draft",
            "tile-draft-1",
            "tile-draft-",
            "draft-123e4567-e89b-12d3-a456-426614174000",
            "draft-123E4567-E89B-12D3-A456-426614174000",
        ] {
            assert!(cursor.is_draft_session(draft), "{draft}");
        }
        for conversation in [
            "123e4567-e89b-12d3-a456-426614174000",
            "draft-notes",
            "draft-",
            // Only the hyphenated UUID form is a draft id: the other spellings a UUID parser
            // accepts are not what Cursor generates.
            "draft-123e4567e89b12d3a456426614174000",
            "draft-{123e4567-e89b-12d3-a456-426614174000}",
            "my-empty-state-draft",
            "",
        ] {
            assert!(!cursor.is_draft_session(conversation), "{conversation}");
        }
    }

    #[test]
    fn draft_ids_are_only_a_cursor_concept() {
        for kind in AgentKind::ALL {
            if kind != AgentKind::Cursor {
                assert!(!kind.is_draft_session("empty-state-draft"), "{kind:?}");
            }
        }
    }
}
