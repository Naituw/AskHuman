//! Process shutdown and, only for owned local Rex blocks, cleanup of a remaining pane.

#[cfg(unix)]
use super::launch_ctrl::{self, WrapperCloseResult};
use crate::agents::{
    registry::{LaunchProcessOwnership, OwnedRexBlock},
    AgentKind,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeVerdict {
    Ready,
    AlreadyGone,
    Defer(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseStage {
    WrapperSocket,
    DirectSignal,
    RexBlockClose,
    AlreadyExited,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseOutcome {
    pub accepted: bool,
    pub indeterminate: bool,
    pub process_closed: bool,
    pub pane_closed: bool,
    pub stage_used: CloseStage,
    pub detail: Option<String>,
}

impl CloseOutcome {
    fn new(stage_used: CloseStage) -> Self {
        Self {
            accepted: false,
            indeterminate: false,
            process_closed: stage_used == CloseStage::AlreadyExited,
            pane_closed: false,
            stage_used,
            detail: None,
        }
    }

    fn failed(stage: CloseStage, detail: impl Into<String>) -> Self {
        Self {
            detail: Some(detail.into()),
            ..Self::new(stage)
        }
    }
}

pub struct ClosePlan {
    pub kind: AgentKind,
    /// The live session PID selected by the daemon, never a PID from session history.
    pub pid: Option<u32>,
    pub keep_open: bool,
    pub force: bool,
    pub human_authorized_pane_close: bool,
    pub process_ownership: Option<LaunchProcessOwnership>,
    pub owned_rex_block: Option<OwnedRexBlock>,
    pub control_token: Option<String>,
    pub grace_ms: u64,
}

#[cfg(any(target_os = "macos", test))]
mod pane {
    use super::*;
    #[cfg(target_os = "macos")]
    use crate::integrations::rex;
    use anyhow::{ensure, Context, Result};
    use serde_json::{json, Value};
    #[cfg(target_os = "macos")]
    use std::time::Duration;

    pub(super) fn owned_window<'a>(
        meta: &OwnedRexBlock,
        view: &'a Value,
        local_host: &str,
    ) -> Result<Option<&'a Value>> {
        ensure!(
            meta.parent_block_id.as_ref() != Some(&meta.block_id),
            "parentBlock"
        );
        ensure!(
            view["session_id"]
                .as_str()
                .is_none_or(|id| id == meta.session_id),
            "wrong session"
        );
        let windows = view["windows"].as_array().context("missing windows")?;
        let Some(window) = windows.iter().find(|w| w["window_id"] == meta.window_id) else {
            return Ok(None);
        };
        for layer in window["layers"].as_array().context("missing layers")? {
            if layer.get("blocks") == Some(&Value::Null) {
                continue;
            }
            for block in layer["blocks"].as_array().context("missing blocks")? {
                if block["block_id"] == meta.block_id {
                    ensure!(
                        !local_host.is_empty() && block["host_id"] == local_host,
                        "remote Rex block"
                    );
                    return Ok(Some(window));
                }
            }
        }
        Ok(None)
    }

    fn has_attached_app(clients: &Value, session_id: &str) -> Result<bool> {
        if let Some(count) = clients["attached_app_clients"].as_u64() {
            return Ok(count > 0);
        }
        let entries = clients["clients"].as_array().context("missing clients")?;
        for client in entries {
            if client["info"]["kind"]
                .as_str()
                .context("missing client kind")?
                == "app"
                && client["connection_state"]
                    .as_str()
                    .context("missing connection state")?
                    == "connected"
                && client["session_ids"]
                    .as_array()
                    .is_none_or(|ids| ids.iter().any(|id| id == session_id))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // Called only after owned_window has ruled out the parent and checked the session.
    fn owned_session_block<'a>(
        meta: &OwnedRexBlock,
        list: &'a Value,
        local_host: &str,
    ) -> Result<Option<&'a Value>> {
        let blocks = list["blocks"]
            .as_array()
            .context("missing session blocks")?;
        let Some(block) = blocks
            .iter()
            .find(|block| block["block_id"] == meta.block_id)
        else {
            return Ok(None);
        };
        ensure!(
            !local_host.is_empty() && block["host_id"] == local_host,
            "remote Rex block"
        );
        Ok(Some(block))
    }

    pub(super) fn probe_with(
        meta: &OwnedRexBlock,
        host: &str,
        mut read: impl FnMut(&str) -> Result<Value>,
    ) -> Result<ProbeVerdict> {
        let view = read("session.view")?;
        let Some(window) = owned_window(meta, &view, host)? else {
            let list = read("session.list_blocks")?;
            return Ok(match owned_session_block(meta, &list, host)? {
                None => ProbeVerdict::AlreadyGone,
                Some(block) if block["placement"] == "detached" => ProbeVerdict::Ready,
                // The earlier view cannot tell us whether this newly placed block is focused.
                Some(_) => ProbeVerdict::Defer("layoutChanged"),
            });
        };
        let focused = window["focused_block_id"]
            .as_str()
            .context("missing focus")?
            == meta.block_id;
        if focused
            && (!meta.dedicated_window
                || (has_attached_app(&read("session.list_clients")?, &meta.session_id)?
                    && view["active_window_id"]
                        .as_str()
                        .context("missing active window")?
                        == meta.window_id))
        {
            return Ok(ProbeVerdict::Defer("humanFocused"));
        }
        Ok(ProbeVerdict::Ready)
    }

    pub(super) fn close_payload(meta: &OwnedRexBlock) -> Value {
        json!({
            "session_id": meta.session_id,
            "block_id": meta.block_id,
            "keep_last": !meta.dedicated_window,
        })
    }

    #[cfg(target_os = "macos")]
    const RPC_TIMEOUT: Duration = Duration::from_secs(5);

    #[cfg(target_os = "macos")]
    fn local_host() -> Result<String> {
        // Ask the local default independently of the persisted block's server.
        let raw = rex::run_rex_bounded(None, &["api", "call", "server.status"], RPC_TIMEOUT)?;
        let status: Value = serde_json::from_slice(&raw)?;
        Ok(status["host_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("unknown local host")?
            .into())
    }

    #[cfg(target_os = "macos")]
    fn session_rpc(meta: &OwnedRexBlock, method: &str) -> Result<Value> {
        let payload = json!({"session_id": meta.session_id}).to_string();
        let raw = rex::run_rex_bounded(
            meta.server.as_deref(),
            &["api", "call", method, &payload],
            RPC_TIMEOUT,
        )?;
        Ok(serde_json::from_slice(&raw)?)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn probe(meta: &OwnedRexBlock) -> Result<ProbeVerdict> {
        probe_with(meta, &local_host()?, |method| session_rpc(meta, method))
    }

    #[cfg(target_os = "macos")]
    pub(super) fn close(meta: &OwnedRexBlock) -> Result<CloseStage> {
        close_with(
            meta,
            &local_host()?,
            |method| session_rpc(meta, method),
            |args| rex::run_rex_bounded(meta.server.as_deref(), args, RPC_TIMEOUT).map(|_| ()),
        )
    }

    pub(super) fn close_with(
        meta: &OwnedRexBlock,
        host: &str,
        mut read: impl FnMut(&str) -> Result<Value>,
        send: impl FnOnce(&[&str]) -> Result<()>,
    ) -> Result<CloseStage> {
        let close = || -> Result<CloseStage> {
            let view = read("session.view")?;
            if owned_window(meta, &view, host)?.is_none()
                && owned_session_block(meta, &read("session.list_blocks")?, host)?.is_none()
            {
                return Ok(CloseStage::AlreadyExited);
            }
            send(&[
                "api",
                "call",
                "block.close",
                &close_payload(meta).to_string(),
            ])?;
            Ok(CloseStage::RexBlockClose)
        };
        match close() {
            Err(e) if e.to_string().contains("not_found") => Ok(CloseStage::AlreadyExited),
            other => other,
        }
    }
}

#[cfg(target_os = "macos")]
pub async fn inspect_rex_block_for_auto_close(
    meta: &OwnedRexBlock,
    kind: AgentKind,
    pid: Option<u32>,
) -> ProbeVerdict {
    use super::rex_terminal::{inspect_for_close, CloseScreenStatus, RexBlock};
    let target = meta.clone();
    match tokio::task::spawn_blocking(move || pane::probe(&target)).await {
        Ok(Ok(ProbeVerdict::Ready)) => {}
        Ok(Ok(other)) => return other,
        _ => return ProbeVerdict::Defer("rexUnavailable"),
    }
    let Ok(block) = RexBlock::from_known(
        meta.server.clone(),
        meta.session_id.clone(),
        meta.block_id.clone(),
    ) else {
        return ProbeVerdict::Defer("rexUnavailable");
    };
    match inspect_for_close(kind, pid, &block).await {
        CloseScreenStatus::Ready | CloseScreenStatus::NoAdapter => ProbeVerdict::Ready,
        CloseScreenStatus::Defer(reason) => ProbeVerdict::Defer(reason),
    }
}

#[cfg(not(target_os = "macos"))]
pub async fn inspect_rex_block_for_auto_close(
    _meta: &OwnedRexBlock,
    _kind: AgentKind,
    _pid: Option<u32>,
) -> ProbeVerdict {
    ProbeVerdict::Defer("unsupportedPlatform")
}

#[cfg(unix)]
async fn close_wrapper(
    plan: &ClosePlan,
    owner: &LaunchProcessOwnership,
    on_accepted: impl FnOnce() + Send,
) -> CloseOutcome {
    let stage = CloseStage::WrapperSocket;
    let (Some(path), Some(token)) = (
        owner.ctrl_socket_path.as_deref(),
        plan.control_token.as_deref(),
    ) else {
        return CloseOutcome::failed(stage, "wrapperUnavailable");
    };
    let mut outcome = CloseOutcome::new(stage);
    let result = launch_ctrl::request_wrapper_close(
        std::path::Path::new(path),
        &owner.launch_id,
        token,
        plan.pid,
        plan.grace_ms,
        || {
            outcome.accepted = true;
            on_accepted();
        },
    )
    .await;
    match result {
        WrapperCloseResult::Closed { target_exited, .. } => {
            outcome.process_closed = target_exited;
            if !target_exited {
                outcome.detail = Some("targetStillRunning".into());
            }
        }
        WrapperCloseResult::Rejected(reason) | WrapperCloseResult::Unavailable(reason) => {
            outcome.detail = Some(reason);
        }
        WrapperCloseResult::Indeterminate(reason) => {
            outcome.indeterminate = true;
            outcome.detail = Some(reason);
        }
    }
    outcome
}

#[cfg(unix)]
async fn close_direct(plan: &ClosePlan, on_accepted: impl FnOnce() + Send) -> CloseOutcome {
    use crate::agents::detect;
    use std::time::Duration;
    use tokio::time::Instant;

    let Some(pid) = plan.pid else {
        return CloseOutcome::failed(CloseStage::Unsupported, "missingPid");
    };
    let stage = CloseStage::DirectSignal;
    if pid <= 1 || pid > i32::MAX as u32 || pid == std::process::id() {
        return CloseOutcome::failed(stage, "invalidTargetPid");
    }
    if !detect::pid_alive(pid) {
        return CloseOutcome::new(CloseStage::AlreadyExited);
    }
    let kind = plan.kind;
    let identity = tokio::task::spawn_blocking(move || detect::walk_agent_pid(kind, pid)).await;
    if !matches!(identity, Ok(Some(found)) if found == pid) {
        return CloseOutcome::failed(stage, "invalidTargetPid");
    }
    let watch = match launch_ctrl::ExitWatch::new(pid) {
        Ok(watch) => watch,
        Err(e) if e.raw_os_error() == Some(libc::ESRCH) => {
            return CloseOutcome::new(CloseStage::AlreadyExited)
        }
        Err(e) => return CloseOutcome::failed(stage, e.to_string()),
    };
    let mut outcome = CloseOutcome::new(stage);
    on_accepted();
    outcome.accepted = true;
    let deadline = Instant::now() + Duration::from_millis(plan.grace_ms);
    match watch.terminate(deadline, plan.force).await {
        Ok((_, true)) => outcome.process_closed = true,
        Ok((_, false)) => outcome.detail = Some("targetStillRunning".into()),
        Err(e) => outcome.detail = Some(e.to_string()),
    }
    outcome
}

#[cfg(any(target_os = "macos", test))]
fn can_close_pane(plan: &ClosePlan, outcome: &CloseOutcome) -> bool {
    plan.owned_rex_block.is_some()
        && outcome.process_closed
        && !outcome.indeterminate
        && (plan.keep_open
            || (outcome.stage_used == CloseStage::WrapperSocket && outcome.accepted)
            || (plan.force && plan.human_authorized_pane_close))
}

pub async fn execute_close(
    plan: ClosePlan,
    on_accepted: impl FnOnce() + Send + 'static,
) -> CloseOutcome {
    if plan.kind == AgentKind::Dsh {
        return CloseOutcome::failed(CloseStage::Unsupported, "unsupportedAgent");
    }
    #[cfg(not(unix))]
    {
        let _ = on_accepted;
        CloseOutcome::failed(CloseStage::Unsupported, "unsupportedPlatform")
    }
    #[cfg(unix)]
    {
        let outcome = if let Some(owner) = plan
            .process_ownership
            .as_ref()
            .filter(|owner| owner.has_wrapper)
        {
            let outcome = close_wrapper(&plan, owner, on_accepted).await;
            // A rejected or absent wrapper may have exec'd the user's failure shell.
            if !outcome.accepted && !plan.force {
                return outcome;
            }
            outcome
        } else {
            close_direct(&plan, on_accepted).await
        };

        #[cfg(target_os = "macos")]
        let outcome = if can_close_pane(&plan, &outcome) {
            let meta = plan.owned_rex_block.unwrap();
            let mut outcome = outcome;
            match tokio::task::spawn_blocking(move || pane::close(&meta)).await {
                Ok(Ok(stage)) => {
                    outcome.pane_closed = true;
                    if stage == CloseStage::RexBlockClose {
                        outcome.stage_used = stage;
                    }
                }
                Ok(Err(err)) => outcome.detail = Some(err.to_string()),
                Err(err) => outcome.detail = Some(err.to_string()),
            }
            outcome
        } else {
            outcome
        };
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn meta(dedicated_window: bool) -> OwnedRexBlock {
        OwnedRexBlock {
            server: None,
            session_id: "s".into(),
            window_id: "w".into(),
            block_id: "child".into(),
            parent_window_id: Some("source".into()),
            parent_block_id: Some("parent".into()),
            dedicated_window,
            launch_id: "launch".into(),
        }
    }

    fn plan() -> ClosePlan {
        ClosePlan {
            kind: AgentKind::Claude,
            pid: None,
            keep_open: false,
            force: false,
            human_authorized_pane_close: false,
            process_ownership: Some(LaunchProcessOwnership {
                launch_id: "launch".into(),
                has_wrapper: true,
                ctrl_socket_path: None,
            }),
            owned_rex_block: Some(meta(false)),
            control_token: None,
            grace_ms: 300,
        }
    }

    fn view(focused: &str) -> Value {
        json!({"session_id":"s", "active_window_id":"w", "windows":[
            {"window_id":"w", "focused_block_id":focused, "layers":[
                {"kind":"tiled","blocks":[{"block_id":"parent","host_id":"local"}]},
                {"kind":"floating","blocks":[{"block_id":"child","host_id":"local"}]}
            ]}
        ]})
    }

    fn focus(
        meta: &OwnedRexBlock,
        view: &Value,
        clients: &Value,
        host: &str,
    ) -> anyhow::Result<ProbeVerdict> {
        pane::probe_with(meta, host, |method| match method {
            "session.view" => Ok(view.clone()),
            "session.list_clients" => Ok(clients.clone()),
            "session.list_blocks" => Ok(json!({"blocks":[]})),
            _ => panic!("unexpected call {method}"),
        })
    }

    #[test]
    fn same_window_focus_protects_the_child_even_without_app_clients() {
        let clients = json!({"clients":[]});
        assert_eq!(
            focus(&meta(false), &view("child"), &clients, "local").unwrap(),
            ProbeVerdict::Defer("humanFocused")
        );
        assert_eq!(
            focus(&meta(false), &view("parent"), &clients, "local").unwrap(),
            ProbeVerdict::Ready
        );
    }

    #[test]
    fn dedicated_window_requires_an_attached_app_and_active_window_and_focus() {
        let attached = json!({"clients":[{"connection_state":"connected","info":{"kind":"app"}}]});
        let detached = json!({"clients":[
            {"connection_state":"disconnected","info":{"kind":"app"}},
            {"connection_state":"connected","info":{"kind":"app"},"session_ids":["other"]},
            {"connection_state":"connected","info":{"kind":"cli"}}
        ]});
        let check = |v: &Value, clients: &Value| focus(&meta(true), v, clients, "local").unwrap();
        assert_eq!(
            check(&view("child"), &attached),
            ProbeVerdict::Defer("humanFocused")
        );
        assert_eq!(check(&view("child"), &detached), ProbeVerdict::Ready);
        assert_eq!(
            check(&view("child"), &json!({"clients":[]})),
            ProbeVerdict::Ready
        );
        assert_eq!(check(&view("parent"), &attached), ProbeVerdict::Ready);
        let mut other = view("child");
        other["active_window_id"] = json!("other");
        assert_eq!(check(&other, &attached), ProbeVerdict::Ready);
    }

    #[test]
    fn missing_block_is_gone_but_bad_views_remote_blocks_and_parents_fail_closed() {
        let mut gone = view("parent");
        gone["windows"][0]["layers"][1]["blocks"] = json!([]);
        assert_eq!(
            focus(&meta(false), &gone, &json!({}), "local").unwrap(),
            ProbeVerdict::AlreadyGone
        );
        assert!(pane::owned_window(&meta(false), &json!({}), "local").is_err());
        assert!(pane::owned_window(&meta(false), &view("child"), "remote").is_err());
        let mut parent = meta(false);
        parent.block_id = "parent".into();
        assert!(pane::owned_window(&parent, &view("child"), "local").is_err());
        assert!(focus(&meta(true), &view("child"), &json!({}), "local").is_err());
    }

    #[test]
    fn keep_last_is_enabled_only_in_shared_windows() {
        for dedicated in [false, true] {
            assert_eq!(
                pane::close_payload(&meta(dedicated)),
                json!({
                    "session_id":"s","block_id":"child","keep_last":!dedicated
                })
            );
        }
    }

    #[test]
    fn native_cleanup_and_missing_sessions_skip_block_close() {
        for missing_session in [false, true] {
            let stage = pane::close_with(
                &meta(true),
                "local",
                |method| match method {
                    "session.view" if missing_session => anyhow::bail!("session not_found"),
                    "session.view" => Ok(json!({"windows":[]})),
                    "session.list_blocks" => Ok(json!({"blocks":[]})),
                    _ => panic!("unexpected call {method}"),
                },
                |_| panic!(),
            )
            .unwrap();
            assert_eq!(stage, CloseStage::AlreadyExited);
        }
        let stage = pane::close_with(
            &meta(false),
            "local",
            |method| {
                assert_eq!(method, "session.view");
                Ok(view("parent"))
            },
            |args| {
                assert_eq!(serde_json::from_str::<Value>(args[3])?["block_id"], "child");
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(stage, CloseStage::RexBlockClose);
    }

    fn outside_window(method: &str, host: &str, placement: &str) -> anyhow::Result<Value> {
        Ok(match method {
            "session.view" => json!({"session_id":"s","windows":[{"window_id":"w","layers":[]}]}),
            "session.list_blocks" => json!({"blocks":[
                {"block_id":"other","host_id":"local","placement":"detached"},
                {"block_id":"child","host_id":host,"placement":placement}
            ]}),
            _ => panic!("unexpected call {method}"),
        })
    }

    #[test]
    fn detached_local_child_is_unfocused_and_can_be_closed_at_stage_two() {
        let read = |method: &str| outside_window(method, "local", "detached");
        let child = meta(false);
        assert_eq!(
            pane::probe_with(&child, "local", read).unwrap(),
            ProbeVerdict::Ready
        );
        let mut dispatched = false;
        let stage = pane::close_with(&child, "local", read, |args| {
            dispatched = true;
            assert_eq!(&args[..3], ["api", "call", "block.close"]);
            assert_eq!(
                serde_json::from_str::<Value>(args[3])?,
                pane::close_payload(&child)
            );
            Ok(())
        })
        .unwrap();
        assert!(dispatched);
        assert_eq!(stage, CloseStage::RexBlockClose);
    }

    #[test]
    fn session_lookup_rejects_remote_blocks_and_parents_in_either_placement() {
        for placement in ["placed", "detached"] {
            let remote = |method: &str| outside_window(method, "remote", placement);
            assert!(pane::probe_with(&meta(false), "local", remote).is_err());
            assert!(pane::close_with(&meta(false), "local", remote, |_| panic!()).is_err());

            let mut parent = meta(false);
            parent.parent_block_id = Some(parent.block_id.clone());
            let local = |method: &str| outside_window(method, "local", placement);
            assert!(pane::probe_with(&parent, "local", local).is_err());
            assert!(pane::close_with(&parent, "local", local, |_| panic!()).is_err());
        }
    }

    #[test]
    fn placement_between_view_and_list_defers_probe_but_allows_stage_two_close() {
        let read = |method: &str| outside_window(method, "local", "placed");
        let child = meta(false);
        assert_eq!(
            pane::probe_with(&child, "local", read).unwrap(),
            ProbeVerdict::Defer("layoutChanged")
        );
        let mut sent = None;
        let stage = pane::close_with(&child, "local", read, |args| {
            assert_eq!(&args[..3], ["api", "call", "block.close"]);
            sent = Some(serde_json::from_str::<Value>(args[3])?);
            Ok(())
        })
        .unwrap();
        assert_eq!(sent, Some(pane::close_payload(&child)));
        assert_eq!(stage, CloseStage::RexBlockClose);
    }

    #[test]
    fn pane_cleanup_requires_ownership_and_independent_authority() {
        let mut plan = plan();
        let mut outcome = CloseOutcome::new(CloseStage::WrapperSocket);
        outcome.process_closed = true;
        assert!(!can_close_pane(&plan, &outcome));
        outcome.accepted = true;
        assert!(can_close_pane(&plan, &outcome));
        outcome.stage_used = CloseStage::DirectSignal;
        assert!(!can_close_pane(&plan, &outcome));
        plan.keep_open = true;
        assert!(can_close_pane(&plan, &outcome));
        plan.keep_open = false;
        plan.force = true;
        assert!(!can_close_pane(&plan, &outcome));
        plan.human_authorized_pane_close = true;
        assert!(can_close_pane(&plan, &outcome));
        plan.owned_rex_block = None;
        assert!(!can_close_pane(&plan, &outcome));
    }

    #[test]
    fn pane_cleanup_requires_a_confirmed_exit() {
        let mut plan = plan();
        plan.keep_open = true;
        let mut outcome = CloseOutcome::failed(CloseStage::DirectSignal, "invalidTargetPid");
        assert!(!can_close_pane(&plan, &outcome));
        outcome.accepted = true;
        outcome.detail = Some("targetStillRunning".into());
        assert!(!can_close_pane(&plan, &outcome));

        plan.keep_open = false;
        outcome.stage_used = CloseStage::WrapperSocket;
        assert!(!can_close_pane(&plan, &outcome));
        outcome.process_closed = true;
        outcome.indeterminate = true;
        assert!(!can_close_pane(&plan, &outcome));
        plan.force = true;
        plan.human_authorized_pane_close = true;
        assert!(!can_close_pane(&plan, &outcome));
    }

    #[tokio::test]
    async fn dsh_is_never_closed_even_with_force() {
        let mut plan = plan();
        plan.kind = AgentKind::Dsh;
        plan.force = true;
        plan.human_authorized_pane_close = true;
        let result = execute_close(plan, || panic!()).await;
        assert_eq!(result.stage_used, CloseStage::Unsupported);
        assert!(!result.accepted && !result.process_closed && !result.pane_closed);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn missing_wrapper_credentials_preserve_the_failure_shell() {
        let result = execute_close(plan(), || panic!()).await;
        assert_eq!(result.stage_used, CloseStage::WrapperSocket);
        assert!(!result.accepted && !result.process_closed && !result.pane_closed);
    }
}
