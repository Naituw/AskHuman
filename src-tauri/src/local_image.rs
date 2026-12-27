//! Window-scoped image URLs. Only registered, bounded images can be served by this protocol.
use crate::image_resource::{self, ImageInfo};
use crate::image_thumbnail;
use serde::Serialize;
use std::{
    collections::HashMap,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};
use tauri::http::{Method, Request, Response, StatusCode};

pub const SCHEME: &str = "askhuman-image";
const MAX_SCOPES: usize = 256;
const MAX_IMAGES_PER_SCOPE: usize = 128;
const MAX_SCOPE_PIXELS: u64 = image_resource::ANIMATION_PIXELS;
const GENERATED_PREFIX: &str = "askhuman-preview-images-";

fn is_unc_path(path: &str) -> bool {
    let bytes = path.trim().as_bytes();
    if bytes.len() < 2 || !matches!(bytes[0], b'/' | b'\\') || !matches!(bytes[1], b'/' | b'\\') {
        return false;
    }
    if bytes.len() >= 7
        && bytes[0] == b'\\'
        && bytes[1] == b'\\'
        && bytes[2] == b'?'
        && bytes[3] == b'\\'
        && bytes[4].is_ascii_alphabetic()
        && bytes[5] == b':'
        && matches!(bytes[6], b'\\' | b'/')
    {
        return false;
    }
    true
}

struct GeneratedStore {
    _lock: std::fs::File,
    dir: tempfile::TempDir,
}
fn owner_id(metadata: &std::fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(metadata.uid())
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        None
    }
}
fn cleanup_generated_dirs(root: &Path, now: SystemTime, owner: Option<u32>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with(GENERATED_PREFIX)
            || !entry.file_type().is_ok_and(|kind| kind.is_dir())
        {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if owner_id(&metadata) != owner
            || metadata
                .modified()
                .ok()
                .and_then(|stamp| now.duration_since(stamp).ok())
                .is_none_or(|age| age.as_secs() < 24 * 60 * 60)
        {
            continue;
        }
        let Ok(lock) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(entry.path().join(".lock"))
        else {
            continue;
        };
        // Never reap a different process's live preview files, even after a long request.
        if fs2::FileExt::try_lock_exclusive(&lock).is_err() {
            continue;
        }
        drop(lock);
        let _ = std::fs::remove_dir_all(entry.path());
    }
}
impl GeneratedStore {
    fn create() -> Result<Self, &'static str> {
        let dir = tempfile::Builder::new()
            .prefix(GENERATED_PREFIX)
            .tempdir()
            .map_err(|_| "readFailed")?;
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(dir.path().join(".lock"))
            .map_err(|_| "readFailed")?;
        fs2::FileExt::lock_exclusive(&lock).map_err(|_| "readFailed")?;
        let owner = dir
            .path()
            .metadata()
            .ok()
            .and_then(|metadata| owner_id(&metadata));
        cleanup_generated_dirs(&std::env::temp_dir(), SystemTime::now(), owner);
        Ok(Self { _lock: lock, dir })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    bytes: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}
impl Stamp {
    pub fn read(path: &Path) -> Result<Self, &'static str> {
        let metadata = std::fs::metadata(path).map_err(|_| "readFailed")?;
        if !metadata.is_file() {
            return Err("unsupported");
        }
        if metadata.len() > image_resource::IMAGE_BYTES as u64 {
            return Err("limit");
        }
        Ok(Self {
            bytes: metadata.len(),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            identity: {
                use std::os::unix::fs::MetadataExt;
                (
                    metadata.dev(),
                    metadata.ino(),
                    metadata.ctime(),
                    metadata.ctime_nsec(),
                )
            },
        })
    }
}
#[derive(Clone)]
struct Asset {
    path: PathBuf,
    stamp: Stamp,
    info: ImageInfo,
    references: usize,
    thumbnail: bool,
    generated: Option<Arc<tempfile::NamedTempFile>>,
    inline_bytes: Option<Arc<Vec<u8>>>,
    byte_length: u64,
}
impl Asset {
    fn prepared(&self, token: String) -> Prepared {
        Prepared {
            token,
            width: self.info.width,
            height: self.info.height,
            byte_length: self.byte_length,
            display_pixels: self.info.display_pixels,
        }
    }
}
// Revocation is synchronous. Dropping the last NamedTempFile unlinks it, so transfer
// generated files to the blocking pool after releasing the registry lock.
fn release_generated(
    assets: impl Iterator<Item = Asset>,
) -> Option<tauri::async_runtime::JoinHandle<()>> {
    let files: Vec<_> = assets.filter_map(|asset| asset.generated).collect();
    (!files.is_empty()).then(|| tauri::async_runtime::spawn_blocking(move || drop(files)))
}

struct Scope {
    window: String,
    cached_images: bool,
    remote_request: Option<String>,
    assets: HashMap<String, Asset>,
    pixels: u64,
}
impl Scope {
    fn reuse(&mut self, path: &Path, stamp: Stamp, thumbnail: bool) -> Option<Prepared> {
        let (token, asset) = self
            .assets
            .iter_mut()
            .find(|(_, a)| a.path == path && a.thumbnail == thumbnail && a.stamp == stamp)?;
        asset.references += 1;
        Some(asset.prepared(token.clone()))
    }
}
#[derive(Clone)]
pub struct Registry {
    scopes: Arc<Mutex<HashMap<String, Scope>>>,
    remote_request: Option<String>,
    pub workers: Arc<tokio::sync::Semaphore>,
    generated_store: Arc<Mutex<Option<Arc<GeneratedStore>>>>,
}
impl Default for Registry {
    fn default() -> Self {
        Self {
            scopes: Default::default(),
            remote_request: None,
            workers: Arc::new(tokio::sync::Semaphore::new(1)),
            generated_store: Default::default(),
        }
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Prepared {
    pub token: String,
    pub width: u32,
    pub height: u32,
    pub byte_length: u64,
    pub display_pixels: u64,
}
impl Registry {
    /// The preview reader creates its own scope. Tag it at creation so dismissal can also
    /// revoke it while the reader is inspecting or converting the image.
    pub fn for_remote_request(&self, id: &str) -> Self {
        Self {
            remote_request: Some(id.to_owned()),
            ..self.clone()
        }
    }

    fn generated_store(&self) -> Result<Arc<GeneratedStore>, &'static str> {
        let mut store = self.generated_store.lock().unwrap();
        if store.is_none() {
            *store = Some(Arc::new(GeneratedStore::create()?));
        }
        Ok(store.as_ref().unwrap().clone())
    }
    pub fn create_scope(&self, window: &str) -> Result<String, &'static str> {
        self.scope(window, false)
    }

    fn scope(&self, window: &str, cached_images: bool) -> Result<String, &'static str> {
        let mut scopes = self.scopes.lock().unwrap();
        // Document images share one request budget independent of short-lived preview scopes.
        if cached_images {
            if let Some((id, _)) = scopes.iter().find(|(_, s)| {
                s.cached_images && s.window == window && s.remote_request == self.remote_request
            }) {
                return Ok(id.clone());
            }
        }
        if scopes.len() >= MAX_SCOPES {
            return Err("limit");
        }
        let id = uuid::Uuid::new_v4().to_string();
        scopes.insert(
            id.clone(),
            Scope {
                cached_images,
                window: window.to_owned(),
                remote_request: self.remote_request.clone(),
                assets: HashMap::new(),
                pixels: 0,
            },
        );
        Ok(id)
    }
    pub async fn prepare_remote_cached(
        &self,
        window: &str,
        request_id: &str,
        path: PathBuf,
        thumbnail: bool,
    ) -> Result<Prepared, String> {
        let registry = self.for_remote_request(request_id);
        let scope = registry.scope(window, true)?;
        registry
            .prepare_async(window.to_owned(), scope, path, None, thumbnail)
            .await
    }

    async fn prepare_async(
        self,
        window: String,
        scope: String,
        path: PathBuf,
        project: Option<PathBuf>,
        thumbnail: bool,
    ) -> Result<Prepared, String> {
        let thumbnail = thumbnail && project.is_none();
        let workers = if thumbnail {
            image_thumbnail::WORKERS.clone()
        } else {
            self.workers.clone()
        };
        let permit = workers.acquire_owned().await.map_err(|_| "stale")?;
        tauri::async_runtime::spawn_blocking(move || {
            let _permit = permit;
            if thumbnail {
                self.prepare_thumbnail(&window, &scope, &path)
            } else {
                self.prepare_in(&window, &scope, &path, project.as_deref(), false)
            }
            .map_err(|reason| {
                // Only a missing cache file is a miss. Preserve errors for existing images.
                if self.remote_request.is_some() && !path.is_file() {
                    "notFound".to_owned()
                } else {
                    reason.to_owned()
                }
            })
        })
        .await
        .map_err(|e| e.to_string())?
    }

    pub fn release_scope(
        &self,
        window: &str,
        scope: &str,
    ) -> Option<tauri::async_runtime::JoinHandle<()>> {
        let mut scopes = self.scopes.lock().unwrap();
        if scopes.get(scope)?.window != window {
            return None;
        }
        let removed = scopes.remove(scope)?;
        drop(scopes);
        release_generated(removed.assets.into_values())
    }
    pub fn release_window(&self, window: &str) {
        self.release_scopes(|scope| scope.window == window);
    }
    pub fn release_remote_request(&self, id: &str) {
        self.release_scopes(|scope| scope.remote_request.as_deref() == Some(id));
    }
    fn release_scopes(&self, matches: impl Fn(&Scope) -> bool) {
        let removed: Vec<_> = self
            .scopes
            .lock()
            .unwrap()
            .extract_if(|_, scope| matches(scope))
            .map(|(_, scope)| scope)
            .collect();
        release_generated(
            removed
                .into_iter()
                .flat_map(|scope| scope.assets.into_values()),
        );
    }
    pub fn release_asset(&self, window: &str, scope: &str, token: &str) {
        let mut scopes = self.scopes.lock().unwrap();
        let Some(scope) = scopes.get_mut(scope).filter(|s| s.window == window) else {
            return;
        };
        let Some(asset) = scope.assets.get_mut(token) else {
            return;
        };
        asset.references = asset.references.saturating_sub(1);
        if asset.references == 0 {
            scope.pixels = scope.pixels.saturating_sub(asset.info.display_pixels);
            let removed = scope.assets.remove(token);
            drop(scopes);
            release_generated(removed.into_iter());
        }
    }
    fn active(&self, window: &str, id: &str) -> bool {
        self.scopes
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|s| s.window == window)
    }
    pub fn prepare(&self, window: &str, id: &str, path: &Path) -> Result<Prepared, &'static str> {
        self.prepare_in(window, id, path, None, false)
    }

    pub fn prepare_thumbnail(
        &self,
        window: &str,
        id: &str,
        path: &Path,
    ) -> Result<Prepared, &'static str> {
        self.prepare_in(window, id, path, None, true)
    }

    fn prepare_in(
        &self,
        window: &str,
        id: &str,
        path: &Path,
        project: Option<&Path>,
        thumbnail: bool,
    ) -> Result<Prepared, &'static str> {
        if !self.active(window, id) {
            return Err("stale");
        }
        if is_unc_path(&path.to_string_lossy()) {
            return Err("readFailed");
        }
        let path = path.canonicalize().map_err(|_| "readFailed")?;
        if let Some(root) = project {
            if !root.is_absolute() || is_unc_path(&root.to_string_lossy()) {
                return Err("readFailed");
            }
            let root = root.canonicalize().map_err(|_| "readFailed")?;
            if root.parent().is_none() || !root.is_dir() || !path.starts_with(root) {
                return Err("readFailed");
            }
        }
        let stamp = Stamp::read(&path)?;
        {
            let mut scopes = self.scopes.lock().unwrap();
            let scope = scopes
                .get_mut(id)
                .filter(|s| s.window == window)
                .ok_or("stale")?;
            if let Some(prepared) = scope.reuse(&path, stamp, thumbnail) {
                return Ok(prepared);
            }
        }
        let (info, inline_bytes) = if thumbnail {
            let thumb = image_thumbnail::render_desktop_thumbnail(&path).ok_or("imageFailed")?;
            let info = ImageInfo {
                mime: thumb.mime,
                width: thumb.width,
                height: thumb.height,
                display_pixels: u64::from(thumb.width) * u64::from(thumb.height),
            };
            // Large validated SVGs can be served directly from their source file.
            let inline = (thumb.bytes.len() <= image_thumbnail::DESKTOP_MAX_OUTPUT_BYTES)
                .then(|| Arc::new(thumb.bytes));
            (info, inline)
        } else {
            let bytes = image_resource::read(&path, image_resource::IMAGE_BYTES)?;
            (
                image_resource::inspect(&bytes, &crate::attachment_preview::ext(&path))?,
                None,
            )
        };
        if Stamp::read(&path)? != stamp {
            return Err("readFailed");
        }
        let byte_length = inline_bytes
            .as_ref()
            .map_or(stamp.bytes, |bytes| bytes.len() as u64);
        self.register(
            window,
            id,
            Asset {
                path,
                stamp,
                info,
                references: 1,
                thumbnail,
                generated: None,
                inline_bytes,
                byte_length,
            },
        )
    }

    fn register(&self, window: &str, id: &str, asset: Asset) -> Result<Prepared, &'static str> {
        // A scope can be released or another worker can finish the same file during I/O.
        let mut scopes = self.scopes.lock().unwrap();
        let scope = scopes
            .get_mut(id)
            .filter(|s| s.window == window)
            .ok_or("stale")?;
        if asset.thumbnail {
            if let Some(prepared) = scope.reuse(&asset.path, asset.stamp, true) {
                return Ok(prepared);
            }
        }
        if scope.assets.len() >= MAX_IMAGES_PER_SCOPE
            || scope.pixels.saturating_add(asset.info.display_pixels) > MAX_SCOPE_PIXELS
        {
            return Err("limit");
        }
        let token = uuid::Uuid::new_v4().to_string();
        let prepared = asset.prepared(token.clone());
        scope.pixels += asset.info.display_pixels;
        scope.assets.insert(token, asset);
        Ok(prepared)
    }

    pub fn prepare_generated(
        &self,
        window: &str,
        id: &str,
        source: &Path,
        stamp: Stamp,
        bytes: &[u8],
    ) -> Result<Prepared, &'static str> {
        if !self.active(window, id) {
            return Err("stale");
        }
        if bytes.len() > image_resource::IMAGE_BYTES {
            return Err("limit");
        }
        let info = image_resource::inspect(bytes, "png")?;
        if info.mime != "image/png" {
            return Err("imageFailed");
        }
        let source = source.canonicalize().map_err(|_| "readFailed")?;
        if Stamp::read(&source)? != stamp {
            return Err("readFailed");
        }
        let store = self.generated_store()?;
        let mut file =
            tempfile::NamedTempFile::new_in(store.dir.path()).map_err(|_| "readFailed")?;
        file.write_all(bytes).map_err(|_| "readFailed")?;
        if Stamp::read(&source)? != stamp {
            return Err("readFailed");
        }
        self.register(
            window,
            id,
            Asset {
                path: source,
                stamp,
                info,
                references: 1,
                thumbnail: false,
                generated: Some(Arc::new(file)),
                inline_bytes: None,
                byte_length: bytes.len() as u64,
            },
        )
    }
    fn asset(&self, window: &str, token: &str) -> Option<Asset> {
        self.scopes
            .lock()
            .unwrap()
            .values()
            .filter(|s| s.window == window)
            .find_map(|s| s.assets.get(token).cloned())
    }
    pub fn respond(&self, window: &str, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        if !matches!(*request.method(), Method::GET | Method::HEAD) {
            return response(StatusCode::METHOD_NOT_ALLOWED, "text/plain", Vec::new(), 0);
        }
        let token = request.uri().path().strip_prefix('/').unwrap_or("");
        let Some(asset) = self
            .asset(window, token)
            .filter(|_| request.uri().query().is_none())
        else {
            return response(StatusCode::NOT_FOUND, "text/plain", Vec::new(), 0);
        };
        let content = || -> Result<Vec<u8>, &'static str> {
            if Stamp::read(&asset.path)? != asset.stamp {
                return Err("readFailed");
            }
            if request.method() == Method::HEAD {
                return Ok(Vec::new());
            }
            if let Some(bytes) = &asset.inline_bytes {
                return Ok(bytes.as_ref().clone());
            }
            let content_path = asset
                .generated
                .as_ref()
                .map(|file| file.path())
                .unwrap_or(&asset.path);
            let bytes = image_resource::read(content_path, image_resource::IMAGE_BYTES)?;
            let extension = content_path
                .extension()
                .and_then(|v| v.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let extension = if asset.generated.is_some() {
                "png"
            } else {
                &extension
            };
            if image_resource::inspect(&bytes, extension)? != asset.info
                || Stamp::read(&asset.path)? != asset.stamp
            {
                return Err("readFailed");
            }
            Ok(bytes)
        };
        // Recheck ownership after I/O for every source, including inline images and HEAD.
        match content() {
            Ok(bytes) if self.asset(window, token).is_some() => {
                response(StatusCode::OK, asset.info.mime, bytes, asset.byte_length)
            }
            _ => response(StatusCode::NOT_FOUND, "text/plain", Vec::new(), 0),
        }
    }
}
fn response(status: StatusCode, mime: &str, bytes: Vec<u8>, length: u64) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header("Content-Type", mime)
        .header("Content-Length", length.to_string())
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Content-Security-Policy", "default-src 'none'; sandbox")
        .body(bytes)
        .unwrap()
}

#[tauri::command]
pub fn local_image_create_scope(
    window: tauri::Webview,
    registry: tauri::State<'_, Registry>,
) -> Result<String, String> {
    registry.create_scope(window.label()).map_err(str::to_owned)
}

#[tauri::command]
pub fn local_image_release_scope(
    window: tauri::Webview,
    registry: tauri::State<'_, Registry>,
    scope: String,
) {
    registry.release_scope(window.label(), &scope);
}

#[tauri::command]
pub fn local_image_release_asset(
    window: tauri::Webview,
    registry: tauri::State<'_, Registry>,
    scope: String,
    token: String,
) {
    registry.release_asset(window.label(), &scope, &token);
}

pub async fn prepare_for_window(
    window: tauri::Webview,
    registry: tauri::State<'_, Registry>,
    scope: String,
    path: String,
    project: Option<String>,
    thumbnail: bool,
) -> Result<Prepared, String> {
    registry
        .inner()
        .clone()
        .prepare_async(
            window.label().to_owned(),
            scope,
            path.into(),
            project.map(PathBuf::from),
            thumbnail,
        )
        .await
}

pub fn serve(
    context: tauri::UriSchemeContext<'_, tauri::Wry>,
    request: Request<Vec<u8>>,
    responder: tauri::UriSchemeResponder,
) {
    use tauri::Manager;
    let registry = context.app_handle().state::<Registry>().inner().clone();
    let window = context.webview_label().to_owned();
    tauri::async_runtime::spawn(async move {
        let result = if let Ok(permit) = registry.workers.clone().acquire_owned().await {
            tauri::async_runtime::spawn_blocking(move || {
                let _permit = permit;
                registry.respond(&window, &request)
            })
            .await
            .ok()
        } else {
            None
        };
        responder.respond(result.unwrap_or_else(|| {
            response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "text/plain",
                Vec::new(),
                0,
            )
        }));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn png(path: &Path, width: u32, height: u32) {
        image::RgbaImage::new(width, height).save(path).unwrap();
    }
    fn get(token: &str) -> Request<Vec<u8>> {
        Request::builder()
            .uri(format!("{SCHEME}://localhost/{token}"))
            .body(Vec::new())
            .unwrap()
    }
    #[test]
    fn document_images_use_the_real_project_boundary_even_on_cache_hits() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let outside = temp.path().join("outside.png");
        let inside = root.join("inside.png");
        png(&outside, 3, 4);
        png(&inside, 3, 4);
        let registry = Registry::default();
        let scope = registry.create_scope("popup").unwrap();
        registry.prepare("popup", &scope, &outside).unwrap();
        let load = |path: &Path| registry.prepare_in("popup", &scope, path, Some(&root), false);
        assert!(load(&inside).is_ok());
        assert!(load(&outside).is_err());
        #[cfg(unix)]
        {
            let link = root.join("link.png");
            std::os::unix::fs::symlink(outside, &link).unwrap();
            assert!(load(&link).is_err());
        }
    }
    #[test]
    fn serves_binary_original_only_to_the_owner_and_revokes_it() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("space 中文.png");
        png(&path, 3, 4);
        let registry = Registry::default();
        let scope = registry.create_scope("popup").unwrap();
        let image = registry.prepare("popup", &scope, &path).unwrap();
        assert_eq!((image.width, image.height), (3, 4));
        let result = registry.respond("popup", &get(&image.token));
        assert_eq!(result.status(), StatusCode::OK);
        assert_eq!(result.headers()["Content-Type"], "image/png");
        assert_eq!(result.body(), &std::fs::read(&path).unwrap());
        assert_eq!(
            registry.respond("history", &get(&image.token)).status(),
            StatusCode::NOT_FOUND
        );
        registry.release_scope("history", &scope);
        assert_eq!(
            registry.respond("popup", &get(&image.token)).status(),
            StatusCode::OK
        );
        registry.release_scope("popup", &scope);
        assert_eq!(
            registry.respond("popup", &get(&image.token)).status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            registry.prepare("popup", &scope, &path).unwrap_err(),
            "stale"
        );
    }
    #[test]
    fn thumbnail_scope_charges_only_rendered_pixels_for_large_screenshots() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.png");
        image::RgbImage::new(1440, 3120).save(&source).unwrap();
        let registry = Registry::default();
        let scope = registry.create_scope("history").unwrap();
        let mut pixels = 0;
        for i in 0..21 {
            let path = dir.path().join(format!("screenshot-{i}.png"));
            std::fs::copy(&source, &path).unwrap();
            let thumb = registry
                .prepare_thumbnail("history", &scope, &path)
                .unwrap();
            assert_eq!(thumb.height, image_thumbnail::DESKTOP_MAX_EDGE);
            assert!(thumb.width.abs_diff(236) <= 1);
            assert_eq!(
                thumb.display_pixels,
                u64::from(thumb.width) * u64::from(thumb.height)
            );
            pixels += thumb.display_pixels;
        }
        let scopes = registry.scopes.lock().unwrap();
        assert_eq!(scopes[&scope].assets.len(), 21);
        assert_eq!(scopes[&scope].pixels, pixels);
        assert!(pixels < 1440 * 3120);
    }

    #[tokio::test]
    async fn thumbnail_and_original_tokens_are_separate_and_document_images_stay_full_size() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.png");
        image::RgbImage::new(1024, 512).save(&path).unwrap();
        let registry = Registry::default();
        let scope = registry.create_scope("popup").unwrap();
        let prepare = |project| {
            registry.clone().prepare_async(
                "popup".into(),
                scope.clone(),
                path.clone(),
                project,
                true,
            )
        };
        let (first, second) = tokio::join!(prepare(None), prepare(None));
        let thumb = first.unwrap();
        assert_eq!(thumb.token, second.unwrap().token);
        assert_eq!((thumb.width, thumb.height), (512, 256));
        let full = prepare(Some(dir.path().to_owned())).await.unwrap();
        assert_eq!((full.width, full.height), (1024, 512));
        assert_ne!(thumb.token, full.token);
        assert_eq!(
            full.token,
            registry.prepare("popup", &scope, &path).unwrap().token
        );
        assert_eq!(
            registry.respond("popup", &get(&full.token)).body(),
            &std::fs::read(&path).unwrap()
        );
        let asset = registry.asset("popup", &thumb.token).unwrap();
        assert!(asset.generated.is_none());
        assert!(asset.inline_bytes.is_some());
        registry.release_asset("popup", &scope, &thumb.token);
        let mut request = get(&thumb.token);
        let response = registry.respond("popup", &request);
        assert_eq!(response.headers()["Content-Type"], "image/jpeg");
        assert_eq!(response.body().len() as u64, thumb.byte_length);
        assert_eq!(
            registry.respond("other", &request).status(),
            StatusCode::NOT_FOUND
        );
        *request.method_mut() = Method::HEAD;
        let head = registry.respond("popup", &request);
        assert!(head.body().is_empty());
        assert_eq!(
            head.headers()["Content-Length"],
            thumb.byte_length.to_string()
        );

        png(&path, 4, 3);
        assert_eq!(
            registry.respond("popup", &request).status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            registry.respond("popup", &get(&thumb.token)).status(),
            StatusCode::NOT_FOUND
        );
        let replacement = registry.prepare_thumbnail("popup", &scope, &path).unwrap();
        assert_ne!(replacement.token, thumb.token);
        assert_eq!((replacement.width, replacement.height), (4, 3));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(
            registry.respond("popup", &get(&replacement.token)).status(),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    #[cfg(unix)]
    fn same_size_replacement_with_preserved_mtime_revokes_urls_and_refreshes_the_lru() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.svg");
        let replacement = dir.path().join("replacement.svg");
        let original = b"<svg width='10' height='8' fill='red'/>";
        let updated = b"<svg width='10' height='8' fill='tan'/>";
        std::fs::write(&path, original).unwrap();
        let registry = Registry::default();
        let scope = registry.create_scope("history").unwrap();
        let full = registry.prepare("history", &scope, &path).unwrap();
        let thumb = registry
            .prepare_thumbnail("history", &scope, &path)
            .unwrap();
        assert_eq!(
            registry.respond("history", &get(&thumb.token)).body(),
            original
        );

        let before = Stamp::read(&path).unwrap();
        let mut file = std::fs::File::create(&replacement).unwrap();
        file.write_all(updated).unwrap();
        file.set_modified(before.modified.unwrap()).unwrap();
        std::fs::rename(replacement, &path).unwrap();
        let after = Stamp::read(&path).unwrap();
        assert_eq!(
            (before.bytes, before.modified),
            (after.bytes, after.modified)
        );
        assert_ne!(before, after);
        for token in [&full.token, &thumb.token] {
            assert_eq!(
                registry.respond("history", &get(token)).status(),
                StatusCode::NOT_FOUND
            );
        }
        assert_eq!(
            image_thumbnail::render_desktop_thumbnail(&path)
                .unwrap()
                .bytes,
            updated
        );
        let fresh = registry
            .prepare_thumbnail("history", &scope, &path)
            .unwrap();
        assert_ne!(fresh.token, thumb.token);
        assert_eq!(
            registry.respond("history", &get(&fresh.token)).body(),
            updated
        );
    }

    #[test]
    fn thumbnails_support_icons_tga_and_large_validated_svg_files() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::default();
        let scope = registry.create_scope("todos").unwrap();
        let tga = dir.path().join("transparent.tga");
        png(&tga, 16, 8);
        let ico = Path::new(env!("CARGO_MANIFEST_DIR")).join("icons/icon.ico");
        for path in [&tga, &ico] {
            let thumb = registry.prepare_thumbnail("todos", &scope, path).unwrap();
            let result = registry.respond("todos", &get(&thumb.token));
            assert_eq!(result.status(), StatusCode::OK);
            assert_eq!(result.headers()["Content-Type"], "image/png");
            assert!(image::load_from_memory(result.body()).is_ok());
        }
        let svg = dir.path().join("large.svg");
        let source = format!(
            "<svg width='20' height='7'>{}</svg>",
            " ".repeat(image_thumbnail::DESKTOP_MAX_OUTPUT_BYTES)
        );
        std::fs::write(&svg, &source).unwrap();
        let thumb = registry.prepare_thumbnail("todos", &scope, &svg).unwrap();
        assert!(registry
            .asset("todos", &thumb.token)
            .unwrap()
            .inline_bytes
            .is_none());
        let result = registry.respond("todos", &get(&thumb.token));
        assert_eq!(result.headers()["Content-Type"], "image/svg+xml");
        assert_eq!(result.body(), source.as_bytes());
        assert_eq!(thumb.display_pixels, 140);
        registry.release_scope("todos", &scope);
        assert_eq!(
            registry
                .prepare_thumbnail("todos", &scope, &svg)
                .unwrap_err(),
            "stale"
        );
    }

    #[test]
    fn rejects_arbitrary_paths_replaced_files_and_non_images() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("image.png");
        png(&path, 3, 4);
        let registry = Registry::default();
        let scope = registry.create_scope("popup").unwrap();
        let image = registry.prepare("popup", &scope, &path).unwrap();
        assert_eq!(
            registry.respond("popup", &get("../../image.png")).status(),
            StatusCode::NOT_FOUND
        );
        std::fs::write(&path, "changed").unwrap();
        assert_eq!(
            registry.respond("popup", &get(&image.token)).status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            registry.prepare("other", &scope, &path).unwrap_err(),
            "stale"
        );
        let bad = temp.path().join("not-image.png");
        std::fs::write(&bad, "text").unwrap();
        assert_eq!(
            registry.prepare("popup", &scope, &bad).unwrap_err(),
            "imageFailed"
        );
    }
    #[test]
    fn rejects_bytes_dimensions_animations_and_total_scope_budget() {
        let temp = tempfile::tempdir().unwrap();
        let large = temp.path().join("large.png");
        std::fs::File::create(&large)
            .unwrap()
            .set_len(image_resource::IMAGE_BYTES as u64 + 1)
            .unwrap();
        let registry = Registry::default();
        let scope = registry.create_scope("popup").unwrap();
        assert_eq!(
            registry.prepare("popup", &scope, &large).unwrap_err(),
            "limit"
        );
        let huge = temp.path().join("huge.svg");
        std::fs::write(&huge, "<svg width='10000' height='10000'/>").unwrap();
        assert_eq!(
            registry.prepare("popup", &scope, &huge).unwrap_err(),
            "limit"
        );
        for i in 0..3 {
            let path = temp.path().join(format!("{i}.svg"));
            std::fs::write(&path, "<svg width='6000' height='6000'/>").unwrap();
            let result = registry.prepare("popup", &scope, &path);
            if i < 2 {
                assert!(result.is_ok());
            } else {
                assert_eq!(result.unwrap_err(), "limit");
            }
        }
        let gif = temp.path().join("many.gif");
        let mut encoder = image::codecs::gif::GifEncoder::new(std::fs::File::create(&gif).unwrap());
        for _ in 0..501 {
            encoder
                .encode(&[0, 0, 0, 255], 1, 1, image::ExtendedColorType::Rgba8)
                .unwrap();
        }
        drop(encoder);
        assert_eq!(
            registry.prepare("popup", &scope, &gif).unwrap_err(),
            "limit"
        );
    }
    #[test]
    fn reuses_paths_releases_windows_and_preserves_other_scopes() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("image.png");
        png(&path, 3, 4);
        let registry = Registry::default();
        let popup = registry.create_scope("popup").unwrap();
        let history = registry.create_scope("history").unwrap();
        let first = registry.prepare("popup", &popup, &path).unwrap();
        assert_eq!(
            registry.prepare("popup", &popup, &path).unwrap().token,
            first.token
        );
        let second = registry.prepare("history", &history, &path).unwrap();
        registry.release_window("popup");
        assert_eq!(
            registry.respond("popup", &get(&first.token)).status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            registry.respond("history", &get(&second.token)).status(),
            StatusCode::OK
        );
    }
    #[test]
    fn remote_dismissal_immediately_revokes_only_the_dismissed_requests_images() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("image.png");
        png(&path, 3, 4);
        let registry = Registry::default();
        let load = |reader: &Registry| {
            let scope = reader.create_scope("popup").unwrap();
            get(&reader.prepare("popup", &scope, &path).unwrap().token)
        };
        let first = registry.for_remote_request("remote/first");
        let image = load(&first);
        let history = load(&first);
        let other = load(&registry.for_remote_request("remote/other"));
        let local = load(&registry);
        registry.release_remote_request("remote/first");
        for request in [image, history] {
            assert_eq!(
                registry.respond("popup", &request).status(),
                StatusCode::NOT_FOUND
            );
        }
        for request in [other, local] {
            assert_eq!(registry.respond("popup", &request).status(), StatusCode::OK);
        }
    }

    #[test]
    fn releases_shared_assets_only_after_the_last_reference() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("image.png");
        png(&path, 3, 4);
        let registry = Registry::default();
        let scope = registry.create_scope("history").unwrap();
        let other = registry.create_scope("history").unwrap();
        let first = registry.prepare("history", &scope, &path).unwrap();
        #[cfg(unix)]
        let alias = temp.path().join("alias.png");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        #[cfg(not(unix))]
        let alias = path.clone();
        let second = registry.prepare("history", &scope, &alias).unwrap();
        assert_eq!(first.token, second.token);
        registry.release_asset("popup", &scope, &first.token);
        registry.release_asset("history", &other, &first.token);
        registry.release_asset("history", &scope, &first.token);
        assert_eq!(
            registry.respond("history", &get(&first.token)).status(),
            StatusCode::OK
        );
        registry.release_asset("history", &scope, &second.token);
        assert_eq!(
            registry.respond("history", &get(&first.token)).status(),
            StatusCode::NOT_FOUND
        );
    }
    #[test]
    fn refunds_the_scope_pixel_budget_when_an_asset_is_removed() {
        let temp = tempfile::tempdir().unwrap();
        let registry = Registry::default();
        let scope = registry.create_scope("todos").unwrap();
        let paths: Vec<_> = (0..3)
            .map(|i| {
                let path = temp.path().join(format!("{i}.svg"));
                std::fs::write(&path, "<svg width='6000' height='6000'/>").unwrap();
                path
            })
            .collect();
        let first = registry.prepare("todos", &scope, &paths[0]).unwrap();
        registry.prepare("todos", &scope, &paths[1]).unwrap();
        assert_eq!(
            registry.prepare("todos", &scope, &paths[2]).unwrap_err(),
            "limit"
        );
        registry.release_asset("todos", &scope, &first.token);
        assert!(registry.prepare("todos", &scope, &paths[2]).is_ok());
    }
    #[test]
    fn supports_head_and_rejects_queries_and_write_methods() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("image.png");
        png(&path, 3, 4);
        let registry = Registry::default();
        let scope = registry.create_scope("popup").unwrap();
        let image = registry.prepare("popup", &scope, &path).unwrap();
        let mut request = get(&image.token);
        *request.method_mut() = Method::HEAD;
        let response = registry.respond("popup", &request);
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.body().is_empty());
        *request.method_mut() = Method::POST;
        assert_eq!(
            registry.respond("popup", &request).status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
        assert_eq!(
            registry
                .respond("popup", &get(&format!("{}?path=secret", image.token)))
                .status(),
            StatusCode::NOT_FOUND
        );
    }
    #[tokio::test]
    async fn generated_pngs_serve_binary_bytes_and_delete_the_temporary_file_on_release() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.tga");
        std::fs::write(&source, b"source").unwrap();
        let png_file = temp.path().join("converted.png");
        png(&png_file, 10, 8);
        let bytes = std::fs::read(png_file).unwrap();
        let registry = Registry::default();
        let scope = registry.create_scope("popup").unwrap();
        let prepared = registry
            .prepare_generated(
                "popup",
                &scope,
                &source,
                Stamp::read(&source).unwrap(),
                &bytes,
            )
            .unwrap();
        let generated = registry
            .asset("popup", &prepared.token)
            .unwrap()
            .generated
            .as_ref()
            .unwrap()
            .path()
            .to_path_buf();
        assert!(generated.exists());
        let response = registry.respond("popup", &get(&prepared.token));
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["Content-Type"], "image/png");
        assert_eq!(
            response.headers()["Content-Length"],
            bytes.len().to_string()
        );
        assert_eq!(response.body(), &bytes);
        assert_eq!(
            (prepared.width, prepared.height, prepared.display_pixels),
            (10, 8, 80)
        );
        let cleanup = registry.release_scope("popup", &scope).unwrap();
        assert_eq!(
            registry.respond("popup", &get(&prepared.token)).status(),
            StatusCode::NOT_FOUND
        );
        cleanup.await.unwrap();
        assert!(!generated.exists());
    }
    #[test]
    fn generated_images_reject_changed_sources_invalid_bytes_and_cancelled_scopes() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.ico");
        std::fs::write(&source, b"source").unwrap();
        let stamp = Stamp::read(&source).unwrap();
        let png_file = temp.path().join("converted.png");
        png(&png_file, 2, 3);
        let bytes = std::fs::read(png_file).unwrap();
        let registry = Registry::default();
        let scope = registry.create_scope("popup").unwrap();
        assert!(registry
            .prepare_generated("popup", &scope, &source, stamp, b"not png")
            .is_err());
        std::fs::write(&source, b"changed source").unwrap();
        assert_eq!(
            registry
                .prepare_generated("popup", &scope, &source, stamp, &bytes)
                .unwrap_err(),
            "readFailed"
        );
        registry.release_scope("popup", &scope);
        assert_eq!(
            registry
                .prepare_generated("popup", &scope, &source, stamp, &bytes)
                .unwrap_err(),
            "stale"
        );
    }
    #[test]
    fn orphan_cleanup_preserves_live_locked_stores() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(format!("{GENERATED_PREFIX}live"));
        std::fs::create_dir(&dir).unwrap();
        let lock = std::fs::OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(dir.join(".lock"))
            .unwrap();
        fs2::FileExt::lock_exclusive(&lock).unwrap();
        let owner = owner_id(&dir.metadata().unwrap());
        let later = SystemTime::now() + std::time::Duration::from_secs(48 * 60 * 60);
        cleanup_generated_dirs(root.path(), later, owner);
        assert!(dir.exists());
        drop(lock);
        cleanup_generated_dirs(root.path(), later, owner);
        assert!(!dir.exists());
    }
}
