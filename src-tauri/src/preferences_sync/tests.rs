use super::*;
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
