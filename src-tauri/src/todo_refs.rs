//! References to a todo inside message text (docs/specs/todo-collaboration.md §6).
//!
//! A reference is an ordinary Markdown link whose target is `askhuman://todo/<id>`. The label is the
//! author's own words; the id is the only part a machine reads. A surface that knows the element draws it
//! as a chip that opens the todo; every other surface shows the label, so nothing breaks where the element
//! is not known (an older client, an IM chat).
//!
//! The same rules are written in `src/lib/todoRefs.ts` and checked against the shared fixture
//! `ios/Fixtures/wire-v1/todo_refs.json` on every side.

use std::borrow::Cow;
use std::ops::Range;

use crate::ref_markdown;

/// The start of every reference target.
pub const PREFIX: &str = "askhuman://todo/";
/// The longest id a reference may carry; real ids are UUIDs.
const MAX_ID_CHARS: usize = 64;
/// The longest label [`link`] makes from a todo's text.
pub const LABEL_CHARS: usize = 30;
/// How many characters of an id a person is shown.
const SHORT_ID_CHARS: usize = 8;

/// Whether `id` can be the id of a reference: letters, digits, `-` and `_`.
pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_CHARS
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// The target of a reference to todo `id`.
pub fn href(id: &str) -> String {
    format!("{PREFIX}{id}")
}

/// The id a link target names, if the target is a todo reference. The scheme is matched without regard
/// to case (a Markdown renderer may fold it); the id is returned as written.
pub fn id_of_href(target: &str) -> Option<&str> {
    let target = target.trim();
    let head = target.get(..PREFIX.len())?;
    if !head.eq_ignore_ascii_case(PREFIX) {
        return None;
    }
    let id = &target[PREFIX.len()..];
    is_valid_id(id).then_some(id)
}

/// The id a request means by `raw`: a bare id, a reference target, or a whole `[label](target)` link as
/// the person's reply carries it. `None` when `raw` is none of those (the caller then reads it as it
/// always did).
pub fn id_of_reference(raw: &str) -> Option<&str> {
    let raw = raw.trim();
    if let Some(id) = id_of_href(raw) {
        return Some(id);
    }
    // A whole link: the one reference the text holds is the whole of it.
    let [only] = find_spans(raw).try_into().ok()?;
    (only.range == (0..raw.len())).then(|| &raw[only.target.clone()])
}

/// A todo's text as the label of a reference: one short line, with every character that could change how
/// the link parses made harmless. A bracket would end the label early, a backslash could escape the
/// bracket that closes it, and a lone backtick could pair with one further on in the message and swallow
/// the target.
pub fn label_for(text: &str) -> String {
    ref_markdown::sanitize_label(text, LABEL_CHARS, "todo")
}

/// The reference of the todo `id` whose text is `text`, as the `todo` tool hands it to an Agent:
/// `[label](askhuman://todo/<id>)`.
pub fn link(text: &str, id: &str) -> String {
    format!("[{}]({})", label_for(text), href(id))
}

/// A picked todo asks the agent to work on it. A link typed by the user stays a plain reference.
pub fn assignment(lang: crate::i18n::Lang, text: &str, id: &str) -> String {
    crate::i18n::tr(lang, "todo.mergeLine").replace("{text}", &link(text, id))
}

/// A reference found in a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// What the author wrote between the brackets, with the escapes taken out.
    pub label: String,
    pub id: String,
    /// Where the whole link sits in the text, in bytes.
    pub range: Range<usize>,
}

/// Every reference in `text`, in order. Code (fenced blocks and spans) and images are not references.
pub fn find(text: &str) -> Vec<Found> {
    find_spans(text)
        .into_iter()
        .map(|span| Found {
            label: ref_markdown::unescape(&text[span.label]),
            id: text[span.target].to_string(),
            range: span.range,
        })
        .collect()
}

/// Whether `text` may hold a reference; a cheap look that spares every other text the scan.
pub fn may_contain(text: &str) -> bool {
    ref_markdown::may_contain_prefix(text, PREFIX)
}

/// What a person who cannot open the reference reads in its place: `📌 label (#a1b2c3d4)`. The short id
/// lets them find the todo by hand.
pub fn plain(label: &str, id: &str) -> String {
    let label = label.trim();
    let label = if label.is_empty() { "todo" } else { label };
    let short: String = id.chars().take(SHORT_ID_CHARS).collect();
    format!("📌 {label} (#{short})")
}

/// `text` with every reference written out as plain words (see [`plain`]): for surfaces that cannot
/// open one and would show `askhuman://` as a broken link.
pub fn flatten(text: &str) -> Cow<'_, str> {
    if !may_contain(text) {
        return Cow::Borrowed(text);
    }
    let found = find(text);
    if found.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for reference in found {
        out.push_str(&text[at..reference.range.start]);
        out.push_str(&plain(&reference.label, &reference.id));
        at = reference.range.end;
    }
    out.push_str(&text[at..]);
    Cow::Owned(out)
}

/// The distinct todos the `texts` refer to, in the order they first appear.
pub fn ids_in<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for text in texts {
        if !may_contain(text) {
            continue;
        }
        for reference in find(text) {
            if !ids.contains(&reference.id) {
                ids.push(reference.id);
            }
        }
    }
    ids
}

/// The start of `text` that is at most `max_chars` characters long and does not end inside a reference: a
/// reference the cut would split is left out whole, so a cut text never shows half a link.
pub fn prefix(text: &str, max_chars: usize) -> &str {
    if !may_contain(text) {
        return ref_markdown::prefix_without_splitting(text, max_chars, std::iter::empty());
    }
    ref_markdown::prefix_without_splitting(
        text,
        max_chars,
        find(text).into_iter().map(|reference| reference.range),
    )
}

fn find_spans(text: &str) -> Vec<ref_markdown::Span<Range<usize>>> {
    ref_markdown::find_spans(
        text,
        PREFIX.len() + MAX_ID_CHARS + 16,
        |raw, target_start| {
            let trimmed = raw.trim();
            let id = id_of_href(trimmed)?;
            let id_start = target_start + (raw.len() - raw.trim_start().len()) + PREFIX.len();
            Some(id_start..id_start + id.len())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const ID: &str = "a1b2c3d4-0000-4000-8000-000000000001";

    fn fixture() -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ios/Fixtures/wire-v1/todo_refs.json");
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn the_shared_fixture_says_which_targets_are_references() {
        for case in fixture()["hrefs"].as_array().unwrap() {
            let href = case["href"].as_str().unwrap();
            assert_eq!(
                id_of_href(href),
                case["id"].as_str(),
                "{href:?}: {}",
                case["why"]
            );
        }
    }

    #[test]
    fn the_shared_fixture_says_what_a_text_flattens_to() {
        for case in fixture()["flatten"].as_array().unwrap() {
            let text = case["text"].as_str().unwrap();
            assert_eq!(
                flatten(text),
                case["plain"].as_str().unwrap(),
                "{}",
                case["why"]
            );
        }
    }

    #[test]
    fn the_shared_fixture_says_what_a_label_is() {
        for case in fixture()["labels"].as_array().unwrap() {
            let text = case["text"].as_str().unwrap();
            assert_eq!(label_for(text), case["label"].as_str().unwrap(), "{text:?}");
        }
    }

    #[test]
    fn the_ids_a_text_refers_to_come_once_each_in_order_of_appearance() {
        let other = "b2c3d4e5-0000-4000-8000-000000000002";
        let first = link("one", ID);
        let second = link("two", other);
        let texts = [
            format!("{second} then {first}"),
            format!("{first} again, `[x](askhuman://todo/in-code)`"),
            "no reference here".to_string(),
        ];
        assert_eq!(
            ids_in(texts.iter().map(String::as_str)),
            [other.to_string(), ID.to_string()]
        );
        assert!(ids_in(["plain", ""]).is_empty());
    }

    #[test]
    fn a_cut_never_lands_inside_a_reference() {
        let reference = link("Fix it", ID);
        let text = format!("ab {reference} cd");
        let start = 3;
        let end = start + reference.chars().count();
        // Before the link, inside it at every position, right after it, and past the end.
        assert_eq!(prefix(&text, 2), "ab");
        assert_eq!(prefix(&text, 3), "ab ");
        for inside in start + 1..end {
            assert_eq!(prefix(&text, inside), "ab ", "cut at {inside}");
        }
        assert_eq!(prefix(&text, end), format!("ab {reference}"));
        assert_eq!(prefix(&text, 1_000), text);
        // Wide characters count once, and a text without a link is cut like any other.
        assert_eq!(prefix("语言语言", 3), "语言语");
        assert_eq!(prefix("", 5), "");
    }

    #[test]
    fn a_reference_round_trips_through_the_link_the_tool_hands_out() {
        let link = link("Fix the [login] page", ID);
        assert_eq!(
            link,
            format!("[Fix the (login) page](askhuman://todo/{ID})")
        );
        let found = find(&format!("see {link} now"));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, ID);
        assert_eq!(found[0].label, "Fix the (login) page");
    }

    #[test]
    fn a_label_made_from_awkward_text_still_reads_back_as_one_reference() {
        for text in [
            "ends with a backslash \\",
            "\\",
            "a \\] b",
            "cut inside `a code span` and `another",
            "`",
            "``",
        ] {
            let message = format!("see {} and `code` after", link(text, ID));
            let found = find(&message);
            assert_eq!(found.len(), 1, "{text:?} in {message:?}");
            assert_eq!(found[0].id, ID, "{text:?}");
            assert!(!label_for(text).contains(['\\', '`', '[', ']']), "{text:?}");
        }
    }

    #[test]
    fn ranges_point_at_the_whole_link() {
        let text = format!("a [x](askhuman://todo/{ID}) b");
        let found = find(&text);
        assert_eq!(
            &text[found[0].range.clone()],
            format!("[x](askhuman://todo/{ID})")
        );
    }

    #[test]
    fn a_request_may_name_a_todo_by_id_target_or_whole_link() {
        assert_eq!(id_of_reference(&format!("askhuman://todo/{ID}")), Some(ID));
        assert_eq!(
            id_of_reference(&format!(" [Fix it](askhuman://todo/{ID}) ")),
            Some(ID)
        );
        // A bare id is the caller's business, and so is anything else.
        assert_eq!(id_of_reference(ID), None);
        assert_eq!(id_of_reference("[Fix it](https://example.com)"), None);
        // Two references are not one name.
        assert_eq!(
            id_of_reference(&format!(
                "[a](askhuman://todo/{ID}) [b](askhuman://todo/{ID})"
            )),
            None
        );
        // Words around the link are not a name either.
        assert_eq!(
            id_of_reference(&format!("see [a](askhuman://todo/{ID})")),
            None
        );
    }

    #[test]
    fn a_text_without_the_scheme_is_not_scanned() {
        assert!(!may_contain("[x](https://example.com)"));
        assert!(may_contain("[x](ASKHUMAN://TODO/abc)"));
        assert!(matches!(flatten("plain"), Cow::Borrowed("plain")));
    }

    #[test]
    fn code_and_images_are_not_references() {
        let inline = format!("`[x](askhuman://todo/{ID})`");
        assert!(find(&inline).is_empty());
        let fence = format!("```\n[x](askhuman://todo/{ID})\n```\n[y](askhuman://todo/{ID})");
        let found = find(&fence);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].label, "y");
        assert!(find(&format!("![x](askhuman://todo/{ID})")).is_empty());
        // A fence that never closes holds the rest of the text.
        assert!(find(&format!("~~~\n[x](askhuman://todo/{ID})")).is_empty());
    }

    #[test]
    fn a_label_stays_on_one_line_and_has_no_nested_brackets() {
        assert!(find(&format!("[a\nb](askhuman://todo/{ID})")).is_empty());
        assert!(find(&format!("[a [b](askhuman://todo/{ID})")).len() == 1);
        assert_eq!(
            find(&format!("[a \\] b](askhuman://todo/{ID})"))[0].label,
            "a ] b"
        );
    }
}
