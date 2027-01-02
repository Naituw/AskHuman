//! The Mac projection keeps request thumbnails and full text before the phone's fitting pass.

use std::sync::{Arc, OnceLock};

use crate::ios::{
    crypto, envelope, message_refs,
    wire::{RequestView, INLINE_REQUEST_BYTES, MAX_PLAIN_BYTES},
};

pub fn inline_size(plain: usize, packed: usize) -> bool {
    plain <= MAX_PLAIN_BYTES && packed <= INLINE_REQUEST_BYTES
}

pub fn fits_inline(bytes: &[u8]) -> bool {
    bytes.len() <= MAX_PLAIN_BYTES && inline_size(bytes.len(), envelope::compress(bytes).len())
}

/// On-demand cache of Mac projections per `(message_refs, agent_refs)` capability pair.
///
/// Stores a single [`Arc<RequestView>`] upfront (zero extra clones when a request arrives) and
/// shares the same [`MacView`] across capability combinations whenever the request lacks
/// `todo-ref` or `agent-ref` links. Phone-only deliveries never clone or serialize any Mac view.
pub struct MacViewCache {
    base: Arc<RequestView>,
    has_todo: bool,
    has_agent: bool,
    all: OnceLock<MacView>,
    todo_only: OnceLock<MacView>,
    agent_only: OnceLock<MacView>,
    plain: OnceLock<MacView>,
}

impl MacViewCache {
    pub fn new(base: RequestView) -> Self {
        let has_todo = message_refs::request_has_todo_refs(&base);
        let has_agent = message_refs::request_has_agent_refs(&base);
        Self {
            base: Arc::new(base),
            has_todo,
            has_agent,
            all: OnceLock::new(),
            todo_only: OnceLock::new(),
            agent_only: OnceLock::new(),
            plain: OnceLock::new(),
        }
    }

    /// Return the lazy Mac projection matching the receiving peer's negotiated
    /// `(message_refs, agent_refs)`, sharing variants when flattening would be a no-op.
    pub fn get(&self, message_refs: bool, agent_refs: bool) -> &MacView {
        let keep_todo = message_refs || !self.has_todo;
        let keep_agent = agent_refs || !self.has_agent;
        match (keep_todo, keep_agent) {
            (true, true) => self.all.get_or_init(|| MacView::new((*self.base).clone())),
            (true, false) => self.todo_only.get_or_init(|| {
                let mut view = (*self.base).clone();
                message_refs::flatten_request_for(&mut view, true, false);
                MacView::new(view)
            }),
            (false, true) => self.agent_only.get_or_init(|| {
                let mut view = (*self.base).clone();
                message_refs::flatten_request_for(&mut view, false, true);
                MacView::new(view)
            }),
            (false, false) => self.plain.get_or_init(|| {
                let mut view = (*self.base).clone();
                message_refs::flatten_request(&mut view);
                MacView::new(view)
            }),
        }
    }
}

pub struct MacView {
    pub request: RequestView,
    pub bytes: Vec<u8>,
    pub sha256: String,
    pub inline: bool,
}

impl MacView {
    pub fn new(mut request: RequestView) -> Self {
        request.popup_kind.get_or_insert_with(|| {
            if request.ask.as_ref().is_some_and(|a| a.r#async) {
                "note".into()
            } else {
                request.kind.clone()
            }
        });
        request.content_hash.clear();
        let content = serde_json::to_vec(&request).expect("request serializes");
        request.content_hash = crypto::sha256_hex(&content);
        let bytes = serde_json::to_vec(&request).expect("request serializes");
        let inline = fits_inline(&bytes);
        let sha256 = crypto::sha256_hex(&bytes);
        Self {
            request,
            bytes,
            sha256,
            inline,
        }
    }

    pub fn metadata(&self) -> RequestView {
        RequestView {
            ask: None,
            confirm: None,
            inline_assets: Vec::new(),
            ..self.request.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ios::gateway::testkit::sample_ask;

    #[test]
    fn plain_requests_share_one_cached_mac_view_across_all_capability_pairs() {
        let (_, view) = sample_ask("r-shared");
        let cache = MacViewCache::new(view);
        let a = cache.get(true, true) as *const MacView;
        let b = cache.get(true, false) as *const MacView;
        let c = cache.get(false, true) as *const MacView;
        let d = cache.get(false, false) as *const MacView;
        assert_eq!(a, b);
        assert_eq!(a, c);
        assert_eq!(a, d);
    }
}
