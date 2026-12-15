//! Shared npm registry client, integrity verification, and bounded `.tgz` single-entry extraction.
//!
//! Every in-app self-update network operation (version check, Direct binary download, and release
//! notes lookup) flows through this module against `https://registry.npmjs.org` without redirects
//! and with fail-closed SHA-512 SRI verification.

use super::{DownloadProgress, ProgressCb, NPM_PACKAGE};
use anyhow::{anyhow, Context, Result};
use base64::Engine;
use flate2::read::GzDecoder;
use serde_json::Value;
use sha2::{Digest, Sha512};
use std::io::{self, Read, Write};
use std::path::Path;

/// Official npm registry origin pinned by all Direct updater and release-notes requests.
pub const NPM_REGISTRY_ORIGIN: &str = "https://registry.npmjs.org";

/// Verified version metadata returned by the npm registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NpmVersionDist {
    pub package: String,
    pub version: String,
    pub tarball: String,
    pub integrity_sha512: [u8; 64],
}

/// Returns the `(npm_package_name, archive_entry_path)` for the current platform.
pub fn platform_package_and_entry() -> Option<(&'static str, &'static str)> {
    match super::platform_key()? {
        "darwin-arm64" => Some(("@humaninloop/darwin-arm64", "package/bin/AskHuman")),
        "darwin-x64" => Some(("@humaninloop/darwin-x64", "package/bin/AskHuman")),
        "linux-x64" => Some(("@humaninloop/linux-x64", "package/bin/AskHuman")),
        "win32-x64" => Some(("@humaninloop/win32-x64", "package/bin/AskHuman.exe")),
        _ => None,
    }
}

/// Returns true iff `version` is a canonical stable `MAJOR.MINOR.PATCH` string (no `v` prefix,
/// no prerelease or build metadata, no leading zeros on multi-digit segments).
pub fn is_canonical_stable_version(version: &str) -> bool {
    let mut segments = version.split('.');
    let Some(major) = segments.next() else {
        return false;
    };
    let Some(minor) = segments.next() else {
        return false;
    };
    let Some(patch) = segments.next() else {
        return false;
    };
    if segments.next().is_some() {
        return false;
    }
    [major, minor, patch].into_iter().all(|seg| {
        !seg.is_empty()
            && seg.bytes().all(|b| b.is_ascii_digit())
            && (seg.len() == 1 || !seg.starts_with('0'))
    })
}

/// Parses a W3C SRI `sha512-<base64>` digest into its raw 64-byte value.
pub fn parse_sha512_sri(raw: &str) -> Result<[u8; 64]> {
    let encoded = raw
        .trim()
        .strip_prefix("sha512-")
        .ok_or_else(|| anyhow!("npm integrity digest must use sha512 SRI"))?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .context("failed to base64-decode npm sha512 integrity digest")?;
    decoded
        .try_into()
        .map_err(|_| anyhow!("npm sha512 integrity digest must decode to 64 bytes"))
}

fn unscoped_package_name(package: &str) -> &str {
    package.rsplit('/').next().unwrap_or(package)
}

/// Validates that `raw` points to the exact expected tarball path on `https://registry.npmjs.org`
/// with no credentials, non-default port, query string, or fragment.
#[cfg(test)]
pub fn validate_npm_tarball_url(
    raw: &str,
    expected_package: &str,
    expected_version: &str,
) -> Result<reqwest::Url> {
    validate_tarball_url_with_origin(
        raw,
        NPM_REGISTRY_ORIGIN,
        expected_package,
        expected_version,
        true,
    )
}

fn validate_tarball_url_with_origin(
    raw: &str,
    expected_origin: &str,
    expected_package: &str,
    expected_version: &str,
    require_https: bool,
) -> Result<reqwest::Url> {
    if !is_canonical_stable_version(expected_version) {
        return Err(anyhow!(
            "refusing non-canonical version for tarball URL: {expected_version}"
        ));
    }
    let origin = reqwest::Url::parse(expected_origin)
        .map_err(|_| anyhow!("invalid expected registry origin"))?;
    let parsed = reqwest::Url::parse(raw.trim()).map_err(|_| anyhow!("invalid npm tarball URL"))?;

    if require_https && parsed.scheme() != "https" {
        return Err(anyhow!("npm tarball URL must use HTTPS"));
    }
    if parsed.scheme() != origin.scheme() {
        return Err(anyhow!("npm tarball URL scheme mismatch"));
    }
    let expected_host = origin.host_str().map(str::to_ascii_lowercase);
    let actual_host = parsed.host_str().map(str::to_ascii_lowercase);
    if actual_host.is_none() || actual_host != expected_host {
        return Err(anyhow!("npm tarball URL host is not allowed"));
    }
    if parsed.port() != origin.port() {
        return Err(anyhow!("npm tarball URL uses a non-default port"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(anyhow!("npm tarball URL must not contain credentials"));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(anyhow!(
            "npm tarball URL must not contain query or fragment"
        ));
    }

    let unscoped = unscoped_package_name(expected_package);
    let expected_path = format!("/{expected_package}/-/{unscoped}-{expected_version}.tgz");
    if parsed.path() != expected_path {
        return Err(anyhow!(
            "npm tarball URL path mismatch: expected {expected_path}, got {}",
            parsed.path()
        ));
    }
    Ok(parsed)
}

fn build_client(timeout_secs: u64) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(format!("AskHuman/{}", super::current_version()))
        .timeout(std::time::Duration::from_secs(timeout_secs))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("failed to build npm HTTP client")
}

fn npm_metadata_client() -> Result<&'static reqwest::Client> {
    static CLIENT: std::sync::OnceLock<Result<reqwest::Client, String>> =
        std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| build_client(30).map_err(|e| e.to_string()))
        .as_ref()
        .map_err(|e| anyhow!("{e}"))
}

fn npm_download_client() -> Result<&'static reqwest::Client> {
    static CLIENT: std::sync::OnceLock<Result<reqwest::Client, String>> =
        std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| build_client(120).map_err(|e| e.to_string()))
        .as_ref()
        .map_err(|e| anyhow!("{e}"))
}

fn parse_version_dist(
    meta: &Value,
    expected_package: &str,
    expected_version: Option<&str>,
    expected_origin: &str,
    require_https: bool,
) -> Result<NpmVersionDist> {
    let returned_name = meta
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("npm metadata missing package name"))?;
    if returned_name != expected_package {
        return Err(anyhow!(
            "npm metadata package mismatch: expected {expected_package}, got {returned_name}"
        ));
    }

    let returned_version = meta
        .get("version")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("npm metadata missing version"))?;
    if !is_canonical_stable_version(returned_version) {
        return Err(anyhow!(
            "npm metadata returned non-stable version: {returned_version}"
        ));
    }
    if let Some(expected) = expected_version {
        if returned_version != expected {
            return Err(anyhow!(
                "npm metadata version mismatch: expected {expected}, got {returned_version}"
            ));
        }
    }

    let dist = meta
        .get("dist")
        .ok_or_else(|| anyhow!("npm metadata missing dist object"))?;
    let tarball_raw = dist
        .get("tarball")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("npm metadata missing dist.tarball"))?;
    let tarball = validate_tarball_url_with_origin(
        tarball_raw,
        expected_origin,
        expected_package,
        returned_version,
        require_https,
    )?;
    let integrity_raw = dist
        .get("integrity")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("npm metadata missing dist.integrity"))?;
    let integrity_sha512 = parse_sha512_sri(integrity_raw)?;

    Ok(NpmVersionDist {
        package: expected_package.to_string(),
        version: returned_version.to_string(),
        tarball: tarball.into(),
        integrity_sha512,
    })
}

/// Fetches the latest stable `askhuman` metadata from `https://registry.npmjs.org/askhuman/latest`.
pub async fn fetch_latest_main(fresh: bool) -> Result<NpmVersionDist> {
    fetch_latest_main_from(NPM_REGISTRY_ORIGIN, true, fresh).await
}

pub(crate) async fn fetch_latest_main_from(
    origin: &str,
    require_https: bool,
    fresh: bool,
) -> Result<NpmVersionDist> {
    let url = format!("{}/{}/latest", origin.trim_end_matches('/'), NPM_PACKAGE);
    fetch_metadata_url(&url, NPM_PACKAGE, None, origin, require_https, fresh).await
}

/// Fetches exact version metadata for `package@version` from `origin`.
pub(crate) async fn fetch_package_version_from(
    origin: &str,
    require_https: bool,
    package: &str,
    version: &str,
    fresh: bool,
) -> Result<NpmVersionDist> {
    if !is_canonical_stable_version(version) {
        return Err(anyhow!(
            "refusing non-canonical version lookup for {package}: {version}"
        ));
    }
    let url = format!("{}/{package}/{version}", origin.trim_end_matches('/'));
    fetch_metadata_url(&url, package, Some(version), origin, require_https, fresh).await
}

async fn fetch_metadata_url(
    url: &str,
    expected_package: &str,
    expected_version: Option<&str>,
    expected_origin: &str,
    require_https: bool,
    fresh: bool,
) -> Result<NpmVersionDist> {
    let mut request = npm_metadata_client()?
        .get(url)
        .header("Accept", "application/json");
    if fresh {
        request = request
            .header(reqwest::header::CACHE_CONTROL, "no-cache")
            .header(reqwest::header::PRAGMA, "no-cache");
    }
    let resp = request
        .send()
        .await
        .with_context(|| format!("npm registry request failed for {expected_package}"))?;
    if !resp.status().is_success() {
        return Err(anyhow!(
            "npm registry returned HTTP {} for {expected_package}",
            resp.status()
        ));
    }
    let meta = resp
        .json::<Value>()
        .await
        .context("failed to parse npm registry JSON metadata")?;
    parse_version_dist(
        &meta,
        expected_package,
        expected_version,
        expected_origin,
        require_https,
    )
}

/// Streams `dist.tarball` into `writer` while computing SHA-512 in a single pass, enforcing
/// `max_bytes` and failing closed if the digest does not match `dist.integrity_sha512`.
pub(crate) async fn download_verified_tarball_from<W: Write>(
    expected_origin: &str,
    require_https: bool,
    dist: &NpmVersionDist,
    writer: &mut W,
    max_bytes: u64,
    progress: Option<ProgressCb>,
) -> Result<u64> {
    let parsed_url = validate_tarball_url_with_origin(
        &dist.tarball,
        expected_origin,
        &dist.package,
        &dist.version,
        require_https,
    )?;
    let mut resp = npm_download_client()?
        .get(parsed_url)
        .send()
        .await
        .context("npm tarball download request failed")?;
    if !resp.status().is_success() {
        return Err(anyhow!(
            "npm tarball download failed: HTTP {}",
            resp.status()
        ));
    }
    let total = resp.content_length();
    if let Some(len) = total {
        if len > max_bytes {
            return Err(anyhow!(
                "npm tarball exceeds size limit ({len} > {max_bytes} bytes)"
            ));
        }
    }

    let mut hasher = Sha512::new();
    let mut downloaded: u64 = 0;
    while let Some(chunk) = resp
        .chunk()
        .await
        .context("failed while reading npm tarball stream")?
    {
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        if downloaded > max_bytes {
            return Err(anyhow!(
                "npm tarball exceeded size limit ({downloaded} > {max_bytes} bytes)"
            ));
        }
        hasher.update(&chunk);
        writer
            .write_all(&chunk)
            .context("failed while writing npm tarball")?;
        if let Some(cb) = &progress {
            let percentage = match total {
                Some(t) if t > 0 => (downloaded as f64 / t as f64) * 100.0,
                _ => 0.0,
            };
            cb(DownloadProgress {
                downloaded,
                total,
                percentage,
            });
        }
    }
    writer.flush().context("failed to flush npm tarball")?;

    let actual: [u8; 64] = hasher.finalize().into();
    if actual != dist.integrity_sha512 {
        return Err(anyhow!(
            "npm tarball SHA-512 integrity check failed; aborting update"
        ));
    }
    Ok(downloaded)
}

/// Reader wrapper that enforces a hard cap on total decompressed bytes read from a `.tgz` stream,
/// bounding both skipped archive entries and GNU/PAX headers before reaching the target entry.
struct BoundedReader<R> {
    inner: R,
    remaining: u64,
}

impl<R: Read> Read for BoundedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.remaining == 0 {
            let mut probe = [0u8; 1];
            return match self.inner.read(&mut probe)? {
                0 => Ok(0),
                _ => Err(io::Error::other("archive exceeds uncompressed size limit")),
            };
        }
        let max_read = (buf.len() as u64).min(self.remaining) as usize;
        let n = self.inner.read(&mut buf[..max_read])?;
        self.remaining -= n as u64;
        Ok(n)
    }
}

fn normalize_tar_entry_path(path: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => continue,
            std::path::Component::Normal(seg) => {
                let s = seg.to_str()?;
                if s.contains('\0') {
                    return None;
                }
                parts.push(s);
            }
            std::path::Component::ParentDir
            | std::path::Component::RootDir
            | std::path::Component::Prefix(_) => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Extracts a single exact regular file (`expected_path`) from a `.tgz` stream into `writer`.
///
/// Unrelated archive entries are ignored without touching the filesystem, while total
/// decompressed bytes across the entire archive are capped at `max_archive_uncompressed_bytes`.
/// Returns `Ok(Some(bytes_written))` when extracted, `Ok(None)` when absent, or `Err` on
/// invalid entry types, size caps, truncation, or archive corruption.
pub fn extract_single_file_from_tgz<R: Read, W: Write>(
    reader: R,
    expected_path: &str,
    max_archive_uncompressed_bytes: u64,
    max_entry_bytes: u64,
    writer: &mut W,
) -> Result<Option<u64>> {
    let decoder = GzDecoder::new(reader);
    let bounded = BoundedReader {
        inner: decoder,
        remaining: max_archive_uncompressed_bytes,
    };
    let mut archive = tar::Archive::new(bounded);
    let entries = archive
        .entries()
        .context("failed to read entries from npm tarball")?;

    for entry_result in entries {
        let mut entry = entry_result.context("corrupt or oversized npm tarball entry")?;
        let raw_path = entry
            .path()
            .context("invalid path inside npm tarball")?
            .into_owned();
        let Some(normalized) = normalize_tar_entry_path(&raw_path) else {
            continue;
        };
        if normalized != expected_path {
            continue;
        }
        if !entry.header().entry_type().is_file() {
            return Err(anyhow!(
                "refusing non-regular entry for {expected_path} inside npm tarball"
            ));
        }
        let declared_size = entry.size();
        if declared_size > max_entry_bytes {
            return Err(anyhow!(
                "entry {expected_path} exceeds size limit ({declared_size} > {max_entry_bytes} bytes)"
            ));
        }
        let copied = io::copy(&mut entry, writer)
            .with_context(|| format!("failed extracting {expected_path} from npm tarball"))?;
        writer
            .flush()
            .with_context(|| format!("failed flushing extracted {expected_path}"))?;
        if copied != declared_size {
            return Err(anyhow!(
                "truncated extraction for {expected_path}: expected {declared_size} bytes, got {copied}"
            ));
        }
        return Ok(Some(copied));
    }
    Ok(None)
}

#[cfg(test)]
pub(crate) mod testkit {
    use base64::Engine;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use sha2::{Digest, Sha512};
    use std::io::Write;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// Builds a `.tgz` byte buffer containing `(path, data)` regular-file entries.
    pub fn build_tgz(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            for (path, data) in files {
                let mut header = tar::Header::new_gnu();
                header.set_size(data.len() as u64);
                header.set_mode(0o755);
                header.set_entry_type(tar::EntryType::Regular);
                header.set_cksum();
                builder.append_data(&mut header, path, *data).unwrap();
            }
            builder.finish().unwrap();
        }
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&tar_bytes).unwrap();
        gz.finish().unwrap()
    }

    pub fn sha512_sri(bytes: &[u8]) -> String {
        let digest = Sha512::digest(bytes);
        format!(
            "sha512-{}",
            base64::engine::general_purpose::STANDARD.encode(digest)
        )
    }

    /// Minimal HTTP/1.1 mock server for hermetic registry tests.
    /// `build_routes` receives the bound `http://127.0.0.1:<port>` origin.
    pub async fn spawn_mock_http(
        build_routes: impl FnOnce(&str) -> std::collections::HashMap<String, (u16, String, Vec<u8>)>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let origin = format!("http://127.0.0.1:{}", addr.port());
        let routes = build_routes(&origin);
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let routes = routes.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let Ok(n) = stream.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let (status, content_type, body) = routes
                        .get(path)
                        .cloned()
                        .unwrap_or_else(|| (404, "text/plain".to_string(), b"not found".to_vec()));
                    let reason = match status {
                        200 => "OK",
                        302 => "Found",
                        404 => "Not Found",
                        _ => "Error",
                    };
                    let extra = if status == 302 {
                        "Location: http://127.0.0.1/redirected\r\n"
                    } else {
                        ""
                    };
                    let header = format!(
                        "HTTP/1.1 {status} {reason}\r\n\
                         Content-Type: {content_type}\r\n\
                         Content-Length: {}\r\n\
                         {extra}\
                         Connection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                });
            }
        });
        (origin, handle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use serde_json::json;
    use std::collections::HashMap;

    #[test]
    fn canonical_stable_version_rejects_prereleases_and_garbage() {
        assert!(is_canonical_stable_version("0.21.1"));
        assert!(is_canonical_stable_version("1.0.0"));
        assert!(is_canonical_stable_version("12.34.56"));

        assert!(!is_canonical_stable_version(""));
        assert!(!is_canonical_stable_version("v0.21.1"));
        assert!(!is_canonical_stable_version("0.21.2-rc.1"));
        assert!(!is_canonical_stable_version("0.21.2+build.1"));
        assert!(!is_canonical_stable_version("0.21"));
        assert!(!is_canonical_stable_version("0.21.1.0"));
        assert!(!is_canonical_stable_version("01.2.3"));
        assert!(!is_canonical_stable_version("0.21.1 "));
    }

    #[test]
    fn sha512_sri_parser_enforces_algorithm_and_length() {
        let good = testkit::sha512_sri(b"hello");
        let parsed = parse_sha512_sri(&good).unwrap();
        assert_eq!(parsed.as_slice(), Sha512::digest(b"hello").as_slice());

        assert!(parse_sha512_sri("sha256-aaaa").is_err());
        assert!(parse_sha512_sri("sha512-not-valid-base64!!!").is_err());
        let short = format!(
            "sha512-{}",
            base64::engine::general_purpose::STANDARD.encode([0u8; 32])
        );
        assert!(parse_sha512_sri(&short).is_err());
    }

    #[test]
    fn npm_tarball_url_pins_origin_package_version_and_forbids_auth() {
        assert!(validate_npm_tarball_url(
            "https://registry.npmjs.org/@humaninloop/darwin-arm64/-/darwin-arm64-0.21.1.tgz",
            "@humaninloop/darwin-arm64",
            "0.21.1",
        )
        .is_ok());
        assert!(validate_npm_tarball_url(
            "https://registry.npmjs.org/askhuman/-/askhuman-0.21.1.tgz",
            "askhuman",
            "0.21.1",
        )
        .is_ok());

        // Reject HTTP, non-registry host, non-default port, credentials, query, and mismatched pkg/version.
        for bad in [
            "http://registry.npmjs.org/askhuman/-/askhuman-0.21.1.tgz",
            "https://evil.registry.npmjs.org/askhuman/-/askhuman-0.21.1.tgz",
            "https://registry.npmjs.org:8443/askhuman/-/askhuman-0.21.1.tgz",
            "https://user:pass@registry.npmjs.org/askhuman/-/askhuman-0.21.1.tgz",
            "https://registry.npmjs.org/askhuman/-/askhuman-0.21.1.tgz?x=1",
            "https://registry.npmjs.org/askhuman/-/askhuman-0.21.1.tgz#frag",
            "https://registry.npmjs.org/other/-/other-0.21.1.tgz",
            "https://registry.npmjs.org/askhuman/-/askhuman-0.21.0.tgz",
        ] {
            assert!(
                validate_npm_tarball_url(bad, "askhuman", "0.21.1").is_err(),
                "expected rejection for {bad}"
            );
        }
    }

    #[test]
    fn extract_single_file_handles_valid_missing_symlink_and_oversized() {
        let tgz = testkit::build_tgz(&[
            ("package/package.json", br#"{"name":"askhuman"}"#),
            ("package/bin/AskHuman", b"binary-bytes"),
        ]);
        let mut out = Vec::new();
        let extracted = extract_single_file_from_tgz(
            io::Cursor::new(&tgz),
            "package/bin/AskHuman",
            1024 * 1024,
            1024,
            &mut out,
        )
        .unwrap();
        assert_eq!(extracted, Some(12));
        assert_eq!(out, b"binary-bytes");

        // Missing entry returns Ok(None).
        let mut out = Vec::new();
        let missing = extract_single_file_from_tgz(
            io::Cursor::new(&tgz),
            "package/release-notes.json",
            1024 * 1024,
            1024,
            &mut out,
        )
        .unwrap();
        assert_eq!(missing, None);

        // Symlink at expected path is refused.
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            header.set_cksum();
            builder
                .append_link(&mut header, "package/bin/AskHuman", "/etc/passwd")
                .unwrap();
            builder.finish().unwrap();
        }
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&tar_bytes).unwrap();
        let symlink_tgz = gz.finish().unwrap();
        let mut out = Vec::new();
        assert!(extract_single_file_from_tgz(
            io::Cursor::new(&symlink_tgz),
            "package/bin/AskHuman",
            1024 * 1024,
            1024,
            &mut out,
        )
        .is_err());

        // Large preceding entry hits the archive-wide decompressed bound before reaching target.
        let filler = vec![b'A'; 16 * 1024];
        let big_tgz = testkit::build_tgz(&[
            ("package/filler.bin", &filler),
            ("package/bin/AskHuman", b"ok"),
        ]);
        let mut out = Vec::new();
        assert!(extract_single_file_from_tgz(
            io::Cursor::new(&big_tgz),
            "package/bin/AskHuman",
            4 * 1024,
            1024,
            &mut out,
        )
        .is_err());
    }

    #[tokio::test]
    async fn mock_registry_verifies_sha512_rejects_redirects_and_version_mismatch() {
        let tgz = testkit::build_tgz(&[("package/bin/AskHuman", b"hello-bin")]);
        let sri = testkit::sha512_sri(&tgz);
        let tgz_for_routes = tgz.clone();
        let (origin, server) = testkit::spawn_mock_http(move |origin| {
            let mut r = HashMap::new();
            r.insert(
                "/askhuman/latest".to_string(),
                (
                    200,
                    "application/json".to_string(),
                    serde_json::to_vec(&json!({
                        "name": "askhuman",
                        "version": "0.21.2",
                        "dist": {
                            "tarball": format!("{origin}/askhuman/-/askhuman-0.21.2.tgz"),
                            "integrity": sri,
                        }
                    }))
                    .unwrap(),
                ),
            );
            r.insert(
                "/askhuman/-/askhuman-0.21.2.tgz".to_string(),
                (200, "application/octet-stream".to_string(), tgz_for_routes),
            );
            r.insert(
                "/askhuman/0.21.3".to_string(),
                (
                    200,
                    "application/json".to_string(),
                    serde_json::to_vec(&json!({
                        "name": "askhuman",
                        "version": "0.21.3-rc.1",
                        "dist": {
                            "tarball": format!("{origin}/askhuman/-/askhuman-0.21.3.tgz"),
                            "integrity": sri,
                        }
                    }))
                    .unwrap(),
                ),
            );
            r.insert(
                "/askhuman/0.21.4".to_string(),
                (302, "text/plain".to_string(), Vec::new()),
            );
            r
        })
        .await;

        let dist = fetch_latest_main_from(&origin, false, true).await.unwrap();
        assert_eq!(dist.version, "0.21.2");

        let mut downloaded = Vec::new();
        let n = download_verified_tarball_from(
            &origin,
            false,
            &dist,
            &mut downloaded,
            1024 * 1024,
            None,
        )
        .await
        .unwrap();
        assert_eq!(n, tgz.len() as u64);
        assert_eq!(downloaded, tgz);

        // Tampered digest fails closed.
        let mut bad_dist = dist.clone();
        bad_dist.integrity_sha512[0] ^= 0xff;
        let mut bad_out = Vec::new();
        assert!(download_verified_tarball_from(
            &origin,
            false,
            &bad_dist,
            &mut bad_out,
            1024 * 1024,
            None,
        )
        .await
        .is_err());

        // Prerelease returned for stable lookup is rejected.
        assert!(
            fetch_package_version_from(&origin, false, "askhuman", "0.21.3", true)
                .await
                .is_err()
        );

        // Redirects are refused.
        assert!(
            fetch_package_version_from(&origin, false, "askhuman", "0.21.4", true)
                .await
                .is_err()
        );

        server.abort();
    }
}
