//! 三态模式编排：把每家 Agent 的「Rule + Subagent Guard +（超时 Hook | MCP 配置）」聚合为
//! **None / Cli / Mcp** 三态互斥，
//! 供设置 UI 与 `agents`/`doctor` CLI 复用。
//!
//! - **Cli** 模式绑定：CLI 版 Rule + Guard + 超时 Hook（Codex 无超时 Hook）。
//! - **Mcp** 模式绑定：MCP 版 Rule + Guard + MCP 配置（用户级全局）。
//! - Mode changes reconcile the target bundle idempotently. Antigravity uses a managed plugin
//!   (rules and lifecycle/Stop hooks, see `antigravity_plugin`) paired with the global
//!   `mcp_config.json` (`mcpServers.askhuman_mcp`). Global MCP is published before retiring or
//!   updating the plugin so upgrades from plugin-embedded `mcp_config.json` never leave a gap;
//!   any leftover standalone rule from earlier releases is retired afterwards and reported if
//!   modified outside AskHuman.
//!
//! For Codex the "Rule" is no longer a managed `AGENTS.md` block: the interaction protocol is
//! delivered by the mode-owned SessionStart hook (see `codex_protocol`), so delegated runs such as
//! `codex exec` receive no injection at all. A legacy managed block is migrated only by explicit
//! user actions (`set`, `update`, `update_artifact`, `agents update`, the Rules "update" button),
//! never automatically after an upgrade.
//!
//! Lifecycle tracking is an optional capability owned by an active automatic integration. New
//! integrations adopt the default-on preference; explicit opt-out survives mode updates. None
//! mode always removes the on-disk lifecycle artifact.

use crate::integrations::agent_rules::{self, AgentTarget, Variant};
use crate::integrations::{
    agent_ask_question, agent_context_recovery, agent_lifecycle, agent_permission, agent_stop,
    agent_subagent_guard, antigravity_plugin, claude_hook, codex_protocol, cursor_hook, mcp_config,
    mutation_lock,
};
use anyhow::Result;

/// 每家 Agent 的集成模式（互斥三态）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    None,
    Cli,
    Mcp,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::None => "none",
            Mode::Cli => "cli",
            Mode::Mcp => "mcp",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "none" => Some(Mode::None),
            "cli" => Some(Mode::Cli),
            "mcp" => Some(Mode::Mcp),
            _ => None,
        }
    }
}

// MARK: - 超时 Hook 分派（Codex 无超时 Hook）

/// Whether this agent has a managed timeout runtime artifact. Pi uses an Extension rather than a
/// native hook, but keeps this compatibility surface while the UI wire format is migrated.
pub fn timeout_hook_supported(target: AgentTarget) -> bool {
    match target {
        AgentTarget::Cursor => cursor_hook::supported(),
        AgentTarget::ClaudeCode => claude_hook::supported(),
        AgentTarget::Codex | AgentTarget::Grok | AgentTarget::Antigravity => false,
        AgentTarget::Pi | AgentTarget::Dsh => true,
    }
}

/// 超时 Hook 是否已安装（Codex / Grok 恒 false）。
pub fn timeout_hook_is_installed(target: AgentTarget) -> bool {
    match target {
        AgentTarget::Cursor => cursor_hook::is_installed(),
        AgentTarget::ClaudeCode => claude_hook::is_installed(),
        AgentTarget::Codex | AgentTarget::Grok | AgentTarget::Antigravity => false,
        AgentTarget::Pi => super::pi_extension::status().cli,
        AgentTarget::Dsh => super::dsh_plugin::status().cli,
    }
}

/// 超时 Hook 是否需更新（Codex / Grok 恒 false）。
pub fn timeout_hook_needs_update(target: AgentTarget) -> bool {
    match target {
        AgentTarget::Cursor => cursor_hook::needs_update(),
        AgentTarget::ClaudeCode => claude_hook::needs_update(),
        AgentTarget::Codex | AgentTarget::Grok | AgentTarget::Antigravity => false,
        AgentTarget::Pi => {
            let status = super::pi_extension::status();
            status.cli && status.outdated
        }
        AgentTarget::Dsh => {
            let status = super::dsh_plugin::status();
            status.cli && status.outdated
        }
    }
}

/// Installation and update status shown by `agents show` and `doctor`. The DeepSeek
/// plugin also runs in MCP mode, where its CLI timeout guard is deliberately off.
pub fn runtime_status(target: AgentTarget) -> Option<(bool, bool)> {
    if target == AgentTarget::Dsh {
        let plugin = super::dsh_plugin::status();
        return Some((plugin.installed, plugin.outdated));
    }
    timeout_hook_supported(target).then(|| {
        (
            timeout_hook_is_installed(target),
            timeout_hook_needs_update(target),
        )
    })
}

fn timeout_hook_install(target: AgentTarget) -> Result<()> {
    match target {
        AgentTarget::Cursor => cursor_hook::install().map(|_| ()),
        AgentTarget::ClaudeCode => claude_hook::install().map(|_| ()),
        AgentTarget::Codex | AgentTarget::Grok | AgentTarget::Antigravity => Ok(()),
        AgentTarget::Pi => super::pi_extension::set_cli_enabled(true),
        AgentTarget::Dsh => super::dsh_plugin::set_cli_enabled(true),
    }
}

fn timeout_hook_uninstall(target: AgentTarget) -> Result<()> {
    match target {
        AgentTarget::Cursor => cursor_hook::uninstall().map(|_| ()),
        AgentTarget::ClaudeCode => claude_hook::uninstall().map(|_| ()),
        AgentTarget::Codex | AgentTarget::Grok | AgentTarget::Antigravity => Ok(()),
        AgentTarget::Pi => super::pi_extension::set_cli_enabled(false),
        AgentTarget::Dsh => super::dsh_plugin::set_cli_enabled(false),
    }
}

/// 在文件管理器中定位超时 Hook 的配置文件（Codex / Grok 无 Hook，no-op）。
pub fn timeout_hook_reveal(target: AgentTarget) {
    match target {
        AgentTarget::Cursor => cursor_hook::reveal(),
        AgentTarget::ClaudeCode => claude_hook::reveal(),
        AgentTarget::Codex | AgentTarget::Grok | AgentTarget::Antigravity => {}
        AgentTarget::Pi => super::pi_extension::reveal(),
        AgentTarget::Dsh => super::dsh_plugin::reveal(),
    }
}

/// 用系统默认程序打开超时 Hook 的配置文件（Codex / Grok 无 Hook，no-op）。
pub fn timeout_hook_open(target: AgentTarget) {
    match target {
        AgentTarget::Cursor => cursor_hook::open(),
        AgentTarget::ClaudeCode => claude_hook::open(),
        AgentTarget::Codex | AgentTarget::Grok | AgentTarget::Antigravity => {}
        AgentTarget::Pi => super::pi_extension::open(),
        AgentTarget::Dsh => super::dsh_plugin::open(),
    }
}

// MARK: - 状态

/// 当前模式：**以产物（MCP 配置 / 超时 Hook）为首要信号**，产物不明确时再回退到 Rule 正文变体。
///
/// 之所以产物优先：MCP 配置与超时 Hook 由 [`set`] 维护、彼此互斥，是稳定的模式标识；而 Rule 正文会随
/// 内置提示词版本演进而漂移，若以「正文是否精确等于当前 `mcp_reference()`」判定，一旦更新提示词，已装的
/// 旧正文就会失配并被错判成 CLI（曾导致「装了 MCP、改版后却显示 CLI 且提示需更新」的 bug）。
pub fn current(target: AgentTarget) -> Mode {
    if target == AgentTarget::Antigravity {
        // Antigravity pairs its managed plugin with global `mcp_config.json`, so the generic
        // artifact walk below does not apply. Like the other lenient readers, an unreadable state
        // reads as None.
        return antigravity_status()
            .map(|(mode, _, _)| mode)
            .unwrap_or(Mode::None);
    }
    let mcp = mcp_config::is_installed(target);
    if target == AgentTarget::Codex {
        // Codex has no timeout hook, and its protocol carrier (the SessionStart hook) is identical
        // in both modes, so the generic artifact rule below cannot be used: MCP config → Mcp, a
        // legacy AGENTS.md block → its variant, a lone protocol hook → Cli.
        return codex_protocol::current_mode(mcp);
    }
    let hook = timeout_hook_is_installed(target);
    current_from_artifacts(mcp, hook, agent_rules::installed_variant(target))
}

fn current_from_artifacts(mcp: bool, runtime: bool, rule: Option<Variant>) -> Mode {
    match (mcp, runtime) {
        (true, false) => Mode::Mcp,
        (false, true) => Mode::Cli,
        // Runtime artifacts are absent (for example Codex CLI) or conflict after a manual edit;
        // fall back to the managed Rule variant. Lifecycle is intentionally not an input.
        _ => match rule {
            Some(Variant::Mcp) => Mode::Mcp,
            Some(Variant::Cli) => Mode::Cli,
            None => Mode::None,
        },
    }
}

/// 当前模式下的某类产物（供「按产物」过期判断与单项更新）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Artifact {
    Rule,
    Hook,
    Mcp,
}

impl Artifact {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "rule" => Some(Artifact::Rule),
            "hook" => Some(Artifact::Hook),
            "mcp" => Some(Artifact::Mcp),
            _ => None,
        }
    }
}

/// 当前模式下各产物是否过期 / 缺失（与 [`needs_update`] 同口径，逐产物拆开供 UI 概览统计与单项更新）。
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct ArtifactUpdates {
    pub rule: bool,
    pub hook: bool,
    pub mcp: bool,
}

#[derive(Clone, Copy, Default)]
struct ArtifactState {
    rule_installed: bool,
    rule_outdated: bool,
    guard_outdated: bool,
    timeout_supported: bool,
    timeout_installed: bool,
    timeout_outdated: bool,
    permission_outdated: bool,
    recovery_outdated: bool,
    mcp_installed: bool,
    mcp_outdated: bool,
}

/// 逐产物计算当前模式下的过期 / 缺失情况。None 模式仅报告需要清理的残留 Permission Hook。
pub fn artifact_updates(target: AgentTarget) -> ArtifactUpdates {
    if target == AgentTarget::Antigravity {
        return antigravity_status()
            .map(|(_, updates, _)| updates)
            .unwrap_or_default();
    }
    let mode = current(target);
    let updates = artifact_updates_for(
        mode,
        ArtifactState {
            rule_installed: agent_rules::is_installed(target),
            rule_outdated: match mode {
                Mode::Cli => agent_rules::needs_update_variant(target, Variant::Cli),
                Mode::Mcp => agent_rules::needs_update_variant(target, Variant::Mcp),
                Mode::None => false,
            },
            guard_outdated: agent_subagent_guard::needs_update(target, mode),
            timeout_supported: timeout_hook_supported(target),
            timeout_installed: timeout_hook_is_installed(target),
            timeout_outdated: timeout_hook_needs_update(target),
            permission_outdated: permission_needs_reconcile(target, mode),
            // Codex's SessionStart hook is its protocol carrier: its drift is reported through the
            // Rules flag (`rule_outdated`, via `codex_protocol::needs_update`), where the update
            // button performs the migration. Only leftover cleanup in None mode stays a hook flag.
            recovery_outdated: if target == AgentTarget::Codex && mode != Mode::None {
                false
            } else {
                agent_context_recovery::needs_update(target, mode)
            },
            mcp_installed: mcp_config::is_installed(target),
            mcp_outdated: mcp_config::needs_update(target),
        },
    );
    merge_lifecycle_update(
        updates,
        agent_lifecycle::status_for_mode(kind_for_target(target), mode).needs_update,
    )
}

fn merge_lifecycle_update(
    mut updates: ArtifactUpdates,
    lifecycle_needs_update: bool,
) -> ArtifactUpdates {
    updates.hook |= lifecycle_needs_update;
    updates
}

fn artifact_updates_for(mode: Mode, state: ArtifactState) -> ArtifactUpdates {
    match mode {
        Mode::None => ArtifactUpdates {
            hook: state.permission_outdated || state.recovery_outdated,
            ..ArtifactUpdates::default()
        },
        Mode::Cli => ArtifactUpdates {
            rule: !state.rule_installed || state.rule_outdated || state.guard_outdated,
            hook: (state.timeout_supported && (!state.timeout_installed || state.timeout_outdated))
                || state.permission_outdated
                || state.recovery_outdated,
            mcp: false,
        },
        Mode::Mcp => ArtifactUpdates {
            rule: !state.rule_installed || state.rule_outdated || state.guard_outdated,
            hook: state.permission_outdated,
            mcp: !state.mcp_installed || state.mcp_outdated || state.recovery_outdated,
        },
    }
}

fn permission_needs_reconcile(target: AgentTarget, _mode: Mode) -> bool {
    let status = agent_permission::status(target);
    if !status.supported {
        return false;
    }
    status.needs_update
}

/// 当前模式下是否有产物过期 / 缺失（含 Rule / Guard、超时 Hook 与 MCP 配置）。
pub fn needs_update(target: AgentTarget) -> bool {
    let u = artifact_updates(target);
    u.rule || u.hook || u.mcp
}

// MARK: - 切换

/// 一键设为目标模式并完整 reconcile 该模式的托管产物。重复设置同一 mode 也会更新磁盘；
/// Permission 是否安装只读取其独立 preference，本操作绝不改写该 preference。
///
/// Grok 只提供 `None | Mcp` 两态（Composer 的 CLI 会自动后台化、不可靠，见调研）：请求 `Cli` 直接报错，
/// 避免留下「装了 skill 却没 MCP 配置」的半残状态。Grok 的 `Mcp` 产物 = skill（经 `agent_rules` 委托）+
/// MCP 配置，正好复用下方 Mcp 分支（无超时 Hook）。
pub fn set(target: AgentTarget, mode: Mode) -> Result<()> {
    set_with_env(target, mode, &std::collections::BTreeMap::new())
}

pub(crate) fn set_with_env(
    target: AgentTarget,
    mode: Mode,
    env: &std::collections::BTreeMap<String, String>,
) -> Result<()> {
    if !env.is_empty() && (target != AgentTarget::Codex || mode != Mode::Mcp) {
        return Err(anyhow::anyhow!("environment overrides require Codex MCP"));
    }

    for (name, value) in env {
        if !mcp_config::valid_env_name(name) || value.contains('\0') {
            return Err(anyhow::anyhow!("invalid environment override"));
        }
    }
    validate_mode(target, mode)?;
    let lock = mutation_lock::IntegrationMutationLock::acquire()?;
    apply_locked(lock, target, mode, env)
}

fn validate_mode(target: AgentTarget, mode: Mode) -> Result<()> {
    if target == AgentTarget::Grok && mode == Mode::Cli {
        return Err(anyhow::anyhow!(
            "Grok only supports None | Mcp (no CLI mode)"
        ));
    }
    if target == AgentTarget::Pi && mode == Mode::Mcp {
        return Err(anyhow::anyhow!("Pi only supports None | Cli (no MCP mode)"));
    }
    ensure_protocol_deliverable(target, mode)
}

fn apply_locked(
    lock: mutation_lock::IntegrationMutationLock,
    target: AgentTarget,
    mode: Mode,
    env: &std::collections::BTreeMap<String, String>,
) -> Result<()> {
    set_single_unlocked_with_env(target, mode, env)?;
    let extra_result = super::agent_profiles::reconcile_enabled_unlocked(target, mode, env);
    drop(lock);
    if target == AgentTarget::Cursor {
        crate::cursor_desktop::integration_changed()?;
    }
    extra_result
}

pub(crate) fn set_single_unlocked_with_env(
    target: AgentTarget,
    mode: Mode,
    env: &std::collections::BTreeMap<String, String>,
) -> Result<()> {
    if target == AgentTarget::Antigravity {
        return set_antigravity(mode);
    }
    match mode {
        Mode::None => uninstall_all_unlocked(target),
        Mode::Cli => {
            // 卸 MCP 产物 → 装 CLI Rule + 超时 Hook（Codex 跳过 Hook）。
            mcp_config::uninstall(target)?;
            agent_rules::install_variant_unlocked(target, Variant::Cli)?;
            agent_subagent_guard::reconcile_unlocked(target, mode)?;
            if timeout_hook_supported(target) {
                timeout_hook_install(target)?;
            }
            agent_context_recovery::reconcile_unlocked(target, mode)?;
            agent_lifecycle::reconcile_unlocked(kind_for_target(target), mode, true)?;
            agent_permission::reconcile_unlocked(target, mode)?;
            agent_stop::reconcile_unlocked(kind_for_target(target), mode)?;
            agent_ask_question::reconcile_unlocked(kind_for_target(target), mode)?;
            Ok(())
        }
        Mode::Mcp => {
            // 卸超时 Hook → 装 MCP Rule + MCP 配置。
            if timeout_hook_supported(target) {
                timeout_hook_uninstall(target)?;
            }
            agent_rules::install_variant_unlocked(target, Variant::Mcp)?;
            agent_subagent_guard::reconcile_unlocked(target, mode)?;
            mcp_config::install_with_env(target, env)?;
            agent_context_recovery::reconcile_unlocked(target, mode)?;
            agent_lifecycle::reconcile_unlocked(kind_for_target(target), mode, true)?;
            agent_permission::reconcile_unlocked(target, mode)?;
            agent_stop::reconcile_unlocked(kind_for_target(target), mode)?;
            agent_ask_question::reconcile_unlocked(kind_for_target(target), mode)?;
            Ok(())
        }
    }
}

/// Reconcile Antigravity's global `mcp_config.json` (`mcpServers.askhuman_mcp`) and managed
/// plugin as an ordered bundle.
///
/// Both the plugin ownership check and global MCP config validation run before any mutation.
/// Global `mcp_config.json` is published BEFORE retiring/updating the plugin so upgrading from an
/// earlier plugin-embedded `plugins/askhuman/mcp_config.json` never leaves a gap without MCP.
pub(crate) fn reconcile_antigravity_bundle(
    mode: Mode,
    snapshot_plugin: impl Fn() -> Result<antigravity_plugin::Snapshot>,
    prepare_mcp: impl FnOnce(bool) -> Result<mcp_config::PreparedAntigravityConfig>,
    apply_plugin: impl FnOnce(Option<antigravity_plugin::Request>) -> Result<()>,
) -> Result<()> {
    let plugin_before = snapshot_plugin()?;
    plugin_before.manageable()?;
    let config = prepare_mcp(mode == Mode::Mcp)?;
    config.apply().map_err(|error| {
        anyhow::anyhow!(
            "MCP config publication failed at {}: {error:#}; plugin unchanged; retry explicitly: AskHuman agents mode antigravity {}",
            config.path().display(),
            mode.as_str()
        )
    })?;
    let request = (mode != Mode::None).then(|| antigravity_plugin::Request {
        variant: if mode == Mode::Mcp {
            Variant::Mcp
        } else {
            Variant::Cli
        },
        lifecycle: agent_lifecycle::tracking_wanted(crate::agents::AgentKind::Antigravity),
        stop: agent_stop::active_in_mode(crate::agents::AgentKind::Antigravity, mode),
    });
    if let Err(error) = apply_plugin(request) {
        let keep_global_mcp = mode == Mode::Mcp
            && plugin_before.variant == Some(Variant::Mcp)
            && snapshot_plugin().map_or(true, |after| !after.has_legacy_mcp_file);
        let outcome = if keep_global_mcp {
            "preserving published global MCP config so MCP remains available".to_string()
        } else {
            match config.restore() {
                Ok(()) => "prior global MCP config restored".to_string(),
                Err(restore) => {
                    format!("global MCP config restoration refused/failed: {restore:#}")
                }
            }
        };
        anyhow::bail!(
            "Antigravity plugin update failed: {error:#}; {outcome}; retry explicitly: AskHuman agents mode antigravity {}",
            mode.as_str()
        );
    }
    Ok(())
}

/// Publish (or remove) Antigravity's global MCP entry and managed plugin, then retire any
/// standalone rule file left behind by pre-plugin releases.
fn set_antigravity(mode: Mode) -> Result<()> {
    reconcile_antigravity_bundle(
        mode,
        antigravity_plugin::snapshot,
        mcp_config::prepare_antigravity_config,
        |request| match request {
            Some(request) => antigravity_plugin::install(request),
            None => antigravity_plugin::uninstall(),
        },
    )?;
    agent_lifecycle::reconcile_unlocked(crate::agents::AgentKind::Antigravity, mode, true)?;
    retire_earlier_antigravity_rule(mode)
}

/// Remove the standalone rule file of the pre-plugin design (`~/.gemini/config/rules/askhuman-antigravity.md`).
/// Legacy `mcpServers.askhuman` in global `mcp_config.json` is already retired by
/// [`reconcile_antigravity_bundle`].
fn retire_earlier_antigravity_rule(requested: Mode) -> Result<()> {
    if !earlier_antigravity_rule_left() {
        return Ok(());
    }
    let retry = format!(
        "retry explicitly: AskHuman agents mode antigravity {}",
        requested.as_str()
    );
    // The rule's variant does not matter for removal; the writer only needs its location.
    let context = agent_rules::antigravity_context_for_variant(Variant::Cli);
    retire_standalone_antigravity_rule(&context, &retry).map_err(|error| {
        anyhow::anyhow!(
            "the AskHuman plugin is in place, but the earlier Antigravity rule could not be removed and may duplicate it: {error:#}"
        )
    })
}

fn retire_standalone_antigravity_rule(
    context: &super::antigravity_rule::RuleContext,
    retry: &str,
) -> Result<()> {
    use super::antigravity_rule::{self, RuleState};
    antigravity_rule::recover_unlocked(context).map_err(|error| {
        anyhow::anyhow!(
            "Antigravity rule recovery failed: {error:#}; rule {}; ledger {}; {retry}",
            context.target_path.display(),
            context.integration_state_file.display()
        )
    })?;
    let before = antigravity_rule::probe(context)?;
    if matches!(before.state, RuleState::Conflict | RuleState::NeedsRepair) {
        anyhow::bail!(
            "cannot confirm shared Antigravity rule {} using current instance ledger {}: {}",
            context.target_path.display(),
            context.integration_state_file.display(),
            before.reason.as_deref().unwrap_or("rule needs repair")
        );
    }
    antigravity_rule::uninstall_unlocked(context).map_err(|error| {
        anyhow::anyhow!(
            "Antigravity rule removal failed: {error:#}; rule {}; ledger {}; {retry}",
            context.target_path.display(),
            context.integration_state_file.display()
        )
    })
}

/// Codex receives its protocol from a SessionStart hook and there is no static fallback (spec
/// `codex-delegated-run-silence` D11), so below the version floor nothing may be (re)installed:
/// failing up front keeps a mode switch from leaving a half-applied integration. Removal
/// (`Mode::None`) is always allowed.
fn ensure_protocol_deliverable(target: AgentTarget, mode: Mode) -> Result<()> {
    if target == AgentTarget::Codex && mode != Mode::None {
        codex_protocol::ensure_supported()?;
    }
    Ok(())
}

/// 更新当前模式的全部产物到最新（不切换模式）。None 有残留时清理，clean None 幂等 no-op。
pub fn update(target: AgentTarget) -> Result<()> {
    // A mode switch must not slip between reading the current mode and reapplying it.
    let lock = mutation_lock::IntegrationMutationLock::acquire()?;
    let mode = mode_for_update(target)?;
    validate_mode(target, mode)?;
    apply_locked(lock, target, mode, &std::collections::BTreeMap::new())
}

/// Strict current mode for mutation paths: never collapses an unreadable Antigravity status
/// into `Mode::None`.
pub(crate) fn current_strict(target: AgentTarget) -> Result<Mode> {
    if target == AgentTarget::Antigravity {
        // Preserve ledger-backed missing-rule recovery and every strict status error.
        antigravity_status().map(|(mode, _, _)| mode)
    } else {
        Ok(current(target))
    }
}

fn mode_for_update(target: AgentTarget) -> Result<Mode> {
    current_strict(target)
}

/// 把当前模式下的**单个产物**刷新到最新（不切换模式、不动其它产物）。各底层 install 均幂等，
/// 故「重装即更新」；与当前模式不相干的产物（如 None、或在 Cli 模式更新 Mcp）为 no-op。
pub fn update_artifact(target: AgentTarget, artifact: Artifact) -> Result<()> {
    let _lock = mutation_lock::IntegrationMutationLock::acquire()?;
    agent_rules::validate_status(target)?;
    let mode = mode_for_update(target)?;
    let empty = std::collections::BTreeMap::new();
    if target == AgentTarget::Antigravity {
        // Reconcile the plugin and global MCP config together so upgrades never leave a split or
        // duplicate state.
        set_antigravity(mode)?;
        return super::agent_profiles::reconcile_enabled_unlocked(target, mode, &empty);
    }
    ensure_protocol_deliverable(target, mode)?;
    match (mode, artifact) {
        (Mode::Cli, Artifact::Rule) => {
            agent_rules::install_variant_unlocked(target, Variant::Cli)?;
            agent_subagent_guard::reconcile_unlocked(target, mode)?;
        }
        (Mode::Mcp, Artifact::Rule) => {
            agent_rules::install_variant_unlocked(target, Variant::Mcp)?;
            agent_subagent_guard::reconcile_unlocked(target, mode)?;
        }
        (Mode::Cli, Artifact::Hook) => {
            if timeout_hook_supported(target) {
                timeout_hook_install(target)?;
            }
            agent_context_recovery::reconcile_unlocked(target, mode)?;
            agent_lifecycle::reconcile_unlocked(kind_for_target(target), mode, true)?;
            agent_permission::reconcile_unlocked(target, mode)?;
            agent_stop::reconcile_unlocked(kind_for_target(target), mode)?;
        }
        (Mode::Mcp, Artifact::Hook) | (Mode::None, Artifact::Hook) => {
            agent_context_recovery::reconcile_unlocked(target, mode)?;
            agent_lifecycle::reconcile_unlocked(kind_for_target(target), mode, true)?;
            agent_permission::reconcile_unlocked(target, mode)?;
            agent_stop::reconcile_unlocked(kind_for_target(target), mode)?;
        }
        (Mode::Mcp, Artifact::Mcp) => {
            mcp_config::install(target)?;
            agent_context_recovery::reconcile_unlocked(target, mode)?;
        }
        _ => {}
    }
    super::agent_profiles::reconcile_enabled_unlocked(target, mode, &empty)
}

/// 卸载当前 / 全部模式产物（Rule + Guard + 超时 Hook + MCP 配置），保留用户其它内容。
fn uninstall_all_unlocked(target: AgentTarget) -> Result<()> {
    agent_context_recovery::reconcile_unlocked(target, Mode::None)?;
    agent_rules::uninstall_unlocked(target)?;
    agent_subagent_guard::reconcile_unlocked(target, Mode::None)?;
    if timeout_hook_supported(target) {
        timeout_hook_uninstall(target)?;
    }
    mcp_config::uninstall(target)?;
    agent_lifecycle::reconcile_unlocked(kind_for_target(target), Mode::None, false)?;
    agent_permission::reconcile_unlocked(target, Mode::None)?;
    agent_stop::reconcile_unlocked(kind_for_target(target), Mode::None)?;
    agent_ask_question::reconcile_unlocked(kind_for_target(target), Mode::None)?;
    Ok(())
}

pub(crate) fn kind_for_target(target: AgentTarget) -> crate::agents::AgentKind {
    match target {
        AgentTarget::Cursor => crate::agents::AgentKind::Cursor,
        AgentTarget::ClaudeCode => crate::agents::AgentKind::Claude,
        AgentTarget::Codex => crate::agents::AgentKind::Codex,
        AgentTarget::Grok => crate::agents::AgentKind::Grok,
        AgentTarget::Pi => crate::agents::AgentKind::Pi,
        AgentTarget::Antigravity => crate::agents::AgentKind::Antigravity,
        AgentTarget::Dsh => crate::agents::AgentKind::Dsh,
    }
}

/// One strict snapshot for public mode/state views; do not re-read through lossy bool helpers.
///
/// Antigravity pairs its managed plugin with global `mcp_config.json`. Without a plugin, an
/// integration of the earlier design (a standalone rule file and/or global MCP entry) still
/// defines the mode, with every strict error preserved, and is reported as due for migration.
pub(crate) fn antigravity_status() -> Result<(Mode, ArtifactUpdates, bool)> {
    let (mode, updates, rule_installed) = antigravity_artifact_status()?;
    let lifecycle = agent_lifecycle::status_for_mode(crate::agents::AgentKind::Antigravity, mode);
    Ok((
        mode,
        merge_lifecycle_update(updates, lifecycle.needs_update),
        rule_installed,
    ))
}

fn antigravity_artifact_status() -> Result<(Mode, ArtifactUpdates, bool)> {
    let plugin = antigravity_plugin::snapshot()?;
    plugin.manageable()?;
    let mcp = mcp_config::antigravity_config_status()?;
    if plugin.present() {
        return Ok(antigravity_plugin_status(
            &plugin,
            mcp,
            earlier_antigravity_rule_left(),
            agent_stop::enabled(crate::agents::AgentKind::Antigravity),
        ));
    }
    let mcp_any = mcp.installed || mcp.legacy_present;
    let mcp_outdated = !mcp.installed || !mcp.current || mcp.legacy_present;
    // The earlier standalone rule design only ever shipped on Unix.
    if !cfg!(unix) {
        return if mcp_any {
            Ok((
                Mode::Mcp,
                ArtifactUpdates {
                    rule: true,
                    hook: false,
                    mcp: mcp_outdated,
                },
                false,
            ))
        } else {
            Ok((Mode::None, ArtifactUpdates::default(), false))
        };
    }
    let snapshot = agent_rules::antigravity_snapshot()?;
    let (mode, mut updates, rule_installed) =
        antigravity_status_from_snapshot(snapshot, mcp_any, mcp_outdated);
    if mode != Mode::None {
        // The plugin is not installed yet; an update installs/migrates it.
        updates.rule = true;
        updates.mcp = mode == Mode::Mcp && mcp_outdated;
    }
    Ok((mode, updates, rule_installed))
}

/// Whether the pre-plugin standalone rule file is still present. What cannot be read or proven to
/// be AskHuman's counts as left behind: retiring it reports why.
fn earlier_antigravity_rule_left() -> bool {
    if !cfg!(unix) {
        return false;
    }
    agent_rules::antigravity_snapshot().map_or(true, |snapshot| {
        snapshot.state != super::antigravity_rule::RuleState::Missing
    })
}

/// Combined status of the Antigravity plugin and global `mcp_config.json`.
fn antigravity_plugin_status(
    plugin: &antigravity_plugin::Snapshot,
    mcp: mcp_config::AntigravityConfigStatus,
    earlier_rule_left: bool,
    stop_enabled: bool,
) -> (Mode, ArtifactUpdates, bool) {
    use antigravity_plugin::State;
    let mode = match plugin.variant {
        Some(Variant::Cli) => Mode::Cli,
        Some(Variant::Mcp) => Mode::Mcp,
        None => Mode::None,
    };
    let stop_drift = mode != Mode::None && plugin.stop != stop_enabled;
    let plugin_stale = plugin.state != State::OwnedCurrent;
    let updates = match mode {
        Mode::None => ArtifactUpdates::default(),
        Mode::Cli => ArtifactUpdates {
            // A stray global MCP entry or earlier standalone rule is cleared by updating the CLI
            // integration; keep `mcp: false` so Settings exposes the update action on Rules.
            rule: plugin_stale
                || earlier_rule_left
                || mcp.installed
                || mcp.legacy_present
                || plugin.has_legacy_mcp_file,
            hook: stop_drift,
            mcp: false,
        },
        Mode::Mcp => ArtifactUpdates {
            rule: plugin_stale || earlier_rule_left,
            hook: stop_drift,
            mcp: !mcp.installed || !mcp.current || mcp.legacy_present || plugin.has_legacy_mcp_file,
        },
    };
    let rule_installed = matches!(plugin.state, State::OwnedCurrent | State::OwnedOutdated);
    (mode, updates, rule_installed)
}

fn antigravity_status_from_snapshot(
    snapshot: super::antigravity_rule::RuleSnapshot,
    mcp_installed: bool,
    mcp_outdated: bool,
) -> (Mode, ArtifactUpdates, bool) {
    let rule_installed = matches!(
        snapshot.state,
        super::antigravity_rule::RuleState::OwnedCurrent
            | super::antigravity_rule::RuleState::OwnedOutdated
    );
    let rule_outdated = snapshot.state == super::antigravity_rule::RuleState::OwnedOutdated;
    let rule_variant = snapshot
        .ownership
        .as_ref()
        .and_then(|r| match r.variant.as_str() {
            "cli" => Some(Variant::Cli),
            "mcp" => Some(Variant::Mcp),
            _ => None,
        });
    let mode = current_from_artifacts(mcp_installed, false, rule_variant);
    let updates = match mode {
        Mode::None => ArtifactUpdates::default(),
        Mode::Cli => ArtifactUpdates {
            rule: !rule_installed || rule_outdated || rule_variant != Some(Variant::Cli),
            hook: false,
            mcp: false,
        },
        Mode::Mcp => ArtifactUpdates {
            rule: !rule_installed || rule_outdated || rule_variant != Some(Variant::Mcp),
            hook: false,
            mcp: !mcp_installed || mcp_outdated,
        },
    };
    (mode, updates, rule_installed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_parse_as_str_roundtrip() {
        for m in [Mode::None, Mode::Cli, Mode::Mcp] {
            assert_eq!(Mode::parse(m.as_str()), Some(m));
        }
        assert_eq!(Mode::parse("other"), None);
    }

    #[test]
    fn mode_detection_uses_only_core_integration_artifacts() {
        assert_eq!(current_from_artifacts(true, false, None), Mode::Mcp);
        assert_eq!(current_from_artifacts(false, true, None), Mode::Cli);
        assert_eq!(
            current_from_artifacts(false, false, Some(Variant::Cli)),
            Mode::Cli
        );
        assert_eq!(current_from_artifacts(false, false, None), Mode::None);
    }

    #[test]
    fn antigravity_status_does_not_report_mcp_as_an_installed_rule() {
        let snapshot = super::super::antigravity_rule::RuleSnapshot {
            state: super::super::antigravity_rule::RuleState::Missing,
            ownership: None,
            reason: None,
        };
        let (mode, updates, rule_installed) =
            antigravity_status_from_snapshot(snapshot, true, false);

        assert_eq!(mode, Mode::Mcp);
        assert!(!rule_installed);
        assert!(updates.rule);
        assert!(!updates.mcp);
    }

    #[test]
    fn antigravity_mcp_status_marks_a_current_cli_rule_for_update() {
        let snapshot = super::super::antigravity_rule::RuleSnapshot {
            state: super::super::antigravity_rule::RuleState::OwnedCurrent,
            ownership: Some(super::super::antigravity_rule::RuleOwnership {
                path: std::path::PathBuf::from(
                    "/home/test/.gemini/config/rules/askhuman-antigravity.md",
                ),
                generation_version: "1".into(),
                variant: "cli".into(),
                sha256: "owned-digest".into(),
                owner: Some(1),
                legacy_file_identity: None,
            }),
            reason: None,
        };
        let (mode, updates, installed) = antigravity_status_from_snapshot(snapshot, true, false);
        assert_eq!(mode, Mode::Mcp);
        assert!(installed && updates.rule);
        assert!(!updates.mcp && !updates.hook);
    }

    #[test]
    fn codex_has_no_timeout_hook() {
        assert!(!timeout_hook_supported(AgentTarget::Codex));
        assert!(!timeout_hook_is_installed(AgentTarget::Codex));
        assert!(!timeout_hook_needs_update(AgentTarget::Codex));
    }

    #[test]
    fn kind_for_target_covers_every_agent_target() {
        assert_eq!(
            kind_for_target(AgentTarget::Cursor),
            crate::agents::AgentKind::Cursor
        );
        assert_eq!(
            kind_for_target(AgentTarget::ClaudeCode),
            crate::agents::AgentKind::Claude
        );
        assert_eq!(
            kind_for_target(AgentTarget::Codex),
            crate::agents::AgentKind::Codex
        );
        assert_eq!(
            kind_for_target(AgentTarget::Grok),
            crate::agents::AgentKind::Grok
        );
        assert_eq!(
            kind_for_target(AgentTarget::Pi),
            crate::agents::AgentKind::Pi
        );
    }

    #[test]
    fn artifact_updates_route_recovery_to_the_mode_owned_artifact() {
        let clean = ArtifactState {
            rule_installed: true,
            timeout_installed: true,
            mcp_installed: true,
            ..ArtifactState::default()
        };
        assert_eq!(
            artifact_updates_for(Mode::None, clean),
            ArtifactUpdates::default()
        );
        assert_eq!(
            artifact_updates_for(
                Mode::None,
                ArtifactState {
                    recovery_outdated: true,
                    ..clean
                }
            ),
            ArtifactUpdates {
                hook: true,
                ..ArtifactUpdates::default()
            }
        );
        assert_eq!(
            artifact_updates_for(
                Mode::Cli,
                ArtifactState {
                    recovery_outdated: true,
                    ..clean
                }
            ),
            ArtifactUpdates {
                hook: true,
                ..ArtifactUpdates::default()
            }
        );
        assert_eq!(
            artifact_updates_for(
                Mode::Mcp,
                ArtifactState {
                    recovery_outdated: true,
                    ..clean
                }
            ),
            ArtifactUpdates {
                mcp: true,
                ..ArtifactUpdates::default()
            }
        );
    }

    #[test]
    fn artifact_updates_keep_rule_timeout_permission_and_mcp_independent() {
        let clean = ArtifactState {
            rule_installed: true,
            timeout_supported: true,
            timeout_installed: true,
            mcp_installed: true,
            ..ArtifactState::default()
        };
        assert_eq!(
            artifact_updates_for(Mode::Cli, clean),
            ArtifactUpdates::default()
        );
        assert_eq!(
            artifact_updates_for(Mode::Mcp, clean),
            ArtifactUpdates::default()
        );

        for state in [
            ArtifactState {
                rule_installed: false,
                ..clean
            },
            ArtifactState {
                rule_outdated: true,
                ..clean
            },
            ArtifactState {
                guard_outdated: true,
                ..clean
            },
        ] {
            assert!(artifact_updates_for(Mode::Cli, state).rule);
            assert!(artifact_updates_for(Mode::Mcp, state).rule);
        }
        for state in [
            ArtifactState {
                timeout_installed: false,
                ..clean
            },
            ArtifactState {
                timeout_outdated: true,
                ..clean
            },
            ArtifactState {
                permission_outdated: true,
                ..clean
            },
        ] {
            assert!(artifact_updates_for(Mode::Cli, state).hook);
        }
        assert!(
            !artifact_updates_for(
                Mode::Cli,
                ArtifactState {
                    timeout_supported: false,
                    timeout_installed: false,
                    ..clean
                }
            )
            .hook
        );
        assert!(
            artifact_updates_for(
                Mode::Mcp,
                ArtifactState {
                    permission_outdated: true,
                    ..clean
                }
            )
            .hook
        );
        for state in [
            ArtifactState {
                mcp_installed: false,
                ..clean
            },
            ArtifactState {
                mcp_outdated: true,
                ..clean
            },
        ] {
            assert!(artifact_updates_for(Mode::Mcp, state).mcp);
        }
    }

    #[test]
    fn lifecycle_drift_is_classified_as_a_hook_update() {
        let base = ArtifactUpdates {
            rule: true,
            hook: false,
            mcp: false,
        };
        assert_eq!(merge_lifecycle_update(base, false), base);
        assert_eq!(
            merge_lifecycle_update(base, true),
            ArtifactUpdates { hook: true, ..base }
        );
    }
}

#[cfg(test)]
mod env_mode_tests {
    use super::*;
    use std::collections::BTreeMap;
    #[test]
    fn rejects_unsupported_env_modes_before_acquiring_mutation_lock() {
        let env = BTreeMap::from([("DISPLAY".into(), ":1".into())]);
        for (target, mode) in [
            (AgentTarget::ClaudeCode, Mode::Mcp),
            (AgentTarget::Cursor, Mode::Mcp),
            (AgentTarget::Grok, Mode::Mcp),
            (AgentTarget::Pi, Mode::Mcp),
            (AgentTarget::Antigravity, Mode::Cli),
            (AgentTarget::Antigravity, Mode::Mcp),
            (AgentTarget::Codex, Mode::Cli),
            (AgentTarget::Codex, Mode::None),
        ] {
            assert!(set_with_env(target, mode, &env)
                .unwrap_err()
                .to_string()
                .contains("require Codex MCP"));
        }
        let invalid = BTreeMap::from([("".into(), "x".into())]);
        assert!(set_with_env(AgentTarget::Codex, Mode::Mcp, &invalid)
            .unwrap_err()
            .to_string()
            .contains("invalid environment"));
    }
}

#[cfg(test)]
mod antigravity_capability_tests {
    use super::*;
    #[test]
    fn advanced_adapters_remain_closed_except_mcp_lifecycle_and_stop() {
        // Lifecycle tracking and the Stop confirmation are open (the plugin's hooks); their
        // on-disk state is covered by the isolated-home tests below, so nothing here reads the
        // real home directory.
        let kind = crate::agents::AgentKind::Antigravity;
        let target = AgentTarget::Antigravity;
        assert!(!timeout_hook_supported(target));
        assert!(mcp_config::supported(target));
        assert!(!agent_permission::supported(target));
        assert!(agent_stop::supported(kind));
        assert!(!agent_ask_question::supported(kind));
        assert!(!super::super::agent_launch::fork_readiness(kind).ready);
    }

    #[test]
    fn plugin_status_reports_mode_and_what_needs_an_update() {
        use super::antigravity_plugin::{Snapshot, State};
        use super::mcp_config::AntigravityConfigStatus;
        let snapshot = |state, variant, lifecycle, stop, has_legacy_mcp_file| Snapshot {
            state,
            variant,
            lifecycle,
            stop,
            has_legacy_mcp_file,
            reason: None,
            location: std::path::PathBuf::from("/plugin"),
        };
        let clean_mcp = AntigravityConfigStatus {
            installed: true,
            current: true,
            legacy_present: false,
        };
        let absent_mcp = AntigravityConfigStatus::default();
        let none = ArtifactUpdates::default();

        // Clean CLI and clean MCP need nothing.
        assert_eq!(
            antigravity_plugin_status(
                &snapshot(State::OwnedCurrent, Some(Variant::Cli), true, true, false),
                absent_mcp,
                false,
                true,
            ),
            (Mode::Cli, none, true)
        );
        assert_eq!(
            antigravity_plugin_status(
                &snapshot(State::OwnedCurrent, Some(Variant::Mcp), true, true, false),
                clean_mcp,
                false,
                true,
            ),
            (Mode::Mcp, none, true)
        );

        // Stop-only drift (installed plugin flag differs from effective preference) flags hook update.
        assert_eq!(
            antigravity_plugin_status(
                &snapshot(State::OwnedCurrent, Some(Variant::Mcp), true, false, false),
                clean_mcp,
                false,
                true,
            ),
            (
                Mode::Mcp,
                ArtifactUpdates {
                    rule: false,
                    hook: true,
                    mcp: false,
                },
                true
            )
        );
        assert_eq!(
            antigravity_plugin_status(
                &snapshot(State::OwnedCurrent, Some(Variant::Cli), true, true, false),
                absent_mcp,
                false,
                false,
            ),
            (
                Mode::Cli,
                ArtifactUpdates {
                    rule: false,
                    hook: true,
                    mcp: false,
                },
                true
            )
        );

        // Plugin rules drift in MCP mode does not falsely flag a current global MCP entry.
        assert_eq!(
            antigravity_plugin_status(
                &snapshot(State::OwnedOutdated, Some(Variant::Mcp), true, true, false),
                clean_mcp,
                false,
                true,
            ),
            (
                Mode::Mcp,
                ArtifactUpdates {
                    rule: true,
                    hook: false,
                    mcp: false,
                },
                true
            )
        );

        // Legacy plugin-embedded `mcp_config.json` without global `askhuman_mcp` flags both.
        assert_eq!(
            antigravity_plugin_status(
                &snapshot(State::OwnedOutdated, Some(Variant::Mcp), true, true, true),
                absent_mcp,
                false,
                true,
            ),
            (
                Mode::Mcp,
                ArtifactUpdates {
                    rule: true,
                    hook: false,
                    mcp: true,
                },
                true
            )
        );

        // Missing, outdated, or legacy global MCP flags `updates.mcp` even on a current plugin.
        for mcp in [
            absent_mcp,
            AntigravityConfigStatus {
                installed: true,
                current: false,
                legacy_present: false,
            },
            AntigravityConfigStatus {
                installed: true,
                current: true,
                legacy_present: true,
            },
        ] {
            assert_eq!(
                antigravity_plugin_status(
                    &snapshot(State::OwnedCurrent, Some(Variant::Mcp), true, true, false),
                    mcp,
                    false,
                    true,
                ),
                (
                    Mode::Mcp,
                    ArtifactUpdates {
                        rule: false,
                        hook: false,
                        mcp: true,
                    },
                    true
                )
            );
        }

        // Stray global MCP entry in CLI mode flags an update on Rules.
        assert_eq!(
            antigravity_plugin_status(
                &snapshot(State::OwnedCurrent, Some(Variant::Cli), true, true, false),
                clean_mcp,
                false,
                true,
            ),
            (
                Mode::Cli,
                ArtifactUpdates {
                    rule: true,
                    hook: false,
                    mcp: false,
                },
                true
            )
        );

        // A plugin whose files vanished keeps its mode, but its rules are not installed.
        let repair = snapshot(State::NeedsRepair, Some(Variant::Cli), true, true, false);
        let (mode, updates, installed) =
            antigravity_plugin_status(&repair, absent_mcp, false, true);
        assert_eq!(mode, Mode::Cli);
        assert!(updates.rule && !installed);

        // Earlier standalone rule next to a current MCP integration flags only `rule`.
        let current = snapshot(State::OwnedCurrent, Some(Variant::Mcp), true, true, false);
        let (mode, updates, installed) = antigravity_plugin_status(&current, clean_mcp, true, true);
        assert_eq!(mode, Mode::Mcp);
        assert!(updates.rule && !updates.mcp && installed);
    }
}

#[cfg(all(test, unix))]
mod plugin_transition_tests {
    use super::*;
    use crate::integrations::antigravity_rule;
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    /// Runs `body` in a child process whose `HOME` and pinned isolated target point into a fresh
    /// directory: the plugin and the earlier artifacts live at fixed global locations.
    fn in_isolated_home(test: &str, body: impl FnOnce()) {
        const CHILD: &str = "ASKHUMAN_TEST_PLUGIN_ISOLATED_CHILD";
        if std::env::var_os(CHILD).is_some() {
            body();
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let home = root.path().canonicalize().unwrap();
        let state = home.join("state");
        std::fs::create_dir(&state).unwrap();
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
        // Re-execute this test binary itself: `program_path()` would name the installed AskHuman
        // of an inherited target, which does not know the test harness's arguments.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("integrations::agent_mode::plugin_transition_tests::{test}"),
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("HOME", &home)
            // The child's own sandbox replaces any inherited target, which would pin its paths to
            // the real account.
            .env(
                crate::development::routing::TARGET_ENV,
                crate::development::testkit::isolated_target_json(&state),
            )
            .output()
            .unwrap();
        // A filter that matches nothing also exits successfully; insist that the one test ran.
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "stdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn plugin_dir() -> PathBuf {
        crate::paths::antigravity_plugin_dir_in(&crate::paths::integration_home())
    }

    /// Every file below `dir`, by relative path.
    fn tree(dir: &std::path::Path) -> std::collections::BTreeMap<String, Vec<u8>> {
        fn walk(
            base: &std::path::Path,
            dir: &std::path::Path,
            out: &mut std::collections::BTreeMap<String, Vec<u8>>,
        ) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(base, &path, out);
                } else {
                    out.insert(
                        path.strip_prefix(base)
                            .unwrap()
                            .to_string_lossy()
                            .into_owned(),
                        std::fs::read(&path).unwrap(),
                    );
                }
            }
        }
        let mut out = std::collections::BTreeMap::new();
        walk(dir, dir, &mut out);
        out
    }

    /// Seed the pre-plugin integration: a standalone rule file under strict ownership and, for
    /// MCP, a legacy `mcpServers.askhuman` entry in global `mcp_config.json`.
    fn seed_earlier_integration(mode: Mode) {
        let variant = if mode == Mode::Mcp {
            Variant::Mcp
        } else {
            Variant::Cli
        };
        let context = agent_rules::antigravity_context_for_variant(variant);
        antigravity_rule::install_unlocked(&context).unwrap();
        if mode == Mode::Mcp {
            use jsonc_parser::json;
            let config = crate::paths::antigravity_mcp_config_json();
            std::fs::create_dir_all(config.parent().unwrap()).unwrap();
            let existing = std::fs::read_to_string(&config).unwrap_or_else(|_| "{}".into());
            let root =
                jsonc_parser::cst::CstRootNode::parse(&existing, &Default::default()).unwrap();
            let root_obj = root.object_value_or_create().unwrap();
            let servers = root_obj.object_value_or_create("mcpServers").unwrap();
            servers.ensure_multiline();
            servers.append(
                mcp_config::SERVER_NAME,
                json!({
                    "command": "/old/AskHuman",
                    "args": ["mcp"],
                    "timeoutSeconds": 86400,
                }),
            );
            std::fs::write(&config, root.to_string()).unwrap();
        }
    }

    /// Inject a ledger-owned `plugins/askhuman/mcp_config.json` into an existing MCP plugin to
    /// simulate upgrading from a plugin-embedded MCP release.
    fn seed_legacy_plugin_mcp_file() -> Vec<u8> {
        let bytes = serde_json::to_vec_pretty(&serde_json::json!({
            "mcpServers": {
                "mcp": {
                    "command": "/old/AskHuman",
                    "args": ["mcp"],
                    "timeoutSeconds": 86400,
                    "tools": {
                        "ask": { "eager": true, "background": "off" },
                        "show_last": { "eager": true }
                    }
                }
            }
        }))
        .unwrap();
        let mcp_path = plugin_dir().join("mcp_config.json");
        std::fs::write(&mcp_path, &bytes).unwrap();
        let ledger_path = crate::paths::antigravity_plugin_ledger_in(&crate::paths::config_dir());
        let mut ledger: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&ledger_path).unwrap()).unwrap();
        let digest = format!("{:x}", Sha256::digest(&bytes));
        ledger["files"]["mcp_config.json"] = serde_json::Value::String(digest);
        std::fs::write(&ledger_path, serde_json::to_vec_pretty(&ledger).unwrap()).unwrap();
        bytes
    }

    #[test]
    fn dsh_runtime_stays_installed_in_mcp_mode() {
        in_isolated_home("dsh_runtime_stays_installed_in_mcp_mode", || {
            let target = AgentTarget::Dsh;
            for mode in [Mode::Cli, Mode::Mcp, Mode::None] {
                set(target, mode).unwrap();
                assert_eq!(current(target), mode);
                assert_eq!(timeout_hook_is_installed(target), mode == Mode::Cli);
                assert_eq!(runtime_status(target), Some((mode != Mode::None, false)));
            }
        });
    }

    #[test]
    fn plugin_updates_repair_missing_files_and_preserve_strict_errors() {
        in_isolated_home(
            "plugin_updates_repair_missing_files_and_preserve_strict_errors",
            || {
                let target = AgentTarget::Antigravity;
                let dir = plugin_dir();
                let rules = dir.join("rules/AGENTS.md");
                let config = crate::paths::antigravity_mcp_config_json();
                for artifact_only in [true, false] {
                    set(target, Mode::Cli).unwrap();
                    std::fs::remove_file(&rules).unwrap();
                    let (mode, updates, installed) = antigravity_status().unwrap();
                    assert_eq!(mode, Mode::Cli);
                    assert!(updates.rule && !installed);
                    if artifact_only {
                        update_artifact(target, Artifact::Rule).unwrap();
                    } else {
                        update(target).unwrap();
                    }
                    let (mode, updates, installed) = antigravity_status().unwrap();
                    assert_eq!(mode, Mode::Cli);
                    assert!(installed && updates == ArtifactUpdates::default());
                }

                // A malformed global `mcp_config.json` surfaces a strict error and preserves both
                // the malformed config and the plugin across every mode/update call.
                for malformed in [b"{".as_slice(), b"[]", b"{\"mcpServers\":[]}"] {
                    std::fs::write(&config, malformed).unwrap();
                    let before = tree(&dir);
                    assert!(antigravity_status().is_err());
                    assert!(update(target).is_err());
                    assert!(update_artifact(target, Artifact::Rule).is_err());
                    assert!(set(target, Mode::Mcp).is_err());
                    assert!(set(target, Mode::None).is_err());
                    assert_eq!(std::fs::read(&config).unwrap(), malformed);
                    assert_eq!(tree(&dir), before);
                }
                std::fs::remove_file(&config).unwrap();

                // A file someone else edited is a conflict that leaves both plugin and global MCP
                // config untouched.
                let published = std::fs::read(&rules).unwrap();
                std::fs::write(&rules, b"user-edited rules").unwrap();
                let before = tree(&dir);
                assert!(antigravity_status().is_err());
                assert!(update(target).is_err());
                assert!(update_artifact(target, Artifact::Rule).is_err());
                assert!(set(target, Mode::Mcp).is_err());
                assert!(!config.exists());
                assert!(set(target, Mode::None).is_err());
                assert_eq!(tree(&dir), before);
                std::fs::write(&rules, published).unwrap();
                assert_eq!(antigravity_status().unwrap().1, ArtifactUpdates::default());
            },
        );
    }

    #[test]
    fn mode_transitions_manage_global_mcp_and_plugin_without_plugin_mcp_file() {
        in_isolated_home(
            "mode_transitions_manage_global_mcp_and_plugin_without_plugin_mcp_file",
            || {
                let target = AgentTarget::Antigravity;
                let config = crate::paths::antigravity_mcp_config_json();
                std::fs::create_dir_all(config.parent().unwrap()).unwrap();
                std::fs::write(
                    &config,
                    "{\n  // keep comment\n  \"mcpServers\": {\n    \"other\": { \"command\": \"other\" }\n  },\n  \"extra\": 17\n}\n",
                )
                .unwrap();

                for mode in [
                    Mode::Mcp,
                    Mode::Mcp,
                    Mode::Cli,
                    Mode::Mcp,
                    Mode::None,
                    Mode::None,
                ] {
                    set(target, mode).unwrap();
                    assert_eq!(current(target), mode);
                    assert!(!plugin_dir().join("mcp_config.json").exists());
                    assert_eq!(mcp_config::is_installed(target), mode == Mode::Mcp);
                    assert!(!mcp_config::needs_update(target));
                    assert_eq!(antigravity_status().unwrap().1, ArtifactUpdates::default());

                    let text = std::fs::read_to_string(&config).unwrap();
                    assert!(text.contains("// keep comment"));
                    let value: serde_json::Value =
                        jsonc_parser::parse_to_serde_value(&text, &Default::default()).unwrap();
                    assert_eq!(value["extra"], 17);
                    assert_eq!(value["mcpServers"]["other"]["command"], "other");
                    assert_eq!(
                        value["mcpServers"].get("askhuman_mcp").is_some(),
                        mode == Mode::Mcp
                    );
                    assert!(value["mcpServers"].get("askhuman").is_none());
                    if mode == Mode::Mcp {
                        let entry = &value["mcpServers"]["askhuman_mcp"];
                        assert_eq!(entry["args"], serde_json::json!(["mcp"]));
                        assert_eq!(entry["timeoutSeconds"], 86400);
                        assert_eq!(entry["tools"]["ask"]["eager"], true);
                        assert_eq!(entry["tools"]["ask"]["background"], "off");
                        assert_eq!(entry["tools"]["show_last"]["eager"], true);
                    }
                }
            },
        );
    }

    #[test]
    fn legacy_plugin_mcp_config_upgrades_to_global_mcp_and_preserves_hand_edits() {
        in_isolated_home(
            "legacy_plugin_mcp_config_upgrades_to_global_mcp_and_preserves_hand_edits",
            || {
                use super::antigravity_plugin::State;
                let target = AgentTarget::Antigravity;
                let config = crate::paths::antigravity_mcp_config_json();

                // Start from an MCP plugin, then roll back to the pre-migration on-disk shape
                // (plugin-embedded `mcp_config.json`, no global `askhuman_mcp`).
                set(target, Mode::Mcp).unwrap();
                std::fs::remove_file(&config).unwrap();
                let owned_legacy_bytes = seed_legacy_plugin_mcp_file();

                let (mode, updates, rule_installed) = antigravity_status().unwrap();
                assert_eq!(mode, Mode::Mcp);
                assert!(rule_installed && updates.rule && updates.mcp);
                assert!(!mcp_config::is_installed(target));

                // Hand-editing legacy `plugins/askhuman/mcp_config.json` is a strict conflict and
                // refuses to mutate global `mcp_config.json` or delete user edits.
                std::fs::write(plugin_dir().join("mcp_config.json"), b"{\"custom\":true}\n")
                    .unwrap();
                assert!(antigravity_status().is_err());
                assert!(update(target).is_err());
                assert!(set(target, Mode::Mcp).is_err());
                assert!(!config.exists());
                assert_eq!(
                    std::fs::read_to_string(plugin_dir().join("mcp_config.json")).unwrap(),
                    "{\"custom\":true}\n"
                );

                // Restoring ledger-owned bytes allows `update` to migrate cleanly to global MCP.
                std::fs::write(plugin_dir().join("mcp_config.json"), &owned_legacy_bytes).unwrap();
                update(target).unwrap();

                assert!(!plugin_dir().join("mcp_config.json").exists());
                assert!(mcp_config::is_installed(target));
                assert!(!mcp_config::needs_update(target));
                let plugin = antigravity_plugin::snapshot().unwrap();
                assert_eq!(plugin.state, State::OwnedCurrent);
                assert!(!plugin.has_legacy_mcp_file);
                assert_eq!(
                    antigravity_status().unwrap(),
                    (Mode::Mcp, ArtifactUpdates::default(), true)
                );

                // Toggling lifecycle on a pre-migration plugin also publishes global MCP first so
                // MCP is never dropped.
                std::fs::remove_file(&config).unwrap();
                let _ = seed_legacy_plugin_mcp_file();
                agent_lifecycle::set_enabled(crate::agents::AgentKind::Antigravity, false).unwrap();
                assert!(!plugin_dir().join("mcp_config.json").exists());
                assert!(mcp_config::is_installed(target));
                assert_eq!(
                    antigravity_status().unwrap(),
                    (Mode::Mcp, ArtifactUpdates::default(), true)
                );
            },
        );
    }

    #[test]
    fn reconcile_bundle_publishes_global_mcp_before_plugin_and_handles_rollback() {
        use super::antigravity_plugin::{Snapshot, State};
        use std::cell::Cell;
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("mcp_config.json");
        let exe = "/test/AskHuman";

        let make_snap = |variant: Option<Variant>, has_legacy| Snapshot {
            state: if variant.is_some() {
                State::OwnedOutdated
            } else {
                State::Missing
            },
            variant,
            lifecycle: true,
            stop: false,
            has_legacy_mcp_file: has_legacy,
            reason: None,
            location: dir.path().join("plugin"),
        };

        // 1. Fresh install None -> Mcp: global MCP is published before apply_plugin runs, and
        // rolled back when apply_plugin fails.
        let saw_global_mcp_during_plugin_install = Cell::new(false);
        let err = reconcile_antigravity_bundle(
            Mode::Mcp,
            || Ok(make_snap(None, false)),
            |install| {
                mcp_config::PreparedAntigravityConfig::prepare(cfg_path.clone(), install, exe)
            },
            |_| {
                saw_global_mcp_during_plugin_install.set(
                    std::fs::read_to_string(&cfg_path).is_ok_and(|t| t.contains("askhuman_mcp")),
                );
                anyhow::bail!("simulated plugin failure")
            },
        )
        .unwrap_err()
        .to_string();
        assert!(saw_global_mcp_during_plugin_install.get());
        assert!(err.contains("prior global MCP config restored"), "{err}");
        assert!(!cfg_path.exists());

        // 2. Upgrade from legacy plugin `mcp_config.json`: if plugin fails BEFORE removing the
        // legacy file, global MCP is restored to avoid duplicates.
        let err = reconcile_antigravity_bundle(
            Mode::Mcp,
            || Ok(make_snap(Some(Variant::Mcp), true)),
            |install| {
                mcp_config::PreparedAntigravityConfig::prepare(cfg_path.clone(), install, exe)
            },
            |_| anyhow::bail!("simulated pre-delete failure"),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("prior global MCP config restored"), "{err}");
        assert!(!cfg_path.exists());

        // 3. Upgrade from legacy plugin `mcp_config.json`: if plugin fails AFTER removing the
        // legacy file, global MCP is preserved so there is never a gap without MCP.
        let legacy_removed = Cell::new(false);
        let err = reconcile_antigravity_bundle(
            Mode::Mcp,
            || Ok(make_snap(Some(Variant::Mcp), !legacy_removed.get())),
            |install| {
                mcp_config::PreparedAntigravityConfig::prepare(cfg_path.clone(), install, exe)
            },
            |_| {
                legacy_removed.set(true);
                anyhow::bail!("simulated post-delete failure")
            },
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("preserving published global MCP config"),
            "{err}"
        );
        assert!(std::fs::read_to_string(&cfg_path)
            .unwrap()
            .contains("askhuman_mcp"));

        // 4. Switching Mcp -> Cli or Mcp -> None restores global `askhuman_mcp` if the plugin
        // mutation fails after global MCP removal.
        for target_mode in [Mode::Cli, Mode::None] {
            let err = reconcile_antigravity_bundle(
                target_mode,
                || Ok(make_snap(Some(Variant::Mcp), false)),
                |install| {
                    mcp_config::PreparedAntigravityConfig::prepare(cfg_path.clone(), install, exe)
                },
                |_| anyhow::bail!("simulated plugin failure during removal"),
            )
            .unwrap_err()
            .to_string();
            assert!(
                err.contains("prior global MCP config restored"),
                "{target_mode:?}: {err}"
            );
            assert!(
                std::fs::read_to_string(&cfg_path)
                    .unwrap()
                    .contains("askhuman_mcp"),
                "{target_mode:?}: global askhuman_mcp must be restored"
            );
        }
    }

    #[test]
    fn mid_flight_plugin_failure_after_legacy_mcp_removal_preserves_global_mcp() {
        in_isolated_home(
            "mid_flight_plugin_failure_after_legacy_mcp_removal_preserves_global_mcp",
            || {
                use super::antigravity_plugin::State;
                let target = AgentTarget::Antigravity;
                let config = crate::paths::antigravity_mcp_config_json();

                // Seed pre-migration MCP plugin with `plugins/askhuman/mcp_config.json` and no
                // global `askhuman_mcp`.
                set(target, Mode::Mcp).unwrap();
                std::fs::remove_file(&config).unwrap();
                let _ = seed_legacy_plugin_mcp_file();
                assert!(antigravity_plugin::snapshot().unwrap().has_legacy_mcp_file);

                // Run the real bundle orchestrator against the real plugin snapshot, simulating a
                // failure after `ledger.pending` is written and `plugins/askhuman/mcp_config.json`
                // has been removed on disk (before final `write_ledger`).
                let err = reconcile_antigravity_bundle(
                    Mode::Mcp,
                    antigravity_plugin::snapshot,
                    mcp_config::prepare_antigravity_config,
                    |_| {
                        let ledger_path =
                            crate::paths::antigravity_plugin_ledger_in(&crate::paths::config_dir());
                        let mut ledger: serde_json::Value =
                            serde_json::from_slice(&std::fs::read(&ledger_path).unwrap()).unwrap();
                        let mut next_files = ledger["files"].as_object().unwrap().clone();
                        next_files.remove("mcp_config.json");
                        ledger["pending"] = serde_json::json!({
                            "manifest": ledger["manifest"],
                            "files": next_files,
                        });
                        std::fs::write(&ledger_path, serde_json::to_vec_pretty(&ledger).unwrap())
                            .unwrap();
                        std::fs::remove_file(plugin_dir().join("mcp_config.json")).unwrap();
                        anyhow::bail!(
                            "simulated failure after deleting legacy plugin mcp_config.json"
                        )
                    },
                )
                .unwrap_err()
                .to_string();

                assert!(
                    err.contains("preserving published global MCP config"),
                    "{err}"
                );
                assert!(!plugin_dir().join("mcp_config.json").exists());
                assert!(mcp_config::is_installed(target));
                assert!(!mcp_config::needs_update(target));
                let snap = antigravity_plugin::snapshot().unwrap();
                assert_eq!(snap.state, State::OwnedOutdated);
                assert!(!snap.has_legacy_mcp_file);

                // Explicit retry settles cleanly.
                update(target).unwrap();
                assert_eq!(
                    antigravity_status().unwrap(),
                    (Mode::Mcp, ArtifactUpdates::default(), true)
                );
            },
        );
    }

    #[test]
    fn the_earlier_integration_migrates_to_the_plugin_and_is_then_retired() {
        in_isolated_home(
            "the_earlier_integration_migrates_to_the_plugin_and_is_then_retired",
            || {
                use super::antigravity_plugin::State;
                let target = AgentTarget::Antigravity;
                let config = crate::paths::antigravity_mcp_config_json();
                let earlier_rule =
                    crate::paths::antigravity_rule_file_in(&crate::paths::integration_home());
                std::fs::create_dir_all(config.parent().unwrap()).unwrap();
                std::fs::write(
                    &config,
                    "{\n // keep comment\n \"mcpServers\": {\"other\": {\"command\":\"other\"}}, \"extra\":17\n}\n",
                )
                .unwrap();
                seed_earlier_integration(Mode::Mcp);
                assert!(earlier_rule.exists());
                assert!(std::fs::read_to_string(&config)
                    .unwrap()
                    .contains("\"askhuman\""));

                // The earlier files still define the mode, and both plugin + global MCP upgrade are due.
                let (mode, updates, installed) = antigravity_status().unwrap();
                assert_eq!(mode, Mode::Mcp);
                assert!(installed && updates.rule && updates.mcp);
                assert_eq!(
                    antigravity_plugin::snapshot().unwrap().state,
                    State::Missing
                );

                update(target).unwrap();

                // Plugin carries rules & hooks; global `mcp_config.json` carries `askhuman_mcp`
                // and retired legacy `askhuman`; earlier standalone rule is removed.
                let plugin = antigravity_plugin::snapshot().unwrap();
                assert_eq!(plugin.state, State::OwnedCurrent);
                assert_eq!(plugin.variant, Some(Variant::Mcp));
                assert!(!plugin_dir().join("mcp_config.json").exists());
                assert!(!earlier_rule.exists());
                let text = std::fs::read_to_string(&config).unwrap();
                assert!(text.contains("// keep comment"));
                let value: serde_json::Value =
                    jsonc_parser::parse_to_serde_value(&text, &Default::default()).unwrap();
                assert_eq!(value["extra"], 17);
                assert_eq!(value["mcpServers"]["other"]["command"], "other");
                assert!(value["mcpServers"].get("askhuman").is_none());
                assert!(value["mcpServers"].get("askhuman_mcp").is_some());
                assert_eq!(
                    antigravity_status().unwrap(),
                    (Mode::Mcp, ArtifactUpdates::default(), true)
                );

                // A second update changes nothing.
                let plugin_before = tree(&plugin_dir());
                let config_before = std::fs::read(&config).unwrap();
                update(target).unwrap();
                assert_eq!(tree(&plugin_dir()), plugin_before);
                assert_eq!(std::fs::read(&config).unwrap(), config_before);

                // None removes both the plugin and `askhuman_mcp`, preserving the user's config.
                set(target, Mode::None).unwrap();
                assert_eq!(
                    antigravity_plugin::snapshot().unwrap().state,
                    State::Missing
                );
                assert!(!plugin_dir().exists());
                assert_eq!(antigravity_status().unwrap().0, Mode::None);
                let after_none = std::fs::read_to_string(&config).unwrap();
                assert!(after_none.contains("// keep comment"));
                let v: serde_json::Value =
                    jsonc_parser::parse_to_serde_value(&after_none, &Default::default()).unwrap();
                assert_eq!(v["extra"], 17);
                assert_eq!(v["mcpServers"]["other"]["command"], "other");
                assert!(v["mcpServers"].get("askhuman_mcp").is_none());
                assert!(v["mcpServers"].get("askhuman").is_none());
            },
        );
    }

    #[test]
    fn an_earlier_rule_the_user_changed_is_reported_while_the_plugin_stays() {
        in_isolated_home(
            "an_earlier_rule_the_user_changed_is_reported_while_the_plugin_stays",
            || {
                use super::antigravity_plugin::State;
                let target = AgentTarget::Antigravity;
                let earlier_rule =
                    crate::paths::antigravity_rule_file_in(&crate::paths::integration_home());
                seed_earlier_integration(Mode::Cli);
                std::fs::write(&earlier_rule, b"my own rules").unwrap();

                // Without a plugin the earlier rule still defines the mode: its conflict is a
                // strict status error and an update refuses to run.
                assert!(antigravity_status().is_err());
                assert!(update(target).is_err());
                assert!(antigravity_plugin::snapshot().unwrap().state == State::Missing);

                // An explicit mode change publishes the plugin, then stops at the changed rule.
                let error = set(target, Mode::Cli).unwrap_err().to_string();
                assert!(error.contains("plugin is in place"), "{error}");
                assert_eq!(std::fs::read(&earlier_rule).unwrap(), b"my own rules");
                assert_eq!(
                    antigravity_plugin::snapshot().unwrap().state,
                    State::OwnedCurrent
                );
                let (mode, updates, _) = antigravity_status().unwrap();
                assert_eq!(mode, Mode::Cli);
                assert!(updates.rule);

                // Updating again reports it again and still touches neither file.
                let plugin_before = tree(&plugin_dir());
                assert!(update(target).is_err());
                assert_eq!(std::fs::read(&earlier_rule).unwrap(), b"my own rules");
                assert_eq!(tree(&plugin_dir()), plugin_before);

                // Once the user removes it, the next update settles.
                std::fs::remove_file(&earlier_rule).unwrap();
                update(target).unwrap();
                assert_eq!(antigravity_status().unwrap().1, ArtifactUpdates::default());
            },
        );
    }

    #[test]
    fn the_lifecycle_switch_edits_the_plugin_hooks() {
        in_isolated_home("the_lifecycle_switch_edits_the_plugin_hooks", || {
            use crate::agents::AgentKind;
            let kind = AgentKind::Antigravity;
            let target = AgentTarget::Antigravity;
            let hooks = plugin_dir().join("hooks.json");

            // Without an integration there is nothing to carry the hooks.
            assert!(agent_lifecycle::set_enabled(kind, true).is_err());
            assert!(!agent_lifecycle::any_installed());

            set(target, Mode::Mcp).unwrap();
            let status = agent_lifecycle::status(kind);
            assert!(status.supported && status.enabled && status.installed);
            assert!(!status.needs_update && !status.cleanup_required);
            assert!(hooks.exists());
            assert!(agent_lifecycle::any_installed());
            assert!(agent_lifecycle::tracking_installed(kind));

            agent_lifecycle::set_enabled(kind, false).unwrap();
            let status = agent_lifecycle::status(kind);
            assert!(!status.enabled && status.preference_configured && !status.installed);
            assert!(!status.needs_update);
            // Stop confirmation defaults on, so hooks.json stays until Stop is also disabled.
            assert!(hooks.exists());
            assert_eq!(current(target), Mode::Mcp);
            assert!(!agent_lifecycle::any_installed());

            agent_stop::set_enabled(kind, false).unwrap();
            assert!(!hooks.exists());

            // Both preferences survive an update of the integration.
            update(target).unwrap();
            assert!(!hooks.exists());
            assert_eq!(antigravity_status().unwrap().1, ArtifactUpdates::default());

            agent_lifecycle::set_enabled(kind, true).unwrap();
            assert!(hooks.exists());
            assert_eq!(antigravity_status().unwrap().1, ArtifactUpdates::default());

            // Removing the integration removes the hooks with it and keeps the preference.
            set(target, Mode::None).unwrap();
            assert!(!hooks.exists());
            let status = agent_lifecycle::status(kind);
            assert!(!status.enabled && !status.installed && status.preference_configured);
            assert_eq!(agent_lifecycle::preference(kind), Some(true));
        });
    }
}
