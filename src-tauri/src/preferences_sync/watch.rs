//! Watch the binding, config, and chosen profile. Never recursively watch a whole cloud drive.
use super::*;
use notify::{RecursiveMode, Watcher};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

#[cfg(target_os = "macos")]
fn observe_wake() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    unsafe extern "C" {
        fn ah_preferences_observe_wake(wake: extern "C" fn());
    }
    extern "C" fn wake() {
        WAKE.notify_one();
    }
    // The callback captures no stack data and stays valid for the lifetime of the process.
    ONCE.call_once(|| unsafe { ah_preferences_observe_wake(wake) });
}

pub fn spawn() -> tokio::task::JoinHandle<()> {
    tokio::spawn(async {
        if let Err(error) = listen().await {
            eprintln!("[preferences] watch: {error}")
        }
    })
}

fn folder_watch(root: &Path, tx: UnboundedSender<bool>) -> Result<notify::RecommendedWatcher> {
    let dir = root.to_owned();
    let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        let Ok(event) = result else { return };
        if matches!(event.kind, notify::EventKind::Access(_)) {
            return;
        }
        let replaced = event.paths.contains(&dir);
        if replaced
            || event.paths.iter().any(|p| {
                p.starts_with(&dir)
                    && (p.extension().is_some_and(|e| e == "json" || e == "icloud")
                        || p.file_name().is_some_and(|f| f == "devices"))
            })
        {
            let _ = tx.send(replaced);
        }
    })?;
    watcher.watch(root.parent().unwrap(), RecursiveMode::NonRecursive)?;
    if root.is_dir() {
        watcher.watch(root, RecursiveMode::Recursive)?;
    }
    Ok(watcher)
}

async fn listen() -> Result<()> {
    let (tx, mut rx) = unbounded_channel();
    let mut binding = crate::daemon::config_watch::spawn_file(crate::paths::state_dir(), FILE);
    let mut config = crate::daemon::config_watch::spawn();
    let mut watched = None;
    let mut reset = false;
    let mut binding_only = true;
    let mut watcher = None;
    loop {
        let next = state()?
            .filter(|s| !s.paused)
            .map(|s| store::root(&s.folder));
        let changed = watched != next;
        if reset || changed {
            watcher = None;
            if let Some(dir) = &next {
                #[cfg(target_os = "macos")]
                observe_wake();
                match folder_watch(dir, tx.clone()) {
                    Ok(w) => watcher = Some(w),
                    Err(e) => record_failure(e.to_string())?,
                }
            }
            watched = next;
        }
        if watcher.is_some() && (!binding_only || changed) {
            tokio::task::spawn_blocking(check).await?;
        }
        (binding_only, reset) = tokio::select! {
            Some(())=binding.recv()=>(true,false),
            Some(())=config.recv()=>(false,watcher.is_none() && watched.is_some()),
            Some(replaced)=rx.recv()=>(false,replaced),
            _=WAKE.notified()=>(false,true),
        };
    }
}

fn check() {
    if let Err(error) = handle(
        Request {
            op: "check".into(),
            ..Request::default()
        },
        true,
        |_| {},
    ) {
        let _ = record_failure(format!("{error:#}"));
    }
}
fn record_failure(error: String) -> Result<()> {
    let _guard = FileLock::exclusive(&path().with_extension("lock"))?;
    if let Some(mut s) = state()? {
        s.issues.insert("folder".into(), error);
        store::write(&path(), &s)?;
    }
    Ok(())
}
