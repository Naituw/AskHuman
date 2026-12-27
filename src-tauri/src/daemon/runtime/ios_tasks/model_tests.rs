//! The model lists of `task.options` and the check of a picked model at `task.create`
//! (docs/specs/ios-task-model.md).

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::agents::model_catalog::{DefaultInfo, ModelEntry};
use crate::codex_desktop::{LaunchStatus, LaunchTarget};

fn readiness(kind: AgentKind, ready: bool, executable: Option<&str>) -> AgentReadiness {
    AgentReadiness {
        kind,
        label: kind.label().to_string(),
        command: kind.as_str().to_string(),
        executable: executable.map(str::to_string),
        custom_command_active: false,
        custom_command_via_powershell: false,
        custom_command_env_keys: Vec::new(),
        custom_command_error: None,
        version: None,
        binary_ready: executable.is_some(),
        launch_supported: agent_launch::launch_supported(kind),
        lifecycle_ready: true,
        integration_ready: true,
        integration_mode: "hooks".to_string(),
        ready,
        diagnostics: if ready {
            Vec::new()
        } else {
            vec!["not installed".to_string()]
        },
        protocol_minimum_version: None,
        protocol_supported: true,
    }
}

fn codex_status(target: Option<LaunchTarget>) -> LaunchStatus {
    LaunchStatus {
        preference: LaunchTarget::Desktop,
        target,
        desktop_available: target == Some(LaunchTarget::Desktop),
        terminal_available: target == Some(LaunchTarget::Terminal),
        integrated: true,
        desktop_reason: None,
        terminal_reason: None,
        create_transport: None,
    }
}

/// Cursor's route as the terminal route alone gives it: it can start exactly when its CLI is
/// ready.
fn cursor_status(ready: bool) -> crate::cursor_desktop::LaunchStatus {
    let target = ready.then_some(LaunchTarget::Terminal);
    crate::cursor_desktop::LaunchStatus {
        preference: LaunchTarget::Terminal,
        target,
        desktop_available: false,
        terminal_available: ready,
        integrated: true,
        desktop_reason: None,
        terminal_reason: None,
    }
}

/// Antigravity's route as the App alone gives it: it can start exactly when `ready` says so,
/// whatever its CLI is.
fn antigravity_status(ready: bool) -> crate::antigravity_desktop::LaunchStatus {
    let target = ready.then_some(LaunchTarget::Desktop);
    crate::antigravity_desktop::LaunchStatus {
        preference: LaunchTarget::Desktop,
        target,
        desktop_available: ready,
        terminal_available: false,
        integrated: true,
        desktop_reason: None,
        terminal_reason: None,
    }
}

/// DeepSeek Harness's route as a running host gives it: it can start exactly when `ready` says
/// so, whatever its CLI is.
fn dsh_status(ready: bool) -> crate::dsh_host::LaunchStatus {
    let target = ready.then_some(LaunchTarget::Desktop);
    crate::dsh_host::LaunchStatus {
        preference: LaunchTarget::Desktop,
        target,
        desktop_available: ready,
        terminal_available: false,
        integrated: true,
        desktop_reason: None,
        terminal_reason: None,
        hosts: Vec::new(),
    }
}

fn runtime() -> Option<(PathBuf, PathBuf)> {
    Some((PathBuf::from("/app/codex"), PathBuf::from("/data/codex")))
}

fn entry(id: &str, efforts: &[&str], default_effort: Option<&str>) -> ModelEntry {
    ModelEntry {
        efforts: efforts.iter().map(|e| e.to_string()).collect(),
        default_effort: default_effort.map(str::to_string),
        ..ModelEntry::plain(id, &format!("Label {id}"))
    }
}

fn catalog(models: Vec<ModelEntry>) -> AgentCatalog {
    AgentCatalog {
        models,
        ..AgentCatalog::default()
    }
}

fn pick(model: Option<&str>, effort: Option<&str>) -> ModelChoice {
    ModelChoice::new(model.map(str::to_string), effort.map(str::to_string))
}

fn probes_of(readiness: Vec<AgentReadiness>, target: Option<LaunchTarget>) -> AgentProbes {
    let cursor = cursor_status(
        readiness
            .iter()
            .any(|item| item.kind == AgentKind::Cursor && item.ready),
    );
    let antigravity = antigravity_status(
        readiness
            .iter()
            .any(|item| item.kind == AgentKind::Antigravity && item.ready),
    );
    let dsh = dsh_status(
        readiness
            .iter()
            .any(|item| item.kind == AgentKind::Dsh && item.ready),
    );
    AgentProbes {
        readiness,
        statuses: LaunchStatuses {
            terminal: true,
            codex: codex_status(target),
            cursor,
            antigravity,
            dsh,
        },
    }
}

fn catalog_sources(probes: &AgentProbes) -> Vec<CatalogSource> {
    catalog_routes(probes)
        .into_iter()
        .filter_map(|(kind, target)| {
            let native = probes
                .readiness
                .iter()
                .find(|item| item.kind == kind && !item.custom_command_active)?
                .executable
                .as_deref();
            source::catalog_source(kind, target, native, runtime().as_ref())
        })
        .collect()
}

// ---------------------------------------------------------------- what the phone is offered

#[tokio::test]
async fn explicit_refresh_relaxes_only_selected_ready_agents() {
    fn lookup(kind: AgentKind, target: LaunchTarget) -> Option<CatalogSource> {
        source::catalog_source(kind, target, Some("/opt/bin/sample"), None)
    }
    let probes = probes_of(
        vec![
            readiness(AgentKind::Antigravity, true, None),
            readiness(AgentKind::Grok, true, Some("/opt/bin/sample")),
            readiness(AgentKind::Pi, false, None),
        ],
        None,
    );
    let routes = catalog_routes(&probes);
    assert_eq!(routes.len(), 2);
    for (agent_kind, antigravity, grok) in [
        (Some("antigravity"), "new", "cached"),
        (None, "new", "new"),
        (Some("unknown"), "cached", "cached"),
    ] {
        let cache = CatalogCache::new(CATALOG_TTL, FAILURE_RETRY);
        for &(kind, target) in &routes {
            let key = lookup(kind, target).unwrap().cache_key();
            cache
                .get(&key, OPTIONS_CATALOG_WAIT, || {
                    Ok(catalog(vec![entry("cached", &[], None)]))
                })
                .await
                .unwrap();
        }
        let request = wire::TaskOptionsGet {
            req_id: None,
            force_reload: Some(true),
            agent_kind: agent_kind.map(str::to_owned),
        };
        let catalogs =
            fetch_catalogs_with(routes.clone(), &request, &cache, lookup, |_, timeout| {
                assert_eq!(timeout, Duration::from_secs(20));
                Ok(catalog(vec![entry("new", &[], None)]))
            })
            .await;
        assert_eq!(catalogs[&AgentKind::Antigravity].models[0].id, antigravity);
        assert_eq!(catalogs[&AgentKind::Grok].models[0].id, grok);
    }

    static GROK_LOADS: AtomicUsize = AtomicUsize::new(0);
    let cache = CatalogCache::new(CATALOG_TTL, FAILURE_RETRY);
    let request = wire::TaskOptionsGet {
        force_reload: Some(true),
        agent_kind: Some("antigravity".into()),
        ..Default::default()
    };
    let catalogs = fetch_catalogs_with(routes, &request, &cache, lookup, |source, _| {
        if source.kind == AgentKind::Grok {
            GROK_LOADS.fetch_add(1, Ordering::SeqCst);
        }
        Ok(catalog(vec![entry("new", &[], None)]))
    })
    .await;
    assert_eq!(GROK_LOADS.load(Ordering::SeqCst), 0);
    assert!(!catalogs.contains_key(&AgentKind::Grok));
    assert_eq!(catalogs[&AgentKind::Antigravity].models[0].id, "new");
}

#[cfg(unix)]
#[test]
fn custom_launch_without_a_native_cli_keeps_default_tasks_available_on_both_pickers() {
    check_custom_pi_pickers(
        "custom_launch_without_a_native_cli_keeps_default_tasks_available_on_both_pickers",
        false,
    );
}

#[cfg(unix)]
#[test]
fn pi_wrapper_shadowing_the_native_cli_is_never_probed_by_readiness_fork_or_catalogs() {
    check_custom_pi_pickers(
        "pi_wrapper_shadowing_the_native_cli_is_never_probed_by_readiness_fork_or_catalogs",
        true,
    );
}

#[cfg(unix)]
fn check_custom_pi_pickers(test: &str, shadows_native: bool) {
    use crate::agents::task_options;
    use crate::integrations::{agent_mode, agent_rules::AgentTarget};
    use crate::onboarding::testutil;
    use std::os::unix::fs::PermissionsExt;

    if !testutil::in_child() {
        return testutil::run_in_child(module_path!(), test);
    }
    let home = testutil::throwaway_home();
    let shell = home.join("shell");
    std::fs::write(
        &shell,
        "#!/bin/sh\nPATH=\"$HOME/bin:/usr/bin:/bin\" exec /bin/sh -c \"$2\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::env::set_var("SHELL", &shell);
    std::fs::create_dir_all(home.join("bin")).unwrap();
    let name = if shadows_native { "pi" } else { "my-pi" };
    let wrapper = home.join("bin").join(name);
    std::fs::write(&wrapper, "#!/bin/sh\ntouch \"$0.ran\"\n").unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let kind = AgentKind::Pi;
    let mut cfg = AppConfig::default();
    cfg.agent_tasks
        .launch_commands
        .insert(kind, format!("~/bin/{name} --profile local"));
    cfg.save_to(&crate::paths::config_file()).unwrap();
    agent_mode::set(AgentTarget::Pi, agent_mode::Mode::Cli).unwrap();
    let ready = agent_launch::readiness(kind);
    assert!(ready.custom_command_active && ready.ready, "{ready:?}");
    let (lookup, _) = agent_launch::lookup_with_login_path("pi");
    if shadows_native {
        assert_eq!(
            lookup,
            agent_launch::EnvLookup::Found(wrapper.to_string_lossy().into_owned())
        );
    } else {
        assert_eq!(lookup, agent_launch::EnvLookup::Missing);
    }
    assert!(agent_launch::catalog_executable(kind).is_none());
    assert!(agent_launch::fork_readiness(kind).ready);
    let probes = probes_of(vec![ready], None);
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            let desktop = task_options::options(kind, false).await.unwrap();
            assert!(!desktop.listed && desktop.models.is_empty());
            let choice = task_options::validate(
                kind,
                LaunchTarget::Terminal,
                home.to_str().unwrap(),
                ModelChoice::default(),
            )
            .await
            .unwrap();
            let catalogs =
                fetch_catalogs(catalog_routes(&probes), &wire::TaskOptionsGet::default()).await;
            let phone = agent_options(&probes, "ask", Lang::En, &catalogs);
            assert!(phone[0].ready && phone[0].models.is_none());
            let choice = resolve_pick(kind, None, &choice).await.unwrap();
            assert!(choice.is_default());
            let record = agent_launch::create_record_with_choice(
                agent_launch::LaunchSource {
                    channel: "ios".into(),
                    target: String::new(),
                },
                &home,
                kind,
                LaunchPermission::AgentDefault,
                "hello",
                &[],
                &[],
                &choice,
            )
            .unwrap();
            assert_eq!(record.executable, wrapper.to_string_lossy());
            assert_eq!(record.prefix_args, ["--profile", "local"]);
            assert!(!wrapper.with_extension("ran").exists());
        });
}

#[test]
fn a_connected_host_without_a_terminal_offers_no_cli_or_mark() {
    let mut probes = probes_of(
        vec![
            readiness(AgentKind::Dsh, true, None),
            readiness(AgentKind::Claude, true, Some("/bin/claude")),
        ],
        None,
    );
    probes.statuses.terminal = false;
    let options = agent_options(&probes, "ask", Lang::En, &HashMap::new());
    assert!(options[0].ready);
    assert!(!options[1].ready);
    assert!(options.iter().all(|option| option.mark_preset.is_none()));
    assert_eq!(
        catalog_routes(&probes),
        [(AgentKind::Dsh, LaunchTarget::Desktop)]
    );
}

#[test]
fn only_an_agent_that_would_run_in_a_terminal_offers_a_mark() {
    let ready = |kind, executable| readiness(kind, true, executable);
    let probes = probes_of(
        vec![
            ready(AgentKind::Claude, Some("/bin/claude")),
            ready(AgentKind::Cursor, Some("/bin/cursor-agent")),
            ready(AgentKind::Codex, Some("/bin/codex")),
            ready(AgentKind::Antigravity, None),
            ready(AgentKind::Dsh, None),
            readiness(AgentKind::Pi, false, Some("/bin/pi")),
        ],
        Some(LaunchTarget::Desktop),
    );
    let options = agent_options(&probes, "ask", Lang::En, &HashMap::new());
    let preset = |kind: &str| options.iter().find(|o| o.kind == kind).unwrap().mark_preset;
    assert_eq!(preset("claude"), Some(true));
    assert_eq!(preset("cursor"), Some(true), "Cursor's terminal route");
    // The apps have no launch id to find the session by.
    assert_eq!(preset("codex"), None, "the Codex App");
    assert_eq!(preset("antigravity"), None);
    assert_eq!(preset("dsh"), None);
    assert_eq!(
        preset("pi"),
        None,
        "an Agent that cannot start offers nothing"
    );

    // The same Codex, started in a terminal, can carry one.
    let probes = probes_of(
        vec![readiness(AgentKind::Codex, true, Some("/bin/codex"))],
        Some(LaunchTarget::Terminal),
    );
    let options = agent_options(&probes, "ask", Lang::En, &HashMap::new());
    assert_eq!(options[0].mark_preset, Some(true));
}

#[test]
fn a_list_is_only_asked_for_agents_that_can_start() {
    let probes = probes_of(
        vec![
            readiness(AgentKind::Claude, true, Some("/bin/claude")),
            readiness(AgentKind::Cursor, false, Some("/bin/cursor-agent")),
            readiness(AgentKind::Grok, true, None),
            readiness(AgentKind::Pi, true, Some("/bin/pi")),
            readiness(AgentKind::Codex, false, Some("/bin/codex")),
        ],
        None,
    );
    let kinds: Vec<AgentKind> = catalog_sources(&probes).iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [AgentKind::Claude, AgentKind::Pi]);
}

#[test]
fn a_list_is_read_from_the_executable_the_launch_would_use() {
    let source =
        source::catalog_source(AgentKind::Pi, LaunchTarget::Terminal, Some("/bin/pi"), None)
            .unwrap();
    assert_eq!(source.executable, "/bin/pi");
    assert_eq!(source.codex_home, None);
    assert!(source::catalog_source(AgentKind::Pi, LaunchTarget::Terminal, None, None).is_none());
    // Codex goes through the runtime of its launch route, not through its terminal command.
    let source = source::catalog_source(
        AgentKind::Codex,
        LaunchTarget::Desktop,
        Some("/bin/codex"),
        runtime().as_ref(),
    )
    .unwrap();
    assert_eq!(source.executable, "/app/codex");
    assert_eq!(source.codex_home, Some(PathBuf::from("/data/codex")));
    assert!(source::catalog_source(
        AgentKind::Codex,
        LaunchTarget::Desktop,
        Some("/bin/codex"),
        None
    )
    .is_none());
}

#[test]
fn antigravitys_list_comes_from_agy_when_there_is_one_and_from_the_aliases_when_not() {
    let with_agy = source::catalog_source(
        AgentKind::Antigravity,
        LaunchTarget::Desktop,
        Some("/bin/agy"),
        None,
    )
    .unwrap();
    assert_eq!(with_agy.executable, "/bin/agy");
    // The App route needs no `agy`: an empty executable stands for the documented aliases.
    let without =
        source::catalog_source(AgentKind::Antigravity, LaunchTarget::Desktop, None, None).unwrap();
    assert_eq!(without.executable, "");
    assert_eq!(without.kind, AgentKind::Antigravity);
    assert_ne!(with_agy.cache_key(), without.cache_key());
}

#[test]
fn antigravity_is_listed_when_its_app_can_start_it_whatever_its_cli_says() {
    let probes = probes_of(
        vec![
            readiness(AgentKind::Antigravity, true, None),
            readiness(AgentKind::Claude, true, Some("/bin/claude")),
        ],
        None,
    );
    let kinds: Vec<AgentKind> = catalog_sources(&probes).iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [AgentKind::Antigravity, AgentKind::Claude]);
    // And not when neither route can.
    let probes = probes_of(
        vec![readiness(AgentKind::Antigravity, false, Some("/bin/agy"))],
        None,
    );
    assert!(catalog_sources(&probes).is_empty());
}

#[test]
fn antigravity_offers_models_and_the_permission_choice() {
    let probes = probes_of(
        vec![
            readiness(AgentKind::Antigravity, true, None),
            readiness(AgentKind::Claude, true, Some("/bin/claude")),
        ],
        None,
    );
    let mut found = HashMap::new();
    found.insert(
        AgentKind::Antigravity,
        Arc::new(catalog(vec![entry("flash", &[], None)])),
    );
    let options = agent_options(&probes, "ask", Lang::En, &found);
    let by_kind = |kind: &str| options.iter().find(|o| o.kind == kind).unwrap();
    let antigravity = by_kind("antigravity");
    assert!(antigravity.ready);
    // Models without an effort row.
    let models = antigravity.models.as_ref().unwrap();
    assert_eq!(models[0].id, "flash");
    assert_eq!(models[0].efforts, None);
    // Both routes can honour YOLO (the App's YOLO sidecar, `agy`'s flag), so the phone chooses
    // as it does for every Agent but Pi.
    assert!(antigravity.permission_selectable);
    assert!(by_kind("claude").permission_selectable);
    assert!(antigravity.subtitle.contains("Antigravity"));
}

#[test]
fn an_antigravity_that_cannot_start_says_why_from_its_own_routes() {
    let probes = probes_of(
        vec![readiness(AgentKind::Antigravity, false, Some("/bin/agy"))],
        None,
    );
    let options = agent_options(&probes, "ask", Lang::En, &HashMap::new());
    let antigravity = &options[0];
    assert!(!antigravity.ready);
    // The CLI's diagnostics are not the reason: the routes are.
    assert_ne!(antigravity.reason.as_deref(), Some("not installed"));
    assert!(antigravity.reason.is_some());
}

#[test]
fn deepseek_harness_lists_models_through_a_host_and_needs_no_executable() {
    let with_cli = source::catalog_source(
        AgentKind::Dsh,
        LaunchTarget::Desktop,
        Some("/bin/dsh"),
        None,
    )
    .unwrap();
    let without =
        source::catalog_source(AgentKind::Dsh, LaunchTarget::Desktop, None, None).unwrap();
    // Nothing is run for the list, so the CLI makes no difference to where it is read from.
    assert_eq!(without.executable, "");
    assert_eq!(with_cli.executable, "");
    assert_eq!(without.kind, AgentKind::Dsh);
    assert_eq!(with_cli.cache_key(), without.cache_key());
}

#[test]
fn deepseek_harness_is_listed_when_a_host_can_start_it_whatever_its_cli_says() {
    let probes = probes_of(
        vec![
            readiness(AgentKind::Dsh, true, None),
            readiness(AgentKind::Claude, true, Some("/bin/claude")),
        ],
        None,
    );
    let kinds: Vec<AgentKind> = catalog_sources(&probes).iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [AgentKind::Dsh, AgentKind::Claude]);
    // And not when neither route can, whatever its CLI says.
    let probes = probes_of(
        vec![readiness(AgentKind::Dsh, false, Some("/bin/dsh"))],
        None,
    );
    assert!(catalog_sources(&probes).is_empty());
}

#[test]
fn deepseek_harness_offers_its_hosts_models_and_the_permission_choice() {
    let probes = probes_of(vec![readiness(AgentKind::Dsh, true, None)], None);
    let mut found = HashMap::new();
    found.insert(
        AgentKind::Dsh,
        Arc::new(catalog(vec![entry(
            "deepseek/deepseek-v4-pro",
            &["low", "high"],
            Some("high"),
        )])),
    );
    let options = agent_options(&probes, "ask", Lang::En, &found);
    let dsh = options.iter().find(|o| o.kind == "dsh").unwrap();
    assert!(dsh.ready);
    let models = dsh.models.as_ref().unwrap();
    assert_eq!(models[0].id, "deepseek/deepseek-v4-pro");
    assert_eq!(
        models[0].efforts.as_deref(),
        Some(&["low".to_string(), "high".to_string()][..])
    );
    // The host has permission presets, and YOLO maps to its full-access one.
    assert!(dsh.permission_selectable);
}

#[test]
fn a_deepseek_harness_that_cannot_start_says_why_from_its_own_routes() {
    let probes = probes_of(
        vec![readiness(AgentKind::Dsh, false, Some("/bin/dsh"))],
        None,
    );
    let options = agent_options(&probes, "ask", Lang::En, &HashMap::new());
    let dsh = &options[0];
    assert!(!dsh.ready);
    assert_ne!(dsh.reason.as_deref(), Some("not installed"));
    assert!(dsh.reason.is_some());
}

#[test]
fn codex_is_listed_when_a_route_can_start_it() {
    let probes = probes_of(
        vec![readiness(AgentKind::Codex, false, Some("/bin/codex"))],
        Some(LaunchTarget::Desktop),
    );
    let sources = catalog_sources(&probes);
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].executable, "/app/codex");
}

#[test]
fn the_models_of_a_ready_agent_reach_the_options_and_nothing_else_does() {
    let probes = probes_of(
        vec![
            readiness(AgentKind::Claude, true, Some("/bin/claude")),
            readiness(AgentKind::Pi, false, Some("/bin/pi")),
            readiness(AgentKind::Grok, true, Some("/bin/grok")),
        ],
        None,
    );
    let mut found = HashMap::new();
    found.insert(
        AgentKind::Claude,
        Arc::new(catalog(vec![
            entry("opus", &["low", "high"], Some("high")),
            entry("haiku", &[], None),
        ])),
    );
    // A list for an Agent that cannot start is never sent.
    found.insert(
        AgentKind::Pi,
        Arc::new(catalog(vec![entry("p/m", &[], None)])),
    );
    let options = agent_options(&probes, "ask", Lang::En, &found);
    let by_kind = |kind: &str| options.iter().find(|o| o.kind == kind).unwrap();
    let claude = by_kind("claude");
    let models = claude.models.as_ref().unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].id, "opus");
    assert_eq!(models[0].label, "Label opus");
    assert_eq!(
        models[0].efforts,
        Some(vec!["low".to_string(), "high".to_string()])
    );
    assert_eq!(models[0].default_effort.as_deref(), Some("high"));
    // No effort row for a model without efforts: the field is absent, not empty.
    assert_eq!(models[1].efforts, None);
    assert!(by_kind("pi").models.is_none() && by_kind("pi").default_model.is_none());
    assert!(!by_kind("pi").ready && by_kind("pi").reason.is_some());
    // An Agent whose list never came simply has none.
    assert!(by_kind("grok").models.is_none() && by_kind("grok").default_model.is_none());
    assert!(by_kind("grok").ready);
}

#[test]
fn the_default_row_is_sent_only_when_something_is_known_about_it() {
    let mut budget = MODELS_BYTES_BUDGET;
    let (models, default) = model_options(Some(&catalog(vec![])), &mut budget);
    assert!(models.is_none() && default.is_none());
    let (models, default) = model_options(None, &mut budget);
    assert!(models.is_none() && default.is_none());
    let known = AgentCatalog {
        models: vec![entry("a", &[], None)],
        default: DefaultInfo {
            label: Some("Model A".into()),
            efforts: vec!["low".into(), "high".into()],
            default_effort: Some("high".into()),
            configured_effort: None,
        },
        ..AgentCatalog::default()
    };
    let (_, default) = model_options(Some(&known), &mut budget);
    let default = default.unwrap();
    assert_eq!(default.label.as_deref(), Some("Model A"));
    assert_eq!(default.efforts.as_ref().map(Vec::len), Some(2));
    assert_eq!(default.default_effort.as_deref(), Some("high"));
    // Only efforts: still worth showing the row.
    let only_efforts = AgentCatalog {
        default: DefaultInfo {
            efforts: vec!["low".into()],
            ..DefaultInfo::default()
        },
        ..AgentCatalog::default()
    };
    let (_, default) = model_options(Some(&only_efforts), &mut budget);
    assert_eq!(default.unwrap().label, None);
}

#[test]
fn a_default_effort_that_is_not_among_the_offered_ones_is_not_sent() {
    let mut budget = MODELS_BYTES_BUDGET;
    let odd = AgentCatalog {
        default: DefaultInfo {
            label: Some("Model C".into()),
            efforts: vec!["low".into(), "high".into()],
            default_effort: Some("xhigh".into()),
            configured_effort: Some("xhigh".into()),
        },
        ..AgentCatalog::default()
    };
    let (_, default) = model_options(Some(&odd), &mut budget);
    assert_eq!(default.unwrap().default_effort, None);
}

#[test]
fn model_lists_stop_at_the_byte_budget() {
    let many = catalog(
        (0..500)
            .map(|i| entry(&format!("model-{i:03}"), &["low", "medium", "high"], None))
            .collect(),
    );
    let mut budget = 1_000;
    let (models, _) = model_options(Some(&many), &mut budget);
    let models = models.unwrap();
    assert!(models.len() < 500);
    let used: usize = models
        .iter()
        .map(|m| serde_json::to_vec(m).unwrap().len())
        .sum();
    assert!(used <= 1_000, "{used}");
    // Whatever is left goes to the next Agent, not to this one again.
    assert_eq!(budget, 1_000 - used);
    let mut none_left = 0;
    let (models, _) = model_options(Some(&many), &mut none_left);
    assert!(models.is_none());
}

#[test]
fn the_options_message_stays_far_below_the_wire_limit_for_the_largest_lists() {
    use crate::agents::model_catalog::{MAX_LABEL_CHARS, MAX_MODELS_PER_AGENT, MAX_NOTE_CHARS};
    let heavy = |kind: AgentKind| {
        let models = (0..MAX_MODELS_PER_AGENT)
            .map(|i| ModelEntry {
                label: "L".repeat(MAX_LABEL_CHARS),
                note: Some("n".repeat(MAX_NOTE_CHARS)),
                ..entry(
                    &format!("model-{i}"),
                    &["low", "medium", "high"],
                    Some("low"),
                )
            })
            .collect();
        (kind, Arc::new(catalog(models)))
    };
    let found: HashMap<_, _> = AgentKind::ALL.into_iter().map(heavy).collect();
    let readiness: Vec<_> = AgentKind::ALL
        .into_iter()
        .map(|kind| readiness(kind, true, Some("/bin/x")))
        .collect();
    let probes = probes_of(readiness, Some(LaunchTarget::Terminal));
    let options = TaskOptions {
        req_id: None,
        attachments_supported: None,
        enabled: true,
        blocked: None,
        permission_mode: "ask".into(),
        workspaces: Vec::new(),
        agents: agent_options(&probes, "ask", Lang::En, &found),
    };
    let size = serde_json::to_vec(&options).unwrap().len();
    assert!(size <= MODELS_BYTES_BUDGET + 16 * 1024, "{size}");
    assert!(size < crate::ios::wire::MAX_PLAIN_BYTES / 2, "{size}");
}

// ---------------------------------------------------------------- checking a pick

/// A load that fails the test if it runs.
fn never() -> impl FnOnce() -> Result<AgentCatalog, String> + Send + 'static {
    || panic!("the model list must not be loaded")
}

/// The list as cached, for a test where the Agent's configuration has not changed since.
fn unchanged(catalog: &AgentCatalog) -> AgentCatalog {
    catalog.clone()
}

fn cache() -> Arc<CatalogCache> {
    CatalogCache::new(Duration::from_secs(600), Duration::from_secs(600))
}

const WAIT: Duration = Duration::from_secs(30);

#[tokio::test]
async fn a_default_pick_is_resolved_without_any_list() {
    let cache = cache();
    let resolved = resolve_pick_with(
        &cache,
        AgentKind::Claude,
        "k",
        WAIT,
        never(),
        unchanged,
        &ModelChoice::default(),
    )
    .await;
    assert_eq!(resolved, Ok(ModelChoice::default()));
    let resolved = resolve_pick(AgentKind::Claude, None, &ModelChoice::default()).await;
    assert_eq!(resolved, Ok(ModelChoice::default()));
}

#[tokio::test]
async fn a_picked_model_and_effort_are_checked_against_the_agents_list() {
    let cache = cache();
    let list = catalog(vec![
        entry("model-a", &["low", "high"], Some("high")),
        entry("model-b", &[], None),
    ]);
    let ok = resolve_pick_with(
        &cache,
        AgentKind::Claude,
        "k",
        WAIT,
        move || Ok(list),
        unchanged,
        &pick(Some("model-a"), Some("low")),
    )
    .await;
    assert_eq!(ok, Ok(pick(Some("model-a"), Some("low"))));
    // Now cached; the two ways to be refused are told apart.
    let cases = [
        (pick(Some("ghost"), None), "modelUnavailable"),
        (pick(Some("ghost"), Some("low")), "modelUnavailable"),
        (pick(Some("model-a"), Some("max")), "effortUnavailable"),
        (pick(Some("model-b"), Some("low")), "effortUnavailable"),
    ];
    for (wanted, reason) in cases {
        let loads = Arc::new(AtomicUsize::new(0));
        let counted = loads.clone();
        let result = resolve_pick_with(
            &cache,
            AgentKind::Claude,
            "k",
            WAIT,
            move || {
                counted.fetch_add(1, Ordering::SeqCst);
                Err("offline".to_string())
            },
            unchanged,
            &wanted,
        )
        .await;
        assert_eq!(result, Err(reason.to_string()), "{wanted:?}");
        // A pick the list lacks is looked up once more; it still fails, on the older list.
        assert_eq!(loads.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn a_pick_the_cached_list_already_holds_is_never_looked_up_again() {
    let cache = cache();
    let list = catalog(vec![entry("model-a", &["low"], None)]);
    cache
        .get("k", WAIT, move || Ok(list))
        .await
        .expect("filled");
    for _ in 0..3 {
        let resolved = resolve_pick_with(
            &cache,
            AgentKind::Pi,
            "k",
            WAIT,
            never(),
            unchanged,
            &pick(Some("model-a"), Some("low")),
        )
        .await;
        assert_eq!(resolved, Ok(pick(Some("model-a"), Some("low"))));
    }
}

#[tokio::test]
async fn a_model_released_since_the_list_was_cached_is_found_by_asking_again() {
    let cache = cache();
    let old = catalog(vec![entry("model-a", &[], None)]);
    cache.get("k", WAIT, move || Ok(old)).await.expect("filled");
    let new = catalog(vec![
        entry("model-a", &[], None),
        entry("model-b", &[], None),
    ]);
    let resolved = resolve_pick_with(
        &cache,
        AgentKind::Grok,
        "k",
        WAIT,
        move || Ok(new),
        unchanged,
        &pick(Some("model-b"), None),
    )
    .await;
    assert_eq!(resolved, Ok(pick(Some("model-b"), None)));
}

#[tokio::test]
async fn without_any_list_a_picked_model_is_refused() {
    let cache = cache();
    let resolved = resolve_pick_with(
        &cache,
        AgentKind::Cursor,
        "k",
        WAIT,
        || Err("not signed in".to_string()),
        unchanged,
        &pick(Some("model-a"), None),
    )
    .await;
    assert_eq!(resolved, Err("modelUnavailable".to_string()));
    // A list that is too late counts as none.
    let slow = resolve_pick_with(
        &cache,
        AgentKind::Cursor,
        "slow",
        Duration::from_millis(10),
        || {
            std::thread::sleep(Duration::from_millis(300));
            Ok(catalog(vec![entry("model-a", &[], None)]))
        },
        unchanged,
        &pick(Some("model-a"), None),
    )
    .await;
    assert_eq!(slow, Err("modelUnavailable".to_string()));
}

#[tokio::test]
async fn a_pick_for_an_agent_with_no_source_is_refused_with_the_matching_reason() {
    let resolved = resolve_pick(AgentKind::Pi, None, &pick(Some("p/m"), None)).await;
    assert_eq!(resolved, Err("modelUnavailable".to_string()));
    let resolved = resolve_pick(AgentKind::Pi, None, &pick(None, Some("low"))).await;
    assert_eq!(resolved, Err("effortUnavailable".to_string()));
}

#[tokio::test]
async fn codexs_pinned_effort_is_replaced_for_a_model_that_cannot_take_it() {
    let cache = cache();
    let list = AgentCatalog {
        models: vec![entry("model-b", &["medium", "high"], Some("high"))],
        default: DefaultInfo {
            configured_effort: Some("low".into()),
            ..DefaultInfo::default()
        },
        ..AgentCatalog::default()
    };
    let resolved = resolve_pick_with(
        &cache,
        AgentKind::Codex,
        "k",
        WAIT,
        move || Ok(list),
        unchanged,
        &pick(Some("model-b"), None),
    )
    .await;
    // What the launch carries is the resolved pick, not what the phone sent.
    assert_eq!(resolved, Ok(pick(Some("model-b"), Some("high"))));
}

#[tokio::test]
async fn a_pick_is_checked_against_the_configuration_as_it_is_now_not_as_it_was_cached() {
    let cache = cache();
    let list = AgentCatalog {
        models: vec![entry("model-b", &["medium", "high"], Some("high"))],
        default: DefaultInfo {
            configured_effort: Some("low".into()),
            ..DefaultInfo::default()
        },
        ..AgentCatalog::default()
    };
    cache
        .get("k", WAIT, move || Ok(list))
        .await
        .expect("filled");
    // `config.toml` was edited after the list was cached: it now pins an effort model-b takes,
    // so nothing has to be replaced and no effort is passed.
    let edited = |cached: &AgentCatalog| AgentCatalog {
        default: DefaultInfo {
            configured_effort: Some("medium".into()),
            ..cached.default.clone()
        },
        ..cached.clone()
    };
    let resolved = resolve_pick_with(
        &cache,
        AgentKind::Codex,
        "k",
        WAIT,
        never(),
        edited,
        &pick(Some("model-b"), None),
    )
    .await;
    assert_eq!(resolved, Ok(pick(Some("model-b"), None)));
    // The cached list itself is not touched: with the old configuration the answer is the old one.
    let resolved = resolve_pick_with(
        &cache,
        AgentKind::Codex,
        "k",
        WAIT,
        never(),
        unchanged,
        &pick(Some("model-b"), None),
    )
    .await;
    assert_eq!(resolved, Ok(pick(Some("model-b"), Some("high"))));
}

#[tokio::test]
async fn a_pick_only_the_current_configuration_allows_does_not_ask_the_agent_again() {
    let cache = cache();
    // Cached while the default model took `low` only; it has been switched to one that takes
    // `max` too.
    let list = AgentCatalog {
        models: vec![entry("model-a", &["low"], None)],
        default: DefaultInfo {
            efforts: vec!["low".into()],
            ..DefaultInfo::default()
        },
        ..AgentCatalog::default()
    };
    cache
        .get("k", WAIT, move || Ok(list))
        .await
        .expect("filled");
    let switched = |cached: &AgentCatalog| AgentCatalog {
        default: DefaultInfo {
            efforts: vec!["low".into(), "max".into()],
            ..cached.default.clone()
        },
        ..cached.clone()
    };
    let loads = Arc::new(AtomicUsize::new(0));
    let counted = loads.clone();
    let resolved = resolve_pick_with(
        &cache,
        AgentKind::Codex,
        "k",
        WAIT,
        move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Err("offline".to_string())
        },
        switched,
        &pick(None, Some("max")),
    )
    .await;
    assert_eq!(resolved, Ok(pick(None, Some("max"))));
    assert_eq!(loads.load(Ordering::SeqCst), 0);
}

#[test]
fn speed_capabilities_reach_the_phone_only_when_the_runtime_advertises_them() {
    use crate::agents::model_catalog::SpeedCatalog;
    let mut list = catalog(vec![entry("a", &[], None), entry("b", &[], None)]);
    list.speed = Some(SpeedCatalog {
        fast_models: std::collections::HashSet::from(["a".into()]),
    });
    let mut budget = MODELS_BYTES_BUDGET;
    let (models, default) = model_options(Some(&list), &mut budget);
    let models = models.unwrap();
    assert_eq!(models[0].fast_supported, Some(true));
    assert_eq!(models[1].fast_supported, Some(false));
    assert!(default.is_none_or(|default| default.fast_supported.is_none()));
    list.speed = None;
    let (models, _) = model_options(Some(&list), &mut budget);
    assert!(models.unwrap().iter().all(|m| m.fast_supported.is_none()));
}
