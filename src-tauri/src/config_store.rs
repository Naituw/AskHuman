//! Edits change only explicit overrides. The complete, typed view is for validation and display.

use crate::agents::AgentKind;
use crate::config::{harden_dir, harden_file, AppConfig, SECRET_SPECS};
use crate::{file_lock::FileLock, paths, secrets};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{borrow::Cow, fs, io, path::Path, sync::LazyLock};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum ConfigPatchOp {
    Set { path: String, value: Value },
    Remove { path: String },
}

impl ConfigPatchOp {
    pub fn path(&self) -> &str {
        match self {
            Self::Set { path, .. } | Self::Remove { path } => path,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretOp {
    Unchanged,
    Set(String),
    Clear { strict: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretEdit {
    pub account: &'static str,
    pub op: SecretOp,
}

#[derive(Debug)]
pub struct EditOutcome {
    pub before: AppConfig,
    pub after: AppConfig,
    #[cfg(test)]
    pub before_raw: Value,
    #[cfg(test)]
    pub after_raw: Value,
    #[cfg(test)]
    pub wrote: bool,
}

pub fn complete_value(cfg: &AppConfig) -> Value {
    let mut value = serde_json::to_value(cfg.clone().for_display()).expect("AppConfig serializes");
    value["channels"]["popup"]["windowMode"] = json!(cfg.channels.popup.window_mode);
    let ios = &cfg.channels.ios;
    let fields = &mut value["channels"]["ios"];
    fields["mode"] = json!(ios.mode);
    fields["directHost"] = json!(ios.direct_host);
    fields["directPort"] = json!(ios.direct_port);
    fields["macIcon"] = json!(ios.mac_icon);
    fields["insecureLocal"] = json!(ios.insecure_local);
    value["general"]["agentCollaborationStyles"] = json!(cfg.general.agent_collaboration_styles);
    value["agentTasks"]["launchCommands"] = json!(cfg.agent_tasks.launch_commands);
    value
}

static DEFAULTS: LazyLock<Value> = LazyLock::new(|| AppConfig::default().to_complete_value());
const LAUNCH: &str = "agentTasks.launchCommands";
const TARGETS: &str = "agentCollaboration.targets";
const PAIRS: &str = "agentCollaboration.pairs";
const STYLES: &str = "general.agentCollaborationStyles";
const REPLIES: &str = "general.quickReplies";

pub fn get_path<'a>(raw: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(raw, |node, key| node.get(key))
}

fn at_or_below(path: &str, section: &str) -> bool {
    path == section
        || path
            .strip_prefix(section)
            .is_some_and(|tail| tail.starts_with('.'))
}

pub fn is_secret_path(path: &str) -> bool {
    SECRET_SPECS.iter().any(|spec| spec.account == path)
}

pub fn contains_secret_path(path: &str) -> bool {
    SECRET_SPECS
        .iter()
        .any(|spec| at_or_below(spec.account, path))
}

pub fn is_dedicated_settings_path(path: &str) -> bool {
    matches!(
        path,
        "general.collaborationStyle" | "general.collaborationStyleCustomText"
    ) || [STYLES, "sessionTitle", "agentCollaboration"]
        .iter()
        .any(|section| at_or_below(path, section))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathKind {
    FixedLeaf,
    DynamicLaunchCommand(AgentKind),
    DynamicCollabTarget(AgentKind),
    DynamicCollabPair(String),
    DynamicAgentStyleEntry(AgentKind),
    DynamicAgentStyleField {
        agent: AgentKind,
        field: &'static str,
    },
    Section,
}

pub fn classify_path(path: &str) -> Result<PathKind, String> {
    if let Some(value) = get_path(&DEFAULTS, path) {
        return Ok(if value.is_object() {
            PathKind::Section
        } else {
            PathKind::FixedLeaf
        });
    }

    let unknown = || format!("unknown config path: {path}");
    let parse = |key: &str| AgentKind::parse(key).ok_or_else(|| format!("invalid agent in {path}"));
    let (parent, key) = path.rsplit_once('.').ok_or_else(unknown)?;
    Ok(match parent {
        LAUNCH => PathKind::DynamicLaunchCommand(parse(key)?),
        TARGETS => PathKind::DynamicCollabTarget(parse(key)?),
        PAIRS => {
            let (from, to) = key
                .split_once("->")
                .ok_or_else(|| format!("invalid pair in {path}"))?;
            PathKind::DynamicCollabPair(format!(
                "{}->{}",
                parse(from)?.as_str(),
                parse(to)?.as_str()
            ))
        }
        STYLES => PathKind::DynamicAgentStyleEntry(parse(key)?),
        _ => {
            let (STYLES, agent) = parent.rsplit_once('.').ok_or_else(unknown)? else {
                return Err(unknown());
            };
            let field = match key {
                "style" => "style",
                "customText" => "customText",
                _ => return Err(unknown()),
            };
            PathKind::DynamicAgentStyleField {
                agent: parse(agent)?,
                field,
            }
        }
    })
}

impl PathKind {
    pub fn canonical_path(&self, path: &str) -> String {
        match self {
            Self::FixedLeaf | Self::Section => path.to_owned(),
            Self::DynamicLaunchCommand(agent) => format!("{LAUNCH}.{}", agent.as_str()),
            Self::DynamicCollabTarget(agent) => format!("{TARGETS}.{}", agent.as_str()),
            Self::DynamicCollabPair(pair) => format!("{PAIRS}.{pair}"),
            Self::DynamicAgentStyleEntry(agent) => format!("{STYLES}.{}", agent.as_str()),
            Self::DynamicAgentStyleField { agent, field } => {
                format!("{STYLES}.{}.{field}", agent.as_str())
            }
        }
    }
}

pub fn validate_leaf_op(
    op: &ConfigPatchOp,
    allow_section_remove: bool,
) -> Result<ConfigPatchOp, String> {
    let kind = classify_path(op.path())?;
    let path = kind.canonical_path(op.path());
    if kind == PathKind::Section
        && !(allow_section_remove && matches!(op, ConfigPatchOp::Remove { .. }))
    {
        return Err(format!("expected a config leaf, got section {path}"));
    }
    let ConfigPatchOp::Set { value, .. } = op else {
        return Ok(ConfigPatchOp::Remove { path });
    };
    if path == REPLIES && value.is_null() {
        return Ok(ConfigPatchOp::Remove { path });
    }

    match kind {
        // The compatibility decoder skips malformed launch commands and ignores unknown fields.
        PathKind::DynamicLaunchCommand(_) if !value.is_string() => {
            return Err(format!("{path} must be a string"));
        }
        PathKind::DynamicAgentStyleEntry(_) => {
            if !value.as_object().is_some_and(|entry| {
                entry
                    .keys()
                    .all(|k| matches!(k.as_str(), "style" | "customText"))
            }) {
                return Err(format!(
                    "{path} must be an object with only style and customText"
                ));
            }
        }
        _ if value.is_object() => return Err(format!("expected a scalar or list at {path}")),
        _ => {}
    }

    // Validate each assignment independently so a later op cannot hide an invalid one.
    let op = ConfigPatchOp::Set {
        path,
        value: value.clone(),
    };
    let mut probe = json!({});
    apply_patch_op(&mut probe, &op);
    serde_json::from_value::<AppConfig>(probe)
        .map_err(|e| format!("invalid value for {}: {e}", op.path()))?;
    Ok(op)
}

fn set_path(raw: &mut Value, path: &str, value: Value) {
    let mut parent = raw;
    let mut keys = path.split('.').peekable();
    while let Some(key) = keys.next() {
        if !parent.is_object() {
            *parent = json!({});
        }
        if keys.peek().is_none() {
            parent[key] = value;
            return;
        }
        parent = &mut parent[key];
    }
}

fn remove_path(raw: &mut Value, path: &str) -> bool {
    let Some(object) = raw.as_object_mut() else {
        return false;
    };
    let Some((key, rest)) = path.split_once('.') else {
        return object.remove(path).is_some();
    };
    let Some(child) = object.get_mut(key) else {
        return false;
    };
    if !remove_path(child, rest) {
        return false;
    }
    if child.as_object().is_some_and(|o| o.is_empty()) {
        object.remove(key);
    }
    true
}

fn canonical_pair(raw_key: &str) -> Option<String> {
    let (from, to) = raw_key.split_once("->")?;
    Some(format!(
        "{}->{}",
        AgentKind::parse(from)?.as_str(),
        AgentKind::parse(to)?.as_str()
    ))
}

fn dynamic_key_matches(kind: &PathKind, key: &str) -> bool {
    match kind {
        PathKind::DynamicLaunchCommand(agent) | PathKind::DynamicCollabTarget(agent) => {
            AgentKind::parse(key) == Some(*agent)
        }
        PathKind::DynamicCollabPair(pair) => canonical_pair(key).as_deref() == Some(pair.as_str()),
        _ => false,
    }
}

fn remove_equivalent_dynamic_keys(raw: &mut Value, path: &str) {
    let Ok(kind) = classify_path(path) else {
        return;
    };
    let map_path = match &kind {
        PathKind::DynamicLaunchCommand(_) => LAUNCH,
        PathKind::DynamicCollabTarget(_) => TARGETS,
        PathKind::DynamicCollabPair(_) => PAIRS,
        _ => return,
    };
    let stale: Vec<String> = get_path(raw, map_path)
        .and_then(Value::as_object)
        .map(|map| {
            map.keys()
                .filter(|key| dynamic_key_matches(&kind, key))
                .map(|key| format!("{map_path}.{key}"))
                .collect()
        })
        .unwrap_or_default();
    for key_path in stale {
        remove_path(raw, &key_path);
    }
}

pub fn apply_patch_op(raw: &mut Value, op: &ConfigPatchOp) {
    remove_equivalent_dynamic_keys(raw, op.path());
    match op {
        ConfigPatchOp::Set { path, value } => set_path(raw, path, value.clone()),
        ConfigPatchOp::Remove { path } => {
            remove_path(raw, path);
        }
    }
}

pub(crate) fn replace_section_raw(raw: &mut Value, path: &str, value: Value) {
    if value.as_object().is_some_and(|o| o.is_empty()) {
        remove_path(raw, path);
    } else {
        set_path(raw, path, value);
    }
}

fn parse_value_no_dup_keys(text: &str) -> Result<Value, String> {
    use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};

    struct UniqueKeys;

    impl<'de> DeserializeSeed<'de> for UniqueKeys {
        type Value = Value;

        fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
            deserializer.deserialize_any(self)
        }
    }

    impl<'de> Visitor<'de> for UniqueKeys {
        type Value = Value;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a JSON value with unique object keys")
        }

        fn visit_unit<E>(self) -> Result<Value, E> {
            Ok(Value::Null)
        }

        fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
            Ok(value.into())
        }

        fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
            Ok(value.into())
        }

        fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
            Ok(value.into())
        }

        fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
            Ok(value.into())
        }

        fn visit_str<E>(self, value: &str) -> Result<Value, E> {
            Ok(value.into())
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
            let mut values = Vec::new();
            while let Some(value) = seq.next_element_seed(UniqueKeys)? {
                values.push(value);
            }
            Ok(Value::Array(values))
        }

        fn visit_map<A: MapAccess<'de>>(self, mut object: A) -> Result<Value, A::Error> {
            let mut map = serde_json::Map::new();
            while let Some(key) = object.next_key::<String>()? {
                if map.contains_key(&key) {
                    return Err(de::Error::custom(format!("duplicate config key: {key}")));
                }
                map.insert(key, object.next_value_seed(UniqueKeys)?);
            }
            Ok(Value::Object(map))
        }
    }

    let mut parser = serde_json::Deserializer::from_str(text);
    let value = UniqueKeys
        .deserialize(&mut parser)
        .map_err(|e| e.to_string())?;
    parser.end().map_err(|e| e.to_string())?;
    Ok(value)
}

// Serde also accepts positional structs, but edits and redaction address fields by name.
fn validate_known_sections_are_objects(raw: &Value) -> Result<(), String> {
    fn walk(
        object: &serde_json::Map<String, Value>,
        schema: &Value,
        path: &str,
    ) -> Result<(), String> {
        for (key, child) in object {
            let schema_child = &schema[key];
            if child.is_null() || (path != STYLES && !schema_child.is_object()) {
                continue;
            }
            let child_path = if path.is_empty() {
                key.clone()
            } else {
                format!("{path}.{key}")
            };
            let section = child
                .as_object()
                .ok_or_else(|| format!("config section {child_path} must be a JSON object"))?;
            walk(section, schema_child, &child_path)?;
        }
        Ok(())
    }

    let root = raw.as_object().ok_or("config root must be a JSON object")?;
    walk(root, &DEFAULTS, "")
}

pub fn parse_raw_strict(text: &str) -> io::Result<Value> {
    let invalid = |message| io::Error::new(io::ErrorKind::InvalidData, message);
    let raw = parse_value_no_dup_keys(text).map_err(invalid)?;
    validate_known_sections_are_objects(&raw).map_err(invalid)?;
    Ok(raw)
}

pub fn read_raw_strict_at(path: &Path) -> io::Result<Value> {
    let text = match fs::read_to_string(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(json!({})),
        result => result?,
    };
    parse_raw_strict(&text)
}

pub fn read_raw_strict_primary() -> io::Result<Value> {
    let primary = paths::config_file();
    if primary.try_exists()? || crate::dev_instance::is_dev_instance() {
        read_raw_strict_at(&primary)
    } else {
        read_raw_strict_at(&paths::legacy_config_file())
    }
}

pub fn decode_strict(raw: &Value) -> Result<AppConfig, String> {
    let mut cfg: AppConfig = serde_json::from_value(raw.clone()).map_err(|e| e.to_string())?;
    cfg.agent_collaboration = cfg.agent_collaboration.sanitize();
    Ok(cfg)
}

pub fn write_raw_to(path: &Path, raw: &Value) -> io::Result<()> {
    crate::development::routing::require_config_writes().map_err(io::Error::other)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
        harden_dir(dir);
    }
    let json = serde_json::to_string_pretty(raw)?;
    let tmp = path.with_extension(format!("json.tmp-{}", uuid::Uuid::new_v4()));
    let result = fs::write(&tmp, json).and_then(|()| {
        harden_file(&tmp);
        fs::rename(&tmp, path)
    });
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    harden_file(path);
    Ok(())
}

fn apply_secret(raw: &mut Value, edit: &SecretEdit) -> Result<bool, String> {
    apply_secret_with(
        raw,
        edit,
        secrets::set,
        secrets::delete,
        secrets::writes_disabled(),
    )
}

fn apply_secret_with(
    raw: &mut Value,
    edit: &SecretEdit,
    set_secret: impl FnOnce(&str, &str) -> Result<(), secrets::Unavailable>,
    delete_secret: impl FnOnce(&str) -> Result<(), secrets::Unavailable>,
    writes_disabled: bool,
) -> Result<bool, String> {
    let account = edit.account;
    match &edit.op {
        SecretOp::Unchanged => return Ok(false),
        SecretOp::Set(value) if value.is_empty() => {
            remove_path(raw, account);
            return Ok(false);
        }
        SecretOp::Set(value) => {
            if set_secret(account, value).is_err() {
                set_path(raw, account, Value::String(value.clone()));
                return Ok(false);
            }
        }
        SecretOp::Clear { strict } => {
            if delete_secret(account).is_err()
                && *strict
                && !writes_disabled
                && get_path(raw, account)
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
            {
                return Err(format!(
                    "failed to clear credential {account} from keychain"
                ));
            }
        }
    }
    // Even a keychain-only change must reach the file watcher.
    remove_path(raw, account);
    Ok(true)
}

fn edit_locked<Ops: AsRef<[ConfigPatchOp]>>(
    path: &Path,
    use_legacy_fallback: bool,
    create_if_missing: bool,
    build_ops: impl FnOnce(&AppConfig) -> Ops,
    secrets: &[SecretEdit],
    allow_section_remove: bool,
    pre_commit: impl FnOnce(&AppConfig, &AppConfig) -> Result<(), String>,
) -> Result<EditOutcome, String> {
    crate::development::routing::require_config_writes()?;
    let before_raw = if use_legacy_fallback {
        read_raw_strict_primary()
    } else {
        read_raw_strict_at(path)
    }
    .map_err(|e| e.to_string())?;
    let before = decode_strict(&before_raw)?;
    let mut after_raw = before_raw.clone();
    for op in build_ops(&before).as_ref() {
        let op = validate_leaf_op(op, allow_section_remove)?;
        if is_secret_path(op.path()) {
            return Err(format!("{} requires a secret edit", op.path()));
        }
        apply_patch_op(&mut after_raw, &op);
    }
    for edit in secrets {
        if !is_secret_path(edit.account) {
            return Err(format!("unknown secret account: {}", edit.account));
        }
    }
    let provisional = decode_strict(&after_raw)?;
    pre_commit(&before, &provisional)?;

    let mut force_write = false;
    let mut secrets_mutated = false;
    for edit in secrets {
        if edit.op != SecretOp::Unchanged {
            secrets_mutated = true;
        }
        force_write |= apply_secret(&mut after_raw, edit)?;
    }
    let after = if !secrets_mutated {
        provisional
    } else {
        decode_strict(&after_raw)?
    };
    let wrote = after_raw != before_raw || force_write || (create_if_missing && !path.exists());
    if wrote {
        write_raw_to(path, &after_raw).map_err(|e| e.to_string())?;
    }
    Ok(EditOutcome {
        before,
        after,
        #[cfg(test)]
        before_raw,
        #[cfg(test)]
        after_raw,
        #[cfg(test)]
        wrote,
    })
}

/// Derive the implicit repair from each snapshot so a concurrent disable stays unpinned.
pub(crate) fn settings_ops<'a>(
    before: &AppConfig,
    ops: &'a [ConfigPatchOp],
) -> Cow<'a, [ConfigPatchOp]> {
    let mut enabled = before.agent_tasks.enabled;
    for op in ops {
        match op.path() {
            "general" | "general.daemonLifecycle" => return Cow::Borrowed(ops),
            "agentTasks" | "agentTasks.enabled" => {
                enabled = matches!(op, ConfigPatchOp::Set { value, .. } if value == true);
            }
            _ => {}
        }
    }
    let mut ops = Cow::Borrowed(ops);
    if enabled && before.general.daemon_lifecycle != crate::config::DaemonLifecycleMode::KeepAlive {
        ops.to_mut().push(ConfigPatchOp::Set {
            path: "general.daemonLifecycle".into(),
            value: json!("keepalive"),
        });
    }
    ops
}

pub fn validate_task_lifecycle(after: &AppConfig) -> Result<(), String> {
    if after.agent_tasks.enabled
        && after.general.daemon_lifecycle != crate::config::DaemonLifecycleMode::KeepAlive
    {
        return Err("agentTasks.enabled requires general.daemonLifecycle = keepalive".into());
    }
    Ok(())
}

/// Side-effect-free validation of proposed ops against the current disk configuration
/// before starting the daemon or triggering one-time sync base migration.
pub fn preflight_ops(
    ops: &[ConfigPatchOp],
    allow_section_remove: bool,
    check: impl FnOnce(&AppConfig, &AppConfig) -> Result<(), String>,
) -> Result<(AppConfig, AppConfig), String> {
    preflight_ops_with(|_| ops, allow_section_remove, check)
}

pub(crate) fn preflight_ops_with<Ops: AsRef<[ConfigPatchOp]>>(
    build_ops: impl FnOnce(&AppConfig) -> Ops,
    allow_section_remove: bool,
    check: impl FnOnce(&AppConfig, &AppConfig) -> Result<(), String>,
) -> Result<(AppConfig, AppConfig), String> {
    crate::development::routing::require_config_writes()?;
    let before_raw = read_raw_strict_primary().map_err(|e| e.to_string())?;
    let before = decode_strict(&before_raw)?;
    let mut after_raw = before_raw;
    for op in build_ops(&before).as_ref() {
        let op = validate_leaf_op(op, allow_section_remove)?;
        if is_secret_path(op.path()) {
            return Err(format!("{} requires a secret edit", op.path()));
        }
        apply_patch_op(&mut after_raw, &op);
    }
    let provisional = decode_strict(&after_raw)?;
    check(&before, &provisional)?;
    Ok((before, provisional))
}

/// Callers that already own config.lock can derive and apply patches in a single read/decode pass.
pub(crate) fn edit_raw_locked_with<Ops: AsRef<[ConfigPatchOp]>>(
    path: &Path,
    use_legacy_fallback: bool,
    create_if_missing: bool,
    build_ops: impl FnOnce(&AppConfig) -> Ops,
    secrets: &[SecretEdit],
    allow_section_remove: bool,
    pre_commit: impl FnOnce(&AppConfig, &AppConfig) -> Result<(), String>,
) -> Result<EditOutcome, String> {
    edit_locked(
        path,
        use_legacy_fallback,
        create_if_missing,
        build_ops,
        secrets,
        allow_section_remove,
        pre_commit,
    )
}

/// Callers that already own config.lock can include their edit in a larger transaction.
pub fn edit_raw_locked(
    path: &Path,
    use_legacy_fallback: bool,
    create_if_missing: bool,
    ops: &[ConfigPatchOp],
    secrets: &[SecretEdit],
    allow_section_remove: bool,
    pre_commit: impl FnOnce(&AppConfig, &AppConfig) -> Result<(), String>,
) -> Result<EditOutcome, String> {
    edit_raw_locked_with(
        path,
        use_legacy_fallback,
        create_if_missing,
        |_| ops,
        secrets,
        allow_section_remove,
        pre_commit,
    )
}

/// Derive patches from the latest configuration while holding the same lock as the write.
pub(crate) fn edit_raw_with<Ops: AsRef<[ConfigPatchOp]>>(
    build_ops: impl FnOnce(&AppConfig) -> Ops,
    secrets: &[SecretEdit],
    allow_section_remove: bool,
    pre_commit: impl FnOnce(&AppConfig, &AppConfig) -> Result<(), String>,
) -> Result<EditOutcome, String> {
    crate::preferences_sync::ensure_override_base_migrated()?;
    let path = paths::config_file();
    let _lock = FileLock::exclusive(&path.with_extension("lock")).map_err(|e| e.to_string())?;
    edit_locked(
        &path,
        true,
        false,
        build_ops,
        secrets,
        allow_section_remove,
        pre_commit,
    )
}

pub fn edit_raw(
    ops: &[ConfigPatchOp],
    secrets: &[SecretEdit],
    allow_section_remove: bool,
    pre_commit: impl FnOnce(&AppConfig, &AppConfig) -> Result<(), String>,
) -> Result<EditOutcome, String> {
    edit_raw_with(|_| ops, secrets, allow_section_remove, pre_commit)
}

pub fn edit_raw_at(
    path: &Path,
    create_if_missing: bool,
    ops: &[ConfigPatchOp],
    secrets: &[SecretEdit],
    allow_section_remove: bool,
    pre_commit: impl FnOnce(&AppConfig, &AppConfig) -> Result<(), String>,
) -> Result<EditOutcome, String> {
    let _lock = FileLock::exclusive(&path.with_extension("lock")).map_err(|e| e.to_string())?;
    edit_raw_locked(
        path,
        false,
        create_if_missing,
        ops,
        secrets,
        allow_section_remove,
        pre_commit,
    )
}

#[derive(Debug, Clone, PartialEq)]
pub struct PruneCandidate {
    pub path: String,
    pub value: Value,
}

pub fn plan_prune(raw: &Value) -> Result<Vec<PruneCandidate>, String> {
    let complete = decode_strict(raw)?.to_complete_value();
    let mut result = Vec::new();
    collect_prunable("", raw, &DEFAULTS, &complete, &mut result);
    Ok(result)
}

fn collect_prunable(
    path: &str,
    raw: &Value,
    default: &Value,
    complete: &Value,
    result: &mut Vec<PruneCandidate>,
) {
    if let Some(object) = raw.as_object().filter(|o| !o.is_empty()) {
        for (key, child) in object {
            let child_path = if path.is_empty() {
                key.clone()
            } else {
                format!("{path}.{key}")
            };
            if path == STYLES {
                if AgentKind::parse(key).is_some() && is_empty_style(child) {
                    result.push(PruneCandidate {
                        path: child_path,
                        value: child.clone(),
                    });
                }
            } else if let Some(schema) = default.get(key) {
                // Other dynamic maps have an empty schema. Every explicit entry survives.
                collect_prunable(&child_path, child, schema, &complete[key], result);
            }
        }
        return;
    }

    let prune = match path {
        "" => false,
        REPLIES => raw.is_null(),
        _ if is_secret_path(path) => raw.is_null() || raw == "",
        "general.historyLimit"
        | "channels.autoActivation"
        | "sessionTitle.enabled"
        | "agentCollaboration.enabled" => raw.is_null() || raw == default,
        _ if default.is_object() => raw.is_object(),
        _ => complete == default,
    };
    if prune {
        result.push(PruneCandidate {
            path: path.to_owned(),
            value: raw.clone(),
        });
    }
}

fn is_empty_style(entry: &Value) -> bool {
    entry.as_object().is_some_and(|fields| {
        fields
            .iter()
            .all(|(key, value)| matches!(key.as_str(), "style" | "customText") && value.is_null())
    })
}

pub fn apply_prune_paths(raw: &mut Value, paths: &[String]) {
    for path in paths {
        remove_path(raw, path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn unavailable_keychain_allows_clearing_only_plaintext_or_best_effort() {
        let account = secrets::ACCOUNT_IOS_BROKER_PASSWORD;
        let apply = |raw: &mut Value, op| {
            apply_secret_with(
                raw,
                &SecretEdit { account, op },
                |_, _| Err(secrets::Unavailable),
                |_| Err(secrets::Unavailable),
                false,
            )
        };
        let mut raw = json!({});
        let strict = SecretOp::Clear { strict: true };
        assert_eq!(apply(&mut raw, SecretOp::Set("fixture".into())), Ok(false));
        assert_eq!(get_path(&raw, account), Some(&json!("fixture")));
        assert_eq!(apply(&mut raw, strict.clone()), Ok(true));
        assert_eq!(raw, json!({}));

        for original in [json!({}), json!({"channels":{"ios":{"password":""}}})] {
            let mut raw = original.clone();
            assert_eq!(
                apply(&mut raw, strict.clone()),
                Err(format!(
                    "failed to clear credential {account} from keychain"
                ))
            );
            assert_eq!(raw, original);
            assert_eq!(apply(&mut raw, SecretOp::Clear { strict: false }), Ok(true));
            assert_eq!(raw, json!({}));
        }
    }

    fn set(path: &str, value: Value) -> ConfigPatchOp {
        ConfigPatchOp::Set {
            path: path.into(),
            value,
        }
    }

    fn remove(path: &str) -> ConfigPatchOp {
        ConfigPatchOp::Remove { path: path.into() }
    }

    #[test]
    fn complete_schema_includes_all_sections_and_skipped_defaults() {
        let cfg = AppConfig::default();
        let disk = json!(cfg);
        let view = cfg.to_complete_value();
        let sections = [
            "codexDesktop",
            "cursorDesktop",
            "antigravityDesktop",
            "dshHost",
            "general",
            "channels",
            "agentTasks",
            "permissions",
            "experimental",
            "todoSync",
            "sessionTitle",
            "agentCollaboration",
        ];
        assert_eq!(view.as_object().unwrap().len(), sections.len());
        for section in sections {
            assert!(view[section].is_object(), "{section}");
        }
        for (key, value) in [
            ("channels.popup.windowMode", json!("merged")),
            ("channels.ios.mode", json!("broker")),
            ("channels.ios.directHost", json!("")),
            ("channels.ios.directPort", json!(0)),
            ("channels.ios.macIcon", json!("")),
            ("channels.ios.insecureLocal", json!(false)),
            (STYLES, json!({})),
            (LAUNCH, json!({})),
            ("general.historyLimit", json!(2000)),
            ("channels.autoActivation", json!(true)),
            ("sessionTitle.enabled", json!(true)),
            ("agentCollaboration.enabled", json!(true)),
        ] {
            assert!(get_path(&disk, key).is_none(), "{key}");
            assert_eq!(get_path(&view, key), Some(&value), "{key}");
        }
        let cfg = decode_strict(&json!({
            "channels": {"ios":{"mode":"direct","directPort":123,"insecureLocal":true}},
            "agentTasks":{"launchCommands":{"pi":"pi --help"}}
        }))
        .unwrap();
        let view = cfg.to_complete_value();
        assert_eq!(view["channels"]["ios"]["mode"], "direct");
        assert_eq!(view["channels"]["ios"]["directPort"], 123);
        assert_eq!(view["channels"]["ios"]["insecureLocal"], true);
        assert_eq!(view["agentTasks"]["launchCommands"]["pi"], "pi --help");
    }

    #[test]
    fn secret_and_dedicated_paths_respect_segment_boundaries() {
        for spec in SECRET_SPECS {
            assert!(is_secret_path(spec.account));
            assert!(contains_secret_path(spec.account));
            let channel = spec.account.rsplit_once('.').unwrap().0;
            assert!(!is_secret_path(channel));
            assert!(contains_secret_path(channel));
        }
        assert!(contains_secret_path("channels"));
        for path in [
            "channels.ios.host",
            "channels.io",
            "channels.popup",
            "general",
            "channels.ios.password.extra",
        ] {
            assert!(!contains_secret_path(path));
        }
        for path in [
            "general.collaborationStyle",
            "general.collaborationStyleCustomText",
            STYLES,
            "general.agentCollaborationStyles.pi.style",
            "sessionTitle",
            "sessionTitle.perAgent.pi",
            "agentCollaboration",
            "agentCollaboration.pairs.pi->claude",
        ] {
            assert!(is_dedicated_settings_path(path), "{path}");
        }
        for path in [
            "general",
            "general.theme",
            "sessionTitleExtra",
            "agentCollaborationStyles",
            LAUNCH,
        ] {
            assert!(!is_dedicated_settings_path(path), "{path}");
        }
    }

    #[test]
    fn patch_validation_canonicalizes_dynamic_keys_and_normalizes_replies() {
        for (path, canonical, value) in [
            (
                "agentTasks.launchCommands.Pi",
                "agentTasks.launchCommands.pi",
                json!("pi"),
            ),
            (
                "agentCollaboration.targets.CLAUDE",
                "agentCollaboration.targets.claude",
                json!("ask"),
            ),
            (
                "agentCollaboration.pairs. Pi ->Codex",
                "agentCollaboration.pairs.pi->codex",
                json!("deny"),
            ),
            (
                "general.agentCollaborationStyles.Pi",
                "general.agentCollaborationStyles.pi",
                json!({"customText":"draft","style":null}),
            ),
            (
                "general.agentCollaborationStyles.Pi.style",
                "general.agentCollaborationStyles.pi.style",
                json!("autonomous"),
            ),
            (
                "general.agentCollaborationStyles.PI.customText",
                "general.agentCollaborationStyles.pi.customText",
                Value::Null,
            ),
            (REPLIES, REPLIES, json!(["one", "two"])),
            (
                "channels.ios.macIcon",
                "channels.ios.macIcon",
                json!("mac-mini"),
            ),
        ] {
            let op = set(path, value.clone());
            assert_eq!(validate_leaf_op(&op, false).unwrap(), set(canonical, value));
            assert_eq!(
                validate_leaf_op(&remove(path), false).unwrap(),
                remove(canonical)
            );
        }
        assert_eq!(
            validate_leaf_op(&set(REPLIES, Value::Null), false).unwrap(),
            remove(REPLIES)
        );
        assert_eq!(
            json!(remove("general.theme")),
            json!({"op":"remove","path":"general.theme"})
        );
        assert_eq!(
            serde_json::from_value::<ConfigPatchOp>(json!({"op":"set","path":REPLIES,"value":[]}))
                .unwrap(),
            set(REPLIES, json!([]))
        );
    }

    #[test]
    fn validation_rejects_unknown_paths_invalid_types_and_section_writes() {
        for key in [
            "",
            "general.notKnown",
            "channels.ios.password.other",
            "general.theme.foo",
            "agentTasks.launchCommands.invalid",
            "agentCollaboration.targets.unknown",
            "agentCollaboration.pairs.pi",
            "agentCollaboration.pairs.pi->unknown",
            "agentCollaboration.pairs.pi->dsh->codex",
            "general.agentCollaborationStyles.unknown",
            "general.agentCollaborationStyles.pi.extra",
            "general.agentCollaborationStyles.pi.style.deep",
        ] {
            assert!(validate_leaf_op(&remove(key), true).is_err(), "{key}");
        }
        for key in ["channels", "channels.ios", LAUNCH, TARGETS, PAIRS, STYLES] {
            assert!(validate_leaf_op(&set(key, json!({})), true).is_err());
            assert!(validate_leaf_op(&remove(key), false).is_err());
            assert_eq!(validate_leaf_op(&remove(key), true).unwrap(), remove(key));
        }
        for (key, value) in [
            ("general.theme", json!("invalid")),
            ("channels.ios.directPort", json!(65536)),
            ("general.historyLimit", json!(-1)),
            (REPLIES, json!(["one", 2])),
            (REPLIES, json!("reply")),
            ("agentTasks.launchCommands.pi", json!(12)),
            ("agentCollaboration.targets.pi", json!("maybe")),
            ("agentCollaboration.pairs.pi->dsh", Value::Null),
            ("general.agentCollaborationStyles.pi", json!([])),
            (
                "general.agentCollaborationStyles.pi",
                json!({"future":null}),
            ),
            (
                "general.agentCollaborationStyles.pi",
                json!({"style":"other"}),
            ),
            (
                "general.agentCollaborationStyles.pi.style",
                json!("invalid"),
            ),
            (
                "general.agentCollaborationStyles.pi.customText",
                json!(false),
            ),
        ] {
            assert!(validate_leaf_op(&set(key, value), false).is_err(), "{key}");
        }
    }

    #[test]
    fn patches_preserve_unknown_siblings_empty_lists_and_explicit_defaults() {
        let mut raw = json!({
            "unknown": {"future": {}},
            "general": {"quickReplies":[],"historyLimit":2000,"future":null},
            "agentCollaboration": {"targets":{"pi":"ask"}, "pairs":{"pi->codex":"ask"}},
            "channels":{"future":true,"ios":{"future":{"deep":0}}}
        });
        let original = raw.clone();
        for (key, value) in [
            ("channels.ios.mode", json!("direct")),
            ("agentTasks.launchCommands.pi", json!("pi")),
            (
                "general.agentCollaborationStyles.pi.customText",
                json!("draft"),
            ),
            ("agentCollaboration.pairs.codex->pi", json!("allow")),
        ] {
            apply_patch_op(&mut raw, &set(key, value.clone()));
            assert_eq!(get_path(&raw, key), Some(&value));
            apply_patch_op(&mut raw, &remove(key));
            assert_eq!(raw, original);
        }
        let mut empty = json!({});
        replace_section_raw(&mut empty, "channels.telegram", json!({"enabled":false}));
        assert_eq!(empty, json!({"channels":{"telegram":{"enabled":false}}}));
        replace_section_raw(&mut empty, "channels.telegram", json!({}));
        assert_eq!(empty, json!({}));
    }

    #[test]
    fn strict_read_rejects_duplicate_keys_and_positional_sections() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.json");
        for (text, message) in [
            (
                r#"{"general":{},"general":{}}"#,
                "duplicate config key: general",
            ),
            (
                r#"{"general":{"theme":"dark","theme":"light"}}"#,
                "duplicate config key: theme",
            ),
            (
                r#"{"future":[{"x":1,"\u0078":2}]}"#,
                "duplicate config key: x",
            ),
            (
                r#"{"channels":{"telegram":[true,"secret","123","https://api.telegram.org"]}}"#,
                "config section channels.telegram must be a JSON object",
            ),
            (
                r#"{"general":[]}"#,
                "config section general must be a JSON object",
            ),
            (
                r#"{"general":{"agentCollaborationStyles":{"pi":["aligned","draft"]}}}"#,
                "config section general.agentCollaborationStyles.pi must be a JSON object",
            ),
            (
                r#"{"agentTasks":{"launchCommands":false}}"#,
                "config section agentTasks.launchCommands must be a JSON object",
            ),
        ] {
            fs::write(&path, text).unwrap();
            let error = read_raw_strict_at(&path).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.to_string().starts_with(message), "{error}");
        }
    }

    #[test]
    fn strict_parse_preserves_lists_nulls_and_unknown_sections() {
        let raw = json!({
            "general":{"quickReplies":["yes"],"agentCollaborationStyles":{"pi":null}},
            "channels":{"telegram":null,"future":[{"enabled":true},null,-1,2.5,u64::MAX]},
            "future":[{"a":"one"},{"a":"two"}]
        });
        assert_eq!(parse_raw_strict(&raw.to_string()).unwrap(), raw);
        assert!(parse_raw_strict("{} {}").is_err());
    }

    #[test]
    fn strict_read_and_edit_reject_corrupt_files_without_rewriting() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.json");
        assert_eq!(read_raw_strict_at(&path).unwrap(), json!({}));
        for invalid in [b"{".as_slice(), b"[]", b"null", b"7", b"\xff"] {
            fs::write(&path, invalid).unwrap();
            assert_eq!(
                read_raw_strict_at(&path).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert!(edit_raw_at(
                &path,
                true,
                &[remove("general.theme")],
                &[],
                false,
                |_, _| panic!()
            )
            .is_err());
            assert_eq!(fs::read(&path).unwrap(), invalid);
        }
        let invalid = json!({"general":{"theme":"invalid"}});
        write_raw_to(&path, &invalid).unwrap();
        assert!(edit_raw_at(
            &path,
            false,
            &[remove("general.theme")],
            &[],
            false,
            |_, _| panic!()
        )
        .is_err());
        assert_eq!(read_raw_strict_at(&path).unwrap(), invalid);
    }

    #[test]
    fn edits_create_only_on_request_and_keep_sanitization_in_memory() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.json");
        let edit = |create, ops: &[ConfigPatchOp]| {
            edit_raw_at(&path, create, ops, &[], false, |_, _| Ok(())).unwrap()
        };
        assert!(!edit(false, &[]).wrote);
        assert!(!path.exists());
        assert!(edit(true, &[]).wrote);
        assert!(!edit(true, &[]).wrote);
        let raw =
            json!({"agentCollaboration":{"maxDepth":99,"targets":{"future":"ask"}},"future":{}});
        write_raw_to(&path, &raw).unwrap();
        let op = set("general.historyLimit", json!(2000));
        let result = edit(false, std::slice::from_ref(&op));
        assert!(result.wrote);
        assert_eq!(result.before_raw, raw);
        assert_eq!(result.before.agent_collaboration.max_depth, 16);
        assert!(result.before.agent_collaboration.targets.is_empty());
        assert_eq!(result.after.general.history_limit, Some(2000));
        assert_eq!(
            result.after_raw["agentCollaboration"],
            raw["agentCollaboration"]
        );
        assert_eq!(result.after_raw["future"], json!({}));
        assert_eq!(read_raw_strict_at(&path).unwrap(), result.after_raw);
        assert!(!edit(false, &[op]).wrote);
    }

    #[cfg(unix)]
    #[test]
    fn validation_and_pre_commit_precede_secret_changes_and_writes() {
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "validation_and_pre_commit_precede_secret_changes_and_writes",
            );
        }
        assert!(secrets::writes_disabled());
        let path = paths::config_file();
        let raw = json!({"general":{"language":"en"}, "channels":{"ios":{"password":"old"}}});
        write_raw_to(&path, &raw).unwrap();
        let credential = |op| SecretEdit {
            account: secrets::ACCOUNT_IOS_BROKER_PASSWORD,
            op,
        };
        let replacement = [credential(SecretOp::Set("new".into()))];
        let invalid = [
            set("agentTasks.launchCommands.pi", json!(123)),
            remove("agentTasks.launchCommands.pi"),
        ];
        assert!(edit_raw(&invalid, &replacement, false, |_, _| panic!()).is_err());
        assert!(edit_raw(
            &[set(secrets::ACCOUNT_IOS_BROKER_PASSWORD, json!("x"))],
            &[],
            false,
            |_, _| panic!()
        )
        .is_err());
        let ops = [set("general.language", json!("zh"))];
        let error = edit_raw(&ops, &replacement, false, |before, after| {
            assert_eq!(before.general.language, "en");
            assert_eq!(after.general.language, "zh");
            assert_eq!(after.channels.ios.password, "old");
            assert!(FileLock::try_exclusive(&path.with_extension("lock"))
                .unwrap()
                .is_none());
            Err("rejected".into())
        })
        .unwrap_err();
        assert_eq!(error, "rejected");
        assert_eq!(read_raw_strict_at(&path).unwrap(), raw);
        let apply = |op| edit_raw(&[], &[credential(op)], false, |_, _| Ok(())).unwrap();
        assert!(!apply(SecretOp::Unchanged).wrote);
        assert_eq!(
            apply(SecretOp::Set("new".into()))
                .after
                .channels
                .ios
                .password,
            "new"
        );
        assert_eq!(
            apply(SecretOp::Set(String::new())).after_raw,
            json!({"general":{"language":"en"}})
        );
        assert!(!apply(SecretOp::Set(String::new())).wrote);
        assert!(apply(SecretOp::Clear { strict: true }).wrote);
        assert!(apply(SecretOp::Clear { strict: false }).wrote);
    }

    fn prune(mut raw: Value) -> Value {
        let candidates = plan_prune(&raw).unwrap();
        for candidate in &candidates {
            assert_eq!(get_path(&raw, &candidate.path), Some(&candidate.value));
        }
        let paths = candidates.into_iter().map(|c| c.path).collect::<Vec<_>>();
        apply_prune_paths(&mut raw, &paths);
        assert!(plan_prune(&raw).unwrap().is_empty());
        raw
    }

    #[test]
    fn prune_removes_complete_defaults_legacy_aliases_and_empty_containers() {
        assert_eq!(prune(AppConfig::default().to_complete_value()), json!({}));
        assert_eq!(
            prune(json!({
                "agentTasks":{"terminal":"terminal-app","launchCommands":{}},
                "general":{"historyLimit":null,"quickReplies":null,"agentCollaborationStyles":{
                    "claude":{},"pi":{"customText":null},"codex":{"style":null,"customText":null}
                }},
                "channels":{"autoActivation":null,"ios":{"password":null},"telegram":{"botToken":""}},
                "sessionTitle":{"enabled":null,"perAgent":{}},
                "agentCollaboration":{"enabled":null,"targets":{},"pairs":{}},
                "experimental":{}
            })),
            json!({})
        );
        assert_eq!(prune(json!({"general":{}})), json!({}));
    }

    #[test]
    fn prune_keeps_explicit_lists_rules_drafts_and_unknown_fields() {
        let keep = json!({
            "future":{}, "general.theme": "system",
            "general":{"quickReplies":[],"historyLimit":200,"future":null,
                "agentCollaborationStyles":{
                    "codex":{"style":null,"customText":"draft"},
                    "claude":{"style":"aligned"},
                    "pi":{"customText":""},
                    "dsh":{"future":null,"style":null},
                    "future":{}
                }},
            "channels":{"autoActivation":false,"ios":{"password":"stored","future":{}}},
            "agentTasks":{"launchCommands":{"pi":"pi","future":false}},
            "sessionTitle":{"enabled":false},
            "agentCollaboration":{"enabled":false,"maxChildrenPerParent":16,
                "targets":{"codex":"ask","claude":"allow","future":"deny"},
                "pairs":{"pi->codex":"ask","pi->claude":"deny"}}
        });
        let mut mixed = keep.clone();
        mixed["general"]["theme"] = json!("system");
        mixed["general"]["agentCollaborationStyles"]["cursor"] = json!({"style":null});
        mixed["channels"]["ios"]["mode"] = json!("broker");
        mixed["agentCollaboration"]["maxDepth"] = json!(4);
        assert_eq!(prune(mixed), keep);
        let replies = json!({"general":{"quickReplies":["yes"]}});
        assert_eq!(prune(replies.clone()), replies);
    }

    #[test]
    fn failed_publish_cleans_up_the_temporary_file() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::create_dir(&path).unwrap();
        assert!(write_raw_to(&path, &json!({})).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn dynamic_map_edits_clear_equivalent_mixed_case_raw_keys() {
        let mut raw = json!({
            "agentTasks": {"launchCommands": {"PI": "old-pi", "future": "keep"}},
            "agentCollaboration": {
                "targets": {"PI": "allow", "future": "deny"},
                "pairs": {" Pi -> Codex ": "allow"}
            }
        });
        apply_patch_op(&mut raw, &remove("agentCollaboration.targets.pi"));
        assert_eq!(
            raw["agentCollaboration"]["targets"],
            json!({"future": "deny"})
        );
        apply_patch_op(&mut raw, &remove("agentCollaboration.pairs.pi->codex"));
        assert!(raw["agentCollaboration"].get("pairs").is_none());
        apply_patch_op(
            &mut raw,
            &set("agentTasks.launchCommands.pi", json!("new-pi")),
        );
        assert_eq!(
            raw["agentTasks"]["launchCommands"],
            json!({"pi": "new-pi", "future": "keep"})
        );
    }
}
