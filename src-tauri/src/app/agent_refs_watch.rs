//! Event-driven watcher for inline `agent-ref` chip state/title updates (`docs/specs/agent-refs.md`).
//!
//! Watches `config_dir()/agents.json` and `state_dir()/session-titles.json` using OS file-system
//! notifications (zero polling) and emits `"agent-refs-updated"` to windows in this process so
//! Popup and History windows refresh live session chips immediately on lifecycle or title changes.

use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::sync::mpsc::UnboundedReceiver;

/// Short secondary coalesce window (each `spawn_file` stream already debounces at 300ms) so a
/// rename updating both `agents.json` and `session-titles.json` produces one frontend refresh.
const COALESCE_MS: Duration = Duration::from_millis(40);

/// Notify every window in this process whenever `agents.json` or `session-titles.json` changes.
pub(super) fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let agents_rx = crate::daemon::config_watch::spawn_file(
            crate::paths::config_dir(),
            crate::paths::AGENTS_FILE_NAME,
        );
        let titles_rx = crate::daemon::config_watch::spawn_file(
            crate::paths::state_dir(),
            crate::paths::SESSION_TITLES_FILE_NAME,
        );
        forward_updates(agents_rx, titles_rx, COALESCE_MS, || {
            app.emit("agent-refs-updated", ()).is_ok()
        })
        .await;
    });
}

/// Forward change events from two independent file-watch receivers with a short coalesce window.
/// Closing one stream never kills the other; the loop exits only when both streams close or
/// `on_change` returns `false`.
async fn forward_updates(
    mut agents_rx: UnboundedReceiver<()>,
    mut titles_rx: UnboundedReceiver<()>,
    coalesce: Duration,
    mut on_change: impl FnMut() -> bool,
) {
    let mut agents_open = true;
    let mut titles_open = true;
    while agents_open || titles_open {
        let received = tokio::select! {
            ev = agents_rx.recv(), if agents_open => match ev {
                Some(()) => true,
                None => {
                    agents_open = false;
                    false
                }
            },
            ev = titles_rx.recv(), if titles_open => match ev {
                Some(()) => true,
                None => {
                    titles_open = false;
                    false
                }
            },
        };
        if !received {
            continue;
        }
        let deadline = tokio::time::Instant::now() + coalesce;
        while agents_open || titles_open {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => break,
                ev = agents_rx.recv(), if agents_open => {
                    if ev.is_none() {
                        agents_open = false;
                    }
                }
                ev = titles_rx.recv(), if titles_open => {
                    if ev.is_none() {
                        titles_open = false;
                    }
                }
            }
        }
        if !on_change() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    #[tokio::test]
    async fn single_closed_stream_does_not_stop_the_other_stream() {
        let (agents_tx, agents_rx) = tokio::sync::mpsc::unbounded_channel();
        let (titles_tx, titles_rx) = tokio::sync::mpsc::unbounded_channel();
        let count = Arc::new(AtomicUsize::new(0));
        let counter = count.clone();

        let task = tokio::spawn(forward_updates(
            agents_rx,
            titles_rx,
            Duration::from_millis(10),
            move || {
                counter.fetch_add(1, Ordering::SeqCst);
                true
            },
        ));

        // Close agents stream first; titles stream must keep delivering updates.
        drop(agents_tx);
        titles_tx.send(()).unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(count.load(Ordering::SeqCst), 1);

        titles_tx.send(()).unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(count.load(Ordering::SeqCst), 2);

        drop(titles_tx);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn simultaneous_updates_across_both_streams_coalesce_into_one_emit() {
        let (agents_tx, agents_rx) = tokio::sync::mpsc::unbounded_channel();
        let (titles_tx, titles_rx) = tokio::sync::mpsc::unbounded_channel();
        let count = Arc::new(AtomicUsize::new(0));
        let counter = count.clone();

        let task = tokio::spawn(forward_updates(
            agents_rx,
            titles_rx,
            Duration::from_millis(25),
            move || {
                counter.fetch_add(1, Ordering::SeqCst);
                true
            },
        ));

        agents_tx.send(()).unwrap();
        titles_tx.send(()).unwrap();
        agents_tx.send(()).unwrap();
        drop(agents_tx);
        drop(titles_tx);
        task.await.unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }
}
