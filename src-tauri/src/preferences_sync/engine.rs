//! Per-setting reconciliation. File modification times and device clocks never break ties.
use super::*;
use fields::{Impact, REPLIES};

pub type Clock = BTreeMap<String, u64>;
pub type Values = BTreeMap<String, Value>;
pub const OVERRIDE_BASE_VERSION: u32 = 2;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Record {
    pub clock: Clock,
    pub value: Value,
    pub author: String,
    pub at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Base {
    pub clock: Clock,
    pub value: Value,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_value"
    )]
    pub previous: Option<Value>,
}

fn deserialize_present_value<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Value>, D::Error> {
    Ok(Some(Value::deserialize(d)?))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub folder: PathBuf,
    pub profile: String,
    pub id: String,
    pub alias: String,
    pub optional: BTreeSet<String>,
    pub paused: bool,
    pub pins: BTreeSet<String>,
    pub pending: BTreeSet<String>,
    pub deferred: BTreeMap<String, Clock>,
    pub base: BTreeMap<String, Base>,
    pub original: Values,
    pub undo: Values,
    pub published: BTreeMap<String, Record>,
    // Keep the latest candidates even when a provider temporarily removes their files.
    pub seen: BTreeMap<String, Vec<Record>>,
    pub checked: i64,
    pub written: i64,
    pub applied: i64,
    pub issues: BTreeMap<String, String>,
    #[serde(default)]
    pub sparse_defaults_normalized: bool,
    #[serde(default)]
    pub override_base_version: u32,
}

const RETIRED_EXPERIMENTAL_ENABLED: &str = "experimental.enabled";

const LEGACY_SPARSE_DEFAULT_KEYS: [&str; 2] = [fields::AUTO_ACTIVATION, fields::HISTORY_LIMIT];

fn is_legacy_sparse_default(key: &str, value: &Value) -> bool {
    match key {
        fields::AUTO_ACTIVATION => value == &json!(false),
        fields::HISTORY_LIMIT => value == &json!(200),
        _ => false,
    }
}

#[derive(Default, Debug, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub op: String,
    pub icloud: bool,
    pub folder: Option<PathBuf>,
    pub alias: Option<String>,
    pub optional: Option<BTreeSet<String>>,
    pub mode: String,
    pub profile: Option<String>,
    pub create: bool,
    pub choices: BTreeMap<String, Choice>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Choice {
    pub token: String,
    pub action: String,
    #[serde(default)]
    pub index: usize,
    #[serde(default)]
    pub confirm: bool,
    pub merged: Option<Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub item: Record,
    pub effective: Value,
    pub impact: Impact,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub key: String,
    pub local: Value,
    pub saved: bool,
    pub default_value: Value,
    pub reset_impact: Impact,
    pub candidates: Vec<Candidate>,
    pub common: Option<Value>,
    pub has_base: bool,
    pub action: &'static str,
    pub reason: &'static str,
    pub token: String,
    pub pinned: bool,
    pub pending: bool,
    pub resolves: bool,
}

fn includes(a: &Clock, b: &Clock) -> bool {
    b.iter()
        .all(|(k, v)| a.get(k).copied().unwrap_or_default() >= *v)
}

fn combine(a: &mut Clock, b: &Clock) {
    for (device, rev) in b {
        let v = a.entry(device.clone()).or_default();
        *v = (*v).max(*rev);
    }
}

pub fn insert(heads: &mut Vec<Record>, item: Record) -> Result<()> {
    for other in heads.iter() {
        if includes(&other.clock, &item.clock) {
            ensure!(
                other.clock != item.clock || other.value == item.value,
                "inconsistent revisions"
            );
            return Ok(());
        }
    }
    heads.retain(|old| !includes(&item.clock, &old.clock));
    heads.push(item);
    Ok(())
}

pub struct Plan {
    pub raw: Value,
    pub rows: Vec<Row>,
    pub updates: Values,
    pub published: bool,
    pub stale: Vec<String>,
}

impl State {
    /// Remove the retired `"experimental.enabled"` key from pre-existing local bindings.
    pub fn retire_removed_keys(&mut self) {
        self.optional.remove(RETIRED_EXPERIMENTAL_ENABLED);
        self.pending.remove(RETIRED_EXPERIMENTAL_ENABLED);
        self.deferred.remove(RETIRED_EXPERIMENTAL_ENABLED);
        self.base.remove(RETIRED_EXPERIMENTAL_ENABLED);
        self.seen.remove(RETIRED_EXPERIMENTAL_ENABLED);
        self.pins.remove(RETIRED_EXPERIMENTAL_ENABLED);
        self.undo.remove(RETIRED_EXPERIMENTAL_ENABLED);
        self.published.remove(RETIRED_EXPERIMENTAL_ENABLED);
        self.original.remove(RETIRED_EXPERIMENTAL_ENABLED);
    }

    pub fn migrate_override_bases(&mut self, raw: &Value, config: &AppConfig) {
        if !self.sparse_defaults_normalized {
            for key in LEGACY_SPARSE_DEFAULT_KEYS {
                if let Some(base) = self.base.get_mut(key) {
                    if is_legacy_sparse_default(key, &base.value)
                        && fields::raw_override(raw, config, key).is_null()
                    {
                        base.value = Value::Null;
                    }
                }
            }
            self.sparse_defaults_normalized = true;
        }
        if self.override_base_version >= OVERRIDE_BASE_VERSION {
            return;
        }
        let defaults = AppConfig::default().to_complete_value();
        for (key, base) in &mut self.base {
            // Older bindings wrote an absent predecessor as JSON null.
            if matches!(base.previous, Some(Value::Null)) {
                base.previous = None;
            }
            // These keys already tracked overrides. An omitted value can be an offline reset.
            if fields::style_agent(key).is_some() {
                if fields::is_legacy_inherited_style(key, &base.value) {
                    base.value = Value::Null;
                }
                continue;
            }
            if matches!(
                key.as_str(),
                fields::TITLE | fields::HISTORY_LIMIT | fields::AUTO_ACTIVATION | REPLIES
            ) {
                continue;
            }
            if base.value.is_null() || !fields::raw_override(raw, config, key).is_null() {
                continue;
            }
            let historical_default = match key.as_str() {
                "experimental.agentNotes" => base.value == false,
                "antigravityDesktop.launchPreference" => base.value == "desktop",
                _ => false,
            };
            if historical_default || base.value == fields::effective_default(&defaults, key) {
                base.value = Value::Null;
            }
        }
        self.override_base_version = OVERRIDE_BASE_VERSION;
    }

    pub fn plan(
        &mut self,
        req: &Request,
        config: &AppConfig,
        raw: &Value,
        shared: &BTreeMap<String, Vec<Record>>,
        auto: bool,
    ) -> Result<Plan> {
        let mut plan = Plan {
            raw: raw.clone(),
            rows: vec![],
            updates: Values::new(),
            published: false,
            stale: vec![],
        };
        let defaults = AppConfig::default().to_complete_value();
        let restore = req.mode == "restore";
        let undo = req.mode == "undo";
        let applying = req.op == "apply" || auto;
        if self.override_base_version < OVERRIDE_BASE_VERSION || !self.sparse_defaults_normalized {
            self.migrate_override_bases(raw, config);
        }
        let mut undo_values = Values::new();
        let keys = if restore {
            fields::keys(&fields::OPTIONAL.iter().map(|s| s.to_string()).collect())
        } else {
            fields::keys(&self.optional)
        };
        for key in keys {
            let default_value = fields::effective_default(&defaults, &key);
            let local = fields::raw_override(raw, config, &key);
            let eff_local = fields::effective_value(&local, &default_value);
            let saved = !local.is_null();
            let pinned = self.pins.contains(&key);
            let pending = self.pending.contains(&key);
            let base = self.base.get(&key);
            let mut versions = shared.get(&key).cloned().unwrap_or_default();
            if restore || undo {
                let Some(raw_target) =
                    (if restore { &self.original } else { &self.undo }).get(&key)
                else {
                    continue;
                };
                let target = fields::canonical_override_value(&key, raw_target);
                if target == local {
                    continue;
                }
                if undo
                    && !pinned
                    && versions
                        .iter()
                        .any(|v| base.is_none_or(|b| !includes(&b.clock, &v.clock)))
                {
                    bail!("a newer change needs review before undo");
                }
                versions = vec![Record {
                    value: target,
                    clock: Clock::new(),
                    author: self.alias.clone(),
                    at: 0,
                }];
            }
            versions.sort_by(|a, b| a.clock.cmp(&b.clock));
            let mut clock = base.map(|b| b.clock.clone()).unwrap_or_default();
            let mut candidates = vec![];
            let mut invalid = !fields::supported(&key, &local);
            for item in versions {
                combine(&mut clock, &item.clock);
                let canonical = fields::canonical_override_value(&key, &item.value);
                let v = fields::effective_value(&canonical, &default_value);
                let impact = if fields::supported(&key, &item.value) {
                    fields::impact(&key, &eff_local, &v, config)?
                } else {
                    invalid = true;
                    Impact {
                        blocked: Some("version"),
                        ..Impact::default()
                    }
                };
                candidates.push(Candidate {
                    item,
                    effective: v,
                    impact,
                });
            }
            let first = candidates.first();
            let resolves = first.is_some_and(|one| {
                let first_val = fields::canonical_override_value(&key, &one.item.value);
                candidates
                    .iter()
                    .any(|c| fields::canonical_override_value(&key, &c.item.value) != first_val)
            });
            let changed = base.is_some_and(|b| b.value != local);
            let newer = base.is_none_or(|b| b.clock != clock);
            let same = first
                .is_some_and(|c| fields::canonical_override_value(&key, &c.item.value) == local)
                && !resolves;
            let conflict = resolves || (changed && newer && !same);
            let (action, reason) = if invalid {
                ("later", "version")
            } else if restore || undo {
                ("take", "restore")
            } else if pinned {
                ("pin", "pinned")
            } else if self.deferred.get(&key) == Some(&clock) && !same {
                ("later", "deferred")
            } else if same {
                ("same", "same")
            } else if conflict {
                ("later", "conflict")
            } else if changed {
                ("send", "local")
            } else if !newer {
                // Already acknowledged this shared clock with no local edits: never re-take an
                // older reset whose effective default changed across an app upgrade.
                ("same", "same")
            } else if let Some(c) = first {
                if c.impact.blocked.is_some() {
                    ("later", "blocked")
                } else if c.impact.confirm.is_some() {
                    ("later", "confirm")
                } else if base.is_none() && !local.is_null() {
                    ("later", "conflict")
                } else {
                    ("take", "remote")
                }
            } else if base.is_none() && !local.is_null() {
                ("send", "local")
            } else {
                ("same", "same")
            };
            let common = base.map(|b| {
                if resolves {
                    b.previous.clone().unwrap_or_else(|| b.value.clone())
                } else {
                    b.value.clone()
                }
            });
            let reset_impact = if auto {
                Impact::default()
            } else {
                fields::impact(&key, &eff_local, &default_value, config)?
            };
            let token = format!(
                "{:x}",
                sha2::Sha256::digest(serde_json::to_vec(&(
                    &self.folder,
                    &self.profile,
                    &key,
                    &local,
                    &candidates,
                    &reset_impact,
                    &req.mode,
                    pinned,
                    &clock
                ))?)
            );
            let row = Row {
                key: key.clone(),
                local: local.clone(),
                saved,
                default_value: default_value.clone(),
                reset_impact,
                candidates,
                common,
                has_base: base.is_some(),
                action,
                reason,
                token,
                pinned,
                pending,
                resolves,
            };
            if applying {
                self.original
                    .entry(key.clone())
                    .or_insert_with(|| local.clone());
                let choice = req.choices.get(&key);
                let stale = !auto && choice.is_none_or(|c| c.token != row.token);
                if stale {
                    plan.stale.push(key.clone())
                }
                let chosen = if auto {
                    action
                } else if stale || invalid {
                    "later"
                } else {
                    choice.unwrap().action.as_str()
                };
                let (mut next, mut send) = (local.clone(), false);
                let mut impact = None;
                match chosen {
                    "pin" => {
                        self.deferred.remove(&key);
                        self.pins.insert(key.clone());
                        self.pending.remove(&key);
                    }
                    "later" => {
                        if !pinned {
                            if !auto && reason != "blocked" {
                                self.deferred.insert(key.clone(), clock.clone());
                            }
                            self.pending.insert(key.clone());
                        }
                    }
                    "same" if action == "same" || same || (pinned && row.candidates.is_empty()) => {
                    }
                    "send" => {
                        ensure!(fields::supported(&key, &local), "unsupported local setting");
                        send = true;
                    }
                    "reset" => {
                        next = Value::Null;
                        send = true;
                        impact = Some(&row.reset_impact);
                    }
                    "merge" if key == REPLIES => {
                        next = choice
                            .and_then(|c| c.merged.clone())
                            .context("missing replies")?;
                        ensure!(
                            next.is_array() && fields::supported(&key, &next),
                            "invalid merged replies"
                        );
                        send = true;
                    }
                    "take" => {
                        let c = row
                            .candidates
                            .get(choice.map_or(0, |c| c.index))
                            .context("missing candidate")?;
                        next = fields::canonical_override_value(&key, &c.item.value);
                        impact = Some(&c.impact);
                        send = resolves || undo;
                    }
                    _ => bail!("invalid decision for {key}"),
                }
                let blocked = impact.is_some_and(|risk| {
                    risk.blocked.is_some()
                        || (risk.confirm.is_some() && !choice.is_some_and(|c| c.confirm))
                });
                if blocked {
                    self.pending.insert(key.clone());
                } else if !matches!(chosen, "later" | "pin") {
                    self.deferred.remove(&key);
                    self.pending.remove(&key);
                    if !undo {
                        self.pins.remove(&key);
                    }
                    if send && !restore && !self.pins.contains(&key) {
                        let rev = clock.entry(self.id.clone()).or_default();
                        *rev = rev.checked_add(1).context("invalid revision")?;
                        let value = if chosen == "reset" {
                            Value::Null
                        } else {
                            next.clone()
                        };
                        self.published.insert(
                            key.clone(),
                            Record {
                                clock: clock.clone(),
                                value,
                                author: self.alias.clone(),
                                at: crate::history::now_ms(),
                            },
                        );
                        plan.published = true;
                    }
                    if next != local {
                        undo_values.insert(key.clone(), local.clone());
                        fields::apply_to_raw(&mut plan.raw, &key, &next);
                        plan.updates.insert(key.clone(), next.clone());
                    }
                    let previous = base.and_then(|b| {
                        if b.value != next {
                            Some(b.value.clone())
                        } else {
                            b.previous.clone()
                        }
                    });
                    self.base.insert(
                        key.clone(),
                        Base {
                            clock,
                            value: next,
                            previous,
                        },
                    );
                }
            }
            plan.rows.push(row);
        }
        if undo && applying {
            let present: BTreeSet<&str> = plan.rows.iter().map(|r| r.key.as_str()).collect();
            for key in req.choices.keys() {
                if !present.contains(key.as_str()) && !plan.stale.contains(key) {
                    plan.stale.push(key.clone());
                }
            }
        }
        if !undo_values.is_empty() && (!undo || plan.stale.is_empty()) {
            self.undo = undo_values;
        }
        Ok(plan)
    }
}
