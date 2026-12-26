//! Remembers what each Agent offered, so the phone's "new task" form does not start a CLI every
//! time it opens (spec `ios-task-model` M12).
//!
//! - A listing is trusted for [`CatalogCache::new`]'s `ttl` (30 minutes in the daemon).
//! - Past that it is still served, and a refresh runs in the background (stale while revalidate).
//! - Explicit refreshes can supersede a normal refresh to allow a longer listing timeout.
//! - A listing that could not be read keeps the previous answer and is asked again after a short
//!   retry delay; with no previous answer the catalog stays missing.
//!
//! The fetch itself is a blocking closure handed in by the caller (it runs on the blocking pool),
//! so the cache knows nothing about processes or files.

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::watch;

use super::AgentCatalog;

/// How long a listing is trusted before it is asked for again.
pub const CATALOG_TTL: Duration = Duration::from_secs(30 * 60);
/// How long a listing that could not be read is left alone before the next attempt.
pub const FAILURE_RETRY: Duration = Duration::from_secs(60);

/// What the cache holds for a key right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Peek {
    Fresh(Arc<AgentCatalog>),
    /// Past its time: usable, but worth renewing.
    Stale(Arc<AgentCatalog>),
    Missing,
}

#[derive(Default)]
struct Slot {
    value: Option<Stored>,
    retry_after: Option<Instant>,
    latest_generation: u64,
    applied_generation: u64,
    refresh: Option<InFlight>,
}

struct InFlight {
    generation: u64,
    relaxed: bool,
    receiver: watch::Receiver<bool>,
}

struct Stored {
    catalog: Arc<AgentCatalog>,
    good_until: Instant,
}

pub struct CatalogCache {
    ttl: Duration,
    retry: Duration,
    slots: Mutex<HashMap<String, Slot>>,
}

impl CatalogCache {
    pub fn new(ttl: Duration, retry: Duration) -> Arc<Self> {
        Arc::new(Self {
            ttl,
            retry,
            slots: Mutex::new(HashMap::new()),
        })
    }

    pub fn peek(&self, key: &str) -> Peek {
        let slots = self.slots.lock().unwrap();
        match slots.get(key).and_then(|slot| slot.value.as_ref()) {
            Some(stored) if Instant::now() < stored.good_until => {
                Peek::Fresh(stored.catalog.clone())
            }
            Some(stored) => Peek::Stale(stored.catalog.clone()),
            None => Peek::Missing,
        }
    }

    /// The catalog to show now.
    ///
    /// - Fresh: returned as it is.
    /// - Stale: returned as it is, and a refresh starts in the background.
    /// - Missing outside failure cooldown: a refresh starts and is waited for, up to `wait`. `None` when it is not done by
    ///   then (it keeps running and fills the cache for the next ask).
    pub async fn get<F>(
        self: &Arc<Self>,
        key: &str,
        wait: Duration,
        fetch: F,
    ) -> Option<Arc<AgentCatalog>>
    where
        F: FnOnce() -> Result<AgentCatalog, String> + Send + 'static,
    {
        let done = {
            let mut slots = self.slots.lock().unwrap();
            let slot = slots.entry(key.to_owned()).or_default();
            let now = Instant::now();
            if let Some(stored) = &slot.value {
                let catalog = stored.catalog.clone();
                if now >= stored.good_until {
                    self.begin_refresh(key, slot, false, fetch);
                }
                return Some(catalog);
            }
            if slot.retry_after.is_some_and(|until| now < until) {
                return None;
            }
            self.begin_refresh(key, slot, false, fetch)
        };
        wait_for(done, wait).await;
        self.latest(key)
    }

    pub async fn force_refresh<F>(
        self: &Arc<Self>,
        key: &str,
        wait: Duration,
        fetch: F,
    ) -> Option<Arc<AgentCatalog>>
    where
        F: FnOnce() -> Result<AgentCatalog, String> + Send + 'static,
    {
        self.refresh_and_wait(key, wait, true, fetch).await
    }

    /// Like [`get`](Self::get), but the answer must also satisfy `enough` (a model the phone named
    /// is in it, say). When what is cached does not, the Agent is asked again and waited for, up
    /// to `wait`; if that fails or is late, the older answer stands.
    pub async fn get_enough<F, P>(
        self: &Arc<Self>,
        key: &str,
        wait: Duration,
        fetch: F,
        enough: P,
    ) -> Option<Arc<AgentCatalog>>
    where
        F: FnOnce() -> Result<AgentCatalog, String> + Send + 'static,
        P: Fn(&AgentCatalog) -> bool,
    {
        if let Some(catalog) = self.latest(key).filter(|catalog| enough(catalog)) {
            return Some(catalog);
        }
        self.refresh_and_wait(key, wait, false, fetch).await
    }

    async fn refresh_and_wait<F>(
        self: &Arc<Self>,
        key: &str,
        wait: Duration,
        relaxed: bool,
        fetch: F,
    ) -> Option<Arc<AgentCatalog>>
    where
        F: FnOnce() -> Result<AgentCatalog, String> + Send + 'static,
    {
        let done = {
            let mut slots = self.slots.lock().unwrap();
            self.begin_refresh(
                key,
                slots.entry(key.to_owned()).or_default(),
                relaxed,
                fetch,
            )
        };
        wait_for(done, wait).await;
        self.latest(key)
    }

    /// The stored catalog, however old.
    fn latest(&self, key: &str) -> Option<Arc<AgentCatalog>> {
        match self.peek(key) {
            Peek::Fresh(catalog) | Peek::Stale(catalog) => Some(catalog),
            Peek::Missing => None,
        }
    }

    fn begin_refresh<F>(
        self: &Arc<Self>,
        key: &str,
        slot: &mut Slot,
        relaxed: bool,
        fetch: F,
    ) -> watch::Receiver<bool>
    where
        F: FnOnce() -> Result<AgentCatalog, String> + Send + 'static,
    {
        if let Some(running) = &slot.refresh {
            if !relaxed || running.relaxed {
                return running.receiver.clone();
            }
        }
        slot.latest_generation += 1;
        let generation = slot.latest_generation;
        let (sender, receiver) = watch::channel(false);
        slot.refresh = Some(InFlight {
            generation,
            relaxed,
            receiver: receiver.clone(),
        });
        let cache = self.clone();
        let key = key.to_string();
        tokio::task::spawn_blocking(move || {
            let outcome = catch_unwind(AssertUnwindSafe(fetch))
                .unwrap_or_else(|_| Err("the catalog fetch panicked".to_string()));
            cache.finish_refresh(&key, generation, outcome);
            let _ = sender.send(true);
        });
        receiver
    }

    fn finish_refresh(&self, key: &str, generation: u64, outcome: Result<AgentCatalog, String>) {
        let mut slots = self.slots.lock().unwrap();
        let slot = slots.get_mut(key).unwrap();
        if slot
            .refresh
            .as_ref()
            .is_some_and(|r| r.generation == generation)
        {
            slot.refresh = None;
        }
        let now = Instant::now();
        match outcome {
            Ok(catalog) if generation >= slot.applied_generation => {
                slot.value = Some(Stored {
                    catalog: Arc::new(catalog),
                    good_until: now + self.ttl,
                });
                slot.applied_generation = generation;
                slot.retry_after = None;
            }
            Err(_) if generation == slot.latest_generation => {
                if let Some(stored) = &mut slot.value {
                    stored.good_until = now + self.retry;
                } else {
                    slot.retry_after = Some(now + self.retry);
                }
            }
            _ => {}
        }
    }
}

async fn wait_for(mut done: watch::Receiver<bool>, wait: Duration) {
    let _ = tokio::time::timeout(wait, done.wait_for(|finished| *finished)).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::model_catalog::ModelEntry;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const LONG: Duration = Duration::from_secs(60);

    fn catalog(ids: &[&str]) -> AgentCatalog {
        AgentCatalog {
            models: ids.iter().map(|id| ModelEntry::plain(id, id)).collect(),
            ..AgentCatalog::default()
        }
    }

    fn ids(catalog: &AgentCatalog) -> Vec<&str> {
        catalog.models.iter().map(|m| m.id.as_str()).collect()
    }

    /// A fetch that counts how often it ran and gives `answer` after `delay`.
    fn fetch(
        runs: &Arc<AtomicUsize>,
        delay: Duration,
        answer: Result<AgentCatalog, String>,
    ) -> impl FnOnce() -> Result<AgentCatalog, String> + Send + 'static {
        let runs = runs.clone();
        move || {
            runs.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(delay);
            answer
        }
    }

    #[tokio::test]
    async fn the_first_ask_fetches_and_the_next_one_reuses_the_answer() {
        let cache = CatalogCache::new(LONG, LONG);
        let runs = Arc::new(AtomicUsize::new(0));
        let first = cache
            .get(
                "k",
                LONG,
                fetch(&runs, Duration::ZERO, Ok(catalog(&["model-a"]))),
            )
            .await
            .unwrap();
        assert_eq!(ids(&first), ["model-a"]);
        let second = cache
            .get(
                "k",
                LONG,
                fetch(&runs, Duration::ZERO, Ok(catalog(&["other"]))),
            )
            .await
            .unwrap();
        assert_eq!(ids(&second), ["model-a"]);
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        assert!(matches!(cache.peek("k"), Peek::Fresh(_)));
        assert_eq!(cache.peek("other-key"), Peek::Missing);
    }

    #[tokio::test]
    async fn keys_do_not_share_answers() {
        let cache = CatalogCache::new(LONG, LONG);
        let runs = Arc::new(AtomicUsize::new(0));
        let a = cache
            .get("a", LONG, fetch(&runs, Duration::ZERO, Ok(catalog(&["x"]))))
            .await
            .unwrap();
        let b = cache
            .get("b", LONG, fetch(&runs, Duration::ZERO, Ok(catalog(&["y"]))))
            .await
            .unwrap();
        assert_eq!((ids(&a), ids(&b)), (vec!["x"], vec!["y"]));
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_slow_fetch_is_not_waited_for_past_the_limit_but_still_fills_the_cache() {
        let cache = CatalogCache::new(LONG, LONG);
        let runs = Arc::new(AtomicUsize::new(0));
        let late = cache
            .get(
                "k",
                Duration::from_millis(20),
                fetch(&runs, Duration::from_millis(300), Ok(catalog(&["model-a"]))),
            )
            .await;
        assert!(late.is_none());
        assert_eq!(cache.peek("k"), Peek::Missing);
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert!(matches!(cache.peek("k"), Peek::Fresh(_)));
        // The next ask is served from what the late fetch left behind.
        let next = cache
            .get(
                "k",
                LONG,
                fetch(&runs, Duration::ZERO, Ok(catalog(&["again"]))),
            )
            .await
            .unwrap();
        assert_eq!(ids(&next), ["model-a"]);
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn concurrent_asks_share_one_fetch() {
        let cache = CatalogCache::new(LONG, LONG);
        let runs = Arc::new(AtomicUsize::new(0));
        let asks = (0..5).map(|_| {
            let cache = cache.clone();
            let slow = fetch(&runs, Duration::from_millis(100), Ok(catalog(&["model-a"])));
            async move { cache.get("k", LONG, slow).await }
        });
        let answers = futures_util::future::join_all(asks).await;
        assert!(answers
            .iter()
            .all(|a| ids(a.as_ref().unwrap()) == ["model-a"]));
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_stale_answer_is_served_at_once_and_renewed_in_the_background() {
        let cache = CatalogCache::new(Duration::from_millis(30), LONG);
        let runs = Arc::new(AtomicUsize::new(0));
        cache
            .get(
                "k",
                LONG,
                fetch(&runs, Duration::ZERO, Ok(catalog(&["old"]))),
            )
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(matches!(cache.peek("k"), Peek::Stale(_)));
        let served = cache
            .get(
                "k",
                LONG,
                fetch(&runs, Duration::from_millis(50), Ok(catalog(&["new"]))),
            )
            .await
            .unwrap();
        assert_eq!(ids(&served), ["old"]);
        tokio::time::sleep(Duration::from_millis(300)).await;
        // The renewed answer is in place (with a ttl this short it is already stale again).
        match cache.peek("k") {
            Peek::Fresh(now) | Peek::Stale(now) => assert_eq!(ids(&now), ["new"]),
            Peek::Missing => panic!("the answer vanished"),
        }
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_failed_renewal_keeps_the_old_answer_and_waits_before_trying_again() {
        let cache = CatalogCache::new(Duration::from_millis(20), Duration::from_millis(200));
        let runs = Arc::new(AtomicUsize::new(0));
        cache
            .get(
                "k",
                LONG,
                fetch(&runs, Duration::ZERO, Ok(catalog(&["old"]))),
            )
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(40)).await;
        cache
            .get(
                "k",
                LONG,
                fetch(&runs, Duration::ZERO, Err("no network".into())),
            )
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(60)).await;
        // Kept, and not worth asking for again yet.
        match cache.peek("k") {
            Peek::Fresh(kept) => assert_eq!(ids(&kept), ["old"]),
            other => panic!("expected the old answer to stay fresh, got {other:?}"),
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert!(matches!(cache.peek("k"), Peek::Stale(_)));
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn missing_catalog_waits_again_after_failure_cooldown() {
        let cache = CatalogCache::new(LONG, LONG);
        let runs = Arc::new(AtomicUsize::new(0));
        assert!(cache
            .get("k", LONG, || Err("offline".into()))
            .await
            .is_none());
        assert_eq!(cache.peek("k"), Peek::Missing);
        let retry = || fetch(&runs, Duration::ZERO, Ok(catalog(&["model-a"])));
        assert!(cache.get("k", LONG, retry()).await.is_none());
        assert_eq!(runs.load(Ordering::SeqCst), 0);
        cache
            .slots
            .lock()
            .unwrap()
            .get_mut("k")
            .unwrap()
            .retry_after = Some(Instant::now());
        let answer = cache.get("k", LONG, retry()).await.unwrap();
        assert_eq!(ids(&answer), ["model-a"]);
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_panicking_fetch_is_a_failure_not_a_crash() {
        let cache = CatalogCache::new(LONG, LONG);
        assert!(cache.get("k", LONG, || panic!("boom")).await.is_none());
        assert_eq!(cache.peek("k"), Peek::Missing);
    }

    #[tokio::test]
    async fn forced_refresh_bypasses_cooldown_and_freshness_and_keeps_last_success() {
        let cache = CatalogCache::new(LONG, LONG);
        assert!(cache
            .get("k", LONG, || Err("offline".into()))
            .await
            .is_none());
        for id in ["first", "second"] {
            let answer = cache
                .force_refresh("k", LONG, move || Ok(catalog(&[id])))
                .await
                .unwrap();
            assert_eq!(ids(&answer), [id]);
        }
        let kept = cache
            .force_refresh("k", LONG, || Err("offline".into()))
            .await
            .unwrap();
        assert_eq!(ids(&kept), ["second"]);
        assert_eq!(cache.peek("k"), Peek::Fresh(kept));
    }

    #[tokio::test]
    async fn older_normal_fetch_cannot_overwrite_or_shorten_a_forced_result() {
        for outcome in [Err("offline".into()), Ok(catalog(&["old"]))] {
            let cache = CatalogCache::new(LONG, Duration::ZERO);
            let (release, gate) = std::sync::mpsc::channel();
            let normal = cache.get("k", LONG, move || {
                gate.recv().unwrap();
                outcome
            });
            tokio::pin!(normal);
            assert!(futures_util::poll!(&mut normal).is_pending());
            let newer = cache
                .force_refresh("k", Duration::from_secs(5), || Ok(catalog(&["new"])))
                .await;
            release.send(()).unwrap();
            let newer = newer.unwrap();
            assert_eq!(ids(&newer), ["new"]);
            assert_eq!(normal.await, Some(newer.clone()));
            assert_eq!(cache.peek("k"), Peek::Fresh(newer));
        }
    }

    #[tokio::test]
    async fn forced_refreshes_share_a_relaxed_fetch_even_after_an_older_failure() {
        let cache = CatalogCache::new(LONG, LONG);
        let (release, gate) = std::sync::mpsc::channel();
        let normal = cache.get("k", LONG, move || {
            gate.recv().unwrap();
            Err("offline".into())
        });
        tokio::pin!(normal);
        assert!(futures_util::poll!(&mut normal).is_pending());
        let (finish, gate) = std::sync::mpsc::channel();
        let first = cache.force_refresh("k", LONG, move || {
            gate.recv().unwrap();
            Ok(catalog(&["new"]))
        });
        tokio::pin!(first);
        assert!(futures_util::poll!(&mut first).is_pending());
        release.send(()).unwrap();
        assert!(normal.await.is_none());
        assert!(cache.slots.lock().unwrap()["k"].retry_after.is_none());
        let second = cache.force_refresh("k", LONG, || Ok(catalog(&["duplicate"])));
        tokio::pin!(second);
        assert!(futures_util::poll!(&mut second).is_pending());
        finish.send(()).unwrap();
        let answer = first.await.unwrap();
        assert_eq!(ids(&answer), ["new"]);
        assert_eq!(second.await, Some(answer));
        assert_eq!(cache.slots.lock().unwrap()["k"].latest_generation, 2);
    }

    #[tokio::test]
    async fn an_ask_that_needs_more_than_the_cache_has_asks_the_agent_again() {
        let cache = CatalogCache::new(LONG, LONG);
        let runs = Arc::new(AtomicUsize::new(0));
        cache
            .get(
                "k",
                LONG,
                fetch(&runs, Duration::ZERO, Ok(catalog(&["model-a"]))),
            )
            .await
            .unwrap();
        // Already good enough: no second fetch.
        let kept = cache
            .get_enough(
                "k",
                LONG,
                fetch(&runs, Duration::ZERO, Ok(catalog(&["unused"]))),
                |c| c.model("model-a").is_some(),
            )
            .await
            .unwrap();
        assert_eq!(ids(&kept), ["model-a"]);
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        // A model that appeared since: the Agent is asked again.
        let renewed = cache
            .get_enough(
                "k",
                LONG,
                fetch(&runs, Duration::ZERO, Ok(catalog(&["model-a", "model-b"]))),
                |c| c.model("model-b").is_some(),
            )
            .await
            .unwrap();
        assert_eq!(ids(&renewed), ["model-a", "model-b"]);
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn when_asking_again_fails_the_older_answer_stands() {
        let cache = CatalogCache::new(LONG, LONG);
        let runs = Arc::new(AtomicUsize::new(0));
        cache
            .get(
                "k",
                LONG,
                fetch(&runs, Duration::ZERO, Ok(catalog(&["model-a"]))),
            )
            .await
            .unwrap();
        let answer = cache
            .get_enough(
                "k",
                LONG,
                fetch(&runs, Duration::ZERO, Err("offline".into())),
                |c| c.model("model-b").is_some(),
            )
            .await
            .unwrap();
        assert_eq!(ids(&answer), ["model-a"]);
        // Too slow counts the same.
        let answer = cache
            .get_enough(
                "k",
                Duration::from_millis(10),
                fetch(
                    &runs,
                    Duration::from_millis(200),
                    Ok(catalog(&["model-a", "model-b"])),
                ),
                |c| c.model("model-b").is_some(),
            )
            .await
            .unwrap();
        assert_eq!(ids(&answer), ["model-a"]);
    }

    #[tokio::test]
    async fn an_ask_that_needs_more_than_an_empty_cache_has_waits_for_the_first_fetch() {
        let cache = CatalogCache::new(LONG, LONG);
        let runs = Arc::new(AtomicUsize::new(0));
        let answer = cache
            .get_enough(
                "k",
                LONG,
                fetch(&runs, Duration::from_millis(30), Ok(catalog(&["model-a"]))),
                |c| c.model("model-a").is_some(),
            )
            .await
            .unwrap();
        assert_eq!(ids(&answer), ["model-a"]);
        let nothing = CatalogCache::new(LONG, LONG)
            .get_enough(
                "k",
                Duration::from_millis(10),
                fetch(&runs, Duration::from_millis(200), Ok(catalog(&["model-a"]))),
                |_| true,
            )
            .await;
        assert!(nothing.is_none());
    }
}
