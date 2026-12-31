use super::*;
use crate::development::testkit::{pin_isolated_target, process_env_lock};
use config_store::ConfigPatchOp;
use engine::{Base, Clock, Plan, Record};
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
        &config_store::decode_strict(cfg).unwrap(),
        cfg,
        &shared.heads,
        req.op == "check",
    )
    .unwrap()
}
fn preview(s: &mut State, cfg: &Value) -> Plan {
    plan(
        &mut s.clone(),
        cfg,
        Request {
            op: "preview".into(),
            ..Request::default()
        },
    )
}
fn row<'a>(view: &'a Plan, key: &str) -> &'a engine::Row {
    view.rows.iter().find(|r| r.key == key).unwrap()
}
fn decisions(view: &Plan) -> Request {
    let mut choices = json!({});
    for r in &view.rows {
        choices[&r.key] = json!({"token":r.token,"action":r.action});
    }
    serde_json::from_value(json!({"op":"apply","choices":choices})).unwrap()
}
// Folder tests pin an isolated target for both the sync root and local impact checks.
fn join(folder: &Path, cfg: &mut Value) -> State {
    let mut s = store::connect(folder).unwrap();
    let p = preview(&mut s, cfg);
    assert_eq!(p.rows.len(), 36);
    *cfg = plan(&mut s, cfg, decisions(&p)).raw;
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
    *cfg = result.raw;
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
    let cfg = AppConfig::default().to_complete_value();
    for key in keys {
        let v = fields::effective_default(&cfg, &key);
        assert!(fields::supported(&key, &v), "{key}: {v}");
        assert_eq!(
            v.is_null(),
            key == REPLIES || key.starts_with(fields::STYLES),
            "{key}"
        );
        let mut raw = json!({});
        fields::apply_to_raw(&mut raw, &key, &v);
        let typed = config_store::decode_strict(&raw).unwrap();
        assert_eq!(fields::raw_override(&raw, &typed, &key), v, "{key}");
        fields::apply_to_raw(&mut raw, &key, &Value::Null);
        assert_eq!(raw, json!({}), "{key}");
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
    assert_eq!(fields::get(&result.raw, GUARD), true);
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
    assert_eq!(fields::get(&p.raw, TITLE), true);
    assert_eq!(fields::get(&p.raw, THEME), Value::Null);
    assert!(b.pending.contains(THEME));
}

#[test]
fn restoring_defaults_must_not_overwrite_a_local_extension_or_pin_the_title() {
    let mut raw = json!({
        "sessionTitle": {"enabled": true, "future": 1},
        "general": {"futureKey": true, "historyLimit": 200},
        "channels": {"autoActivation": false, "autoEndWatch": true}
    });
    fields::apply_to_raw(&mut raw, TITLE, &Value::Null);
    fields::apply_to_raw(&mut raw, fields::HISTORY_LIMIT, &Value::Null);
    fields::apply_to_raw(&mut raw, fields::AUTO_ACTIVATION, &Value::Null);
    fields::apply_to_raw(&mut raw, THEME, &json!("light"));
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
        state.override_base_version = 0;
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
    let default = fields::effective_default(&cfg.to_complete_value(), fields::HISTORY_LIMIT);
    let reset = fields::effective_value(&Value::Null, &default);
    assert_eq!(reset, 2000);
    let same_effective = fields::impact(fields::HISTORY_LIMIT, &json!(2000), &reset, &cfg).unwrap();
    assert_eq!(same_effective.confirm, None);
    assert_eq!(same_effective.count, 0);

    let reset_from_higher =
        fields::impact(fields::HISTORY_LIMIT, &json!(5000), &reset, &cfg).unwrap();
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
            fields::apply_to_raw(cfg, key, &[json!("dark"), json!(true), json!(false)][i]);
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
            fields::apply_to_raw(cfg, THEME, &json!(theme));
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
        fields::apply_to_raw(&mut devices[2].1, THEME, &json!("system"));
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
    x = result.raw;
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

fn run_operation(op: &str) -> Value {
    handle(
        Request {
            op: op.into(),
            ..Request::default()
        },
        false,
        |_| {},
    )
    .unwrap()
}

fn binding() -> State {
    state().unwrap().unwrap()
}

#[test]
fn explicit_default_survives_join_and_restart_until_one_causally_newer_unset() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let mut empty = json!({});
    let mut a = join(dir.path(), &mut empty);
    assert_eq!(empty, json!({}));
    assert!(a.published.is_empty());
    assert_eq!(a.override_base_version, 2);
    assert!(a.sparse_defaults_normalized);

    let set = ConfigPatchOp::Set {
        path: THEME.into(),
        value: json!("system"),
    };
    config_store::edit_raw(&[set], &[], false, |_, _| Ok(())).unwrap();
    let mut raw = local().unwrap().0;
    let b = join(dir.path(), &mut raw);
    assert_eq!(b.published.len(), 1);
    assert_eq!(b.published[THEME].value, "system");
    assert_eq!(b.published[THEME].clock[&b.id], 1);
    store::write(&path(), &b).unwrap();
    run_operation("check");
    assert_eq!(binding().published, b.published);
    assert_eq!(local().unwrap().0, json!({"general":{"theme":"system"}}));
    check(&mut a, &mut empty);
    assert_eq!(empty, raw);
    let mut incoming = json!({});
    let mut c = join(dir.path(), &mut incoming);
    assert_eq!(incoming, raw);
    assert!(c.published.is_empty());

    let unset = ConfigPatchOp::Remove { path: THEME.into() };
    config_store::edit_raw(&[unset], &[], false, |_, _| Ok(())).unwrap();
    run_operation("check");
    let reset = binding().published[THEME].clone();
    assert!(reset.value.is_null());
    assert_eq!(reset.clock[&b.id], 2);
    run_operation("check");
    assert_eq!(binding().published[THEME], reset);
    for (device, cfg) in [(&mut a, &mut empty), (&mut c, &mut incoming)] {
        check(device, cfg);
        assert_eq!(*cfg, json!({}));
        assert_eq!(device.base[THEME].clock, reset.clock);
        assert!(device.published.is_empty());
    }
    let mut fresh = json!({});
    let d = join(dir.path(), &mut fresh);
    assert_eq!(fresh, json!({}));
    assert_eq!(d.base[THEME].clock, reset.clock);
    assert!(d.published.is_empty() && d.pending.is_empty());
}

#[test]
fn a_first_join_with_an_explicit_default_conflicts_with_a_remote_choice() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    join(dir.path(), &mut json!({"general":{"theme":"dark"}}));
    let mut s = store::connect(dir.path()).unwrap();
    let raw = json!({"general":{"theme":"system"}});
    let view = preview(&mut s, &raw);
    let theme = row(&view, THEME);
    assert!(theme.saved && !theme.has_base);
    assert_eq!(theme.local, theme.default_value);
    assert_eq!((theme.action, theme.reason), ("later", "conflict"));
    assert_eq!(theme.candidates[0].item.value, "dark");
    let result = plan(&mut s, &raw, decisions(&view));
    assert_eq!(result.raw, raw);
    assert!(s.pending.contains(THEME) && !result.published);
}

#[test]
fn composite_styles_replies_and_aliases_have_canonical_overrides() {
    let read = |raw: &Value, key: &str| {
        fields::raw_override(raw, &config_store::decode_strict(raw).unwrap(), key)
    };
    let mut raw = json!({});
    assert_eq!(read(&raw, fields::STYLE), Value::Null);
    raw = json!({"general":{"collaborationStyleCustomText":"draft"}});
    assert_eq!(
        read(&raw, fields::STYLE),
        json!({"style":"aligned","customText":"draft"})
    );
    let aligned = json!({"style":"aligned","customText":""});
    fields::apply_to_raw(&mut raw, fields::STYLE, &aligned);
    assert_eq!(raw, json!({"general":{"collaborationStyle":"aligned"}}));
    assert_eq!(read(&raw, fields::STYLE), aligned);
    let custom = json!({"style":"custom","customText":"draft"});
    fields::apply_to_raw(&mut raw, fields::STYLE, &custom);
    assert_eq!(read(&raw, fields::STYLE), custom);
    fields::apply_to_raw(&mut raw, fields::STYLE, &Value::Null);
    assert_eq!(raw, json!({}));

    let agent = "general.agentCollaborationStyles.pi";
    fields::apply_to_raw(&mut raw, agent, &json!({"customText":"draft"}));
    assert_eq!(
        read(&raw, agent),
        json!({"style":null,"customText":"draft"})
    );
    fields::apply_to_raw(&mut raw, agent, &Value::Null);
    assert_eq!(raw, json!({}));

    raw = json!({"general":{"quickReplies":null}});
    assert_eq!(read(&raw, REPLIES), Value::Null);
    for value in [json!([]), json!(["one", "two"]), Value::Null] {
        fields::apply_to_raw(&mut raw, REPLIES, &value);
        assert_eq!(read(&raw, REPLIES), value);
    }
    assert_eq!(raw, json!({}));
    let alias = json!({"agentTasks":{"terminal":"terminal-app"}});
    assert_eq!(read(&alias, "agentTasks.terminal"), "system");
    assert!(!fields::supported(
        "agentTasks.terminal",
        &json!("terminal-app")
    ));
}

#[test]
fn taking_and_resetting_an_agent_style_preserves_unknown_siblings() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let key = "general.agentCollaborationStyles.pi";
    let config = |entry: Value| json!({"general":{"agentCollaborationStyles":{"pi":entry}}});
    let mut remote_raw = config(json!({"style":"custom","customText":"draft"}));
    let mut raw = config(json!({"style":"aligned","future":true}));
    let mut remote = join(dir.path(), &mut remote_raw);
    let mut s = join(dir.path(), &mut raw);
    remote.optional.insert(fields::STYLES.into());
    s.optional.insert(fields::STYLES.into());
    check(&mut remote, &mut remote_raw);
    let mut take = decisions(&preview(&mut s, &raw));
    take.choices.get_mut(key).unwrap().action = "take".into();
    raw = plan(&mut s, &raw, take).raw;
    assert_eq!(
        raw,
        config(json!({"style":"custom","customText":"draft","future":true}))
    );

    for (incoming, expected) in [
        (
            json!({"customText":"draft"}),
            json!({"customText":"draft","future":true}),
        ),
        (
            json!({"style":"aligned"}),
            json!({"style":"aligned","future":true}),
        ),
    ] {
        remote_raw = config(incoming);
        check(&mut remote, &mut remote_raw);
        check(&mut s, &mut raw);
        assert_eq!(raw, config(expected));
    }
    remote_raw = json!({});
    check(&mut remote, &mut remote_raw);
    check(&mut s, &mut raw);
    assert_eq!(raw, config(json!({"future":true})));
    let view = preview(&mut s, &raw);
    let inherited = row(&view, key);
    assert!(!inherited.saved);
    assert_eq!(inherited.local, Value::Null);
    assert_eq!(inherited.action, "same");
    assert!(s.published.is_empty());
}

#[test]
fn optional_styles_and_replies_sync_empty_choices_lists_and_resets_as_distinct_edits() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let mut a_raw = json!({"general":{"collaborationStyleCustomText":"draft","quickReplies":[]}});
    let mut b_raw = json!({});
    let mut a = join(dir.path(), &mut a_raw);
    let mut b = join(dir.path(), &mut b_raw);
    for device in [&mut a, &mut b] {
        device
            .optional
            .extend([fields::STYLE.to_string(), REPLIES.to_string()]);
    }
    check(&mut a, &mut a_raw);
    check(&mut b, &mut b_raw);
    assert_eq!(
        b_raw,
        json!({"general":{
            "collaborationStyle":"aligned","collaborationStyleCustomText":"draft","quickReplies":[]
        }})
    );
    assert_eq!(b.original[REPLIES], Value::Null);
    assert_eq!(b.undo[fields::STYLE], Value::Null);
    fields::apply_to_raw(&mut b_raw, REPLIES, &json!(["one", "two"]));
    check(&mut b, &mut b_raw);
    check(&mut a, &mut a_raw);
    assert_eq!(a_raw["general"]["quickReplies"], json!(["one", "two"]));
    assert_eq!(a.undo[REPLIES], json!([]));
    let mut reset = decisions(&preview(&mut a, &a_raw));
    for key in [fields::STYLE, REPLIES] {
        reset.choices.get_mut(key).unwrap().action = "reset".into();
    }
    let result = plan(&mut a, &a_raw, reset);
    assert!(result.published);
    assert_eq!(result.raw, json!({}));
    store::publish(&a).unwrap();
    check(&mut b, &mut b_raw);
    assert_eq!(b_raw, json!({}));
    assert_eq!(b.undo[REPLIES], json!(["one", "two"]));
}

#[test]
fn a_present_null_predecessor_survives_restart_and_only_legacy_null_is_ambiguous() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let mut s = store::connect(dir.path()).unwrap();
    let base = Base {
        previous: Some(Value::Null),
        ..Base::default()
    };
    assert_eq!(json!(base).get("previous"), Some(&Value::Null));
    assert!(json!(Base::default()).get("previous").is_none());
    s.base.insert(THEME.into(), base.clone());
    s.base.insert(TITLE.into(), Base::default());
    restart(&mut s);
    assert_eq!(s.base[THEME].previous, Some(Value::Null));
    assert_eq!(s.base[TITLE].previous, None);

    s.override_base_version = 1;
    s.base.insert(TITLE.into(), base);
    restart(&mut s);
    s.migrate_override_bases(&json!({}), &AppConfig::default());
    assert_eq!(s.base[THEME].previous, None);
    assert_eq!(s.base[TITLE].previous, None);
    assert_eq!(s.override_base_version, 2);
}

#[test]
fn legacy_dense_bases_migrate_in_preview_without_persisting_or_sending_false_resets() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let mut s = join(dir.path(), &mut json!({}));
    s.optional = fields::OPTIONAL.iter().map(|k| k.to_string()).collect();
    let mut old = json!(AppConfig::default());
    old["experimental"]["agentNotes"] = json!(false);
    old["antigravityDesktop"]["launchPreference"] = json!("desktop");
    old["general"]["language"] = json!("en");
    for key in fields::keys(&s.optional) {
        let value = fields::get(&old, &key);
        s.base.insert(
            key,
            Base {
                value,
                ..Base::default()
            },
        );
    }
    let theme = s.base.get_mut(THEME).unwrap();
    theme.clock.insert(s.id.clone(), 3);
    theme.previous = Some(json!("light"));
    let mut fixture = json!(s);
    fixture
        .as_object_mut()
        .unwrap()
        .remove("overrideBaseVersion");
    store::write(&path(), &fixture).unwrap();
    let raw = json!({"general":{"language":"en","alwaysOnTop":true}});
    config_store::write_raw_to(&crate::paths::config_file(), &raw).unwrap();

    let preview = run_operation("preview");
    assert!(preview["rows"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["action"] == "same"));
    assert_eq!(binding().override_base_version, 0);
    run_operation("check");
    let migrated = binding();
    assert_eq!(migrated.override_base_version, 2);
    assert!(migrated.published.is_empty() && migrated.pending.is_empty());
    assert_eq!(local().unwrap().0, raw);
    for key in [
        THEME,
        "experimental.agentNotes",
        "antigravityDesktop.launchPreference",
    ] {
        assert!(migrated.base[key].value.is_null(), "{key}");
    }
    assert_eq!(migrated.base[THEME].clock, s.base[THEME].clock);
    assert_eq!(migrated.base[THEME].previous, Some(json!("light")));
    assert_eq!(migrated.base["general.language"].value, "en");
    assert_eq!(migrated.base["general.alwaysOnTop"].value, true);
}

#[test]
fn migration_preserves_offline_unsets_of_old_sparse_and_nondefault_dense_overrides() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let mut raw = json!({});
    let mut s = join(dir.path(), &mut raw);
    s.override_base_version = 0;
    s.optional = fields::OPTIONAL.iter().map(|k| k.to_string()).collect();
    let edits = [
        (THEME, json!("dark")),
        (fields::HISTORY_LIMIT, json!(200)),
        (fields::AUTO_ACTIVATION, json!(false)),
        (TITLE, json!(true)),
        (REPLIES, json!([])),
        (
            "general.agentCollaborationStyles.pi",
            json!({"style":"aligned","customText":null}),
        ),
    ];
    for (key, value) in &edits {
        s.base.insert(
            (*key).into(),
            Base {
                value: value.clone(),
                ..Base::default()
            },
        );
    }
    check(&mut s, &mut raw);
    assert_eq!(s.published.len(), edits.len());
    for (key, previous) in edits {
        assert_eq!(s.published[key].value, Value::Null, "{key}");
        assert_eq!(s.base[key].previous, Some(previous), "{key}");
    }
}

#[test]
fn paused_legacy_binding_migrates_both_generations_before_the_first_set_or_unset() {
    let _lock = process_env_lock();
    for was_explicit in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let _target = pin_isolated_target(home.path());
        let dir = tempfile::tempdir().unwrap();
        let mut s = join(dir.path(), &mut json!({}));
        s.override_base_version = 0;
        s.sparse_defaults_normalized = false;
        s.paused = true;
        s.optional.insert(fields::HISTORY_LIMIT.into());
        s.base.get_mut(THEME).unwrap().value = json!("system");
        s.base.insert(
            fields::HISTORY_LIMIT.into(),
            Base {
                value: json!(200),
                ..Base::default()
            },
        );
        store::write(&path(), &s).unwrap();
        let op = if was_explicit {
            config_store::write_raw_to(
                &crate::paths::config_file(),
                &json!({"general":{"theme":"system"}}),
            )
            .unwrap();
            ConfigPatchOp::Remove { path: THEME.into() }
        } else {
            ConfigPatchOp::Set {
                path: THEME.into(),
                value: json!("system"),
            }
        };
        let edit = config_store::edit_raw(&[op], &[], false, |_, _| Ok(())).unwrap();
        assert!(edit.wrote);
        ensure_override_base_migrated().unwrap();
        let paused = binding();
        assert!(paused.paused && paused.sparse_defaults_normalized);
        assert_eq!(paused.override_base_version, 2);
        assert!(paused.base[fields::HISTORY_LIMIT].value.is_null());
        assert_eq!(
            paused.base[THEME].value,
            fields::get(&edit.before_raw, THEME)
        );
        assert!(paused.published.is_empty());
        run_operation("resume");
        let resumed = binding();
        assert_eq!(resumed.published.len(), 1);
        assert_eq!(
            resumed.published[THEME].value,
            fields::get(&edit.after_raw, THEME)
        );
    }
}

#[test]
fn pre_edit_migration_fast_paths_leave_both_lock_files_absent() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    ensure_override_base_migrated().unwrap();
    store::write(&path(), &store::connect(dir.path()).unwrap()).unwrap();
    ensure_override_base_migrated().unwrap();
    assert!(!path().with_extension("lock").exists());
    assert!(!crate::paths::config_file().with_extension("lock").exists());
}

fn prune_and_compare() -> PruneReport {
    let before = local().unwrap().0;
    let old_binding = state().unwrap();
    let dry = prune_config(false).unwrap();
    assert!(!dry.applied);
    assert_eq!(local().unwrap().0, before);
    assert_eq!(json!(state().unwrap()), json!(old_binding));
    let applied = prune_config(true).unwrap();
    assert!(applied.applied);
    assert_eq!(json!(dry.pruned), json!(applied.pruned));
    assert_eq!(json!(dry.skipped), json!(applied.skipped));
    assert_eq!(dry.remaining_overrides, applied.remaining_overrides);
    applied
}

#[test]
fn local_config_accepts_a_missing_file_and_rejects_ambiguous_input() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let config = crate::paths::config_file();
    assert_eq!(local().unwrap().0, json!({}));
    assert!(!config.exists());
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    for text in [
        r#"{"general":{"theme":"dark","theme":"system"}}"#,
        r#"{"general":[]}"#,
    ] {
        fs::write(&config, text).unwrap();
        assert!(local().is_err());
        assert!(prune_config(true).is_err());
        assert_eq!(fs::read_to_string(&config).unwrap(), text);
    }
}

#[test]
fn pruning_leaves_config_untouched_when_the_binding_cannot_be_written() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let mut raw = json!({"general":{"theme":"system"}});
    let s = join(dir.path(), &mut raw);
    store::write(&path(), &s).unwrap();
    let config = crate::paths::config_file();
    config_store::write_raw_to(&config, &raw).unwrap();
    let original = fs::read(&config).unwrap();
    assert_eq!(prune_config(false).unwrap().pruned.len(), 1);

    // Block replacement after the binding was read so the failure exercises the write.
    let result = with_locked_binding(|current| {
        fs::rename(path(), path().with_extension("backup")).unwrap();
        fs::create_dir(path()).unwrap();
        prune_locked(true, current, |after| {
            config_store::write_raw_to(&config, after)
        })
    });
    assert!(result.is_err());
    assert_eq!(fs::read(&config).unwrap(), original);
    assert!(prune_config(true).is_err());
    assert_eq!(fs::read(&config).unwrap(), original);
}

#[test]
fn failed_config_write_restores_the_binding_from_before_migration_and_pruning() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let mut raw = json!({"general":{"theme":"system"}});
    let mut previous = join(dir.path(), &mut raw);
    previous.override_base_version = 0;
    previous.sparse_defaults_normalized = false;
    store::write(&path(), &previous).unwrap();
    config_store::write_raw_to(&crate::paths::config_file(), &raw).unwrap();

    let result = with_locked_binding(|current| {
        prune_locked(true, current, |after| {
            assert_eq!(after, &json!({}));
            let staged = binding();
            assert_eq!(staged.override_base_version, OVERRIDE_BASE_VERSION);
            assert!(staged.sparse_defaults_normalized);
            assert_eq!(staged.base[THEME].value, Value::Null);
            Err(std::io::Error::other("config write failed"))
        })
    });
    assert_eq!(result.unwrap_err().to_string(), "config write failed");
    assert_eq!(json!(binding()), json!(previous));
    assert_eq!(local().unwrap().0, raw);
}

#[test]
fn pruning_preserves_an_explicit_default_deferred_on_first_join() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    join(dir.path(), &mut json!({"general":{"theme":"dark"}}));
    let mut raw = json!({"general":{"theme":"system"}});
    let s = join(dir.path(), &mut raw);
    assert!(s.pending.contains(THEME) && s.deferred.contains_key(THEME));
    assert!(!s.base.contains_key(THEME));
    store::write(&path(), &s).unwrap();
    config_store::write_raw_to(&crate::paths::config_file(), &raw).unwrap();

    let report = prune_and_compare();
    assert!(report.pruned.is_empty());
    assert_eq!(report.remaining_overrides, 1);
    assert_eq!(
        json!(report.skipped),
        json!([{
            "path": THEME, "syncKey": THEME, "reason": "unsent_sync_edit"
        }])
    );
    assert_eq!(local().unwrap().0, json!({"general":{"theme":"system"}}));
    assert_eq!(json!(binding()), json!(s));
}

#[test]
fn pruning_active_and_paused_bindings_preserves_unsent_groups_and_acknowledged_clocks() {
    let _lock = process_env_lock();
    for paused in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let _target = pin_isolated_target(home.path());
        let dir = tempfile::tempdir().unwrap();
        let mut original = json!({
            "general":{"theme":"dark","alwaysOnTop":true},
            "sessionTitle":{"enabled":true}
        });
        let mut s = join(dir.path(), &mut original);
        s.paused = paused;
        if paused {
            s.override_base_version = 0;
        }
        let pi = "general.agentCollaborationStyles.pi";
        let codex = "general.agentCollaborationStyles.codex";
        s.optional.insert(fields::STYLE.into());
        s.optional.insert(fields::STYLES.into());
        for (key, value) in [
            (fields::STYLE, json!({"style":"autonomous","customText":""})),
            (pi, json!({"style":"custom","customText":"draft"})),
            (codex, Value::Null),
        ] {
            s.base.insert(
                key.into(),
                Base {
                    value,
                    ..Base::default()
                },
            );
        }
        s.base.get_mut(TITLE).unwrap().previous = Some(json!(false));
        store::write(&path(), &s).unwrap();
        let raw = json!({
            "general":{
                "theme":"system","alwaysOnTop":true,"quickReplies":[],
                "collaborationStyle":"aligned","collaborationStyleCustomText":"",
                "agentCollaborationStyles":{"pi":{},"codex":{"style":null}},
                "future":{"mode":"opaque"}
            },
            "sessionTitle":{"enabled":true}
        });
        config_store::write_raw_to(&crate::paths::config_file(), &raw).unwrap();
        let report = prune_and_compare();
        assert_eq!(report.remaining_overrides, 5);
        assert_eq!(report.pruned.len(), 4);
        assert_eq!(report.skipped.len(), 3);
        for key in [THEME, fields::STYLE, "general.collaborationStyleCustomText"] {
            let entry = report.skipped.iter().find(|e| e.path == key).unwrap();
            assert_eq!(entry.sync_key, fields::sync_key(key));
            assert_eq!(entry.reason, "unsent_sync_edit");
        }
        for key in [TITLE, "general.alwaysOnTop", pi, codex] {
            assert!(report.pruned.iter().any(|entry| entry.path == key));
        }
        let expected = json!({"general":{
            "theme":"system","quickReplies":[],
            "collaborationStyle":"aligned","collaborationStyleCustomText":"",
            "future":{"mode":"opaque"}
        }});
        assert_eq!(local().unwrap().0, expected);
        let after = binding();
        assert_eq!(after.override_base_version, 2);
        assert_eq!(after.paused, paused);
        assert_eq!(after.published, s.published);
        assert_eq!(after.written, s.written);
        for (key, base) in &after.base {
            assert_eq!(base.clock, s.base[key].clock);
            assert_eq!(base.previous, s.base[key].previous);
            if matches!(key.as_str(), TITLE | "general.alwaysOnTop") {
                assert_eq!(base.value, Value::Null);
            } else {
                assert_eq!(base.value, s.base[key].value);
            }
        }
        run_operation(if paused { "resume" } else { "check" });
        let synced = binding();
        assert_eq!(synced.published[THEME].value, "system");
        assert_eq!(synced.published[TITLE], s.published[TITLE]);
        assert_eq!(
            synced.published["general.alwaysOnTop"],
            s.published["general.alwaysOnTop"]
        );
        assert!(!synced.published.contains_key(codex));
        assert_eq!(synced.published[pi].value, Value::Null);
        assert_eq!(local().unwrap().0, expected);
    }
}

#[test]
fn pruning_a_redundant_style_leaf_keeps_the_unsent_composite_and_migrates_even_without_removals() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let mut s = join(dir.path(), &mut json!({}));
    s.optional.insert(fields::STYLE.into());
    s.base.insert(fields::STYLE.into(), Base::default());
    store::write(&path(), &s).unwrap();
    let raw =
        json!({"general":{"collaborationStyle":"aligned","collaborationStyleCustomText":"draft"}});
    config_store::write_raw_to(&crate::paths::config_file(), &raw).unwrap();
    let report = prune_and_compare();
    assert!(report.skipped.is_empty());
    assert_eq!(report.pruned.len(), 1);
    assert_eq!(report.pruned[0].path, fields::STYLE);
    assert_eq!(report.remaining_overrides, 1);
    assert_eq!(
        local().unwrap().0,
        json!({"general":{"collaborationStyleCustomText":"draft"}})
    );
    assert_eq!(binding().base[fields::STYLE].value, Value::Null);

    s.override_base_version = 0;
    s.base.get_mut(THEME).unwrap().value = json!("system");
    store::write(&path(), &s).unwrap();
    assert!(prune_and_compare().pruned.is_empty());
    assert_eq!(binding().override_base_version, 2);
    assert!(binding().base[THEME].value.is_null());
}

#[test]
fn pruning_without_a_binding_counts_lists_once_and_ignores_empty_objects() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let raw = json!({
        "general":{"theme":"system","quickReplies":[]},
        "agentTasks":{"terminal":"terminal-app"},
        "extension":{"list":[1,2],"child":{}}
    });
    config_store::write_raw_to(&crate::paths::config_file(), &raw).unwrap();
    let report = prune_and_compare();
    assert_eq!(report.remaining_overrides, 2);
    assert_eq!(report.pruned.len(), 2);
    assert!(report.skipped.is_empty());
    assert_eq!(
        local().unwrap().0,
        json!({
            "general":{"quickReplies":[]},
            "extension":{"list":[1,2],"child":{}}
        })
    );
    assert!(!path().exists());
}

#[test]
fn stale_undo_preserves_all_history_and_pinned_undo_never_publishes() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let mut raw = json!({"general":{"theme":"dark"},"sessionTitle":{"enabled":true},"future":1});
    let mut s = join(dir.path(), &mut raw);
    s.undo.insert(THEME.into(), Value::Null);
    s.undo.insert(TITLE.into(), Value::Null);
    store::write(&path(), &s).unwrap();
    config_store::write_raw_to(&crate::paths::config_file(), &raw).unwrap();
    let device_file = store::root(dir.path())
        .join("devices")
        .join(format!("{}.json", s.id));
    let snapshot = fs::read(&device_file).unwrap();
    let review = |s: &State, stale: bool| {
        let view = plan(
            &mut s.clone(),
            &raw,
            Request {
                op: "preview".into(),
                mode: "undo".into(),
                ..Request::default()
            },
        );
        let mut req = decisions(&view);
        req.mode = "undo".into();
        req.profile = Some(s.profile.clone());
        if stale {
            req.choices.get_mut(THEME).unwrap().token.clear();
        }
        req
    };
    let mut attempted = s.clone();
    let partial = plan(&mut attempted, &raw, review(&s, true));
    assert_eq!(partial.stale, vec![THEME]);
    assert!(partial.updates.contains_key(TITLE));
    assert_eq!(attempted.undo, s.undo);
    let response = handle(review(&s, true), false, |_| {}).unwrap();
    assert_eq!(response["stale"], json!([THEME]));
    assert_eq!(response["changed"], json!([]));
    assert_eq!(response["alias"], s.alias);
    assert_eq!(response["pending"], json!(s.pending));
    assert_eq!(binding().undo, s.undo);
    assert_eq!(json!(binding()), json!(s));
    assert_eq!(local().unwrap().0, raw);
    assert_eq!(fs::read(&device_file).unwrap(), snapshot);

    s.pins.extend([THEME.to_string(), TITLE.to_string()]);
    store::write(&path(), &s).unwrap();
    handle(review(&s, false), false, |_| {}).unwrap();
    let after = binding();
    assert_eq!(local().unwrap().0, json!({"future":1}));
    assert_eq!(after.published, s.published);
    assert_eq!(after.pins, s.pins);
    assert_eq!(after.undo[THEME], "dark");
    assert_eq!(after.undo[TITLE], true);
    assert_eq!(fs::read(&device_file).unwrap(), snapshot);
}

#[test]
fn pinned_undo_stays_local_after_a_newer_remote_edit() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let mut remote_raw = json!({"general":{"theme":"dark"}});
    let mut remote = join(dir.path(), &mut remote_raw);
    let mut raw = json!({});
    let mut s = join(dir.path(), &mut raw);
    assert_eq!(fields::get(&raw, THEME), "dark");
    assert_eq!(s.undo[THEME], Value::Null);
    let pin = theme_choice(&mut s, &raw, "pin");
    assert!(!plan(&mut s, &raw, pin).published);
    store::write(&path(), &s).unwrap();
    config_store::write_raw_to(&crate::paths::config_file(), &raw).unwrap();

    remote_raw["general"]["theme"] = json!("light");
    check(&mut remote, &mut remote_raw);
    run_operation("check");
    let pinned = binding();
    assert_eq!(pinned.seen[THEME][0].value, "light");
    assert_ne!(pinned.seen[THEME][0].clock, pinned.base[THEME].clock);
    assert_eq!(local().unwrap().0, raw);

    let preview = handle(
        Request {
            op: "preview".into(),
            mode: "undo".into(),
            ..Request::default()
        },
        false,
        |_| {},
    )
    .unwrap();
    let theme = &preview["rows"][0];
    assert_eq!(theme["key"], THEME);
    assert_eq!(theme["pinned"], true);
    assert_eq!(theme["action"], "take");
    let undo = serde_json::from_value(json!({
        "op":"apply", "mode":"undo", "profile":pinned.profile,
        "choices":{(THEME):{"token":theme["token"],"action":"take"}}
    }))
    .unwrap();
    let result = handle(undo, false, |_| {}).unwrap();
    assert_eq!(result["changed"], json!([THEME]));
    assert_eq!(result["stale"], json!([]));
    assert_eq!(local().unwrap().0, json!({}));
    let after = binding();
    assert!(after.pins.contains(THEME));
    assert_eq!(after.base[THEME].clock, pinned.base[THEME].clock);
    assert!(after.published.is_empty());
    assert_eq!(after.written, pinned.written);
    assert_eq!(
        store::load(&after).unwrap().heads[THEME],
        vec![remote.published[THEME].clone()]
    );
}

#[test]
fn v1_snapshots_exchange_concrete_defaults_and_resolve_a_concurrent_reset_as_null() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let mut legacy = store::connect(dir.path()).unwrap();
    store::create(&mut legacy).unwrap();
    let devices = store::root(dir.path()).join("devices");
    // v0.23.1 wrote effective concrete choices and used null for an explicit reset.
    let publish_v1 = |clock: &Clock, value: Value| {
        store::write(
            &devices.join(format!("{}.json", legacy.id)),
            &json!({
                "version":1, "profile":legacy.profile, "device":legacy.id, "alias":"Older device",
                "entries":{(THEME):{"clock":clock,"value":value,"author":"Older device","at":1}}
            }),
        )
        .unwrap();
    };
    let mut legacy_clock = Clock::from([(legacy.id.clone(), 1)]);
    publish_v1(&legacy_clock, json!("system"));
    let mut raw = json!({});
    let mut current = join(dir.path(), &mut raw);
    assert_eq!(raw, json!({"general":{"theme":"system"}}));
    assert!(current.published.is_empty());
    let current_file = devices.join(format!("{}.json", current.id));
    let read_v1 = || {
        let snapshot: Value = store::read(&current_file).unwrap();
        assert_eq!(snapshot["version"], 1);
        assert_eq!(snapshot["profile"], legacy.profile);
        let record = &snapshot["entries"][THEME];
        assert!(record.get("value").is_some());
        let clock: Clock = serde_json::from_value(record["clock"].clone()).unwrap();
        (clock, record["value"].clone())
    };

    let view = preview(&mut current, &raw);
    assert_eq!(row(&view, THEME).action, "same");
    let mut reset = decisions(&view);
    reset.choices.get_mut(THEME).unwrap().action = "reset".into();
    raw = plan(&mut current, &raw, reset).raw;
    assert_eq!(raw, json!({}));
    store::publish(&current).unwrap();
    let (clock, reset) = read_v1();
    assert_eq!(reset, Value::Null);
    assert_eq!(clock[&legacy.id], 1);
    assert_eq!(clock[&current.id], 1);

    legacy_clock = clock;
    legacy_clock.insert(legacy.id.clone(), 2);
    publish_v1(&legacy_clock, json!("dark"));
    check(&mut current, &mut raw);
    assert_eq!(fields::get(&raw, THEME), "dark");
    fields::apply_to_raw(&mut raw, THEME, &json!("system"));
    check(&mut current, &mut raw);
    let (clock, explicit) = read_v1();
    assert_eq!(explicit, "system");
    assert_eq!(clock[&current.id], 2);
    legacy_clock.insert(legacy.id.clone(), 3);
    publish_v1(&legacy_clock, Value::Null);

    let view = preview(&mut current, &raw);
    let theme = row(&view, THEME);
    assert!(theme.resolves);
    assert_eq!(theme.reason, "conflict");
    assert!(theme.candidates.iter().all(|c| c.effective == "system"));
    let mut req = decisions(&view);
    let choice = req.choices.get_mut(THEME).unwrap();
    choice.action = "take".into();
    choice.index = theme
        .candidates
        .iter()
        .position(|c| c.item.value.is_null())
        .unwrap();
    let result = plan(&mut current, &raw, req);
    assert!(result.published);
    assert_eq!(result.raw, json!({}));
    assert_eq!(result.updates[THEME], Value::Null);
    store::publish(&current).unwrap();
    let (clock, resolved) = read_v1();
    assert_eq!(resolved, Value::Null);
    assert_eq!(clock[&current.id], 3);
    assert_eq!(clock[&legacy.id], 3);
    assert_eq!(store::load(&current).unwrap().heads[THEME].len(), 1);
}

#[test]
fn taking_a_remote_reset_checks_effective_risk_and_preserves_unrelated_raw_data() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let mut a_raw = json!({"cursorDesktop":{"suppressBackgroundCompletionFollowUp":true}});
    let mut a = join(dir.path(), &mut a_raw);
    let mut b_raw = json!({"cursorDesktop":{"futureKey":true},"extension":{"list":[1]}});
    let b = join(dir.path(), &mut b_raw);
    config_store::write_raw_to(&crate::paths::config_file(), &b_raw).unwrap();
    store::write(&path(), &b).unwrap();
    fields::apply_to_raw(&mut a_raw, GUARD, &Value::Null);
    check(&mut a, &mut a_raw);
    run_operation("check");
    assert_eq!(local().unwrap().0, b_raw);
    let mut pending = binding();
    assert!(pending.pending.contains(GUARD));
    let view = preview(&mut pending, &b_raw);
    let guard = row(&view, GUARD);
    assert!(guard.candidates[0].item.value.is_null());
    assert_eq!(guard.candidates[0].effective, false);
    assert_eq!(guard.candidates[0].impact.confirm, Some("background"));
    assert_eq!(guard.reset_impact.confirm, Some("background"));
    let mut take = decisions(&view);
    take.profile = Some(pending.profile.clone());
    let choice = take.choices.get_mut(GUARD).unwrap();
    choice.action = "take".into();
    choice.confirm = true;
    handle(take, false, |_| {}).unwrap();
    assert_eq!(
        local().unwrap().0,
        json!({"cursorDesktop":{"futureKey":true},"extension":{"list":[1]}})
    );
    assert!(binding().published.is_empty());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let permissions = fs::metadata(crate::paths::config_file())
            .unwrap()
            .permissions();
        assert_eq!(permissions.mode() & 0o777, 0o600);
    }
}

#[test]
fn legacy_null_agent_style_records_canonicalize_to_inherited_and_reject_unknown_fields() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let key = format!("{}.pi", fields::STYLES);
    assert!(fields::supported(
        &key,
        &json!({"style":null,"customText":null})
    ));
    assert!(!fields::supported(
        &key,
        &json!({"style":null,"future":true})
    ));

    let dir = tempfile::tempdir().unwrap();
    let mut raw =
        json!({"general":{"agentCollaborationStyles":{"pi":{"style":"autonomous","future":1}}}});
    let mut s = store::connect(dir.path()).unwrap();
    s.optional.insert(fields::STYLES.into());
    store::create(&mut s).unwrap();
    let peer_id = uuid::Uuid::new_v4().to_string();
    let clock = BTreeMap::from([(peer_id.clone(), 1)]);
    store::write(
        &store::root(dir.path())
            .join("devices")
            .join(format!("{peer_id}.json")),
        &store::Snapshot {
            version: 1,
            profile: s.profile.clone(),
            device: peer_id,
            alias: "Legacy".into(),
            entries: BTreeMap::from([(
                key.clone(),
                engine::Record {
                    clock: clock.clone(),
                    value: json!({"style":null,"customText":null}),
                    author: "Legacy".into(),
                    at: 1,
                },
            )]),
        },
    )
    .unwrap();
    s.base.insert(
        key.clone(),
        engine::Base {
            clock: Clock::new(),
            value: json!({"style":"autonomous","customText":null}),
            previous: None,
        },
    );
    let view = preview(&mut s, &raw);
    let item = row(&view, &key);
    assert_eq!(item.action, "take");
    assert_eq!(item.reason, "remote");
    let result = plan(&mut s, &raw, decisions(&view));
    raw = result.raw;
    assert_eq!(
        raw,
        json!({"general":{"agentCollaborationStyles":{"pi":{"future":1}}}})
    );
    assert_eq!(s.base[&key].value, Value::Null);
}

#[test]
fn disappeared_undo_row_is_reported_stale_without_dropping_undo_history() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let mut raw = json!({"general":{"theme":"dark"},"sessionTitle":{"enabled":true}});
    let mut s = store::connect(dir.path()).unwrap();
    store::create(&mut s).unwrap();
    s.undo.insert(THEME.into(), Value::Null);
    s.undo.insert(TITLE.into(), json!(false));
    s.base.insert(
        THEME.into(),
        engine::Base {
            clock: Clock::new(),
            value: json!("dark"),
            previous: None,
        },
    );
    s.base.insert(
        TITLE.into(),
        engine::Base {
            clock: Clock::new(),
            value: json!(true),
            previous: None,
        },
    );
    store::write(&path(), &s).unwrap();
    config_store::write_raw_to(&crate::paths::config_file(), &raw).unwrap();

    let preview = handle(
        Request {
            op: "preview".into(),
            mode: "undo".into(),
            ..Request::default()
        },
        false,
        |_| {},
    )
    .unwrap();
    let choices: BTreeMap<String, Value> = preview["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["key"].as_str().unwrap().to_string(),
                json!({"token": row["token"], "action": "take"}),
            )
        })
        .collect();
    assert_eq!(choices.len(), 2);

    // Externally unset theme so it already matches its undo target before apply.
    raw["general"].as_object_mut().unwrap().remove("theme");
    raw.as_object_mut().unwrap().remove("general");
    config_store::write_raw_to(&crate::paths::config_file(), &raw).unwrap();

    let req: Request = serde_json::from_value(json!({
        "op": "apply",
        "mode": "undo",
        "profile": s.profile,
        "choices": choices,
    }))
    .unwrap();
    let response = handle(req, false, |_| {}).unwrap();
    assert_eq!(response["stale"], json!([THEME]));
    assert_eq!(response["changed"], json!([]));
    assert_eq!(binding().undo, s.undo);
    assert_eq!(local().unwrap().0, raw);
}

#[test]
fn restore_canonicalizes_legacy_null_agent_style_original_and_disconnects_cleanly() {
    let _lock = process_env_lock();
    let home = tempfile::tempdir().unwrap();
    let _target = pin_isolated_target(home.path());
    let dir = tempfile::tempdir().unwrap();
    let key = format!("{}.pi", fields::STYLES);
    let mut s = store::connect(dir.path()).unwrap();
    s.optional.insert(fields::STYLES.into());
    store::create(&mut s).unwrap();
    s.original
        .insert(key.clone(), json!({"style": null, "customText": null}));
    s.original.insert(THEME.into(), json!("light"));
    store::write(&path(), &s).unwrap();
    config_store::write_raw_to(
        &crate::paths::config_file(),
        &json!({"general":{"theme":"dark"}}),
    )
    .unwrap();

    let preview = handle(
        Request {
            op: "preview".into(),
            mode: "restore".into(),
            ..Request::default()
        },
        false,
        |_| {},
    )
    .unwrap();
    let rows = preview["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["key"], THEME);
    let req: Request = serde_json::from_value(json!({
        "op": "apply",
        "mode": "restore",
        "profile": s.profile,
        "choices": { (THEME): { "token": rows[0]["token"], "action": "take" } },
    }))
    .unwrap();
    let result = handle(req, false, |_| {}).unwrap();
    assert_eq!(result["connected"], false);
    assert_eq!(local().unwrap().0, json!({"general":{"theme":"light"}}));
}
