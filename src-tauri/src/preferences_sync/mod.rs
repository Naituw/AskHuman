//! Folder-backed preferences, kept separate from the user's config and todo transport.
mod engine;
mod fields;
#[cfg(target_os = "macos")]
mod icloud;
mod store;
mod watch;

use crate::{agents::AgentKind, config::AppConfig, config_store, file_lock::FileLock};
use anyhow::{bail, ensure, Context, Result};
use engine::{Request, State, OVERRIDE_BASE_VERSION};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Digest;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
pub use watch::spawn;
pub const FILE: &str = "preference-sync.json";

fn path() -> PathBuf {
    crate::paths::state_dir().join(FILE)
}

fn state() -> Result<Option<State>> {
    let file = path();
    if !file.try_exists()? {
        return Ok(None);
    }
    let mut state: State = store::read(&file)?;
    state.retire_removed_keys();
    Ok(Some(state))
}

fn with_locked_binding<T>(run: impl FnOnce(Option<State>) -> Result<T>) -> Result<T> {
    let _sync = FileLock::exclusive(&path().with_extension("lock"))?;
    let _config = FileLock::exclusive(&crate::paths::config_file().with_extension("lock"))?;
    run(state()?)
}

/// Capture legacy defaults before a local edit can change which keys are present, even on pause.
pub fn ensure_override_base_migrated() -> Result<(), String> {
    let legacy = |s: &State| s.override_base_version < OVERRIDE_BASE_VERSION;
    if state().map_err(|e| e.to_string())?.filter(legacy).is_none() {
        return Ok(());
    }
    with_locked_binding(|binding| {
        if let Some(mut s) = binding.filter(legacy) {
            let (raw, cfg) = local()?;
            s.migrate_override_bases(&raw, &cfg);
            store::write(&path(), &s)?;
        }
        Ok(())
    })
    .map_err(|e| format!("{e:#}"))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrunedEntry {
    pub path: String,
    pub value: Value,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedPruneEntry {
    pub path: String,
    pub sync_key: String,
    pub reason: &'static str,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PruneReport {
    pub applied: bool,
    pub pruned: Vec<PrunedEntry>,
    pub skipped: Vec<SkippedPruneEntry>,
    pub remaining_overrides: usize,
}

pub fn prune_config(apply: bool) -> Result<PruneReport, String> {
    if apply {
        crate::development::routing::require_config_writes()?;
    }
    with_locked_binding(|binding| {
        prune_locked(apply, binding, |raw| {
            config_store::write_raw_to(&crate::paths::config_file(), raw)
        })
    })
    .map_err(|e| format!("{e:#}"))
}

fn count_overrides(raw: &Value) -> usize {
    match raw {
        Value::Object(map) => map.values().map(count_overrides).sum(),
        _ => 1,
    }
}

fn prune_locked(
    apply: bool,
    mut binding: Option<State>,
    write_config: impl FnOnce(&Value) -> std::io::Result<()>,
) -> Result<PruneReport> {
    let (raw, before) = local()?;
    let candidates = config_store::plan_prune(&raw).map_err(anyhow::Error::msg)?;
    let previous_binding = binding.clone();
    let mut migrated = false;
    let mut skipped_keys = BTreeSet::new();
    if let Some(s) = &mut binding {
        if s.override_base_version < OVERRIDE_BASE_VERSION || !s.sparse_defaults_normalized {
            s.migrate_override_bases(&raw, &before);
            migrated = true;
        }
        // Each key owns disjoint paths. In particular, both global style leaves must
        // be removed together to see whether the composite override would disappear.
        let mut keys: BTreeSet<_> = fields::keys(&s.optional).into_iter().collect();
        keys.extend(s.base.keys().cloned());
        for key in keys {
            let paths: Vec<_> = candidates
                .iter()
                .filter(|entry| fields::sync_key(&entry.path) == key)
                .map(|entry| entry.path.clone())
                .collect();
            if paths.is_empty() {
                continue;
            }
            let pre = fields::raw_override(&raw, &before, &key);
            let mut test_raw = raw.clone();
            config_store::apply_prune_paths(&mut test_raw, &paths);
            let test_cfg = config_store::decode_strict(&test_raw).map_err(anyhow::Error::msg)?;
            let post = fields::raw_override(&test_raw, &test_cfg, &key);
            if pre == post {
                continue;
            }
            if let Some(base) = s.base.get_mut(&key).filter(|base| base.value == pre) {
                base.value = post;
            } else {
                // A deferred first join has no acknowledged base yet.
                skipped_keys.insert(key);
            }
        }
    }
    let mut pruned = vec![];
    let mut skipped = vec![];
    for config_store::PruneCandidate { path, value } in candidates {
        let key = fields::sync_key(&path);
        if skipped_keys.contains(key) {
            skipped.push(SkippedPruneEntry {
                sync_key: key.into(),
                path,
                reason: "unsent_sync_edit",
            });
        } else {
            pruned.push(PrunedEntry { path, value });
        }
    }
    let mut after_raw = raw;
    let paths: Vec<_> = pruned.iter().map(|entry| entry.path.clone()).collect();
    config_store::apply_prune_paths(&mut after_raw, &paths);
    // A removed override with an old base would look like a reset to the next sync.
    if apply && (migrated || !pruned.is_empty()) {
        if let Some(updated) = binding.as_ref() {
            store::write(&path(), updated)?;
        }
    }
    if apply && !pruned.is_empty() {
        if let Err(err) = write_config(&after_raw) {
            if let Some(previous) = previous_binding.as_ref() {
                let _ = store::write(&path(), previous);
            }
            return Err(err.into());
        }
    }
    Ok(PruneReport {
        applied: apply,
        pruned,
        skipped,
        remaining_overrides: count_overrides(&after_raw),
    })
}

pub fn active() -> bool {
    state().ok().flatten().is_some_and(|s| !s.paused)
}

fn embedded_settings_open(app: &tauri::AppHandle) -> bool {
    use tauri::Manager;
    app.try_state::<crate::app::popup_inbox::Inbox>()
        .is_some_and(|inbox| inbox.settings_open())
}

pub fn watch_settings(app: tauri::AppHandle) {
    use tauri::{Emitter, Manager};
    tauri::async_runtime::spawn(async move {
        let mut rx = crate::daemon::config_watch::spawn_file(crate::paths::state_dir(), FILE);
        while rx.recv().await.is_some() {
            let label = if embedded_settings_open(&app) {
                "popup"
            } else {
                "settings"
            };
            let Some(window) = app.get_webview_window(label) else {
                continue;
            };
            let Ok((_, cfg)) = local() else { continue };
            let data = cfg.to_complete_value();
            let mut update = engine::Values::new();
            for &key in fields::STANDARD.iter().chain(fields::OPTIONAL) {
                let value = key.split('.').fold(&data, |v, part| &v[part]);
                update.insert(key.into(), value.clone());
            }
            let _ = window.emit_to(label, "preferences-updated", update);
        }
    });
}

fn status(s: Option<&State>) -> Value {
    match s {
        None => json!({"connected":false}),
        Some(s) => {
            #[cfg(target_os = "macos")]
            let cloud = icloud::contains(&s.folder);
            #[cfg(not(target_os = "macos"))]
            let cloud = false;
            json!({"connected":true,"icloud":cloud,"folder":s.folder,"profile":s.profile,"alias":s.alias,"optional":s.optional,
            "paused":s.paused,"pins":s.pins,"pending":s.pending,"checked":s.checked,"written":s.written,
            "applied":s.applied,"issues":s.issues,"canUndo":!s.undo.is_empty()})
        }
    }
}

fn local() -> Result<(Value, AppConfig)> {
    let raw = config_store::read_raw_strict_primary()?;
    let config = config_store::decode_strict(&raw)
        .map_err(anyhow::Error::msg)
        .context("invalid local config")?;
    Ok((raw, config))
}

fn integrated() -> Vec<AgentKind> {
    use crate::integrations::{agent_mode, agent_rules::AgentTarget};
    if crate::dev_instance::is_dev_instance_context() {
        return vec![];
    }
    AgentKind::ALL
        .into_iter()
        .filter(|k| {
            let target = AgentTarget::parse(k.as_str()).unwrap();
            agent_mode::current(target) != agent_mode::Mode::None
        })
        .collect()
}

fn refresh(s: &mut State, before: &AppConfig, after: &AppConfig, retry: bool) {
    if crate::dev_instance::is_dev_instance_context() {
        return;
    }
    if before
        .cursor_desktop
        .suppress_background_completion_follow_up
        != after
            .cursor_desktop
            .suppress_background_completion_follow_up
    {
        crate::cursor_desktop::sync_protection_artifacts();
    }
    let mut targets =
        crate::commands::session_title_rule_changes(&before.session_title, &after.session_title);
    let a = &before.general;
    let b = &after.general;
    if b.menu_bar_icon == crate::config::MenuBarIconMode::Always
        && (a.menu_bar_icon != b.menu_bar_icon || (retry && s.issues.contains_key("login")))
    {
        if let Err(e) = crate::integrations::login_item::ensure_installed() {
            s.issues.insert("login".into(), e.to_string());
        } else {
            s.issues.remove("login");
        }
    }
    for kind in AgentKind::ALL {
        let name = kind.as_str();
        if !targets.contains(&kind)
            && ((retry && s.issues.contains_key(name))
                || a.agent_collaboration_styles.get(name) != b.agent_collaboration_styles.get(name)
                || ((a.collaboration_style != b.collaboration_style
                    || a.collaboration_style_custom_text != b.collaboration_style_custom_text)
                    && b.agent_collaboration_styles
                        .get(name)
                        .and_then(|p| p.style)
                        .is_none()))
        {
            targets.push(kind);
        }
    }
    for result in crate::commands::apply_collaboration_targets(&targets) {
        if let Some(error) = result.error {
            s.issues.insert(result.agent, error);
        } else {
            s.issues.remove(&result.agent);
        }
    }
}

fn handle(req: Request, background: bool, _progress: impl Fn(&str)) -> Result<Value> {
    let op = req.op.as_str();
    if op == "status" {
        return Ok(status(state()?.as_ref()));
    }
    let preview = op == "preview";
    let auto = matches!(op, "check" | "resume");
    ensure!(
        auto || matches!(op, "preview" | "apply" | "pause" | "disconnect" | "retry"),
        "unknown preferences operation"
    );
    ensure!(
        matches!(req.mode.as_str(), "" | "restore" | "undo")
            && (req.mode.is_empty() || preview || op == "apply"),
        "invalid preferences mode"
    );
    crate::development::routing::require_config_writes().map_err(anyhow::Error::msg)?;
    let folder = if req.icloud {
        #[cfg(target_os = "macos")]
        {
            Some(icloud::default_folder()?)
        }
        #[cfg(not(target_os = "macos"))]
        bail!("icloud-unavailable")
    } else {
        req.folder.clone()
    };
    // A provider may take seconds to supply the contents. Let pause and disconnect proceed
    // during the download, then re-read the binding under the lock before applying anything.
    #[cfg(target_os = "macos")]
    if (preview || auto || op == "apply") && req.mode != "restore" {
        let binding = state()?;
        if let Some(dir) = binding
            .as_ref()
            .filter(|s| !s.paused || op == "resume" || preview)
            .map(|s| &s.folder)
            .or(folder.as_ref())
            .filter(|p| icloud::contains(p))
        {
            icloud::prepare(dir, &_progress)?;
        }
    }
    let _sync = if preview {
        None
    } else {
        Some(FileLock::exclusive(&path().with_extension("lock"))?)
    };
    let current = state()?;
    let joining = current.is_none();
    if background && current.as_ref().is_none_or(|s| s.paused) {
        return Ok(status(current.as_ref()));
    }
    let mut s = if let Some(state) = current {
        ensure!(folder.is_none(), "already connected");
        state
    } else {
        ensure!(
            (preview || op == "apply") && req.mode.is_empty(),
            "not connected"
        );
        let dir = folder.context("select a folder")?;
        if req.icloud && !dir.try_exists()? {
            store::candidate(dir)?
        } else {
            store::connect(&dir)?
        }
    };
    if op == "disconnect" {
        fs::remove_file(path())?;
        return Ok(status(None));
    }
    if op == "pause" {
        s.paused = true;
        store::write(&path(), &s)?;
        return Ok(status(Some(&s)));
    }
    if op == "resume" {
        s.paused = false;
    }
    if op == "retry" {
        let (_, cfg) = local()?;
        refresh(&mut s, &cfg, &cfg, true);
        store::write(&path(), &s)?;
        return Ok(status(Some(&s)));
    }
    ensure!(!s.paused || preview || req.mode == "restore", "paused");
    let before_undo = (op == "apply" && req.mode == "undo").then(|| s.clone());
    let mut renamed = false;
    if preview || op == "apply" {
        if op == "apply" {
            ensure!(
                req.profile.as_ref() == Some(&s.profile) && req.create == s.profile.is_empty(),
                "profile changed, preview again"
            );
        }
        if let Some(alias) = req.alias.as_deref() {
            let name = alias.trim();
            ensure!(
                !name.is_empty() && name.chars().count() <= 40 && !name.contains(['/', '\\', '\n']),
                "invalid alias"
            );
            renamed = s.alias != name;
            s.alias = name.into();
        }
        if let Some(options) = &req.optional {
            ensure!(
                options
                    .iter()
                    .all(|o| fields::OPTIONAL.contains(&o.as_str())),
                "unknown preference"
            );
            s.optional = options.clone();
            let keys = fields::keys(options);
            s.pending.retain(|k| keys.contains(k));
            s.deferred.retain(|k, _| keys.contains(k));
            s.base.retain(|k, _| keys.contains(k));
            s.seen.retain(|k, _| keys.contains(k));
            s.pins.retain(|k| keys.contains(k));
            s.undo.retain(|k, _| keys.contains(k));
        }
    }
    let restore = req.mode == "restore";
    let shared = if restore {
        store::Shared::default()
    } else {
        store::load(&s)?
    };
    #[cfg(target_os = "macos")]
    if joining && !s.profile.is_empty() && icloud::contains(&s.folder) {
        ensure!(!shared.devices.is_empty(), "icloud-download-pending");
    }
    let integration = if !preview && !crate::dev_instance::is_dev_instance_context() {
        Some(crate::integrations::mutation_lock::IntegrationMutationLock::acquire()?)
    } else {
        None
    };
    let lock = if preview {
        None
    } else {
        Some(FileLock::exclusive(
            &crate::paths::config_file().with_extension("lock"),
        )?)
    };
    let (raw, before) = local()?;
    let plan = s.plan(&req, &before, &raw, &shared.heads, auto)?;
    if preview {
        let mut view = status(Some(&s));
        view["connected"] = json!(!joining);
        view["devices"] = json!(shared.devices);
        view["rows"] = json!(plan.rows);
        view["agents"] = json!(integrated().iter().map(|a| a.as_str()).collect::<Vec<_>>());
        return Ok(view);
    }
    if restore {
        ensure!(
            plan.stale.is_empty() && plan.updates.len() == plan.rows.len(),
            "review and confirm all settings to restore"
        );
    }
    if let Some(original) = before_undo.filter(|_| !plan.stale.is_empty()) {
        let mut view = status(Some(&original));
        view["stale"] = json!(plan.stale);
        view["changed"] = json!([]);
        return Ok(view);
    }
    s.seen = shared.heads;
    let after = config_store::decode_strict(&plan.raw).map_err(anyhow::Error::msg)?;
    let now = crate::history::now_ms();
    if req.create && joining {
        if req.icloud && !s.folder.try_exists()? {
            fs::create_dir(&s.folder)?;
        }
        store::create(&mut s)?;
    }
    if !restore && (joining || plan.published || renamed) {
        store::publish(&s)?;
        s.written = now;
    }
    if !plan.updates.is_empty() {
        config_store::write_raw_to(&crate::paths::config_file(), &plan.raw)?;
        s.applied = now;
    }
    drop(lock);
    // Each integration refresh acquires its own mutation lock, as in save_session_title_settings.
    drop(integration);
    if plan.updates.contains_key("general.menuBarIcon")
        && !crate::dev_instance::is_dev_instance_context()
    {
        crate::onboarding::state::mark_background_decided();
    }
    refresh(&mut s, &before, &after, false);
    if restore {
        fs::remove_file(path())?;
        return Ok(status(None));
    }
    s.checked = now;
    s.issues.remove("folder");
    store::write(&path(), &s)?;
    let mut view = status(Some(&s));
    view["stale"] = json!(plan.stale);
    view["changed"] = json!(plan.updates.keys().collect::<Vec<_>>());
    Ok(view)
}

async fn dispatch(request: Request, window: Option<tauri::WebviewWindow>) -> Result<Value, String> {
    if matches!(request.op.as_str(), "apply" | "resume" | "check") && request.mode != "restore" {
        crate::client::ensure_running()
            .await
            .map_err(|e| e.to_string())?;
    }
    tokio::task::spawn_blocking(move || {
        handle(request, false, |kind| {
            use tauri::Emitter;
            if let Some(window) = &window {
                let _ = window.emit_to(window.label(), "preference-download", kind);
            }
        })
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))
}

fn is_settings_window(label: &str, embedded_open: bool) -> bool {
    label == "settings" || (label == "popup" && embedded_open)
}

#[tauri::command]
pub async fn preference_sync(
    window: tauri::WebviewWindow,
    request: Request,
) -> Result<Value, String> {
    use tauri::Manager;
    if !is_settings_window(window.label(), embedded_settings_open(window.app_handle())) {
        return Err("only available in Settings".into());
    }
    dispatch(request, Some(window)).await
}

pub fn cli() -> Result<Value, String> {
    let request: Request = serde_json::from_reader(std::io::stdin()).map_err(|e| e.to_string())?;
    crate::cli::cfgio::block_on(dispatch(request, None))
}

#[cfg(test)]
mod tests;
