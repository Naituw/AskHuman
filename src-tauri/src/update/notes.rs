//! Release notes lookup and interval aggregation backed by `package/release-notes.json`
//! inside the verified `askhuman` npm main tarball.

use super::registry::{
    download_verified_tarball_from, extract_single_file_from_tgz, fetch_latest_main_from,
    fetch_package_version_from, is_canonical_stable_version, NPM_REGISTRY_ORIGIN,
};
use super::NPM_PACKAGE;
use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use std::io::Cursor;

const NOTES_ARCHIVE_ENTRY: &str = "package/release-notes.json";
const MAX_NOTES_TARBALL_BYTES: u64 = 2 * 1024 * 1024;
const MAX_NOTES_UNCOMPRESSED_BYTES: u64 = 4 * 1024 * 1024;
const MAX_NOTES_JSON_BYTES: u64 = 2 * 1024 * 1024;
const EXPECTED_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseNotesIndex {
    schema_version: u32,
    #[serde(default)]
    entries: Vec<ReleaseNoteEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseNoteEntry {
    version: String,
    body: String,
}

fn empty_index() -> ReleaseNotesIndex {
    ReleaseNotesIndex {
        schema_version: EXPECTED_SCHEMA_VERSION,
        entries: Vec::new(),
    }
}

fn strip_v_prefix(raw: &str) -> &str {
    raw.trim().trim_start_matches('v')
}

async fn fetch_notes_index_from(
    origin: &str,
    require_https: bool,
    exact_version: Option<&str>,
) -> Result<(String, ReleaseNotesIndex)> {
    let dist = match exact_version.filter(|v| is_canonical_stable_version(v)) {
        Some(ver) => {
            fetch_package_version_from(origin, require_https, NPM_PACKAGE, ver, false).await?
        }
        None => fetch_latest_main_from(origin, require_https, false).await?,
    };
    let mut tarball_bytes = Vec::new();
    download_verified_tarball_from(
        origin,
        require_https,
        &dist,
        &mut tarball_bytes,
        MAX_NOTES_TARBALL_BYTES,
        None,
    )
    .await?;

    let mut json_bytes = Vec::new();
    let extracted = extract_single_file_from_tgz(
        Cursor::new(&tarball_bytes),
        NOTES_ARCHIVE_ENTRY,
        MAX_NOTES_UNCOMPRESSED_BYTES,
        MAX_NOTES_JSON_BYTES,
        &mut json_bytes,
    )?;
    if extracted.is_none() {
        // Pre-migration tarballs (<= 0.21.1) do not ship release-notes.json; degrade cleanly.
        return Ok((dist.version, empty_index()));
    }
    let index: ReleaseNotesIndex =
        serde_json::from_slice(&json_bytes).context("failed to parse release-notes.json")?;
    if index.schema_version != EXPECTED_SCHEMA_VERSION {
        return Err(anyhow!(
            "unsupported release-notes.json schemaVersion: {}",
            index.schema_version
        ));
    }
    Ok((dist.version, index))
}

/// Returns the markdown release notes for the latest stable `askhuman` release.
pub async fn latest_notes() -> Result<String> {
    latest_notes_from(NPM_REGISTRY_ORIGIN, true).await
}

async fn latest_notes_from(origin: &str, require_https: bool) -> Result<String> {
    let (latest_ver, index) = fetch_notes_index_from(origin, require_https, None).await?;
    Ok(index
        .entries
        .into_iter()
        .find(|entry| strip_v_prefix(&entry.version) == latest_ver)
        .map(|entry| entry.body)
        .unwrap_or_default())
}

/// Returns the markdown release notes for a specific version from the latest npm notes index.
pub async fn notes_for_tag(version: &str) -> Result<String> {
    notes_for_tag_from(NPM_REGISTRY_ORIGIN, true, version).await
}

async fn notes_for_tag_from(origin: &str, require_https: bool, version: &str) -> Result<String> {
    let target = strip_v_prefix(version);
    if target.is_empty() {
        return Err(anyhow!("未找到发布说明"));
    }
    let (_latest_ver, index) = fetch_notes_index_from(origin, require_https, None).await?;
    index
        .entries
        .into_iter()
        .find(|entry| strip_v_prefix(&entry.version) == target && !entry.body.trim().is_empty())
        .map(|entry| entry.body)
        .ok_or_else(|| anyhow!("未找到 v{target} 的发布说明"))
}

/// Aggregates markdown release notes for all stable versions in `(from, to]`, newest-first.
/// Preserves any `-prerelease` suffix on `from` so `0.21.2-rc.1 -> 0.21.2` includes `0.21.2`.
pub async fn aggregated_notes(from: &str, to: &str) -> Result<String> {
    aggregated_notes_from(NPM_REGISTRY_ORIGIN, true, from, to).await
}

async fn aggregated_notes_from(
    origin: &str,
    require_https: bool,
    from: &str,
    to: &str,
) -> Result<String> {
    let from_clean = strip_v_prefix(from);
    let to_clean = strip_v_prefix(to);
    let exact = is_canonical_stable_version(to_clean).then_some(to_clean);
    let (resolved_to, index) = fetch_notes_index_from(origin, require_https, exact).await?;
    let upper = if to_clean.is_empty() {
        resolved_to.as_str()
    } else {
        to_clean
    };
    Ok(aggregate_entries(&index.entries, from_clean, upper))
}

fn aggregate_entries(entries: &[ReleaseNoteEntry], from: &str, to: &str) -> String {
    let mut picked: Vec<(String, String)> = Vec::new();
    for entry in entries {
        let ver = strip_v_prefix(&entry.version);
        if !is_canonical_stable_version(ver) {
            continue;
        }
        let body = entry.body.trim();
        if body.is_empty() {
            continue;
        }
        if super::compare_versions(ver, from) > 0 && super::compare_versions(ver, to) <= 0 {
            picked.push((ver.to_string(), body.to_string()));
        }
    }
    picked.sort_by(|a, b| super::compare_versions(&b.0, &a.0).cmp(&0));
    picked
        .into_iter()
        .map(|(ver, body)| format!("## v{ver}\n\n{body}"))
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::registry::testkit;
    use serde_json::json;
    use std::collections::HashMap;

    fn entry(version: &str, body: &str) -> ReleaseNoteEntry {
        ReleaseNoteEntry {
            version: version.to_string(),
            body: body.to_string(),
        }
    }

    #[test]
    fn aggregate_picks_interval_newest_first_and_handles_prerelease_from() {
        let list = vec![
            entry("0.6.0", "six"),
            entry("0.5.4", "five-four"),
            entry("0.5.3", "five-three"),
            entry("0.5.2", "five-two"),
        ];
        let out = aggregate_entries(&list, "0.5.2", "0.6.0");
        assert!(out.contains("## v0.6.0"));
        assert!(out.contains("## v0.5.4"));
        assert!(out.contains("## v0.5.3"));
        assert!(!out.contains("## v0.5.2"));
        assert!(out.find("## v0.6.0").unwrap() < out.find("## v0.5.4").unwrap());

        // Prerelease `from` must include its target stable release.
        let rc_out = aggregate_entries(&list, "0.6.0-rc.1", "0.6.0");
        assert!(rc_out.contains("## v0.6.0"));
        assert!(!rc_out.contains("## v0.5.4"));
    }

    #[test]
    fn aggregate_skips_prereleases_and_empty_bodies() {
        let list = vec![
            entry("0.6.0-rc.1", "rc"),
            entry("0.6.0", "   "),
            entry("0.5.4", "stable"),
        ];
        let out = aggregate_entries(&list, "0.5.3", "0.6.0");
        assert!(out.contains("## v0.5.4"));
        assert!(!out.contains("rc"));
        assert!(!out.contains("## v0.6.0"));
    }

    #[tokio::test]
    async fn mock_npm_notes_reads_latest_tag_aggregate_and_pre_migration_tarballs() {
        let index_json = serde_json::to_vec(&json!({
            "schemaVersion": 1,
            "entries": [
                { "version": "0.21.2", "body": "### Fixes\n- Unified npm updates" },
                { "version": "0.21.1", "body": "### Features\n- Session marks" },
                { "version": "0.21.0", "body": "### Features\n- Title history" }
            ]
        }))
        .unwrap();
        let v212_tgz = testkit::build_tgz(&[
            ("package/package.json", b"{}"),
            ("package/release-notes.json", &index_json),
        ]);
        let v212_sri = testkit::sha512_sri(&v212_tgz);

        let v211_legacy_tgz = testkit::build_tgz(&[("package/package.json", b"{}")]);
        let v211_sri = testkit::sha512_sri(&v211_legacy_tgz);

        let bad_schema_json =
            serde_json::to_vec(&json!({ "schemaVersion": 99, "entries": [] })).unwrap();
        let bad_tgz = testkit::build_tgz(&[("package/release-notes.json", &bad_schema_json)]);
        let bad_sri = testkit::sha512_sri(&bad_tgz);

        let (origin, server) = testkit::spawn_mock_http(move |origin| {
            let mut r = HashMap::new();
            let v212_meta = serde_json::to_vec(&json!({
                "name": "askhuman",
                "version": "0.21.2",
                "dist": {
                    "tarball": format!("{origin}/askhuman/-/askhuman-0.21.2.tgz"),
                    "integrity": v212_sri,
                }
            }))
            .unwrap();
            r.insert(
                "/askhuman/latest".to_string(),
                (200, "application/json".to_string(), v212_meta.clone()),
            );
            r.insert(
                "/askhuman/0.21.2".to_string(),
                (200, "application/json".to_string(), v212_meta),
            );
            r.insert(
                "/askhuman/-/askhuman-0.21.2.tgz".to_string(),
                (200, "application/octet-stream".to_string(), v212_tgz),
            );
            r.insert(
                "/askhuman/0.21.1".to_string(),
                (
                    200,
                    "application/json".to_string(),
                    serde_json::to_vec(&json!({
                        "name": "askhuman",
                        "version": "0.21.1",
                        "dist": {
                            "tarball": format!("{origin}/askhuman/-/askhuman-0.21.1.tgz"),
                            "integrity": v211_sri,
                        }
                    }))
                    .unwrap(),
                ),
            );
            r.insert(
                "/askhuman/-/askhuman-0.21.1.tgz".to_string(),
                (200, "application/octet-stream".to_string(), v211_legacy_tgz),
            );
            r.insert(
                "/askhuman/0.22.0".to_string(),
                (
                    200,
                    "application/json".to_string(),
                    serde_json::to_vec(&json!({
                        "name": "askhuman",
                        "version": "0.22.0",
                        "dist": {
                            "tarball": format!("{origin}/askhuman/-/askhuman-0.22.0.tgz"),
                            "integrity": bad_sri,
                        }
                    }))
                    .unwrap(),
                ),
            );
            r.insert(
                "/askhuman/-/askhuman-0.22.0.tgz".to_string(),
                (200, "application/octet-stream".to_string(), bad_tgz),
            );
            r
        })
        .await;

        assert_eq!(
            latest_notes_from(&origin, false).await.unwrap(),
            "### Fixes\n- Unified npm updates"
        );
        assert_eq!(
            notes_for_tag_from(&origin, false, "v0.21.1").await.unwrap(),
            "### Features\n- Session marks"
        );
        assert!(notes_for_tag_from(&origin, false, "0.99.9").await.is_err());

        let agg = aggregated_notes_from(&origin, false, "0.21.0", "0.21.2")
            .await
            .unwrap();
        assert!(agg.contains("## v0.21.2"));
        assert!(agg.contains("## v0.21.1"));
        assert!(!agg.contains("## v0.21.0"));

        let rc_agg = aggregated_notes_from(&origin, false, "0.21.2-rc.1", "0.21.2")
            .await
            .unwrap();
        assert!(rc_agg.contains("## v0.21.2"));
        assert!(!rc_agg.contains("## v0.21.1"));

        // Pre-migration tarball without release-notes.json degrades cleanly to empty string.
        assert_eq!(
            aggregated_notes_from(&origin, false, "0.21.0", "0.21.1")
                .await
                .unwrap(),
            ""
        );

        // Unknown schemaVersion fails cleanly.
        assert!(aggregated_notes_from(&origin, false, "0.21.0", "0.22.0")
            .await
            .is_err());

        server.abort();
    }
}
