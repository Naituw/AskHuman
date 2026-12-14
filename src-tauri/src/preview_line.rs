//! The one-line preview of a Markdown text that a list row leads with: the text flattened to one plain line,
//! cut after [`MAX_CHARS`] characters. It is not the first line on purpose. An Agent often opens a report with
//! a heading of two or four characters ("Summary"), which says nothing on a row by itself; flattened, the heading
//! is followed by the words under it.
//!
//! The same rule runs here, in TypeScript (`src/lib/previewLine.ts`) and in Swift (`AHMarkdown/PreviewLine.swift`),
//! and all three pass `ios/Fixtures/preview-line/cases.json` (`docs/architecture-invariants.md`). Change the
//! fixture first, then the three implementations.

use regex::Regex;
use std::sync::LazyLock;

/// The longest preview a row carries, in Unicode characters (scalar values).
pub const MAX_CHARS: usize = 100;

/// A thematic break and the divider row of a table.
static NOISE_LINES: LazyLock<[Regex; 2]> = LazyLock::new(|| {
    [
        Regex::new(r"^(?:[-*_]\s*){3,}$").expect("thematic break pattern"),
        Regex::new(r"^\|?(?:\s*:?-{3,}:?\s*\|)+\s*(?::?-{3,}:?\s*\|?)?$")
            .expect("table divider pattern"),
    ]
});

/// What Markdown puts around the words of a line.
enum Markup {
    /// A pattern replaced by a template.
    Replace(Regex, &'static str),
    /// An underscore emphasis. An underscore only marks emphasis at the edge of a word, so `feature_flag` keeps
    /// its underscore: the closing mark must be followed by a character that is not a word character, or by the
    /// end. The `regex` crate has no look-ahead, so that is checked on the text after the match.
    Emphasis(Regex),
}

/// The marks taken off a line, in this order. `\w` is spelled out because it is ASCII only in JavaScript and
/// Unicode in the other engines.
static MARKUP: LazyLock<Vec<Markup>> = LazyLock::new(|| {
    let replace = |pattern: &str, template: &'static str| {
        Markup::Replace(Regex::new(pattern).expect("markup pattern"), template)
    };
    let emphasis = |pattern: &str| Markup::Emphasis(Regex::new(pattern).expect("emphasis pattern"));
    vec![
        replace(r"^(?:>\s*)+", ""),
        replace(r"^#{1,6}\s+", ""),
        replace(r"^[-*+]\s+(?:\[[ xX]\]\s+)?", ""),
        replace(r"!\[([^\]]*)\]\([^)]*\)", "${1}"),
        replace(r"\[([^\]]+)\]\([^)]*\)", "${1}"),
        replace(r"~~([^~]+)~~", "${1}"),
        replace(r"\*\*([^*]+)\*\*", "${1}"),
        emphasis(r"(^|[^A-Za-z0-9_])__([^_]+)__"),
        replace(r"\*([^*]+)\*", "${1}"),
        emphasis(r"(^|[^A-Za-z0-9_])_([^_]+)_"),
        replace(r"\*", ""),
    ]
});

impl Markup {
    fn apply(&self, text: &str) -> String {
        match self {
            Markup::Replace(pattern, template) => pattern.replace_all(text, *template).into_owned(),
            Markup::Emphasis(pattern) => unwrap_emphasis(pattern, text),
        }
    }
}

/// Takes the marks off every emphasis `pattern` finds whose closing mark ends a word. The search resumes at the
/// closing mark, not after the character that follows it, so that character can be the one in front of the next
/// emphasis (`_a_ _b_`).
fn unwrap_emphasis(pattern: &Regex, text: &str) -> String {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = String::with_capacity(text.len());
    // `text[..copied]` is in `out` already, or was dropped on purpose.
    let mut copied = 0;
    let mut from = 0;
    while from <= text.len() {
        let Some(found) = pattern.captures_at(text, from) else {
            break;
        };
        let whole = found.get(0).expect("the whole match");
        if text[whole.end()..].chars().next().is_some_and(is_word) {
            // A word goes on after the closing mark, so it is no emphasis: look again from the next character on.
            let step = text[whole.start()..]
                .chars()
                .next()
                .map_or(1, char::len_utf8);
            from = whole.start() + step;
            continue;
        }
        out.push_str(&text[copied..whole.start()]);
        out.push_str(found.get(1).map_or("", |m| m.as_str()));
        out.push_str(&found[2]);
        copied = whole.end();
        from = whole.end();
    }
    out.push_str(&text[copied..]);
    out
}

// Match code and escapes before layout breaks. Other angle-bracketed text stays literal.
static INLINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"`+([^`]+)`+|`+|\\<|&lt;([Bb][Rr]\s*/?)&gt;|<[Bb][Rr](?:\s(?:[^"'<>]|"[^"]*"|'[^']*')*)?/?>"#)
        .expect("preview inline tokens")
});
static CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`([0-9]+)`").unwrap());

fn plain_line(line: &str) -> String {
    // All source backticks are consumed here. Indexed spans keep their contents out of the markup rules.
    let mut code = Vec::new();
    let masked = INLINE.replace_all(line, |m: &regex::Captures<'_>| {
        if let Some(literal) = m.get(1) {
            code.push(&line[literal.range()]);
            format!("`{}`", code.len() - 1)
        } else if let Some(entity) = m.get(2) {
            format!("<{}>", entity.as_str())
        } else if let Some(escaped) = m[0].strip_prefix('\\') {
            escaped.to_string()
        } else if m[0].starts_with('`') {
            String::new()
        } else {
            " ".to_string()
        }
    });
    let text = strip_marks(masked.into_owned());
    if code.is_empty() {
        return text;
    }
    CODE.replace_all(&text, |m: &regex::Captures<'_>| {
        code[m[1].parse::<usize>().unwrap()]
    })
    .into_owned()
}

fn strip_marks(line: String) -> String {
    MARKUP.iter().fold(line, |text, markup| markup.apply(&text))
}

/// Summary-only peers can still send a Markdown heading. Keep the old cleanup for those lines,
/// but never interpret a literal break in an already flattened preview.
pub(crate) fn clip_peer_line(line: &str, max: usize) -> String {
    clip(&strip_marks(line.trim().replace('`', "")), max)
}

/// Flattens Markdown to one plain line: the words of every line, without the marks around them, joined by a
/// space. `stop_after` bounds the work, not the result: once more than `stop_after` characters are collected the
/// rest of the text is not read, so the result is cut at a line, and its first `stop_after` characters are those of
/// the whole.
fn flatten(text: &str, stop_after: usize) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut length = 0;
    let mut fence = "";
    // A lone `\r` ends a line too; the empty piece a `\r\n` leaves between its two characters is skipped as blank.
    for source in text.split(['\r', '\n']) {
        let line = source.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("```") || line.starts_with("~~~") {
            let marker = &line[..line
                .bytes()
                .take_while(|b| *b == line.as_bytes()[0])
                .count()];
            if fence.is_empty() {
                fence = marker;
                continue;
            }
            if marker.starts_with(fence) && marker == line {
                fence = "";
                continue;
            }
        }
        if fence.is_empty() && NOISE_LINES.iter().any(|pattern| pattern.is_match(line)) {
            continue;
        }
        let stripped = if fence.is_empty() {
            plain_line(line)
        } else {
            line.to_string()
        };
        let words = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
        if words.is_empty() {
            continue;
        }
        length += words.chars().count() + usize::from(!parts.is_empty());
        parts.push(words);
        if length > stop_after {
            break;
        }
    }
    parts.join(" ")
}

/// Cuts `text` after `max` characters and marks the cut with an ellipsis. A space the cut lands on goes with it,
/// so there is never one in front of the ellipsis.
pub(crate) fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        None => text.to_string(),
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
    }
}

/// The one-line preview of `text`: flattened, then cut after `max` characters. Empty when the text has no words.
pub fn preview_line(text: &str, max: usize) -> String {
    clip(&flatten(text, max), max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Case {
        name: String,
        text: String,
        max: usize,
        expected: String,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Fixture {
        max_chars: usize,
        cases: Vec<Case>,
    }

    fn fixture() -> Fixture {
        serde_json::from_str(include_str!("../../ios/Fixtures/preview-line/cases.json"))
            .expect("the shared fixture")
    }

    #[test]
    fn the_limit_is_the_one_of_the_shared_fixture() {
        let fixture = fixture();
        assert_eq!(MAX_CHARS, fixture.max_chars);
        assert_eq!(crate::ios::wire::PUSH_PREVIEW_MAX_CHARS, fixture.max_chars);
    }

    #[test]
    fn every_case_of_the_shared_fixture_gives_its_preview() {
        let fixture = fixture();
        assert!(!fixture.cases.is_empty());
        for case in fixture.cases {
            assert_eq!(
                preview_line(&case.text, case.max),
                case.expected,
                "{}",
                case.name
            );
        }
    }

    /// Reading less of a long text must not change the preview, only the work it takes.
    #[test]
    fn stopping_early_gives_the_preview_of_the_whole_text() {
        let report = std::iter::once("## Summary".to_string())
            .chain((0..400).map(|i| format!("- step {i} finished and **checked**")))
            .collect::<Vec<_>>()
            .join("\n");
        let fixture = fixture();
        let texts = std::iter::once(report).chain(fixture.cases.into_iter().map(|case| case.text));
        for text in texts {
            for max in [1, 5, 20, 100] {
                assert_eq!(
                    preview_line(&text, max),
                    clip(&flatten(&text, usize::MAX), max),
                    "max {max} for {text:?}"
                );
            }
        }
    }

    #[test]
    fn a_long_text_is_read_only_as_far_as_the_preview_needs() {
        let lines = (0..5_000)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let read = flatten(&lines, 10);
        assert!(
            read.chars().count() > 10 && read.chars().count() < 40,
            "{read}"
        );
        assert!(flatten(&lines, usize::MAX).chars().count() > 40_000);
    }

    #[test]
    fn a_character_is_a_scalar_value_not_a_byte() {
        assert_eq!(preview_line("你好，世界！再见", 5), "你好，世界…");
        assert_eq!(preview_line("😀😀😀😀", 3), "😀😀😀…");
        assert_eq!(preview_line("😀😀😀", 3), "😀😀😀");
    }
}
