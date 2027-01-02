use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

type Windows<K> = HashMap<K, VecDeque<Instant>>;

#[derive(Default)]
pub struct CollabRateLimiter {
    pairs: Windows<(String, String)>,
    senders: Windows<String>,
}

fn expire<K>(windows: &mut Windows<K>, now: Instant, secs: u64) {
    windows.retain(|_, times| {
        while times
            .front()
            .is_some_and(|t| now.duration_since(*t).as_secs() >= secs)
        {
            times.pop_front();
        }
        !times.is_empty()
    });
}

impl CollabRateLimiter {
    pub fn check(&mut self, from: &str, to: &str, now: Instant) -> Result<(), Value> {
        expire(&mut self.pairs, now, 300);
        expire(&mut self.senders, now, 60);
        // Both directions consume the same budget to stop ping-pong.
        let pair = (from.min(to).to_owned(), from.max(to).to_owned());
        let limits = [
            (self.pairs.get(&pair), 6, 300, "pair"),
            (self.senders.get(from), 10, 60, "sender"),
        ];
        if let Some((until, scope)) = limits
            .into_iter()
            .filter_map(|(window, cap, secs, scope)| {
                let times = window?;
                (times.len() >= cap).then(|| (times[0] + Duration::from_secs(secs), scope))
            })
            .max_by_key(|(until, _)| *until)
        {
            return Err(json!({"ok":false,"code":"rateLimited","scope":scope,
                "retryAfterSecs":(until-now).as_secs_f64().ceil() as u64,
                "message":"Ask a human to resolve the exchange."}));
        }
        self.pairs.entry(pair).or_default().push_back(now);
        self.senders
            .entry(from.to_owned())
            .or_default()
            .push_back(now);
        Ok(())
    }
}

/// Registry snapshots retain transient currentTool and turnSteps fields.
pub fn resolve_target<'a>(records: &'a [Value], target: &str) -> Result<&'a Value, Value> {
    let unwrapped = crate::agent_refs::target_of_reference(target);
    let effective = unwrapped.as_deref().unwrap_or_else(|| target.trim());
    let (kind, prefix) = effective
        .split_once(':')
        .map_or((None, effective), |(k, s)| (Some(k), s));
    let mut matches: Vec<_> = records
        .iter()
        .filter(|r| {
            !prefix.is_empty()
                && kind.is_none_or(|k| r["kind"] == k)
                && r["sessionId"]
                    .as_str()
                    .is_some_and(|id| id.starts_with(prefix))
        })
        .collect();
    if kind.is_some() && matches.iter().any(|r| r["sessionId"] == prefix) {
        matches.retain(|r| r["sessionId"] == prefix);
    }
    match matches.as_slice() {
        [] => Err(json!({"ok":false,"code":"sessionNotFound","target":target})),
        [one] => Ok(one),
        _ => Err(
            json!({"ok":false,"code":"ambiguousTarget","candidates":matches.iter().map(|r|
            format!("{}:{}",r["kind"].as_str().unwrap(),r["sessionId"].as_str().unwrap())).collect::<Vec<_>>()}),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sliding_limits_are_atomic_and_bidirectional() {
        let mut limiter = CollabRateLimiter::default();
        let t = Instant::now();
        for _ in 0..6 {
            limiter.check("a", "b", t).unwrap();
        }
        assert_eq!(
            limiter.check("b", "a", t).unwrap_err()["retryAfterSecs"],
            300
        );
        for i in 0..4 {
            limiter.check("a", &i.to_string(), t).unwrap();
        }
        assert_eq!(limiter.check("a", "c", t).unwrap_err()["scope"], "sender");
        limiter
            .check("a", "c", t + Duration::from_secs(60))
            .unwrap();
        limiter
            .check("b", "a", t + Duration::from_secs(300))
            .unwrap();
    }
    #[test]
    fn prefix_resolution_fails_closed() {
        let rows = [
            json!({"kind":"pi","sessionId":"abc"}),
            json!({"kind":"codex","sessionId":"abcd"}),
        ];
        assert_eq!(
            resolve_target(&rows, "abc").unwrap_err()["candidates"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(resolve_target(&rows, "pi:a").unwrap(), &rows[0]);
        assert_eq!(resolve_target(&rows, "abcd").unwrap(), &rows[1]);
        assert_eq!(
            resolve_target(&rows, "x").unwrap_err()["code"],
            "sessionNotFound"
        );
    }

    #[test]
    fn resolve_target_accepts_inline_agent_ref_links_and_urls() {
        let rows = [
            json!({"kind":"codex","sessionId":"0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b"}),
            json!({"kind":"claude","sessionId":"a1b2c3d4-0000-4000-8000-000000000001"}),
        ];
        assert_eq!(
            resolve_target(
                &rows,
                "[Fix login](askhuman://agent/Codex:0195a1b2-3c4d-7e8f)"
            )
            .unwrap(),
            &rows[0]
        );
        assert_eq!(
            resolve_target(&rows, "askhuman://agent/claude:a1b2c3d4").unwrap(),
            &rows[1]
        );
    }
}
