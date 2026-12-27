//! Markdown local link and inline image extraction, normalization, and host-side resolution
//! for remote inline assets (`docs/specs/remote-inline-assets.md`).

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use pulldown_cmark::{CowStr, Event, Options, Parser, Tag};
use sha2::{Digest, Sha256};

use crate::ios::wire::InlineAssetStatus;

/// One-based inclusive line range parsed from a `#L10-L20` fragment or `:10-20` suffix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineRange {
    pub start: u32,
    pub end: u32,
}

/// Canonicalized destination string, deterministic 20-char base32 key, and optional line range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedInlineHref {
    pub canonical: String,
    pub ref_key: String,
    pub line_range: Option<LineRange>,
}

/// One Markdown link or image destination found in a Markdown body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedLink {
    pub raw_dest: String,
    pub canonical: String,
    pub ref_key: String,
    pub is_image: bool,
}

/// One resolved host-side filesystem target aggregated across all raw href forms pointing to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedInlineTarget {
    pub ref_keys: Vec<String>,
    pub status: InlineAssetStatus,
    pub path: Option<PathBuf>,
    pub name: String,
    pub size: u64,
    pub is_image: bool,
}

const BASE32_ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

fn base32_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity((bytes.len() * 8).div_ceil(5));
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &b in bytes {
        acc = (acc << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(BASE32_ALPHABET[((acc >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(BASE32_ALPHABET[((acc << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// Deterministic 20-character lowercase RFC 4648 base32 key for a canonicalized destination string.
pub fn compute_ref_key(canonical: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"askhuman.inline.ref\0");
    hasher.update(canonical.as_bytes());
    let digest = hasher.finalize();
    base32_lower(&digest[..12])
}

/// Lossy UTF-8 percent-decoding matching JavaScript/Swift (`TextDecoder({ fatal: true })` per run).
pub fn percent_decode_lossy(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit()
        {
            let run_start = i;
            let mut decoded = Vec::new();
            while i + 2 < bytes.len()
                && bytes[i] == b'%'
                && bytes[i + 1].is_ascii_hexdigit()
                && bytes[i + 2].is_ascii_hexdigit()
            {
                let hi = hex_val(bytes[i + 1]);
                let lo = hex_val(bytes[i + 2]);
                decoded.push((hi << 4) | lo);
                i += 3;
            }
            match std::str::from_utf8(&decoded) {
                Ok(s) => out.push_str(s),
                Err(_) => out.push_str(&input[run_start..i]),
            }
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn hex_val(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        b'A'..=b'F' => b - b'A' + 10,
        _ => 0,
    }
}

/// Parse `#L10`, `#L10-L20`, `#10`, or `#10-20` into a 1-based inclusive line range.
pub fn parse_fragment_line_range(fragment: &str) -> Option<LineRange> {
    let trimmed = fragment.trim();
    if trimmed.is_empty() {
        return None;
    }
    let rest = trimmed
        .strip_prefix('L')
        .or_else(|| trimmed.strip_prefix('l'))
        .unwrap_or(trimmed);
    if let Some((a_str, b_raw)) = rest.split_once('-') {
        let b_str = b_raw
            .strip_prefix('L')
            .or_else(|| b_raw.strip_prefix('l'))
            .unwrap_or(b_raw);
        if a_str.is_empty()
            || b_str.is_empty()
            || !a_str.bytes().all(|b| b.is_ascii_digit())
            || !b_str.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let start: u32 = a_str.parse().ok()?;
        let end: u32 = b_str.parse().ok()?;
        if start < 1 {
            return None;
        }
        Some(LineRange {
            start,
            end: end.max(start),
        })
    } else {
        if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let start: u32 = rest.parse().ok()?;
        if start < 1 {
            return None;
        }
        Some(LineRange { start, end: start })
    }
}

/// Strip a trailing `:line`, `:line:col`, or `:start-end` suffix from a path string.
pub fn strip_trailing_line_col(input: &str) -> (&str, Option<LineRange>) {
    let Some(last_colon) = input.rfind(':') else {
        return (input, None);
    };
    let tail = &input[last_colon + 1..];
    if tail.is_empty() {
        return (input, None);
    }
    // Check `:line:col` first.
    if tail.bytes().all(|b| b.is_ascii_digit()) {
        let before_last = &input[..last_colon];
        if let Some(prev_colon) = before_last.rfind(':') {
            let mid = &before_last[prev_colon + 1..];
            if !mid.is_empty() && mid.bytes().all(|b| b.is_ascii_digit()) {
                if let Ok(line) = mid.parse::<u32>() {
                    let range = (line >= 1).then_some(LineRange {
                        start: line,
                        end: line,
                    });
                    return (&before_last[..prev_colon], range);
                }
            }
        }
        let range = tail
            .parse::<u32>()
            .ok()
            .filter(|&n| n >= 1)
            .map(|n| LineRange { start: n, end: n });
        return (before_last, range);
    }
    // Check `:start-end`.
    if let Some((a, b)) = tail.split_once('-') {
        if !a.is_empty()
            && !b.is_empty()
            && a.bytes().all(|c| c.is_ascii_digit())
            && b.bytes().all(|c| c.is_ascii_digit())
        {
            let range = a
                .parse::<u32>()
                .ok()
                .zip(b.parse::<u32>().ok())
                .filter(|&(start, _)| start >= 1)
                .map(|(start, end)| LineRange {
                    start,
                    end: end.max(start),
                });
            return (&input[..last_colon], range);
        }
    }
    (input, None)
}

/// Normalize any Markdown link/image destination into its canonical form, `ref_key`, and line range.
pub fn normalize_inline_href(raw_dest: &str) -> Option<NormalizedInlineHref> {
    let trimmed = raw_dest.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (before_hash, frag) = match trimmed.split_once('#') {
        Some((a, b)) => (a, Some(b)),
        None => (trimmed, None),
    };
    let before_query = match before_hash.split_once('?') {
        Some((a, _)) => a,
        None => before_hash,
    };
    let frag_range = frag.and_then(parse_fragment_line_range);
    let (no_line, suffix_range) = strip_trailing_line_col(before_query);
    if no_line.is_empty() {
        return None;
    }
    let canonical = percent_decode_lossy(no_line);
    if canonical.is_empty() {
        return None;
    }
    let ref_key = compute_ref_key(&canonical);
    Some(NormalizedInlineHref {
        canonical,
        ref_key,
        line_range: frag_range.or(suffix_range),
    })
}

/// Returns true for URI schemes that should never be treated as local filesystem paths.
fn has_non_file_scheme(s: &str) -> bool {
    let Some(colon) = s.find(':') else {
        return false;
    };
    // Windows drive letter (`C:\...` or `C:/...`).
    if colon == 1 && s.as_bytes()[0].is_ascii_alphabetic() {
        return false;
    }
    let scheme = &s[..colon];
    if scheme.is_empty()
        || !scheme.as_bytes()[0].is_ascii_alphabetic()
        || !scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    {
        return false;
    }
    !scheme.eq_ignore_ascii_case("file")
}

fn is_windows_drive_path(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\')
}

/// Resolve a canonicalized Markdown destination into a local host filesystem path.
/// Returns `None` for remote URLs (`http:`, `https:`, `mailto:`, `data:`, etc.), anchors,
/// remote `file://host/...` URLs, or empty paths.
pub fn resolve_local_path(canonical: &str, base_dir: Option<&Path>) -> Option<PathBuf> {
    let trimmed = canonical.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || has_non_file_scheme(trimmed) {
        return None;
    }

    if let Some(rest) = trimmed
        .strip_prefix("file://")
        .or_else(|| trimmed.strip_prefix("FILE://"))
    {
        let path_part = if let Some(after_local) = rest
            .strip_prefix("localhost/")
            .or_else(|| rest.strip_prefix("LOCALHOST/"))
        {
            format!("/{after_local}")
        } else if rest.starts_with('/') {
            rest.to_string()
        } else {
            // Remote host in file:// URL is rejected.
            return None;
        };
        // Strip leading slash before Windows drive letter (`file:///C:/foo` -> `C:/foo`).
        let normalized = if path_part.len() >= 4
            && path_part.starts_with('/')
            && is_windows_drive_path(&path_part[1..])
        {
            &path_part[1..]
        } else {
            path_part.as_str()
        };
        return Some(clean_path(Path::new(normalized)));
    }

    if trimmed.starts_with("\\\\") || trimmed.starts_with("//") {
        return None;
    }

    if let Some(after_tilde) = trimmed.strip_prefix("~/") {
        let home = dirs::home_dir()?;
        return Some(clean_path(&home.join(after_tilde)));
    }

    if trimmed.starts_with('/') || is_windows_drive_path(trimmed) {
        return Some(clean_path(Path::new(trimmed)));
    }

    let base = base_dir?;
    Some(clean_path(&base.join(trimmed)))
}

fn clean_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn markdown_destination(source: &str, parsed: CowStr<'_>) -> String {
    // CommonMark consumes the separator before a dotfile, even in <C:\repo\.env>.
    // Protect it only in the affected link, keeping the parser's handling of titles and escapes.
    if !matches!(parsed.as_bytes(), [drive, b':', b'\\' | b'.', ..] if drive.is_ascii_alphabetic())
        || !source.contains(r"\.")
    {
        return parsed.into_string();
    }
    let escaped = source.replace(r"\.", r"\\.");
    let parser = Parser::new_ext(&escaped, Options::all());
    if let Some((_, def)) = parser.reference_definitions().iter().next() {
        return def.dest.to_string();
    }
    for (event, span) in parser.into_offset_iter() {
        if let Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) = event {
            if span == (0..escaped.len()) && is_windows_drive_path(&dest_url) {
                return dest_url.into_string();
            }
        }
    }
    parsed.into_string()
}

/// Reading one link in a document can stop at the matching destination.
pub fn extract_markdown_links(markdown: &str) -> impl Iterator<Item = ExtractedLink> + '_ {
    let pictures = crate::markdown_html::Pictures::default();
    let mut events = Parser::new_ext(markdown, Options::all()).into_offset_iter();
    std::iter::from_fn(move || {
        let (event, span) = events.next()?;
        let destination = |id: &str, url| {
            let source = events
                .reference_definitions()
                .get(id)
                .map_or(&markdown[span], |def| &markdown[def.span.clone()]);
            markdown_destination(source, url)
        };
        Some(match event {
            Event::Start(Tag::Link { dest_url, id, .. }) => {
                vec![(destination(&id, dest_url), false)]
            }
            Event::Start(Tag::Image { dest_url, id, .. }) => {
                vec![(destination(&id, dest_url), true)]
            }
            Event::Html(s) | Event::InlineHtml(s) => pictures.links(&s),
            _ => Vec::new(),
        })
    })
    .flatten()
    .filter_map(|(raw_dest, is_image)| {
        let norm = normalize_inline_href(&raw_dest)?;
        Some(ExtractedLink {
            raw_dest,
            canonical: norm.canonical,
            ref_key: norm.ref_key,
            is_image,
        })
    })
}

fn is_image_name(name: &str) -> bool {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "heic" | "heif" | "svg"
    )
}

fn display_name_for(path: &Path, fallback: &str) -> String {
    path.file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            fallback
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(fallback)
                .to_string()
        })
}

/// Scan `texts` for local Markdown links and images, resolve them on the host filesystem,
/// deduplicate by resolved path, aggregate all matching `ref_keys`, and cap at `max_targets`.
pub fn resolve_inline_targets(
    texts: &[&str],
    base_dir: Option<&Path>,
    max_targets: usize,
    max_file_bytes: u64,
) -> Vec<ResolvedInlineTarget> {
    if max_targets == 0 {
        return Vec::new();
    }
    let mut targets: Vec<ResolvedInlineTarget> = Vec::new();
    let mut by_dedup_key: HashMap<PathBuf, usize> = HashMap::new();
    let mut seen_ref_keys: HashSet<String> = HashSet::new();

    for text in texts {
        for link in extract_markdown_links(text) {
            let Some(resolved) = resolve_local_path(&link.canonical, base_dir) else {
                continue;
            };
            let dedup_key = std::fs::canonicalize(&resolved).unwrap_or_else(|_| resolved.clone());

            if let Some(&idx) = by_dedup_key.get(&dedup_key) {
                if seen_ref_keys.insert(link.ref_key.clone()) {
                    targets[idx].ref_keys.push(link.ref_key);
                }
                if link.is_image {
                    targets[idx].is_image = true;
                }
                continue;
            }

            if targets.len() >= max_targets {
                continue;
            }

            let name = display_name_for(&resolved, &link.canonical);
            let (status, path, size, is_image) = match std::fs::metadata(&resolved) {
                Ok(meta) if meta.is_dir() => (InlineAssetStatus::Directory, None, 0, false),
                Ok(meta) if meta.is_file() => {
                    let size = meta.len();
                    if size > max_file_bytes {
                        (InlineAssetStatus::TooLarge, None, size, false)
                    } else {
                        let img = link.is_image || is_image_name(&name);
                        (InlineAssetStatus::File, Some(resolved), size, img)
                    }
                }
                _ => (InlineAssetStatus::Missing, None, 0, false),
            };

            let mut ref_keys = Vec::with_capacity(2);
            if seen_ref_keys.insert(link.ref_key.clone()) {
                ref_keys.push(link.ref_key);
            }
            if ref_keys.is_empty() {
                continue;
            }
            let idx = targets.len();
            by_dedup_key.insert(dedup_key, idx);
            targets.push(ResolvedInlineTarget {
                ref_keys,
                status,
                path,
                name,
                size,
                is_image,
            });
        }
    }

    targets
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct FixtureFile {
        cases: Vec<FixtureCase>,
    }

    #[derive(Deserialize)]
    struct FixtureLineRange {
        start: u32,
        end: u32,
    }

    #[derive(Deserialize)]
    struct FixtureCase {
        raw: String,
        canonical: String,
        ref_key: String,
        line_range: Option<FixtureLineRange>,
    }

    #[test]
    fn matches_wire_fixture_inline_ref_keys() {
        let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ios/Fixtures/wire-v1/inline_ref_keys.json");
        let raw = std::fs::read_to_string(&fixture_path)
            .expect("inline_ref_keys.json fixture must exist");
        let fixture: FixtureFile = serde_json::from_str(&raw).expect("valid fixture JSON");
        assert!(!fixture.cases.is_empty());
        for case in fixture.cases {
            let norm = normalize_inline_href(&case.raw)
                .unwrap_or_else(|| panic!("expected Some for {}", case.raw));
            assert_eq!(
                norm.canonical, case.canonical,
                "canonical mismatch for {}",
                case.raw
            );
            assert_eq!(
                norm.ref_key, case.ref_key,
                "ref_key mismatch for {}",
                case.raw
            );
            let expected_lr = case.line_range.map(|lr| LineRange {
                start: lr.start,
                end: lr.end,
            });
            assert_eq!(
                norm.line_range, expected_lr,
                "line_range mismatch for {}",
                case.raw
            );
        }
    }

    #[test]
    fn drive_links_keep_dotfile_separators_in_paths_and_reference_keys() {
        for (markdown, path, image) in [
            (
                r"[absolute](<C:\Temp\.tmp123\project\cliff.toml>)",
                r"C:\Temp\.tmp123\project\cliff.toml",
                false,
            ),
            (
                r"[workflow](d:\repo\.github\ci.yml#L5)",
                r"d:\repo\.github\ci.yml",
                false,
            ),
            (
                r#"![icon](<C:\My Project\.vscode\icon.png> "Icon")"#,
                r"C:\My Project\.vscode\icon.png",
                true,
            ),
            (
                "[settings][env]\n\n[env]: <C:\\My Project\\.env> \"Config\"",
                r"C:\My Project\.env",
                false,
            ),
            (r"[settings](C:\.agents\.env)", r"C:\.agents\.env", false),
            (r"[escaped](C:\\repo\\.env)", r"C:\repo\.env", false),
            (
                r"[title](<C:\repo\.github\a&amp;b\(1\).md>)",
                r"C:\repo\.github\a&b(1).md",
                false,
            ),
            (r"[relative](notes\.md)", "notes.md", false),
            (
                r"[web](https://example.invalid/v\.1)",
                "https://example.invalid/v.1",
                false,
            ),
        ] {
            let link = extract_markdown_links(markdown).next().unwrap();
            assert_eq!(link.canonical, path, "{markdown}");
            assert_eq!(link.ref_key, compute_ref_key(path), "{markdown}");
            assert_eq!(link.is_image, image, "{markdown}");
        }
    }

    #[test]
    fn resolves_files_dirs_missing_and_deduplicates_ref_keys() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("sample.rs");
        std::fs::write(&file_path, "fn main() {}\n").unwrap();
        let sub_dir = dir.path().join("sub");
        std::fs::create_dir(&sub_dir).unwrap();
        let big_path = dir.path().join("big.bin");
        std::fs::write(&big_path, vec![0u8; 64]).unwrap();

        let md = format!(
            "[rel](sample.rs#L1) [abs]({}#L1-L2) [dir](sub) [gone](missing.rs) [big](big.bin) [web](https://example.com)",
            reqwest::Url::from_file_path(&file_path).unwrap()
        );
        let resolved = resolve_inline_targets(&[&md], Some(dir.path()), 32, 32);
        assert_eq!(resolved.len(), 4);
        assert_eq!(resolved[0].status, InlineAssetStatus::File);
        assert_eq!(resolved[0].ref_keys.len(), 2);
        assert_eq!(resolved[1].status, InlineAssetStatus::Directory);
        assert_eq!(resolved[2].status, InlineAssetStatus::Missing);
        assert_eq!(resolved[3].status, InlineAssetStatus::TooLarge);
    }
}
