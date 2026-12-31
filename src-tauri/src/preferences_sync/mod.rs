//! Folder-backed preferences, kept separate from the user's config and todo transport.
mod engine;
mod fields;
#[cfg(target_os = "macos")]
mod icloud;
mod store;
mod watch;

use crate::{agents::AgentKind, config::AppConfig, file_lock::FileLock};
use anyhow::{bail, ensure, Context, Result};
use engine::{Request, State};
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

pub fn active() -> bool {
    state().ok().flatten().is_some_and(|s| !s.paused)
}

// Settings keeps a long-lived draft. Preserve any newer values the user did not edit.
pub fn keep_unedited(
    config: &mut AppConfig,
    previous: &AppConfig,
    changed: &[String],
) -> Result<(), String> {
    if !path().exists() {
        return Ok(());
    }
    let mut next = json!(config);
    let before = json!(previous);
    for &k in fields::STANDARD.iter().chain(fields::OPTIONAL) {
        if k.starts_with("sessionTitle.")
            || k.starts_with("general.collaborationStyle")
            || k == fields::STYLES
        {
            continue;
        }
        if !changed.iter().any(|key| key == k) {
            fields::put(&mut next, k, &fields::get(&before, k));
        }
    }
    *config = serde_json::from_value(next).map_err(|e| e.to_string())?;
    Ok(())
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
            let data = json!(cfg.for_display());
            let mut update = engine::Values::new();
            for &key in fields::STANDARD.iter().chain(fields::OPTIONAL) {
                let value = key.split('.').fold(&data, |v, part| &v[part]);
                if key == fields::STYLES && value.is_null() {
                    update.insert(key.into(), json!({}));
                } else {
                    update.insert(key.into(), value.clone());
                }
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
    let mut path = crate::paths::config_file();
    if !path.try_exists()? && !crate::dev_instance::is_dev_instance() {
        path = crate::paths::legacy_config_file();
    }
    let raw: Value = if path.try_exists()? {
        store::read(&path)?
    } else {
        json!({})
    };
    let config = serde_json::from_value(raw.clone()).context("invalid local config")?;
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
    let (mut raw, before) = local()?;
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
    s.seen = shared.heads;
    let after: AppConfig = serde_json::from_value(plan.config)?;
    for (key, value) in &plan.updates {
        fields::put(&mut raw, key, value);
    }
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
        store::write(&crate::paths::config_file(), &raw)?;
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
