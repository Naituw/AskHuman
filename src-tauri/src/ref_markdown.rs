//! Shared Markdown link scanner and label sanitizer for `todo-ref` and `agent-ref`.

use std::ops::Range;

/// Maximum bytes scanned inside `[label]` before abandoning a bracket.
pub(crate) const MAX_LABEL_BYTES: usize = 500;

/// One matched `[label](target)` link located by [`find_spans`].
pub(crate) struct Span<T> {
    pub(crate) range: Range<usize>,
    pub(crate) label: Range<usize>,
    pub(crate) target: T,
}

/// Cheap ASCII case-insensitive substring pre-check before scanning Markdown.
pub(crate) fn may_contain_prefix(text: &str, prefix: &str) -> bool {
    text.len() >= prefix.len()
        && text
            .as_bytes()
            .windows(prefix.len())
            .any(|window| window.eq_ignore_ascii_case(prefix.as_bytes()))
}

/// Collapse whitespace, neutralize link-breaking punctuation, cap at `max_chars` Unicode scalars,
/// and return `fallback` when empty.
pub(crate) fn sanitize_label(text: &str, max_chars: usize, fallback: &str) -> String {
    let mut label = String::new();
    let mut chars = 0;
    let mut pending_space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            pending_space = !label.is_empty();
            continue;
        }
        if chars + usize::from(pending_space) + 1 > max_chars {
            label.push('…');
            return label;
        }
        if pending_space {
            label.push(' ');
            chars += 1;
            pending_space = false;
        }
        label.push(match c {
            '[' => '(',
            ']' => ')',
            '\\' => '/',
            '`' => '\'',
            other => other,
        });
        chars += 1;
    }
    if label.is_empty() {
        fallback.to_string()
    } else {
        label
    }
}

/// Remove CommonMark ASCII-punctuation backslash escapes inside `[label]`.
pub(crate) fn unescape(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek().is_some_and(char::is_ascii_punctuation) {
            out.extend(chars.next());
        } else {
            out.push(c);
        }
    }
    out
}

/// Scan `text` for Markdown links `[label](target)` outside fenced code blocks, inline code spans,
/// and images (`![...]`). `parse_target` receives `(raw_target, target_start_byte)`.
pub(crate) fn find_spans<T>(
    text: &str,
    max_target_bytes: usize,
    mut parse_target: impl FnMut(&str, usize) -> Option<T>,
) -> Vec<Span<T>> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let at_line_start = i == 0 || bytes[i - 1] == b'\n';
        if at_line_start {
            if let Some(end) = fenced_block_end(text, i) {
                i = end;
                continue;
            }
        }
        match bytes[i] {
            // Only ASCII punctuation can be backslash-escaped; never skip `\n` or a UTF-8 lead byte.
            b'\\' => {
                i += if bytes.get(i + 1).is_some_and(u8::is_ascii_punctuation) {
                    2
                } else {
                    1
                };
            }
            b'`' => i = code_span_end(bytes, i),
            b'[' if i > 0 && bytes[i - 1] == b'!' => i += 1,
            b'[' => match reference_at(text, i, max_target_bytes, &mut parse_target) {
                Some(span) => {
                    i = span.range.end;
                    spans.push(span);
                }
                None => i += 1,
            },
            _ => i += 1,
        }
    }
    spans
}

/// Prefix of `text` of at most `max_chars` characters that never ends inside any span in `ranges`.
pub(crate) fn prefix_without_splitting(
    text: &str,
    max_chars: usize,
    ranges: impl IntoIterator<Item = Range<usize>>,
) -> &str {
    let mut end = text
        .char_indices()
        .nth(max_chars)
        .map_or(text.len(), |(at, _)| at);
    if end < text.len() {
        if let Some(split) = ranges
            .into_iter()
            .find(|range| range.start < end && end < range.end)
        {
            end = split.start;
        }
    }
    &text[..end]
}

/// If a fenced code block opens at the start of the line at `start`, return where it ends
/// (just past its closing line, or the end of `text` when unclosed).
fn fenced_block_end(text: &str, start: usize) -> Option<usize> {
    let line = &text[start..];
    let indent = line.bytes().take_while(|&byte| byte == b' ').count();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let marker = rest
        .bytes()
        .next()
        .filter(|&byte| byte == b'`' || byte == b'~')?;
    let length = rest.bytes().take_while(|&byte| byte == marker).count();
    if length < 3 {
        return None;
    }
    let mut position = start + line.find('\n').map_or(line.len(), |newline| newline + 1);
    while position < text.len() {
        let next = text[position..]
            .find('\n')
            .map_or(text.len(), |newline| position + newline + 1);
        let candidate = text[position..next].trim_start_matches(' ');
        let run = candidate.bytes().take_while(|&byte| byte == marker).count();
        if run >= length && candidate[run..].trim().is_empty() {
            return Some(next);
        }
        position = next;
    }
    Some(text.len())
}

/// Return where the code span opening at `start` ends: past the matching closing backtick run,
/// or just past the opening run if unclosed.
fn code_span_end(bytes: &[u8], start: usize) -> usize {
    let length = bytes[start..]
        .iter()
        .take_while(|&&byte| byte == b'`')
        .count();
    let mut i = start + length;
    while i < bytes.len() {
        if bytes[i] != b'`' {
            i += 1;
            continue;
        }
        let run = bytes[i..].iter().take_while(|&&byte| byte == b'`').count();
        if run == length {
            return i + run;
        }
        i += run;
    }
    start + length
}

fn reference_at<T>(
    text: &str,
    open: usize,
    max_target_bytes: usize,
    parse_target: &mut impl FnMut(&str, usize) -> Option<T>,
) -> Option<Span<T>> {
    let bytes = text.as_bytes();
    let mut i = open + 1;
    let label_start = i;
    loop {
        if i - label_start > MAX_LABEL_BYTES {
            return None;
        }
        match *bytes.get(i)? {
            // Only ASCII punctuation can be escaped; `\` before `\n` must not skip the newline
            // and let a label span multiple lines, nor step inside a multi-byte UTF-8 sequence.
            b'\\' => {
                i += if bytes.get(i + 1).is_some_and(u8::is_ascii_punctuation) {
                    2
                } else {
                    1
                };
            }
            b']' => break,
            b'[' | b'\n' => return None,
            _ => i += 1,
        }
    }
    let label = label_start..i;
    i += 1;
    if *bytes.get(i)? != b'(' {
        return None;
    }
    i += 1;
    let target_start = i;
    let reach = bytes.len().min(target_start + max_target_bytes);
    let close = bytes[target_start..reach]
        .iter()
        .position(|&byte| byte == b')')?
        + target_start;
    let target = parse_target(&text[target_start..close], target_start)?;
    Some(Span {
        range: open..close + 1,
        label,
        target,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backslash_before_newline_does_not_allow_multiline_label() {
        let text = "[line one\\\nline two](askhuman://agent/codex:abcd1234)";
        let spans = find_spans(text, 200, |raw, _| {
            raw.starts_with("askhuman://agent/")
                .then(|| raw.to_string())
        });
        assert!(spans.is_empty(), "label must not cross newline via \\\\n");
    }

    #[test]
    fn backslash_before_multibyte_utf8_never_splits_char_boundary() {
        let text =
            "前\\中 [ok](askhuman://agent/codex:abcd1234) 和 [\\文](askhuman://agent/codex:1234)";
        let spans = find_spans(text, 200, |raw, _| {
            raw.starts_with("askhuman://agent/")
                .then(|| raw.to_string())
        });
        assert_eq!(spans.len(), 2);
        assert_eq!(unescape(&text[spans[0].label.clone()]), "ok");
        assert_eq!(unescape(&text[spans[1].label.clone()]), "\\文");
    }
}
