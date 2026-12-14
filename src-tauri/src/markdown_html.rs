//! Raw tags in Markdown attachments and remote inline asset discovery. Only the Markdown
//! parser's HTML events reach this module, never escaped tags, code spans or fences.
use std::cell::RefCell;

use html5ever::tokenizer::{
    BufferQueue, EndTag, Tag, Token, TokenSink, TokenSinkResult, Tokenizer,
};

use crate::attachment_markdown::{
    allowed_url, escape_attr, local_file_destination, local_link_open,
};

#[derive(Default)]
struct Fragment {
    text: String,
    links: Vec<(String, bool)>,
}

#[derive(Default)]
struct Picture {
    dark: Option<String>,
    light: Option<String>,
}

/// HTML blocks can arrive as one event per line. Keep picture sources until the fallback image.
#[derive(Default)]
pub struct Pictures(RefCell<Option<Picture>>);

struct Sink<'a> {
    source: &'a str,
    render: bool,
    picture: &'a RefCell<Option<Picture>>,
    output: RefCell<Fragment>,
}

fn attribute<'a>(tag: &'a Tag, key: &str) -> Option<&'a str> {
    tag.attrs
        .iter()
        .find(|a| &*a.name.local == key)
        .map(|a| a.value.as_ref())
}

impl TokenSink for Sink<'_> {
    type Handle = ();

    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let out = &mut *self.output.borrow_mut();
        match token {
            Token::TagToken(tag) => {
                let name = tag.name.as_ref();
                let image = name == "img";
                if tag.attrs.iter().any(|a| a.name.local.starts_with("on")) {
                    if self.render {
                        out.text.push_str(&format!("&lt;{name}&gt;"));
                    }
                    return TokenSinkResult::Continue;
                }
                let mut picture = self.picture.borrow_mut();
                if name == "picture" {
                    *picture = (tag.kind != EndTag).then(Picture::default);
                } else if name == "source" && picture.is_some() {
                    if let (Some(picture), Some(src), Some(media)) = (
                        picture.as_mut(),
                        attribute(&tag, "srcset"),
                        attribute(&tag, "media"),
                    ) {
                        let src = src.trim();
                        if !src.contains([',', ' ', '\t', '\n', '\r'])
                            && local_file_destination(src)
                        {
                            let media = media
                                .split_whitespace()
                                .collect::<String>()
                                .to_ascii_lowercase();
                            match media.as_str() {
                                "(prefers-color-scheme:dark)" => {
                                    picture.dark.get_or_insert_with(|| src.into());
                                }
                                "(prefers-color-scheme:light)" => {
                                    picture.light.get_or_insert_with(|| src.into());
                                }
                                _ => {}
                            }
                        }
                    }
                    return TokenSinkResult::Continue;
                }
                if !self.render {
                    if tag.kind != EndTag && (name == "a" || image) {
                        if let Some(dest) = attribute(&tag, if image { "src" } else { "href" }) {
                            out.links.push((dest.to_owned(), image));
                            if image {
                                if let Some(pic) = picture.take() {
                                    out.links.extend(
                                        [pic.dark, pic.light]
                                            .into_iter()
                                            .flatten()
                                            .map(|url| (url, true)),
                                    );
                                }
                            }
                        }
                    }
                } else {
                    render_tag(
                        &mut out.text,
                        &tag,
                        self.source,
                        if image { picture.take() } else { None },
                    );
                }
            }
            Token::CharacterTokens(text) if self.render => out.text.push_str(&escape_attr(&text)),
            _ => (),
        }
        TokenSinkResult::Continue
    }
}

fn render_tag(out: &mut String, tag: &Tag, source: &str, picture: Option<Picture>) {
    let name = tag.name.as_ref();
    let closing = tag.kind == EndTag;
    const TAGS: &str = "br b strong i em s strike del ins kbd code samp var tt sub sup q span ruby rp rt details summary a img picture p div section h1 h2 h3 h4 h5 h6 hr blockquote pre ol ul li dl dt dd table thead tbody tfoot tr th td";
    if !TAGS.split_ascii_whitespace().any(|t| t == name) {
        // Inline placeholder names are case sensitive, unlike HTML tag names.
        if source.eq_ignore_ascii_case(&format!("<{name}>")) {
            out.push_str(&escape_attr(source));
        } else {
            out.push_str(&format!("&lt;{}{name}&gt;", if closing { "/" } else { "" }));
        }
        return;
    }
    if closing {
        out.push_str(&format!("</{name}>"));
        return;
    }
    let title = attribute(tag, "title").unwrap_or_default();
    if name == "a" {
        let url = attribute(tag, "href").unwrap_or_default();
        if local_file_destination(url) {
            out.push_str(&local_link_open(url, title));
            return;
        }
    }
    out.push('<');
    out.push_str(name);
    if name == "table" {
        out.push_str(" data-md-raw");
    }
    if name == "img" {
        if let Some(src) = attribute(tag, "src").filter(|s| local_image_destination(s)) {
            out.push_str(&format!(" data-md-image=\"{}\"", escape_attr(src)));
            if let Some(pic) = picture {
                for (mode, path) in [("dark", pic.dark), ("light", pic.light)] {
                    if let Some(path) = path.filter(|p| local_image_destination(p)) {
                        out.push_str(&format!(" data-md-{mode}=\"{}\"", escape_attr(&path)));
                    }
                }
            }
        }
    }
    for a in &tag.attrs {
        let key = a.name.local.as_ref();
        let value = a.value.as_ref();
        let keep = match (name, key) {
            ("details", "open") => true,
            ("a", "href") => allowed_url(value, false),
            ("img", "src") => allowed_url(value, true),
            ("a" | "img", "title") | ("img", "alt") => true,
            ("td" | "th", "colspan" | "rowspan")
            | ("img", "width" | "height")
            | ("ol", "start") => value.parse::<u32>().is_ok(),
            (_, "align") => matches!(value, "left" | "center" | "right"),
            (_, "dir") => matches!(value, "ltr" | "rtl" | "auto"),
            _ => false,
        };
        if keep {
            out.push_str(&format!(" {key}=\"{}\"", escape_attr(value)));
        }
    }
    out.push('>');
}

pub fn local_image_destination(src: &str) -> bool {
    local_file_destination(src) && !src.to_ascii_lowercase().starts_with("file:")
}

impl Pictures {
    fn parse(&self, source: &str, render: bool) -> Fragment {
        let input = BufferQueue::default();
        input.push_back(source.into());
        let sink = Sink {
            source,
            render,
            picture: &self.0,
            output: RefCell::default(),
        };
        let tokenizer = Tokenizer::new(sink, Default::default());
        let _ = tokenizer.feed(&input);
        tokenizer.end();
        tokenizer.sink.output.into_inner()
    }

    pub fn links(&self, source: &str) -> Vec<(String, bool)> {
        self.parse(source, false).links
    }

    pub fn render(&self, source: &str) -> String {
        self.parse(source, true).text
    }
}

#[cfg(test)]
mod tests {
    use crate::{attachment_markdown::render_popup, inline_links::extract_markdown_links};

    #[test]
    fn picture_sources_are_inert_and_scoped_to_one_image() {
        let text = "<picture>\n<source media='(prefers-color-scheme: dark)' srcset='night.webp'>\n<img src='day.webp'>\n</picture>\n\n<img src='another.png'>\n\n`<source>`";
        let html = render_popup(text).unwrap();
        assert!(
            html.contains("data-md-image=\"day.webp\" data-md-dark=\"night.webp\""),
            "{html}"
        );
        assert_eq!(html.matches("data-md-dark").count(), 1);
        assert!(!html.contains("srcset="));
        assert!(html.contains("&lt;source&gt;"));
        let paths: Vec<_> = extract_markdown_links(text)
            .map(|link| link.raw_dest)
            .collect();
        assert_eq!(paths, ["day.webp", "night.webp", "another.png"]);
    }

    #[test]
    fn attachment_cells_preserve_breaks_and_literal_text() {
        let html = render_popup(
            "| A<br>B | C |\n|---|---|\n| <kbd>K</kbd><BR />ok | List<T> and `<br>` |\n",
        )
        .unwrap();
        assert!(html.contains("A<br>B"), "{html}");
        assert!(html.contains("<kbd>K</kbd><br>ok"), "{html}");
        assert!(html.contains("List&lt;T&gt;"), "{html}");
        assert!(html.contains("<code>&lt;br&gt;</code>"), "{html}");
    }

    #[test]
    fn attachment_markup_keeps_structure_without_author_control_attributes() {
        let cases: serde_json::Value = serde_json::from_str(include_str!(
            "../../ios/Fixtures/wire-v1/markdown-html.json"
        ))
        .unwrap();
        let sample = |name: &str| {
            let row = cases
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["name"] == name)
                .unwrap();
            render_popup(row["source"].as_str().unwrap()).unwrap()
        };
        let table = sample("merged HTML table");
        assert!(table.contains(r#"<th colspan="2">Title</th>"#));
        assert!(table.contains(r#"<td rowspan="2">A<br>B</td>"#));
        let inert = sample("no active markup or host attributes");
        for banned in [
            "<script",
            "<iframe",
            "<form",
            " onclick=",
            " style=",
            "javascript:",
            "data:text",
            "data-todo-ref=",
        ] {
            assert!(!inert.contains(banned), "{inert}");
        }
        assert_eq!(inert.matches("Button").count(), 1);
    }

    #[test]
    fn raw_links_use_the_same_local_file_policy_and_skip_examples() {
        let text = "Links <a href='a&amp;b.md'>a</a> <img src='plot.png'>\n\n~~~html\n<img src='code.png'>\n~~~";
        let targets: Vec<_> = extract_markdown_links(text)
            .map(|t| (t.raw_dest, t.is_image))
            .collect();
        assert_eq!(
            targets,
            [("a&b.md".into(), false), ("plot.png".into(), true)]
        );
        let html = render_popup(text).unwrap();
        assert!(html.contains("data-local-link=\"a&amp;b.md\""));
        assert!(!html.contains("src=\"plot.png\""));
    }
}
