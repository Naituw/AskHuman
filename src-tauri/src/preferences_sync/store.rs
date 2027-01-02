//! A device owns one snapshot. A missing file is never interpreted as a deletion.
use super::*;
use crate::i18n::{self, Lang};
use engine::{insert, Record, State};
use std::io::Write;

#[derive(Serialize, Deserialize)]
pub struct Profile {
    pub version: u32,
    pub profile: String,
}

#[derive(Serialize, Deserialize)]
pub struct Snapshot {
    pub version: u32,
    pub profile: String,
    pub device: String,
    pub alias: String,
    pub entries: BTreeMap<String, Record>,
}

pub fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = fs::read(path).with_context(|| {
        format!(
            "waiting for {}",
            path.file_name().unwrap_or_default().to_string_lossy()
        )
    })?;
    serde_json::from_slice(&bytes).map_err(|_| {
        anyhow::anyhow!(
            "invalid JSON in {}",
            path.file_name().unwrap_or_default().to_string_lossy()
        )
    })
}

pub fn write(path: &Path, data: &impl Serialize) -> Result<()> {
    let parent = path.parent().context("missing parent")?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(&serde_json::to_vec_pretty(data)?)?;
    tmp.persist(path)?;
    Ok(())
}

pub fn root(folder: &Path) -> PathBuf {
    folder.join(if crate::dev_instance::is_dev_instance_context() {
        "AskHuman Preferences (Sandbox)"
    } else {
        "AskHuman Preferences"
    })
}

fn profile(root: &Path) -> Result<Option<String>> {
    if !root.try_exists()? {
        return Ok(None);
    }
    ensure!(
        !root.is_symlink() && !root.join("devices").is_symlink(),
        "invalid preferences directory"
    );
    let p: Profile = read(&root.join("profile.json"))?;
    ensure!(
        p.version == 1 && uuid::Uuid::parse_str(&p.profile).is_ok(),
        "unsupported preferences profile"
    );
    Ok(Some(p.profile))
}

pub fn connect(folder: &Path) -> Result<State> {
    ensure!(
        folder.is_absolute() && folder.is_dir(),
        "select a local folder"
    );
    candidate(folder.canonicalize()?)
}

pub fn candidate(folder: PathBuf) -> Result<State> {
    let id = uuid::Uuid::new_v4().to_string();
    let profile = profile(&root(&folder))?.unwrap_or_default();
    Ok(State {
        folder,
        profile,
        alias: i18n::tr(Lang::current(), "preferences.defaultAlias").replace("{id}", &id[..4]),
        id,
        paused: false,
        optional: BTreeSet::new(),
        pins: BTreeSet::new(),
        pending: BTreeSet::new(),
        deferred: BTreeMap::new(),
        base: BTreeMap::new(),
        original: BTreeMap::new(),
        undo: BTreeMap::new(),
        published: BTreeMap::new(),
        seen: BTreeMap::new(),
        checked: 0,
        written: 0,
        applied: 0,
        issues: BTreeMap::new(),
        sparse_defaults_normalized: true,
        override_base_version: engine::OVERRIDE_BASE_VERSION,
    })
}

pub fn create(state: &mut State) -> Result<()> {
    let dir = root(&state.folder);
    fs::create_dir(&dir).context("folder changed, preview again")?;
    fs::create_dir(dir.join("devices"))?;
    state.profile = uuid::Uuid::new_v4().to_string();
    write(
        &dir.join("profile.json"),
        &Profile {
            version: 1,
            profile: state.profile.clone(),
        },
    )
}

#[derive(Default)]
pub struct Shared {
    pub heads: BTreeMap<String, Vec<Record>>,
    pub devices: BTreeSet<String>,
}

pub fn load(state: &State) -> Result<Shared> {
    let mut shared = Shared::default();
    let dir = root(&state.folder);
    let id = profile(&dir)?;
    if state.profile.is_empty() && id.is_none() {
        return Ok(shared);
    }
    ensure!(
        id.as_ref() == Some(&state.profile),
        "waiting for the original profile"
    );
    let keys = fields::keys(&state.optional);
    shared.heads = state.seen.clone();
    for (key, record) in &state.published {
        if keys.contains(key) {
            insert(shared.heads.entry(key.clone()).or_default(), record.clone())?;
        }
    }
    for entry in fs::read_dir(dir.join("devices")).context("waiting for devices")? {
        let path = entry?.path();
        ensure!(
            path.extension().is_none_or(|e| e != "icloud"),
            "waiting for iCloud download"
        );
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        ensure!(!path.is_symlink(), "invalid device file");
        let file: Snapshot = read(&path)?;
        ensure!(
            file.version == 1
                && file.profile == state.profile
                && uuid::Uuid::parse_str(&file.device).is_ok(),
            "unsupported device snapshot"
        );
        shared.devices.insert(file.alias);
        for (key, record) in file.entries {
            if !keys.contains(&key) {
                continue;
            }
            ensure!(
                record.clock.contains_key(&file.device)
                    && record
                        .clock
                        .iter()
                        .all(|(device, n)| uuid::Uuid::parse_str(device).is_ok() && *n > 0),
                "invalid revision"
            );
            insert(shared.heads.entry(key).or_default(), record)?;
        }
    }
    Ok(shared)
}

pub fn publish(state: &State) -> Result<()> {
    let dir = root(&state.folder);
    ensure!(
        profile(&dir)?.as_ref() == Some(&state.profile),
        "profile changed"
    );
    let snapshot = Snapshot {
        version: 1,
        profile: state.profile.clone(),
        device: state.id.clone(),
        alias: state.alias.clone(),
        entries: state.published.clone(),
    };
    write(
        &dir.join("devices").join(format!("{}.json", state.id)),
        &snapshot,
    )
}
