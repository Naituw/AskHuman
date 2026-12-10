//! Window-scoped, offline-sandboxed HTML document protocol (`askhuman-html:`).
//!
//! Serving sandboxed HTML previews over a dedicated custom URI scheme lets each iframe carry its
//! own HTTP `Content-Security-Policy` header (`script-src 'unsafe-inline'` with zero network access)
//! without inheriting or loosening the parent Tauri window's strict `script-src 'self'` policy.
//! Paired with `<iframe sandbox="allow-scripts" referrerpolicy="no-referrer">` (never
//! `allow-same-origin`), every preview executes in an isolated opaque origin with no access to
//! Tauri IPC, the parent DOM, local files, or the network.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use tauri::{
    http::{Method, Request, Response, StatusCode},
    Manager, State, UriSchemeContext, UriSchemeResponder, Webview,
};

pub const SCHEME: &str = "askhuman-html";
pub const CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
    img-src data:; font-src data:; connect-src 'none'; media-src 'none'; object-src 'none'; \
    frame-src 'none'; base-uri 'none'; form-action 'none'";

/// The largest previewable attachment plus headroom for the wrapper the frontend puts around it
/// (CSP, theme and the annotation runtime add about 22 KiB).
const MAX_DOC_BYTES: usize = crate::attachment_preview::limits::SOURCE_BYTES + 512 * 1024;
const MAX_TOTAL_BYTES: usize = 48 * 1024 * 1024;
const MAX_ENTRIES: usize = 64;

struct Entry {
    window: String,
    bytes: Vec<u8>,
}

#[derive(Default)]
struct Store {
    entries: HashMap<String, Entry>,
    order: VecDeque<String>,
    total_bytes: usize,
}

#[derive(Default)]
pub struct Registry(Mutex<Store>);

impl Registry {
    pub fn register(&self, window: &str, html: String) -> Result<String, &'static str> {
        let bytes = html.into_bytes();
        if bytes.is_empty() || bytes.len() > MAX_DOC_BYTES {
            return Err("limit");
        }
        let token = uuid::Uuid::new_v4().simple().to_string();
        let mut store = self.0.lock().unwrap();
        while store.entries.len() >= MAX_ENTRIES
            || store.total_bytes.saturating_add(bytes.len()) > MAX_TOTAL_BYTES
        {
            let Some(oldest) = store.order.pop_front() else {
                break;
            };
            if let Some(removed) = store.entries.remove(&oldest) {
                store.total_bytes = store.total_bytes.saturating_sub(removed.bytes.len());
            }
        }
        store.total_bytes += bytes.len();
        store.entries.insert(
            token.clone(),
            Entry {
                window: window.to_string(),
                bytes,
            },
        );
        store.order.push_back(token.clone());
        Ok(token)
    }

    pub fn release(&self, window: &str, token: &str) {
        let mut store = self.0.lock().unwrap();
        let owned = store
            .entries
            .get(token)
            .is_some_and(|entry| entry.window == window);
        if !owned {
            return;
        }
        if let Some(removed) = store.entries.remove(token) {
            store.total_bytes = store.total_bytes.saturating_sub(removed.bytes.len());
            store.order.retain(|item| item != token);
        }
    }

    pub fn release_window(&self, window: &str) {
        let mut store = self.0.lock().unwrap();
        let Store {
            entries,
            order,
            total_bytes,
            ..
        } = &mut *store;
        entries.retain(|_, entry| entry.window != window);
        order.retain(|token| entries.contains_key(token));
        *total_bytes = entries.values().map(|entry| entry.bytes.len()).sum();
    }

    fn get(&self, window: &str, token: &str) -> Option<Vec<u8>> {
        self.0
            .lock()
            .unwrap()
            .entries
            .get(token)
            .filter(|entry| entry.window == window)
            .map(|entry| entry.bytes.clone())
    }
}

fn token_from_request(request: &Request<Vec<u8>>) -> Option<&str> {
    if request.uri().query().is_some() {
        return None;
    }
    let raw = request.uri().path().trim_start_matches('/');
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    Some(raw)
}

fn respond_with(
    registry: &Registry,
    window: &str,
    request: &Request<Vec<u8>>,
) -> Response<Vec<u8>> {
    if request.method() != Method::GET {
        return Response::builder()
            .status(StatusCode::METHOD_NOT_ALLOWED)
            .body(Vec::new())
            .unwrap();
    }
    let Some(bytes) = token_from_request(request).and_then(|token| registry.get(window, token))
    else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Vec::new())
            .unwrap();
    };
    let len = bytes.len().to_string();
    Response::builder()
        .status(StatusCode::OK)
        .header("Content-Type", "text/html; charset=utf-8")
        .header("Content-Length", len)
        .header("Content-Security-Policy", CSP)
        .header("Referrer-Policy", "no-referrer")
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .body(bytes)
        .unwrap()
}

pub fn serve<R: tauri::Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let registry = ctx.app_handle().state::<Registry>();
    responder.respond(respond_with(&registry, ctx.webview_label(), &request));
}

#[tauri::command]
pub fn html_sandbox_register(
    window: Webview,
    registry: State<'_, Registry>,
    html: String,
) -> Result<String, String> {
    registry
        .register(window.label(), html)
        .map_err(|reason| reason.to_string())
}

#[tauri::command]
pub fn html_sandbox_release(window: Webview, registry: State<'_, Registry>, token: String) {
    registry.release(window.label(), &token);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_serves_with_offline_csp_and_releases_by_window() {
        let registry = Registry::default();
        let token = registry
            .register("popup", "<html><body>Hi</body></html>".into())
            .unwrap();

        let req = Request::builder()
            .method(Method::GET)
            .uri(format!("askhuman-html://localhost/{token}"))
            .body(Vec::new())
            .unwrap();
        let resp = respond_with(&registry, "popup", &req);
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get("Content-Type").unwrap(),
            "text/html; charset=utf-8"
        );
        assert_eq!(resp.headers().get("Content-Security-Policy").unwrap(), CSP);
        assert_eq!(resp.body(), b"<html><body>Hi</body></html>");
        assert_eq!(
            respond_with(&registry, "history", &req).status(),
            StatusCode::NOT_FOUND
        );

        // Another window cannot release a token it does not own.
        registry.release("history", &token);
        assert_eq!(
            respond_with(&registry, "popup", &req).status(),
            StatusCode::OK
        );

        // Destroying the owning window removes the document.
        registry.release_window("popup");
        assert_eq!(
            respond_with(&registry, "popup", &req).status(),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn rejects_empty_oversized_and_non_get_requests() {
        let registry = Registry::default();
        assert!(registry.register("popup", String::new()).is_err());
        assert!(registry
            .register("popup", "a".repeat(MAX_DOC_BYTES + 1))
            .is_err());

        let token = registry.register("popup", "<p>ok</p>".into()).unwrap();
        let post = Request::builder()
            .method(Method::POST)
            .uri(format!("askhuman-html://localhost/{token}"))
            .body(Vec::new())
            .unwrap();
        assert_eq!(
            respond_with(&registry, "popup", &post).status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
    }
}
