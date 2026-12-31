use super::*;
use crate::development::testkit::{pin_isolated_target, process_env_lock};
use engine::{Clock, Plan, Record};
use fields::{REPLIES, TITLE};
const THEME: &str = "general.theme";
const GUARD: &str = "cursorDesktop.suppressBackgroundCompletionFollowUp";

#[test]
fn only_the_settings_window_or_an_open_settings_panel_can_sync() {
    assert!(is_settings_window("settings", false));
    assert!(is_settings_window("settings", true));
    assert!(!is_settings_window("popup", false));
    assert!(is_settings_window("popup", true));
    assert!(!is_settings_window("popup-mini", true));
    assert!(!is_settings_window("history", true));
}

fn plan(s: &mut State, cfg: &Value, req: Request) -> Plan {
    let shared = store::load(s).unwrap();
    s.plan(
        &req,
        &serde_json::from_value(cfg.clone()).unwrap(),
        cfg,
        &shared.heads,
        req.op == "check",
    )
    .unwrap()
}
fn preview(s: &mut State, cfg: &Value) -> Plan {
    plan(
        s,
        cfg,
        Request {
            op: "preview".into(),
            ..Request::default()
        },
    )
}
fn decisions(view: &Plan) -> Request {
    let mut choices = json!({});
    for r in &view.rows {
        choices[&r.key] = json!({"token":r.token,"action":r.action});
    }
    serde_json::from_value(json!({"op":"apply","choices":choices})).unwrap()
}
// Folder tests hold process_env_lock because store::root depends on the pinned target.
fn join(folder: &Path, cfg: &mut Value) -> State {
    let mut s = store::connect(folder).unwrap();
    let p = preview(&mut s, cfg);
    assert_eq!(p.rows.len(), 36);
    *cfg = plan(&mut s, cfg, decisions(&p)).config;
    if s.profile.is_empty() {
        store::create(&mut s).unwrap();
    }
    store::publish(&s).unwrap();
    s
}
fn check(s: &mut State, cfg: &mut Value) {
    let result = plan(
        s,
        cfg,
        Request {
            op: "check".into(),
            ..Request::default()
        },
    );
    *cfg = result.config;
    if result.published {
        store::publish(s).unwrap()
    }
}
#[test]
#[cfg(target_os = "macos")]
fn cloud_preview_does_not_create_a_folder_or_replace_an_incomplete_profile() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("AskHuman");
    let unexpected = |_: &str| panic!("local fixtures must not request iCloud downloads");
    icloud::prepare(&folder, &unexpected).unwrap();
    let mut s = store::candidate(folder.clone()).unwrap();
    assert!(store::load(&s).unwrap().heads.is_empty());
    assert!(!folder.exists());
    fs::create_dir(&folder).unwrap();
    store::create(&mut s).unwrap();
    icloud::prepare(&folder, &unexpected).unwrap();
    assert_eq!(store::connect(&folder).unwrap().profile, s.profile);
    let root = store::root(&folder);
    fs::rename(root.join("profile.json"), root.join("pending")).unwrap();
    assert_eq!(
        icloud::prepare(&folder, &unexpected)
            .unwrap_err()
            .to_string(),
        "icloud-download-pending"
    );
    assert!(!root.join("profile.json").exists());
}

#[test]
fn allowlist_only_roundtrips_known_units() {
    assert_eq!(fields::STANDARD.len(), 36);
    assert_eq!(fields::OPTIONAL.len(), 14);
    let keys = fields::keys(&fields::OPTIONAL.iter().map(|k| k.to_string()).collect());
    assert_eq!(keys.len(), 55);
    let cfg = json!(AppConfig::default());
    for key in keys {
        let v = fields::get(&cfg, &key);
        assert!(fields::supported(&key, &v), "{key}: {v}");
        assert!(
            !v.is_null()
                || key == TITLE
                || key == fields::HISTORY_LIMIT
                || key == fields::AUTO_ACTIVATION
                || key == REPLIES
                || key.starts_with(fields::STYLES),
            "{key}"
        );
    }
    assert!(!fields::supported(THEME, &json!("future")));
    assert!(!fields::supported(REPLIES, &json!([" "])));
    assert!(!fields::supported(
        fields::STYLE,
        &json!({"style":"custom","customText":"text","secret":"leak"})
    ));
}
#[test]
fn preview_is_read_only_and_optional_text_never_leaks() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let folder = tempfile::tempdir().unwrap();
    let mut cfg = json!({"sessionTitle":{"enabled":false},"channels":{"telegram":{"botToken":"PRIVATE"}},"general":{"quickReplies":["PRIVATE"],"collaborationStyleCustomText":"PRIVATE"}});
    let mut s = store::connect(folder.path()).unwrap();
    let view = preview(&mut s, &cfg);
    assert!(fs::read_dir(folder.path()).unwrap().next().is_none());
    assert!(s.base.is_empty());
    assert!(!json!(view.rows).to_string().contains("PRIVATE"));
    let mut a = join(folder.path(), &mut cfg);
    assert_eq!(a.published.len(), 1);
    assert_eq!(a.published[TITLE].value, false);
    let mut other = json!({});
    let mut b = join(folder.path(), &mut other);
    assert!(b.published.is_empty());
    assert_eq!(other["sessionTitle"]["enabled"], false);
    cfg["sessionTitle"]
        .as_object_mut()
        .unwrap()
        .remove("enabled");
    check(&mut a, &mut cfg);
    check(&mut b, &mut other);
    assert!(other["sessionTitle"].get("enabled").is_none());
}
#[test]
fn different_keys_merge_and_same_key_conflicts_resolve_once() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let f = tempfile::tempdir().unwrap();
    let (mut x, mut y) = (json!({}), json!({}));
    let (mut a, mut b) = (join(f.path(), &mut x), join(f.path(), &mut y));
    x["general"]["theme"] = json!("dark");
    y["sessionTitle"]["enabled"] = json!(true);
    check(&mut a, &mut x);
    check(&mut b, &mut y);
    check(&mut a, &mut x);
    assert_eq!(x, y);
    x["general"]["theme"] = json!("light");
    y["general"]["theme"] = json!("system");
    check(&mut a, &mut x);
    check(&mut b, &mut y);
    assert!(b.pending.contains(THEME));
    assert_eq!(y["general"]["theme"], "system");
    let p = preview(&mut b, &y);
    let mut r = decisions(&p);
    r.choices.get_mut(THEME).unwrap().action = "send".into();
    assert!(plan(&mut b, &y, r).published);
    store::publish(&b).unwrap();
    check(&mut a, &mut x);
    assert_eq!(x, y);
    assert!(a.pending.is_empty());
    assert_eq!(b.published[THEME].clock.len(), 2);
}
#[test]
fn a_protection_downgrade_needs_fresh_confirmation_and_pins_stay_local() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let f = tempfile::tempdir().unwrap();
    let mut x = json!({"cursorDesktop":{"suppressBackgroundCompletionFollowUp":true}});
    let mut y = json!({});
    let mut a = join(f.path(), &mut x);
    let mut b = join(f.path(), &mut y);
    x["cursorDesktop"]["suppressBackgroundCompletionFollowUp"] = json!(false);
    x["general"]["theme"] = json!("dark");
    check(&mut a, &mut x);
    check(&mut b, &mut y);
    assert_eq!(y["general"]["theme"], "dark");
    assert_eq!(fields::get(&y, GUARD), true);
    assert!(b.pending.contains(GUARD));
    let p = preview(&mut b, &y);
    let mut r = decisions(&p);
    r.choices.get_mut(GUARD).unwrap().action = "take".into();
    r.choices.get_mut(THEME).unwrap().action = "pin".into();
    assert!(!plan(&mut b, &y, r).updates.contains_key(GUARD));
    y["general"]["theme"] = json!("light");
    check(&mut b, &mut y);
    assert!(b.published.is_empty());
    let view = preview(&mut b, &y);
    let mut r = decisions(&view);
    let guard = r.choices.get_mut(GUARD).unwrap();
    guard.action = "take".into();
    guard.confirm = true;
    x["cursorDesktop"]["suppressBackgroundCompletionFollowUp"] = json!(true);
    check(&mut a, &mut x);
    let result = plan(&mut b, &y, r);
    assert_eq!(result.stale, vec![GUARD]);
    assert_eq!(fields::get(&result.config, GUARD), true);
}
#[test]
fn concurrent_heads_survive_in_any_order_and_ignore_obsolete_copies() {
    let rev = |entries: &[(&str, u64)], value: &str| Record {
        author: "Mac".into(),
        at: 0,
        value: json!(value),
        clock: entries
            .iter()
            .map(|(k, n)| (k.to_string(), *n))
            .collect::<Clock>(),
    };
    let a = rev(&[("a", 2)], "dark");
    let b = rev(&[("b", 1)], "light");
    let c = rev(&[("c", 1)], "system");
    let resolved = rev(&[("a", 3), ("b", 1), ("c", 1)], "light");
    let mut heads = vec![];
    for x in [a.clone(), c, b.clone(), a.clone()] {
        engine::insert(&mut heads, x).unwrap();
    }
    assert_eq!(heads.len(), 3);
    for x in [resolved.clone(), b, a] {
        engine::insert(&mut heads, x).unwrap();
    }
    assert_eq!(heads, vec![resolved]);
}

#[test]
fn styles_require_opt_in_and_never_cross_agent_boundaries() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = json!({"general":{
        "collaborationStyle":"custom","collaborationStyleCustomText":"global PRIVATE",
        "agentCollaborationStyles":{
            "codex":{"style":"custom","customText":"only Codex"},
            "future":{"customText":"future PRIVATE"}
        }
    }});
    let mut state = join(dir.path(), &mut cfg);
    assert!(state.published.is_empty());
    state.optional.insert(fields::STYLES.into());
    let view = preview(&mut state, &cfg);
    assert_eq!(view.rows.len(), 43);
    let p = plan(&mut state, &cfg, decisions(&view));
    assert!(p.published);
    assert_eq!(state.published.len(), 1);
    let style = &state.published["general.agentCollaborationStyles.codex"];
    assert_eq!(
        style.value,
        json!({"style":"custom","customText":"only Codex"})
    );
    assert!(!json!(state.published).to_string().contains("PRIVATE"));
    state.optional.insert(fields::STYLE.into());
    let p = preview(&mut state, &cfg);
    assert!(plan(&mut state, &cfg, decisions(&p)).published);
    assert_eq!(
        state.published[fields::STYLE].value,
        json!({"style":"custom","customText":"global PRIVATE"})
    );
}

#[test]
fn only_supported_popup_shortcuts_and_safe_values_roundtrip() {
    for spec in ["", "cmd+d", "cmd+shift+v", "ctrl+/", "cmd+alt+space"] {
        assert!(fields::supported("general.speechShortcut", &json!(spec)));
    }
    for spec in [
        "cmd+v",
        "cmd+w",
        "cmd+enter",
        "cmd+garbage",
        "/Users/someone",
    ] {
        assert!(!fields::supported("general.speechShortcut", &json!(spec)));
    }
    assert!(!fields::supported(
        "general.popupSound",
        &json!("/tmp/demo")
    ));
    assert!(!fields::supported(
        "agentTasks.cursorMax.policy",
        &json!("future")
    ));
}

#[test]
fn a_new_revision_on_one_key_does_not_discard_other_reviewed_choices() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let mut first = json!({"general":{"theme":"dark"},"sessionTitle":{"enabled":true}});
    let mut a = join(dir.path(), &mut first);
    let mut b = store::connect(dir.path()).unwrap();
    let second = json!({});
    let request = decisions(&preview(&mut b, &second));
    first["general"]["theme"] = json!("light");
    check(&mut a, &mut first);
    let p = plan(&mut b, &second, request);
    assert_eq!(p.stale, vec![THEME]);
    assert_eq!(fields::get(&p.config, TITLE), true);
    assert_eq!(fields::get(&p.config, THEME), "system");
    assert!(b.pending.contains(THEME));
}

#[test]
fn restoring_defaults_must_not_overwrite_a_local_extension_or_pin_the_title() {
    let mut raw = json!({
        "sessionTitle": {"enabled": true, "future": 1},
        "general": {"futureKey": true, "historyLimit": 200},
        "channels": {"autoActivation": false, "autoEndWatch": true}
    });
    fields::put(&mut raw, TITLE, &Value::Null);
    fields::put(&mut raw, fields::HISTORY_LIMIT, &Value::Null);
    fields::put(&mut raw, fields::AUTO_ACTIVATION, &Value::Null);
    fields::put(&mut raw, THEME, &json!("light"));
    assert_eq!(
        raw,
        json!({
            "sessionTitle": {"future": 1},
            "general": {"futureKey": true, "theme": "light"},
            "channels": {"autoEndWatch": true}
        })
    );
}

#[test]
fn legacy_sparse_base_upgrade_never_publishes_false_reset_to_paired_device() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let mut a_raw = json!({});
    let mut b_raw = json!({
        "general": {"historyLimit": 200},
        "channels": {"autoActivation": false}
    });
    let mut a = join(dir.path(), &mut a_raw);
    let mut b = join(dir.path(), &mut b_raw);

    // Simulate pre-upgrade bindings where both devices opted into both keys and stored legacy defaults in base.
    for state in [&mut a, &mut b] {
        state.optional.insert(fields::HISTORY_LIMIT.into());
        state.optional.insert(fields::AUTO_ACTIVATION.into());
        state.sparse_defaults_normalized = false;
        state.base.insert(
            fields::HISTORY_LIMIT.into(),
            engine::Base {
                clock: Clock::new(),
                value: json!(200),
                previous: None,
            },
        );
        state.base.insert(
            fields::AUTO_ACTIVATION.into(),
            engine::Base {
                clock: Clock::new(),
                value: json!(false),
                previous: None,
            },
        );
    }

    // Device A (omitted keys) upgrades and checks: must re-anchor base to null without publishing.
    check(&mut a, &mut a_raw);
    assert!(a.sparse_defaults_normalized);
    assert!(!a.published.contains_key(fields::HISTORY_LIMIT));
    assert!(!a.published.contains_key(fields::AUTO_ACTIVATION));
    assert_eq!(a.base[fields::HISTORY_LIMIT].value, Value::Null);
    assert_eq!(a.base[fields::AUTO_ACTIVATION].value, Value::Null);

    // Device B (explicit 200 / false) upgrades and checks: explicit overrides stay intact.
    check(&mut b, &mut b_raw);
    assert!(b.sparse_defaults_normalized);
    assert_eq!(fields::get(&b_raw, fields::HISTORY_LIMIT), json!(200));
    assert_eq!(fields::get(&b_raw, fields::AUTO_ACTIVATION), json!(false));

    // A later intentional unset on Device B MUST propagate as a reset (one-time normalization does not swallow it).
    b_raw["general"]
        .as_object_mut()
        .unwrap()
        .remove("historyLimit");
    check(&mut b, &mut b_raw);
    assert_eq!(b.published[fields::HISTORY_LIMIT].value, Value::Null);
}

#[test]
fn history_limit_reset_impact_handles_null_without_panicking() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let cfg = AppConfig::default();
    let same_effective =
        fields::impact(fields::HISTORY_LIMIT, &json!(2000), &Value::Null, &cfg).unwrap();
    assert_eq!(same_effective.confirm, None);
    assert_eq!(same_effective.count, 0);

    let reset_from_higher =
        fields::impact(fields::HISTORY_LIMIT, &json!(5000), &Value::Null, &cfg).unwrap();
    assert_eq!(reset_from_higher.blocked, None);
}

#[test]
fn retiring_experimental_enabled_cleans_binding_without_weakening_unknown_key_validation() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let mut s = store::candidate(dir.path().to_path_buf()).unwrap();
    let retired = "experimental.enabled".to_string();
    s.optional.insert(retired.clone());
    s.optional.insert(fields::HISTORY_LIMIT.into());
    s.pending.insert(retired.clone());
    s.pins.insert(retired.clone());
    s.base.insert(retired.clone(), engine::Base::default());
    s.original.insert(retired.clone(), json!(true));
    s.undo.insert(retired.clone(), json!(false));
    s.retire_removed_keys();
    assert!(!s.optional.contains(&retired));
    assert!(s.optional.contains(fields::HISTORY_LIMIT));
    assert!(!s.pending.contains(&retired));
    assert!(!s.pins.contains(&retired));
    assert!(!s.base.contains_key(&retired));
    assert!(!s.original.contains_key(&retired));
    assert!(!s.undo.contains_key(&retired));
    assert!(!fields::OPTIONAL.contains(&retired.as_str()));
}

#[test]
fn upgrading_with_an_acknowledged_shared_reset_keeps_explicit_legacy_local_value() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let mut a_raw = json!({});
    let mut b_raw = json!({
        "general": {"historyLimit": 200},
        "channels": {"autoActivation": false}
    });
    let mut a = join(dir.path(), &mut a_raw);
    let mut b = join(dir.path(), &mut b_raw);

    let clock_v1: Clock = [(a.id.clone(), 1)].into_iter().collect();
    for (key, legacy_val) in [
        (fields::HISTORY_LIMIT, json!(200)),
        (fields::AUTO_ACTIVATION, json!(false)),
    ] {
        a.optional.insert(key.into());
        b.optional.insert(key.into());
        a.published.insert(
            key.into(),
            Record {
                clock: clock_v1.clone(),
                value: Value::Null,
                author: a.alias.clone(),
                at: 1,
            },
        );
        b.base.insert(
            key.into(),
            engine::Base {
                clock: clock_v1.clone(),
                value: legacy_val,
                previous: None,
            },
        );
    }
    store::publish(&a).unwrap();
    b.sparse_defaults_normalized = false;

    // Preview and repeated auto-checks must keep Device B's explicit 200 / false untouched.
    let view = preview(&mut b, &b_raw);
    for key in [fields::HISTORY_LIMIT, fields::AUTO_ACTIVATION] {
        let row = view.rows.iter().find(|r| r.key == key).unwrap();
        assert_eq!(row.action, "same", "{key}");
    }
    check(&mut b, &mut b_raw);
    check(&mut b, &mut b_raw);
    assert_eq!(fields::get(&b_raw, fields::HISTORY_LIMIT), json!(200));
    assert_eq!(fields::get(&b_raw, fields::AUTO_ACTIVATION), json!(false));

    // A genuinely newer remote reset (clock v2) must still propagate and clear Device B's values.
    let clock_v2: Clock = [(a.id.clone(), 2)].into_iter().collect();
    for key in [fields::HISTORY_LIMIT, fields::AUTO_ACTIVATION] {
        a.published.insert(
            key.into(),
            Record {
                clock: clock_v2.clone(),
                value: Value::Null,
                author: a.alias.clone(),
                at: 2,
            },
        );
    }
    store::publish(&a).unwrap();
    check(&mut b, &mut b_raw);
    assert!(fields::get(&b_raw, fields::HISTORY_LIMIT).is_null());
    assert!(fields::get(&b_raw, fields::AUTO_ACTIVATION).is_null());
}

fn restart(state: &mut State) {
    let path = state.folder.join(format!("{}.json", state.id));
    store::write(&path, state).unwrap();
    *state = store::read(&path).unwrap();
}

fn theme_choice(state: &mut State, config: &Value, action: &str) -> Request {
    let mut request = decisions(&preview(state, config));
    request.choices.get_mut(THEME).unwrap().action = action.into();
    request
}

#[test]
fn three_devices_merge_disjoint_edits_and_pin_one_conflict_across_restarts() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0]] {
        let dir = tempfile::tempdir().unwrap();
        let mut devices = [THEME, TITLE, "general.alwaysOnTop"].map(|key| {
            let mut cfg = json!({});
            let state = join(dir.path(), &mut cfg);
            (state, cfg, key)
        });
        for i in order {
            let (state, cfg, key) = &mut devices[i];
            fields::put(cfg, key, &[json!("dark"), json!(true), json!(false)][i]);
            check(state, cfg);
            assert_eq!(state.published[*key].clock.len(), 1);
            restart(state);
        }
        for (state, cfg, _) in &mut devices {
            check(state, cfg);
            assert_eq!(fields::get(cfg, THEME), "dark");
            assert_eq!(fields::get(cfg, TITLE), true);
            assert_eq!(fields::get(cfg, "general.alwaysOnTop"), false);
            assert!(state.pending.is_empty());
        }

        // All three choose a theme before any of their new snapshots arrive.
        for ((state, cfg, _), theme) in devices.iter_mut().zip(["light", "system", "dark"]) {
            fields::put(cfg, THEME, &json!(theme));
            let send = theme_choice(state, cfg, "send");
            assert!(plan(state, cfg, send).published);
            restart(state);
        }
        for i in order {
            store::publish(&devices[i].0).unwrap();
        }
        for (state, cfg, _) in &mut devices {
            check(state, cfg);
            assert!(state.pending.contains(THEME));
            assert_eq!(store::load(state).unwrap().heads[THEME].len(), 3);
        }
        for (i, action) in [(2, "pin"), (0, "send")] {
            let (state, cfg, _) = &mut devices[i];
            let choice = theme_choice(state, cfg, action);
            assert_eq!(plan(state, cfg, choice).published, i == 0);
            store::publish(state).unwrap();
        }
        assert_eq!(devices[0].0.published[THEME].clock.len(), 3);
        for (i, (state, cfg, _)) in devices.iter_mut().enumerate() {
            restart(state);
            check(state, cfg);
            assert!(state.pending.is_empty());
            assert_eq!(state.pins.contains(THEME), i == 2);
            assert_eq!(
                fields::get(cfg, THEME),
                if i == 2 { "dark" } else { "light" }
            );
            if i != 2 {
                assert_eq!(state.base[THEME].clock.len(), 3);
            }
        }
        // Further local edits on the pinned device stay local and never overwrite shared peers.
        let pinned_before = devices[2].0.published[THEME].clock.clone();
        fields::put(&mut devices[2].1, THEME, &json!("system"));
        check(&mut devices[2].0, &mut devices[2].1);
        assert_eq!(devices[2].0.published[THEME].clock, pinned_before);
        for (state, cfg, _) in &mut devices[0..2] {
            check(state, cfg);
            assert_eq!(fields::get(cfg, THEME), "light");
        }
    }
}

#[test]
fn concurrent_third_publish_invalidates_only_the_reviewed_theme() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let [mut x, mut y, mut z] = [json!({}), json!({}), json!({})];
    let mut a = join(dir.path(), &mut x);
    let mut b = join(dir.path(), &mut y);
    let mut c = join(dir.path(), &mut z);
    y["general"]["theme"] = json!("dark");
    y["sessionTitle"]["enabled"] = json!(true);
    check(&mut b, &mut y);
    x["general"]["theme"] = json!("light");
    let review = theme_choice(&mut a, &x, "send");
    check(&mut c, &mut z);
    z["general"]["theme"] = json!("system");
    check(&mut c, &mut z);
    assert_eq!(c.published[THEME].clock.len(), 2);
    let result = plan(&mut a, &x, review);
    assert_eq!(result.stale, vec![THEME]);
    x = result.config;
    assert_eq!(fields::get(&x, TITLE), true);
    assert_eq!(fields::get(&x, THEME), "light");
    assert!(a.pending.contains(THEME));
    assert!(!a.published.contains_key(THEME));
    let fresh = theme_choice(&mut a, &x, "send");
    assert!(plan(&mut a, &x, fresh).published);
    store::publish(&a).unwrap();
    assert_eq!(a.published[THEME].clock.len(), 3);
    assert!(a.pending.is_empty());
    for (state, cfg) in [(&mut b, &mut y), (&mut c, &mut z)] {
        check(state, cfg);
        assert_eq!(*cfg, x);
        assert!(state.pending.is_empty());
    }
}

#[test]
fn duplicate_device_files_allow_identical_and_obsolete_revisions_only() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let mut devices = [(); 3].map(|_| {
        let mut cfg = json!({});
        (join(dir.path(), &mut cfg), cfg)
    });
    let (a, x) = &mut devices[0];
    let folder = store::root(&a.folder).join("devices");
    let file = folder.join(format!("{}.json", a.id));
    x["general"]["theme"] = json!("dark");
    check(a, x);
    std::fs::copy(&file, folder.join("obsolete.json")).unwrap();
    x["general"]["theme"] = json!("light");
    check(a, x);
    std::fs::copy(&file, folder.join("identical.json")).unwrap();
    for (state, cfg) in &mut devices {
        assert_eq!(store::load(state).unwrap().heads[THEME].len(), 1);
        check(state, cfg);
        assert_eq!(fields::get(cfg, THEME), "light");
        assert!(state.pending.is_empty());
    }
    let mut bad: store::Snapshot = store::read(&file).unwrap();
    bad.entries.get_mut(THEME).unwrap().value = json!("dark");
    store::write(&folder.join("conflict.json"), &bad).unwrap();
    for (state, _) in devices {
        assert!(store::load(&state)
            .err()
            .unwrap()
            .to_string()
            .contains("inconsistent revisions"));
    }
}

#[test]
fn three_device_sparse_defaults_survive_restart_until_a_new_unpinned_reset() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let keys = [
        (fields::HISTORY_LIMIT, json!(200)),
        (fields::AUTO_ACTIVATION, json!(false)),
    ];
    for pinned in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut omitted = json!({});
        let mut explicit =
            json!({"general":{"historyLimit":200},"channels":{"autoActivation":false}});
        let mut a = join(dir.path(), &mut omitted);
        let mut b = join(dir.path(), &mut explicit);
        let mut c = join(dir.path(), &mut json!({}));
        for (key, value) in &keys {
            let clock: Clock = [(c.id.clone(), 1)].into_iter().collect();
            c.optional.insert((*key).into());
            c.published.insert(
                (*key).into(),
                Record {
                    clock: clock.clone(),
                    value: Value::Null,
                    author: c.alias.clone(),
                    at: 1,
                },
            );
            for state in [&mut a, &mut b] {
                state.optional.insert((*key).into());
                state.sparse_defaults_normalized = false;
                state.base.insert(
                    (*key).into(),
                    engine::Base {
                        clock: clock.clone(),
                        value: value.clone(),
                        previous: None,
                    },
                );
            }
            if pinned {
                b.pins.insert((*key).into());
            }
        }
        restart(&mut c);
        store::publish(&c).unwrap();
        for (state, raw, saved) in [(&mut a, &mut omitted, false), (&mut b, &mut explicit, true)] {
            restart(state);
            let view = preview(state, raw);
            for (key, _) in &keys {
                assert_eq!(
                    view.rows.iter().find(|r| r.key == *key).unwrap().saved,
                    saved
                );
            }
            check(state, raw);
            restart(state);
            check(state, raw);
            assert!(state.sparse_defaults_normalized);
            assert!(state.published.is_empty());
            assert!(state.pending.is_empty());
        }
        for (key, value) in &keys {
            assert!(fields::get(&omitted, key).is_null());
            assert_eq!(fields::get(&explicit, key), *value);
            c.published
                .get_mut(*key)
                .unwrap()
                .clock
                .insert(c.id.clone(), 2);
        }
        store::publish(&c).unwrap();
        check(&mut b, &mut explicit);
        for (key, value) in keys.clone() {
            assert_eq!(
                fields::get(&explicit, key),
                if pinned { value } else { Value::Null }
            );
        }
    }
}
