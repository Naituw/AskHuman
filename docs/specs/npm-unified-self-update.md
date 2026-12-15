# Unified Self-Update via npm Registry

## 1. Background & Problem

AskHuman currently splits self-update transport across two sources depending on installation path (`src-tauri/src/update/`):

| Call site | Current endpoint | Hits `api.github.com` 60 req/hr/IP limit? |
|---|---|---|
| `DirectUpdater::check_latest` (24h daemon poll, Settings → About, tray manual check) | `GET api.github.com/repos/Naituw/AskHuman/releases/latest` | **Yes** — fails with HTTP 403/429 under shared proxy/VPN/NAT IPs |
| `DirectUpdater::apply` (in-app update on macOS/Linux) | `GET api.github.com/repos/Naituw/AskHuman/releases/latest` for asset & `SHA256SUMS` URLs | **Yes** — blocked before download even starts |
| `NpmUpdater::check_latest` | Version via `registry.npmjs.org/askhuman/latest`, then `notes::notes_for_tag` via `api.github.com/releases/tags/v<ver>` | Version succeeds, but still spends GitHub API quota and drops notes on 403 |
| Release notes (`update/notes.rs`: popup popover, Settings aggregated changelog, current-version notes) | `api.github.com/releases/latest`, `/releases?per_page=100`, `/releases/tags/v<ver>` | **Yes** — affects both Direct and npm installations |

Meanwhile, `.github/workflows/release.yml` already publishes platform binaries from the **same CI build** (including the Developer ID–signed macOS binaries embedding the notarized `AskHumanTodoSync` helper) to the public npm registry (`@humaninloop/darwin-arm64`, `@humaninloop/darwin-x64`, `@humaninloop/linux-x64`, `@humaninloop/win32-x64`, and `askhuman`) via OIDC Trusted Publishing alongside the GitHub Release.

Live registry metadata on `https://registry.npmjs.org` already provides:
- Cloudflare-backed CDN responses (`HTTP/2 200`, zero redirects, no 60/hr unauthenticated IP wall)
- Exact `dist.tarball` URLs with `Content-Length`
- Standard W3C SRI `dist.integrity` (`sha512-<base64>`)
- SLSA provenance v1 attestations tied to `Naituw/AskHuman` (`release.yml`)

## 2. Goals & Non-Goals

### Goals
1. Move **all** in-app self-update network calls—version checks, `DirectUpdater` binary downloads, and release notes—onto `https://registry.npmjs.org`, eliminating all `api.github.com` dependencies from `src-tauri/src/update/`.
2. Keep **installation mechanics unchanged**:
   - `InstallKind::Direct` (`~/.local/bin/AskHuman`, manual binary downloads, `./scripts/install.sh`) stays zero-Node/npm and atomically replaces the resolved installed binary in place.
   - `InstallKind::Npm` (`node_modules/askhuman` / `node_modules/@humaninloop/*`) continues updating via `npm i -g askhuman@latest`.
3. Preserve or strengthen every security invariant established by commits `6e05d25a` and `ce901bb6` (strict HTTPS origin + exact tarball path pin with redirects disabled, fail-closed SHA-512 SRI verification, bounded pure-Rust single-file tar extraction, macOS `codesign -R` verification before rename, Windows Authenticode readiness).
4. Keep full compatibility with local development overwrite loops (`./scripts/install.sh` ↔ in-app update) and legacy binary installations (`v0.5.4`–`v0.21.1`).

### Explicit Non-Goals (and Deferred Follow-Ups)
- **Do not drop GitHub Releases from CI**: `.github/workflows/release.yml` continues publishing GitHub Releases with exact legacy filenames (`AskHuman-<triple>-v<ver>.{tar.gz,zip}` and `SHA256SUMS`) so existing Direct clients (`<= v0.21.1`) can upgrade into the new npm-backed build and Windows/manual users still have `.zip` downloads and release pages.
- **Do not switch Direct installs to run `npm i -g`**: Direct users may not have Node/npm installed, and installing a second binary under `node_modules` would shadow `~/.local/bin/AskHuman` and trigger daemon tug-of-war.
- **Do not enable automatic apply on unsigned Windows**: `WINDOWS_AUTOMATIC_APPLY_ENABLED` remains `false`; Windows `ManualDirect` continues linking `source_url` to `https://github.com/Naituw/AskHuman/releases/tag/v<ver>`.
- **Do not add custom/third-party npm mirror support for `DirectUpdater`**: unsigned Linux binaries rely on the `https://registry.npmjs.org` trust anchor; third-party mirrors must not be trusted for executable downloads. (`NpmUpdater::apply` continues honoring the user's local `npm` config.)
- **Do not implement online Sigstore/SLSA attestation verification** in the Rust client: macOS already enforces Apple Developer ID `codesign -R` locally, and `registry.npmjs.org` (OIDC Trusted Publishing) + fail-closed SHA-512 matches or exceeds the prior `github.com` + `SHA256SUMS` trust model. (Note: registry-provided `dist.integrity` verifies downloaded bytes against registry metadata; it does not independently authenticate the publisher.)
- **Do not keep a dual GitHub API fallback in `src-tauri/src/update/`**: maintaining `github_client()`, `GITHUB_TOKEN`, and `api.github.com` parsers solely for pre-migration notes or hypothetical npm outages re-introduces the rate-limit and dead-code surface we are removing.
- **Out of scope for this migration** (tracked separately if ever needed):
  - Re-assembling GitHub Release assets from npm tarballs on partial-publish retries (GitHub Actions job re-run reuses the original build job's artifacts; we verify `gitHead == GITHUB_SHA` and fail clearly on mismatch).
  - Cross-process apply lockfile / pre-post disk-image hash abort on concurrent UI apply + `./scripts/install.sh` (existing per-surface UI guards + atomic `rename` remain last-writer-wins without corrupting the binary).
  - Porting `scripts/install-linux.rs`'s `renameat2(RENAME_EXCHANGE)` / retained-directory `/proc` lifecycle into `DirectUpdater` (we fix destination resolution via canonicalized `launch_path()` and keep existing Unix atomic rename).
  - Pre-existing daemon `check_pending_update` `if changed` edge case (`daemon/runtime/mod.rs:1113–1152`) when `notify_update_state_changed()` succeeds and `hello_status()` fails.
  - Rewriting `commands.rs::update_get_notes` IPC signatures or Settings async check state machine (we keep existing signatures and add only a 1-line popup cache invalidation when `latestVersion` changes).

## 3. Architecture Overview

```mermaid
flowchart LR
  subgraph CI[".github/workflows/release.yml (concurrency serialized, tag-only publish)"]
    B["Build 4 targets + macOS Developer ID sign"] --> N["scripts/build-release-notes.mjs\n-> changelog.md + release-notes.json"]
    N --> P1["1. npm publish @humaninloop/* (4 platform pkgs)"]
    P1 --> GH["2. Create GitHub Release (preserve existing on retry)"]
    GH --> P2["3. npm publish askhuman LAST (implicit latest tag; includes release-notes.json)"]
  end

  subgraph Client["AskHuman Client (src-tauri/src/update/)"]
    CHK["Shared check_latest (update/mod.rs)"] --> M1["GET registry.npmjs.org/askhuman/latest"]
    DA["DirectUpdater::apply"] --> M1
    DA --> G["Guard: candidate > current & candidate >= persisted latest"]
    G --> M2["GET registry.npmjs.org/@humaninloop/{plat}/{V}"]
    M2 --> TGZ1["Single-pass stream + SHA-512 SRI\n-> bounded flate2+tar single-file extract\n-> macOS codesign -R -> atomic rename"]
    NA["NpmUpdater::apply"] --> CLI["npm i -g askhuman@latest"]
    RN["notes.rs (lazy UI reads)"] --> M3["GET askhuman/latest or askhuman/{to}"]
    M3 --> TGZ2["Fetch askhuman-{V}.tgz (~20-30 KiB) + SHA-512 SRI\n-> extract package/release-notes.json in memory"]
  end
```

## 4. Detailed Design

### 4.1 Shared npm Registry Module (`src-tauri/src/update/registry.rs`)

Centralizes all npm HTTP, URL/version validation, SHA-512 SRI verification, and pure-Rust `.tgz` single-file extraction so `mod.rs`, `direct.rs`, `npm.rs`, and `notes.rs` share one audited implementation.

#### Platform Mapping
Reuse the shared platform-key mapping (`darwin-arm64`, `darwin-x64`, `linux-x64`, `win32-x64`) alongside `src-tauri/src/cli/install_check.rs:521–530` (extract a shared helper rather than duplicating `(OS, ARCH)` tables):

| Platform key | npm platform package | Expected archive entry |
|---|---|---|
| `darwin-arm64` | `@humaninloop/darwin-arm64` | `package/bin/AskHuman` |
| `darwin-x64` | `@humaninloop/darwin-x64` | `package/bin/AskHuman` |
| `linux-x64` | `@humaninloop/linux-x64` | `package/bin/AskHuman` |
| `win32-x64` | `@humaninloop/win32-x64` | `package/bin/AskHuman.exe` |

#### Strict Version & Metadata Structures
```rust
pub const NPM_REGISTRY_ORIGIN: &str = "https://registry.npmjs.org";

pub struct NpmVersionDist {
    pub package: String,          // exact verified package name
    pub version: String,          // exact canonical stable X.Y.Z
    pub tarball: String,          // validated exact HTTPS URL on registry.npmjs.org
    pub integrity_sha512: [u8; 64],
}
```
- **Canonical stable version validation (`is_canonical_stable_version`)**:
  - At the registry boundary, do **not** use the permissive `normalize_version` helper (which strips arbitrary characters and prerelease suffixes).
  - Require exact `<digits>.<digits>.<digits>` (3 non-empty ASCII digit segments, no `-prerelease`, no leading `v`, no extra characters).
  - Require `meta["name"] == expected_package` and `meta["version"]` to be canonical stable (and `== expected_version` for exact-version lookups). A prerelease `0.21.2-rc.1` can never match `0.21.2`.
- **`fetch_latest_main(fresh: bool) -> Result<NpmVersionDist>`**:
  - `GET {origin}/askhuman/latest` with `Accept: application/json`; adds `Cache-Control: no-cache` and `Pragma: no-cache` when `fresh == true`.
- **`fetch_package_version(package: &str, version: &str, fresh: bool) -> Result<NpmVersionDist>`**:
  - Validates `is_canonical_stable_version(version)` before requesting `GET {origin}/{package}/{version}` (verified live: both `/askhuman/0.21.1` and `/@humaninloop/darwin-arm64/0.21.1` return HTTP 200 directly).
- Both functions accept an internal `base_url` helper (`fetch_*_from(base_url, ...)`) for hermetic local mock-HTTP unit tests.

#### Strict URL Validation & Redirect Prohibition
- **HTTP clients**:
  - Dedicated `reqwest::Client` instances (`User-Agent: AskHuman/<version>`, no auth headers, metadata timeout 30s, download timeout 120s) with **`reqwest::redirect::Policy::none()`** (verified live: all documented registry metadata and `.tgz` endpoints return `HTTP/2 200` directly without redirects).
  - Non-2xx status codes (including 3xx) fail immediately.
- **`validate_npm_tarball_url(raw, expected_package, expected_version)`**:
  - Parses URL and requires:
    1. `url.scheme() == "https"`
    2. `url.host_str().map(str::to_ascii_lowercase) == Some("registry.npmjs.org")`
    3. `url.port().is_none()` (default 443 only)
    4. `url.username().is_empty()` and `url.password().is_none()` (prevents `reqwest` from converting embedded URL credentials into `Authorization: Basic`)
    5. `url.query().is_none()` and `url.fragment().is_none()`
    6. Exact path match: `url.path() == format!("/{expected_package}/-/{unscoped}-{expected_version}.tgz")` where `unscoped` is the part after `/` for scoped packages (e.g. `darwin-arm64` for `@humaninloop/darwin-arm64`) or `expected_package` itself (e.g. `askhuman`).
- **`parse_sha512_sri(raw)`**:
  - Requires `"sha512-"` prefix; base64-decodes via existing `base64` crate to exact length `64` bytes. Fail closed on missing, malformed, or non-SHA-512 integrity.

#### Single Bounded Streaming Download + Verification Helper
- One shared helper:
  ```rust
  pub async fn download_verified_tarball<W: Write>(
      dist: &NpmVersionDist,
      writer: &mut W,
      max_bytes: u64,
      progress: Option<ProgressCb>,
  ) -> Result<u64>
  ```
  - Validates `dist.tarball` via `validate_npm_tarball_url(&dist.tarball, &dist.package, &dist.version)`.
  - Streams response chunks into `writer` while updating `sha2::Sha512` in a single pass.
  - Enforces `downloaded <= max_bytes` during streaming (`256 MiB` for platform binaries, `2 MiB` for `askhuman` notes tarballs).
  - Emits `DownloadProgress` (`downloaded`, `total = resp.content_length()`, `percentage`).
  - Finalizes SHA-512 and compares against `dist.integrity_sha512`; fails closed on mismatch.
  - Serves both `File` (platform tarball on disk, unlinked on error) and `Vec<u8>` (`askhuman` tarball in memory).

#### Pure-Rust Bounded `.tgz` Single-Entry Extraction (`flate2` + `tar`)
- Add `tar = { version = "0.4", default-features = false }` to `src-tauri/Cargo.toml` (`flate2` and `tempfile` are already dependencies).
- `extract_single_file_from_tgz<R: Read, W: Write>(reader: R, expected_path: &str, max_archive_uncompressed_bytes: u64, max_entry_bytes: u64, writer: &mut W) -> Result<Option<u64>>`:
  - Wraps `flate2::read::GzDecoder::new(reader)` in `.take(max_archive_uncompressed_bytes)` **before** constructing `tar::Archive`, bounding total decompressed bytes across all skipped entries and GNU/PAX headers (e.g., `320 MiB` for platform binaries, `4 MiB` for `askhuman` main tarballs).
  - Iterates entries without writing any unrelated paths to disk (unrelated entries are simply ignored rather than unpacked):
    - Normalizes at most a single leading `./` prefix; skips unrelated paths.
    - When normalized path matches `expected_path`:
      - Requires `entry.header().entry_type().is_file()` (refuses symlinks, hardlinks, directories, FIFOs, devices).
      - Reads `declared_size = entry.size()`; requires `declared_size <= max_entry_bytes`.
      - Copies entry bytes into `writer` and requires `copied == declared_size` (rejects truncated/corrupt streams).
      - Returns `Ok(Some(copied))`.
  - Returns `Ok(None)` if the entry was absent.
  - **Caller failure semantics**:
    - `direct.rs` treats `Ok(None)` or `Ok(Some(0))` as fatal errors (never installs a missing or empty executable).
    - `notes.rs` treats `Ok(None)` as an empty index (graceful degradation on pre-migration tarballs).
- Removes the old external `tar -tzf/-tvzf/-xzf` subprocess calls and `zip` archive code from `direct.rs` (`zip` stays in `Cargo.toml` for `dingtalk/docx.rs` and `todo_sync/installer.rs`).

### 4.2 Unified Version Check & SemVer Comparison (`mod.rs`, `direct.rs`, `npm.rs`)

- **Shared version check in `update/mod.rs`**:
  - Both `InstallKind::Direct` and `InstallKind::Npm` return identical remote metadata, so `check_with_freshness(fresh)` calls `registry::fetch_latest_main(fresh)` directly in `update/mod.rs`, keeping `Updater` focused on install-specific `apply` (or delegating `check_latest` to the shared helper).
  - **No release-notes fetch during `check_latest`**: verified across `src-tauri/` and `src/` that neither the daemon broadcast nor any UI surface consumes `UpdateInfo.release_notes` or `UpdateState.release_notes`. Keeping the serialized `releaseNotes: ""` field preserves wire and `update.json` compatibility while saving a wasted network request on every 24h poll.
  - `source_url` is set to `release_url(&version)` (`https://github.com/Naituw/AskHuman/releases/tag/v<version>`) for both kinds, keeping Windows `ManualDirect` opening the GitHub Release page.
- **Canonical executable classification (`detect_install_kind` & `resolve_install_target`)**:
  - Resolve `crate::executable::launch_path()` via `std::fs::canonicalize(&path).unwrap_or(path)` once for both `detect_install_kind()` and `DirectUpdater` target selection.
  - On macOS, a symlink into `node_modules/` is properly classified as `InstallKind::Npm` instead of `Direct`, and a standalone symlink (e.g., `/usr/local/bin/AskHuman -> ~/opt/AskHuman`) replaces the resolved target while preserving the symlink entry point.
- **SemVer prerelease ordering in `compare_versions`**:
  - Update `update::compare_versions(a, b)` (~10 lines) to split on `-` first (optional leading `v` stripped):
    - Compare numeric core segments (`major.minor.patch...`).
    - When cores are equal: stable (`None`) > prerelease (`Some(...)`); two prereleases compare dot-separated identifiers (numeric numerically, alphanumeric lexically, numeric < alphanumeric per SemVer 2.0).
  - Fixes `0.21.1 < 0.21.2-rc.1 < 0.21.2` (previously `0.21.2-rc.1` parsed `"2-rc"` as `0`, making `0.21.1 > 0.21.2-rc.1`), while remaining 100% compatible with `todo_sync/installer.rs` (`X.Y.Z`) and all existing `compare_versions` tests.
  - Keep `normalize_version` for existing persisted/dismissal helpers where permissive stripping is expected, and do **not** apply `normalize_version` to `from` in `aggregated_notes(from, to)` so `0.21.2-rc.1 → 0.21.2` still includes `0.21.2`'s notes.

### 4.3 `DirectUpdater::apply` (`src-tauri/src/update/direct.rs`)

1. Fetch fresh main metadata via `registry::fetch_latest_main(true)`.
2. **No-downgrade & monotonic-state guards**:
   - Require `compare_versions(&main_dist.version, &current_version()) > 0`; otherwise return a clear error ("already up to date / refusing downgrade").
   - Load `persisted = state::load().latest_version`; if non-empty and `compare_versions(&main_dist.version, &persisted) < 0`, refuse with a recheck error rather than installing an older version than what was offered.
3. Resolve `(platform_pkg, expected_entry)` for the current platform key.
4. Fetch exact platform version via `registry::fetch_package_version(platform_pkg, &main_dist.version, true)` (enforces `name == platform_pkg` and `version == main_dist.version`).
5. Stream-download and SHA-512–verify `pkg_dist.tarball` (`max_bytes = 256 MiB`) with `ProgressCb` into a private temporary file (via `tempfile`, cleaned up on error).
6. **Unix install**:
   - Resolve target executable via `resolve_install_target()` (canonicalized `launch_path()`).
   - Create a uniquely named staged file directly in `target.parent()` (`.AskHuman.new-<uuid>` via `tempfile` / `create_new(true)`), extract ONLY `expected_entry` directly into that staged file via `extract_single_file_from_tgz` (`320 MiB` uncompressed cap / `256 MiB` entry cap), and fail if missing or 0 bytes.
   - `chmod 0755` on the staged file.
   - On macOS, run `verify_macos_signature(&staged)?` (`/usr/bin/codesign --verify --strict -R "=anchor apple generic and certificate leaf[subject.OU] = \"DMJXDB9H6Q\" and identifier \"com.naituw.humaninloop\""`).
   - Allocate backup `<exe>.<ver>.bak` checking `p.symlink_metadata().is_ok()` (avoids following a dangling symlink), copy current binary to backup, and atomically `rename(&staged, &current)`.
7. **Windows install** (gated behind `WINDOWS_AUTOMATIC_APPLY_ENABLED = false`):
   - Preserves pre-download gate (`ensure_automatic_apply_allowed()?`), non-RAII temp workdir lifetime for the detached worker (`askhuman_update_<uuid>`), `file_sha256` transaction verification, `verify_windows_authenticode(&worker)?`, `--version` check, and `run_windows_worker` contract (shared with `scripts/install-windows.ps1`), while replacing the download+zip step with npm tarball download + SHA-512 + `extract_single_file_from_tgz(..., "package/bin/AskHuman.exe", ...)`.

### 4.4 `NpmUpdater::apply` (`src-tauri/src/update/npm.rs`)

- Unix continues running `npm i -g askhuman@latest` (preferring the installation prefix's `npm`).
- Windows `stage_windows_npm_worker` (still gated behind `WINDOWS_AUTOMATIC_APPLY_ENABLED = false`) migrates its `npm_latest_version(true)` call to `registry::fetch_latest_main(true)?.version` so Windows compiles cleanly after removing the old helper.

### 4.5 Release Notes Pipeline & Client

#### CI Pipeline & Ordering (`.github/workflows/release.yml` + `scripts/build-release-notes.mjs`)
1. **Concurrency & tag-only publication guard**:
   - Add workflow-level `concurrency: { group: release-publish, cancel-in-progress: false }` so concurrent releases cannot interleave `latest` dist-tag updates.
   - Real publication requires `github.event_name == 'push' && github.ref_type == 'tag'` with tag matching `v${VERSION}`.
   - `workflow_dispatch` runs verification only (building artifacts, running the real `scripts/build-release-notes.mjs` against repository history with a candidate version label, and inspecting `npm pack` contents for all 4 platform packages + `askhuman` including `package/release-notes.json` size and schema) without publishing to npm or GitHub Releases.
2. **Atomic publication order** (makes `askhuman` main package the single final visibility switch):
   1. **Build release notes** via `scripts/build-release-notes.mjs` → writes `changelog.md` and `packaging/npm/humaninloop/release-notes.json`, validates schema & non-empty current release body, and checks `npm pack` contents.
   2. **Pre-publish downgrade check (stable releases)**: query `https://registry.npmjs.org/askhuman/latest` (distinguishing HTTP 404 from network/registry errors). If `current_latest` exists:
      - `candidate < current_latest` → **fail** (prevent moving `latest` backwards).
      - `candidate == current_latest` → verify `gitHead == GITHUB_SHA` (fail on mismatch; allow idempotent retry if matching).
      - `candidate > current_latest` → proceed.
   3. **Publish 4 `@humaninloop/*` platform packages**: in `publish_one`, distinguish genuine `E404` (absent) from registry/auth errors; if version already exists, verify its `gitHead == GITHUB_SHA` (fail clearly on mismatch, skip if matching). For stable releases, omit `--tag latest` (use npm's implicit default tag so npm's downgrade protection stays active); for prereleases (`-`), pass `--tag next`.
   4. **Create GitHub Release** (preserving exact `AskHuman-<triple>-v<VERSION>.{tar.gz,zip}` and `SHA256SUMS` assets, with `overwrite_files: false` so retries do not overwrite already-published assets).
   5. **Publish `askhuman` main package LAST**: once published, all 4 npm platform packages, the GitHub Release, and `release-notes.json` are already live.
3. **`scripts/build-release-notes.mjs`** (tested hermetically by `scripts/build-release-notes.node-test.mjs` under `pnpm test` without requiring `git-cliff` in `build.yml`; exercised with real `git-cliff` in `release.yml`):
   - **Stable tag set**: enumerate git tags matching `^v[0-9]+\.[0-9]+\.[0-9]+$` (excluding prereleases), sorted newest-first by SemVer.
   - **Predecessor resolution before truncation**: map each stable tag to its immediately preceding stable tag across the **full** tag list, then cap the emitted index to `MAX_ENTRIES = 100` (explicitly documenting this 100-release window).
   - **Body resolution per version**:
     - If `docs/release-notes/v<ver>.md` exists, read verbatim (trimmed).
     - Otherwise invoke `git-cliff --config cliff.toml --tag-pattern '^v[0-9]+\.[0-9]+\.[0-9]+$'`:
       - When a preceding stable tag exists: `<prev_stable>..<target_ref>` (with `--tag v<ver>` only if `<target_ref>` is an untagged verification candidate).
       - For the oldest stable tag with no predecessor (e.g. `v0.1.0`): resolve full commit SHA via `git rev-parse --verify 'v0.1.0^{commit}'` and pass `"$sha"` directly (in `git-cliff`, a single full commit SHA walks that commit and all its ancestors including the root commit).
     - Strip leading blank lines (matching current `release.yml:349`).
   - **Empty-body contract**:
     - For the **current** release (`changelog.md` + current stable entry in `release-notes.json`), require a non-empty body (if conventional commits yielded nothing, author `docs/release-notes/v<VERSION>.md`).
     - Omit historical entries whose body is empty.
   - **Schema**:
     ```json
     {
       "schemaVersion": 1,
       "entries": [
         { "version": "0.21.2", "body": "..." },
         { "version": "0.21.1", "body": "..." }
       ]
     }
     ```
   - **Packaging & hygiene**:
     - Add `"release-notes.json"` to `"files"` in `packaging/npm/humaninloop/package.json`.
     - Add `packaging/npm/humaninloop/release-notes.json` to `.gitignore` (CI-generated at publish time, just like `packaging/npm/platforms/*/bin/`).
     - Update `docs/release-notes/README.md` §5 to clarify that post-publish edits still require editing both `main` and GitHub Releases manually, and npm tarballs pick up the updated file starting with the next published release.

#### Client Reader (`src-tauri/src/update/notes.rs`)
Preserves all three existing public signatures (`latest_notes`, `aggregated_notes`, `notes_for_tag`):
- Internal helper `fetch_notes_index(version: Option<&str>) -> Result<ReleaseNotesIndex>`:
  - Calls `registry::fetch_package_version(NPM_PACKAGE, version, false)` if `Some(v)` or `registry::fetch_latest_main(false)` if `None`.
  - Downloads verified `askhuman-<ver>.tgz` into `Vec<u8>` (`max_bytes = 2 MiB`).
  - Extracts `package/release-notes.json` (`4 MiB` uncompressed cap / `2 MiB` entry cap).
  - If `Ok(None)` (pre-migration tarball without `release-notes.json`), returns an empty `ReleaseNotesIndex`.
  - Validates `schema_version == 1`.
- **`latest_notes()`**: fetches `askhuman/latest` index, returns the body matching `dist.version` (or empty string if absent).
- **`aggregated_notes(from, to)`**:
  - Trims `from` (preserving any `-prerelease` suffix, stripping only whitespace and optional leading `v`), validates/normalizes `to`.
  - Fetches `askhuman/<to>` index (if `to` is a canonical stable version, else `askhuman/latest`), filters entries with `compare_versions(ver, from) > 0 && compare_versions(ver, to) <= 0`, sorts newest-first, formats `## v{ver}\n\n{body.trim()}` joined by `\n\n`.
- **`notes_for_tag(version)`**:
  - Fetches `askhuman/latest` index (covering up to 100 stable releases) and returns the entry matching `version` (trimmed, optional `v` stripped).
  - If absent (e.g., unpublished local build or release older than the 100-entry window), returns `Err("未找到 v{target} 的发布说明")`.

### 4.6 Cleanup of Obsolete GitHub-API Helpers & Frontend Copy

- **`src-tauri/src/update/mod.rs`**:
  - Remove `github_token()`, `github_client()`, `github_status_error()`, `github_api_url()`, and `http_client()`.
  - Retain `GITHUB_OWNER`, `GITHUB_REPO`, and `release_url()`.
- **Frontend (`src/views/settings/useAboutUpdates.ts`, `src/views/popup/useUpdateState.ts`, `src/i18n/{en,zh}.{popup,secondary}.ts`)**:
  - Remove the GitHub-specific `/rate-limited|\b403\b|\b429\b/i` rewrite and `GITHUB_TOKEN` hint so npm/proxy errors are shown truthfully without blaming GitHub API quotas.
  - In `src/views/popup/useUpdateState.ts`, clear `updateNotesHtml.value = ""` when an incoming `update-state` event announces a different `latestVersion`, preventing stale popover notes across version bumps.

## 5. Compatibility & Edge Cases

1. **Local dev ↔ in-app update overwrite loop (`~/.local/bin/AskHuman`)**:
   - Local `./scripts/install.sh` installs to `~/.local/bin/AskHuman` (`InstallKind::Direct`) and records both `source` and `installed` SHA-256 hashes in `.askhuman-install-state` (Linux uses `install-linux.rs` with its own hash check).
   - In-app `DirectUpdater::apply` replaces the canonicalized `~/.local/bin/AskHuman` in place without touching `node_modules`.
   - Re-running `./scripts/install.sh` checks both hashes (`STATE_INSTALLED != INSTALLED_HASH`), so it reliably overwrites back to the local build even if local sources were untouched.
   - **Qualified guarantees**:
     - macOS Keychain continuity holds when the local build is signed with the same Developer ID (`DMJXDB9H6Q` + `com.naituw.humaninloop`); ad-hoc local builds (`install.sh` fallback `-`) change Designated Requirement across swaps as before.
     - Dev Instance installs use `.askhuman-dev/bin` and a separate build-record fingerprint (`scripts/install.sh:54–73, 518–520`).
     - Daemon live handoff continues using the existing `notify_update_applied()` + 15s disk-fingerprint watcher (`daemon/runtime/mod.rs:1101–1154`).
2. **Legacy Direct installations (`v0.5.4`–`v0.21.1`)**:
   - Because GitHub Releases remain published with exact legacy asset names and `SHA256SUMS`, legacy Direct clients can complete their final upgrade from GitHub Releases (or via manual download if rate-limited) and automatically switch to npm once replaced in place—no Node/npm install, no `PATH` change, and no re-setup required.
3. **Transition window before the first release with `release-notes.json`**:
   - Version checks and Direct binary downloads work immediately against existing npm packages (`0.21.1` already ships `@humaninloop/*@0.21.1` with `dist.integrity` SHA-512).
   - Release notes degrade gracefully to empty/"not found" on pre-migration tarballs until the first release built by the updated `release.yml` publishes `release-notes.json` (which backfills historical releases at once).
4. **Prerelease tags (`vX.Y.Z-rc.1`)**:
   - Published to npm under `--tag next`, excluded from `/latest` and `release-notes.json`; `compare_versions` orders `0.21.1 < 0.21.2-rc.1 < 0.21.2` properly so an RC build upgrades cleanly to stable `0.21.2` and sees `0.21.2`'s notes.

## 6. Security Invariants Checklist

| Existing guarantee (`6e05d25a` / `ce901bb6`) | New npm-backed guarantee |
|---|---|
| HTTPS-only GitHub + redirect allowlist | HTTPS-only `registry.npmjs.org` (default port, no userinfo/query/fragment), redirects disabled (`Policy::none()`), exact `/{package}/-/{unscoped}-{version}.tgz` path pin |
| Fail-closed `SHA256SUMS` verification | Fail-closed W3C SRI `sha512-` (`dist.integrity`, exact 64 bytes) verified in single streaming pass; temp file deleted on mismatch |
| Reject tar symlinks/hardlinks/path traversal | Pure-Rust `flate2` + `tar` bounds total decompressed archive stream (`.take(...)`), ignores unrelated entries without writing them to disk, extracts only the exact expected regular file (`entry_type().is_file()`), verifies `copied == declared_size` and nonzero size for binaries |
| macOS `/usr/bin/codesign --verify --strict -R` (TeamID + Identifier) on staged file in target dir before rename | Preserved verbatim (extracted directly into same-directory staged file before `codesign`) |
| Windows Authenticode verification + `WINDOWS_AUTOMATIC_APPLY_ENABLED = false` gate | Preserved verbatim (along with `file_sha256` worker contract) |
| No GitHub auth token leaked to CDN | No auth headers sent at all |

## 7. Verification Plan

1. **Rust unit & mock-HTTP tests (`cargo test`)**:
   - `update::registry::tests`: exact URL/origin/port/userinfo/path validation, redirect rejection, canonical stable version validation (rejects prereleases & garbage), `parse_sha512_sri` (valid, wrong algorithm, bad base64, wrong length), streaming SHA-512 pass/fail & byte cap, `extract_single_file_from_tgz` (valid regular file, symlink/hardlink rejected, missing entry returns `Ok(None)`, 0-byte/truncated rejected by binary caller, oversized preceding entry/gzip bomb hits total decompressed cap), package/version mismatch rejection.
   - `update::mod::tests`: SemVer prerelease ordering (`0.21.1 < 0.21.2-rc.1 < 0.21.2`, `rc.1 < rc.2`, backward-compatible with `todo_sync`), canonicalized symlink `install_kind` detection.
   - `update::direct::tests`: mock-HTTP apply flow, no-downgrade guard (`latest <= current` and `latest < persisted`), Windows automatic-apply gate.
   - `update::notes::tests`: `latest_notes`, `aggregated_notes` (including `0.21.2-rc.1 → 0.21.2`), `notes_for_tag` hit/miss, pre-migration tarball without `release-notes.json`, unknown `schemaVersion` rejection.
2. **Release-notes generator tests (`scripts/build-release-notes.node-test.mjs` via `pnpm test`)**:
   - Hermetic tests (no `git-cliff` required in `build.yml`): override vs fallback selection, RC → stable explicit range, older retry range, oldest-tag full-SHA invocation, 100-entry truncation with predecessor computed before truncation, non-empty current body requirement, empty historical omission, valid `schemaVersion: 1` JSON + matching `changelog.md`.
   - Real `git-cliff` + `npm pack` content verification executed in `release.yml`'s verification path.
3. **Frontend & lint checks**:
   - Extend `src/views/popup/useUpdateState.test.ts` for popup notes cache invalidation on version change.
   - Run `pnpm run typecheck`, `pnpm test` (including `lint-repo-invariants`, `rustfmt`, English comments check), `cargo clippy --all-targets -- -D warnings`.
4. **Live smoke test against `https://registry.npmjs.org`**:
   - Build & install locally via `./scripts/install.sh` (or isolated Dev worktree per chosen workspace), verify live `check_fresh()` and platform tarball + SHA-512 verification against `askhuman@0.21.1` / `@humaninloop/darwin-arm64@0.21.1`.
