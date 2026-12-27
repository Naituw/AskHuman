//! Lexical path identity used only after callers have applied their required canonicalization.

/// Normalize separators and the platform's case semantics for stable map keys and comparisons.
pub fn key(value: &str) -> String {
    key_for(std::env::consts::OS, value)
}

pub fn equivalent(left: &str, right: &str) -> bool {
    key(left) == key(right)
}

fn key_for(platform: &str, value: &str) -> String {
    if platform == "windows" {
        windows_path(value).to_ascii_lowercase()
    } else {
        value.replace('\\', "/")
    }
}

/// Use the same spelling for a canonical drive or UNC path and its ordinary form.
pub(crate) fn windows_path(value: &str) -> String {
    let path = value.replace('\\', "/");
    if let Some((prefix, tail)) = path.strip_prefix("//?/").and_then(|p| p.split_once('/')) {
        if prefix.eq_ignore_ascii_case("UNC") {
            return format!("//{tail}");
        }
        if matches!(prefix.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':']) {
            return format!("{prefix}/{tail}");
        }
    }
    path
}

#[cfg(test)]
mod tests {
    #[test]
    fn windows_keys_are_case_and_separator_insensitive() {
        assert_eq!(
            super::key_for("windows", r"C:\Work\Repo"),
            super::key_for("windows", "c:/work/repo")
        );
        assert_eq!(
            super::key_for("windows", r"\\Server\Share\Repo"),
            super::key_for("windows", "//server/share/repo")
        );
    }

    #[test]
    fn windows_canonical_keys_match_drive_and_unc_paths() {
        for (canonical, ordinary) in [
            (r"\\?\C:\Work\Repo", "c:/work/repo"),
            (r"\\?\UNC\Server\Share\Repo", r"\\server\share\repo"),
            ("//?/unc/server/share/repo", "//server/share/repo"),
        ] {
            assert_eq!(
                super::key_for("windows", canonical),
                super::key_for("windows", ordinary)
            );
        }
    }

    #[test]
    fn unix_keys_preserve_case() {
        assert_ne!(
            super::key_for("linux", "/Work/Repo"),
            super::key_for("linux", "/work/repo")
        );
    }
}
