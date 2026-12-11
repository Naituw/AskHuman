//! The original request projection, before the phone's thumbnail and text fitting pass.

use crate::ios::{
    crypto, envelope,
    wire::{RequestView, INLINE_REQUEST_BYTES, MAX_PLAIN_BYTES},
};

pub fn inline_size(plain: usize, packed: usize) -> bool {
    plain <= MAX_PLAIN_BYTES && packed <= INLINE_REQUEST_BYTES
}

pub fn fits_inline(bytes: &[u8]) -> bool {
    bytes.len() <= MAX_PLAIN_BYTES && inline_size(bytes.len(), envelope::compress(bytes).len())
}

pub type DeferredMacView = std::sync::LazyLock<MacView, Box<dyn FnOnce() -> MacView + Send + Sync>>;

pub struct MacView {
    pub request: RequestView,
    pub bytes: Vec<u8>,
    pub sha256: String,
    pub inline: bool,
}

impl MacView {
    /// A phone-only delivery never serializes or compresses the Mac projection.
    pub fn defer(request: RequestView) -> DeferredMacView {
        std::sync::LazyLock::new(Box::new(move || Self::new(request)))
    }
    pub fn new(mut request: RequestView) -> Self {
        if let Some(ask) = &mut request.ask {
            for file in &mut ask.message.files {
                file.thumb = None;
            }
        }
        for inline in &mut request.inline_assets {
            if let Some(asset) = &mut inline.asset {
                asset.thumb = None;
            }
        }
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
            ..self.request.clone()
        }
    }
}
