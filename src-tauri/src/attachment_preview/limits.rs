//! The preview-limit table shared by every surface that shows an attachment: the Mac popup and
//! history window (local files and the Mac interconnect) and the iOS app.
//!
//! The Swift mirror is `ios/Packages/AskHumanKit/Sources/AHProtocol/PreviewLimits.swift`. Both
//! implementations are pinned by `ios/Fixtures/preview-limits/cases.json`, so a limit cannot
//! change on one platform without the other.
//!
//! The rule they share: a file that can be delivered is always shown in full, either rendered or
//! as its complete source. A prefix of a file is never shown, and a file that fits neither tier is
//! opened with the default app instead.

use serde::Deserialize;

/// Largest text shown in the app. It equals the largest file the interconnect can deliver, so a
/// file that reaches a device can always be read there.
pub const SOURCE_BYTES: usize = 10 * 1024 * 1024;
/// Most lines of complete source still shown; a longer file is opened externally.
pub const SOURCE_LINES: usize = 200_000;
/// Markdown and diffs are rendered only up to this many bytes ...
pub const RENDER_BYTES: usize = 2 * 1024 * 1024;
/// ... and this many lines; a larger file falls back to its source.
pub const RENDER_LINES: usize = 20_000;
/// A diff with a line longer than this falls back to its source.
pub const DIFF_LINE_BYTES: usize = 16 * 1024;
/// HTML is limited by layout cost, which follows the element count rather than the byte size.
pub const HTML_ELEMENTS: usize = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Html,
    Markdown,
    Diff,
    Text,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    /// The format's own renderer.
    Rich,
    /// The complete file as plain text.
    Source,
    /// Too large to show in the app.
    External,
}

/// What `decide` needs to know about a file; `bytes` is the length of the text actually shown.
#[derive(Clone, Copy, Debug, Default)]
pub struct Measure {
    pub bytes: usize,
    pub lines: usize,
    pub elements: usize,
    pub longest_line: usize,
}

impl Measure {
    /// Measures only what `kind` is gated on.
    pub fn of(kind: Kind, text: &str) -> Self {
        Self {
            bytes: text.len(),
            lines: count_lines(text),
            elements: if kind == Kind::Html {
                count_elements(text)
            } else {
                0
            },
            longest_line: if kind == Kind::Diff {
                longest_line(text)
            } else {
                0
            },
        }
    }
}

pub fn decide(kind: Kind, measure: &Measure) -> Tier {
    if measure.bytes > SOURCE_BYTES {
        return Tier::External;
    }
    let rich = match kind {
        Kind::Text => false,
        Kind::Markdown => measure.bytes <= RENDER_BYTES && measure.lines <= RENDER_LINES,
        Kind::Diff => {
            measure.bytes <= RENDER_BYTES
                && measure.lines <= RENDER_LINES
                && measure.longest_line <= DIFF_LINE_BYTES
        }
        Kind::Html => measure.elements <= HTML_ELEMENTS,
    };
    if rich {
        Tier::Rich
    } else if measure.lines > SOURCE_LINES {
        Tier::External
    } else {
        Tier::Source
    }
}

/// Lines as `str::lines` counts them: an unterminated last line counts, and a trailing newline
/// does not add an empty one.
pub fn count_lines(text: &str) -> usize {
    let bytes = text.as_bytes();
    let newlines = bytes.iter().filter(|b| **b == b'\n').count();
    newlines + usize::from(bytes.last().is_some_and(|b| *b != b'\n'))
}

/// Approximate element count: every `<` followed by an ASCII letter opens a tag. Comments and
/// script bodies can skew it slightly, which is fine for a gate that only needs the magnitude.
pub fn count_elements(html: &str) -> usize {
    html.as_bytes()
        .windows(2)
        .filter(|pair| pair[0] == b'<' && pair[1].is_ascii_alphabetic())
        .count()
}

/// Longest line in bytes, not counting a trailing carriage return.
pub fn longest_line(text: &str) -> usize {
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).len())
        .max()
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Table {
        source_bytes: usize,
        source_lines: usize,
        render_bytes: usize,
        render_lines: usize,
        diff_line_bytes: usize,
        html_elements: usize,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct DecideCase {
        name: String,
        kind: Kind,
        bytes: usize,
        lines: usize,
        elements: usize,
        longest_line: usize,
        tier: Tier,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct MeasureCase {
        name: String,
        text: String,
        lines: usize,
        elements: usize,
        longest_line: usize,
    }

    #[derive(Deserialize)]
    struct Cases {
        limits: Table,
        decide: Vec<DecideCase>,
        measure: Vec<MeasureCase>,
    }

    fn cases() -> Cases {
        serde_json::from_str(include_str!(
            "../../../ios/Fixtures/preview-limits/cases.json"
        ))
        .unwrap()
    }

    #[test]
    fn constants_match_the_shared_table() {
        let table = cases().limits;
        assert_eq!(SOURCE_BYTES, table.source_bytes);
        assert_eq!(SOURCE_LINES, table.source_lines);
        assert_eq!(RENDER_BYTES, table.render_bytes);
        assert_eq!(RENDER_LINES, table.render_lines);
        assert_eq!(DIFF_LINE_BYTES, table.diff_line_bytes);
        assert_eq!(HTML_ELEMENTS, table.html_elements);
    }

    #[test]
    fn anything_deliverable_is_viewable_in_the_app() {
        assert_eq!(
            SOURCE_BYTES as u64,
            crate::ios::wire::MAX_ASSET_BYTES,
            "a file the interconnect can deliver must be readable where it lands"
        );
    }

    #[test]
    fn decisions_match_the_shared_cases() {
        for case in cases().decide {
            let measure = Measure {
                bytes: case.bytes,
                lines: case.lines,
                elements: case.elements,
                longest_line: case.longest_line,
            };
            assert_eq!(decide(case.kind, &measure), case.tier, "{}", case.name);
        }
    }

    #[test]
    fn measurements_match_the_shared_cases() {
        for case in cases().measure {
            assert_eq!(count_lines(&case.text), case.lines, "{} lines", case.name);
            assert_eq!(
                count_elements(&case.text),
                case.elements,
                "{} elements",
                case.name
            );
            assert_eq!(
                longest_line(&case.text),
                case.longest_line,
                "{} longest line",
                case.name
            );
        }
    }

    #[test]
    fn line_count_agrees_with_str_lines() {
        for text in ["", "a", "a\n", "a\n\n", "\n", "a\r\nb", "a\nb\n", "\n\n\n"] {
            assert_eq!(count_lines(text), text.lines().count(), "{text:?}");
        }
    }

    #[test]
    fn only_the_gated_measurements_are_taken() {
        let html = "<p>a</p>\n";
        assert_eq!(Measure::of(Kind::Html, html).elements, 1);
        assert_eq!(Measure::of(Kind::Markdown, html).elements, 0);
        assert_eq!(Measure::of(Kind::Diff, "ab\ncde").longest_line, 3);
        assert_eq!(Measure::of(Kind::Text, "ab\ncde").longest_line, 0);
    }
}
