//! Small building blocks of the gateway: publish rate limiting, message de-duplication and the
//! ordered outbound queue.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use tokio::sync::oneshot;
use tokio::time::Instant;

use crate::ios::transport::BrokerTransport;
use crate::ios::wire::{
    DEDUP_WINDOW_COUNT, DEDUP_WINDOW_SECS, PUBLISH_BURST, PUBLISH_RATE_PER_SEC,
};

/// Token bucket: `rate` tokens per second up to `burst`.
pub struct TokenBucket {
    rate: f64,
    burst: f64,
    tokens: f64,
    last: Instant,
}

impl TokenBucket {
    pub fn new(rate: f64, burst: f64) -> Self {
        Self {
            rate,
            burst,
            tokens: burst,
            last: Instant::now(),
        }
    }

    /// Reserves one token and returns how long the caller has to wait before using it.
    pub fn reserve(&mut self) -> Duration {
        let now = Instant::now();
        self.tokens = (self.tokens + (now - self.last).as_secs_f64() * self.rate).min(self.burst);
        self.last = now;
        self.tokens -= 1.0;
        if self.tokens >= 0.0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(-self.tokens / self.rate)
        }
    }
}

/// Remembers recent message ids; a message id seen twice within the window is a duplicate.
#[derive(Default)]
pub struct Dedup {
    order: VecDeque<(String, i64)>,
    seen: HashSet<String>,
}

impl Dedup {
    /// Returns `true` when `id` is new (and records it), `false` for a duplicate, invalid id, or
    /// when the unexpired dedup table is full (fail closed so flooding cannot evict active ids).
    pub fn insert(&mut self, id: &str, now_ms: i64) -> bool {
        if id.is_empty() || id.len() > 64 {
            return false;
        }
        let cutoff = now_ms - DEDUP_WINDOW_SECS * 1000;
        while let Some((old, ts)) = self.order.front() {
            if *ts < cutoff {
                self.seen.remove(old);
                self.order.pop_front();
            } else {
                break;
            }
        }
        if self.seen.contains(id) {
            return false;
        }
        if self.seen.len() >= DEDUP_WINDOW_COUNT {
            return false;
        }
        self.seen.insert(id.to_string());
        self.order.push_back((id.to_string(), now_ms));
        true
    }
}

enum Out {
    Publish {
        topic: String,
        payload: Vec<u8>,
        retain: bool,
        announce: bool,
        receipt: Option<String>,
        priority: bool,
    },
    Flush(oneshot::Sender<()>),
}

/// Promote the earliest queued publish of any topic with a waiting priority ACK before a flush.
fn next_index(pending: &VecDeque<Out>) -> usize {
    let mut first_by_topic: HashMap<&str, usize> = HashMap::new();
    for (index, item) in pending.iter().enumerate() {
        let Out::Publish {
            topic, priority, ..
        } = item
        else {
            break;
        };
        let first = *first_by_topic.entry(topic.as_str()).or_insert(index);
        if *priority {
            return first;
        }
    }
    0
}

/// Rate-limited publisher with FIFO ordering per topic.
#[derive(Clone)]
pub struct Outbox {
    tx: UnboundedSender<Out>,
}

impl Outbox {
    pub fn spawn(transport: Arc<dyn BrokerTransport>) -> Self {
        let (tx, mut rx) = unbounded_channel::<Out>();
        tokio::spawn(async move {
            let mut bucket = TokenBucket::new(PUBLISH_RATE_PER_SEC, PUBLISH_BURST);
            let mut pending = VecDeque::new();
            loop {
                if pending.is_empty() {
                    let Some(item) = rx.recv().await else { break };
                    pending.push_back(item);
                }
                if !matches!(pending.front(), Some(Out::Flush(_))) {
                    let wait = bucket.reserve();
                    if !wait.is_zero() {
                        tokio::time::sleep(wait).await;
                    }
                    // Include acknowledgements that arrived while waiting for this slot.
                    while let Ok(item) = rx.try_recv() {
                        pending.push_back(item);
                    }
                }
                let index = next_index(&pending);
                match pending.remove(index).unwrap() {
                    Out::Publish {
                        topic,
                        payload,
                        retain,
                        announce,
                        receipt,
                        ..
                    } => {
                        // A publish the transport refuses (not connected, not authorized) is dropped.
                        let _ = transport
                            .publish_with_traffic(&topic, payload, retain, announce, receipt)
                            .await;
                    }
                    Out::Flush(done) => {
                        let _ = done.send(());
                    }
                }
            }
        });
        Self { tx }
    }

    pub fn send(&self, topic: String, payload: Vec<u8>, retain: bool) {
        self.send_with_traffic(topic, payload, retain, true);
    }

    pub fn send_with_traffic(&self, topic: String, payload: Vec<u8>, retain: bool, announce: bool) {
        let _ = self.tx.send(Out::Publish {
            topic,
            payload,
            retain,
            announce,
            receipt: None,
            priority: false,
        });
    }

    pub fn send_priority(&self, topic: String, payload: Vec<u8>, retain: bool) {
        let _ = self.tx.send(Out::Publish {
            topic,
            payload,
            retain,
            announce: true,
            receipt: None,
            priority: true,
        });
    }

    pub fn send_durable(&self, publication: &crate::ios::multiplex::store::Publication) {
        let _ = self.tx.send(Out::Publish {
            topic: publication.topic.clone(),
            payload: publication.payload.clone(),
            retain: publication.retain,
            announce: true,
            receipt: Some(publication.id.clone()),
            priority: false,
        });
    }

    /// Waits until everything queued so far has been handed to the transport.
    pub async fn flush(&self) {
        let (done_tx, done_rx) = oneshot::channel();
        if self.tx.send(Out::Flush(done_tx)).is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(5), done_rx).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn priority_respects_topic_order_and_flush_barriers() {
        let broker = crate::ios::transport::LoopbackBroker::new();
        let (transport, _events) = broker.connect("publisher", None, None);
        let outbox = Outbox::spawn(transport);
        broker.record_trace();
        outbox.send("a".into(), vec![1], false);
        outbox.send("b".into(), vec![2], false);
        outbox.send_priority("b".into(), vec![3], false);
        outbox.send_priority("c".into(), vec![4], false);
        let (done, flushed) = oneshot::channel();
        outbox.tx.send(Out::Flush(done)).unwrap();
        outbox.send_priority("d".into(), vec![5], false);
        outbox.flush().await;
        flushed.await.unwrap();
        let order: Vec<_> = broker
            .trace()
            .into_iter()
            .map(|(_, bytes)| bytes[0])
            .collect();
        assert_eq!(order, [2, 3, 4, 1, 5]);
    }

    #[tokio::test(start_paused = true)]
    async fn bucket_allows_a_burst_then_paces_at_the_rate() {
        let mut bucket = TokenBucket::new(6.0, 10.0);
        for _ in 0..10 {
            assert_eq!(bucket.reserve(), Duration::ZERO);
        }
        let wait = bucket.reserve();
        assert!(
            wait > Duration::from_millis(150) && wait < Duration::from_millis(180),
            "{wait:?}"
        );
        let next = bucket.reserve();
        assert!(next > wait);
        tokio::time::advance(Duration::from_secs(5)).await;
        assert_eq!(bucket.reserve(), Duration::ZERO);
    }

    #[test]
    fn dedup_rejects_repeats_within_the_window_and_expires_old_ids() {
        let mut dedup = Dedup::default();
        assert!(dedup.insert("a", 0));
        assert!(!dedup.insert("a", 1_000));
        assert!(dedup.insert("b", 2_000));
        // After the window the id is forgotten.
        assert!(dedup.insert("a", DEDUP_WINDOW_SECS * 1000 + 5_000));
    }

    #[test]
    fn dedup_caps_its_memory_without_evicting_unexpired_ids() {
        let mut dedup = Dedup::default();
        for i in 0..DEDUP_WINDOW_COUNT {
            assert!(dedup.insert(&format!("m{i}"), i as i64));
        }
        assert_eq!(dedup.seen.len(), DEDUP_WINDOW_COUNT);
        // Once full with unexpired ids, new ids fail closed instead of evicting earlier ones.
        assert!(!dedup.insert("overflow", DEDUP_WINDOW_COUNT as i64));
        assert!(!dedup.insert("m0", DEDUP_WINDOW_COUNT as i64 + 1));
        assert!(!dedup.insert("", DEDUP_WINDOW_COUNT as i64 + 2));
        assert!(!dedup.insert(&"x".repeat(65), DEDUP_WINDOW_COUNT as i64 + 3));
        // After the dedup window elapses, expired ids are purged and new ids are accepted again.
        let after_window = DEDUP_WINDOW_SECS * 1000 + DEDUP_WINDOW_COUNT as i64 + 10;
        assert!(dedup.insert("after", after_window));
        assert_eq!(dedup.seen.len(), 1);
    }
}
