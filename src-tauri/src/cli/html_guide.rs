//! The HTML guide an Agent reads before it writes an HTML preview: `AskHuman help html`
//! (`docs/specs/html-annotations.md` H14). An Agent that talks to the MCP server reads it the same
//! way, in a shell: the MCP tool has no entry of its own, because reading a guide asks nobody.
//!
//! HTML is the one message format with rules an Agent cannot guess: the word `preview`, how a page
//! meets the app's theme, and the limits of the offline sandbox. Mermaid, links, footnotes and the
//! rest are standard Markdown that every model already writes, so they have no guide.
//!
//! The text is compiled in, so it follows the version. What it says about limits and variables is
//! checked against the front end by `src/lib/htmlGuide.test.ts`.

use crate::i18n::Lang;

/// The guide in the reader's language.
pub fn text(lang: Lang) -> &'static str {
    match lang {
        Lang::En => EN,
        Lang::Zh => ZH,
    }
}

const EN: &str = r#"HTML previews

A message can show HTML in three ways, and each is drawn differently.
- ```html preview: drawn inline at once, on the message's own surface. It follows the app's
  light/dark theme, so write it for the theme (see Theme).
- ```html without "preview": shown as code; the reader can tap to preview it as a page.
- An .html file attached with -f (the MCP tool: `files`): the whole page, drawn as written, like a
  browser tab: browser defaults, your own palette. Use it for a standalone page with its own
  design.

Theme (inline previews)
- Do not hard-code a light or dark palette (white panels, an off-white page, black text). A page
  that paints a light surface but leaves its text colour unset gets near-white text on it in a
  dark window.
- Take colours from CSS variables: --foreground, --background, --card, --card-foreground, --muted,
  --muted-foreground, --border, --primary, --primary-foreground, --accent, --destructive,
  --viz-series-1 to --viz-series-6 (chart series), --font-size-base, --radius.
- Leave the page background unset. If you paint a surface of your own, set its text colour on the
  same element.
- Do not choose colours with @media (prefers-color-scheme): it follows the system, which can differ
  from the app's own theme setting.

Limits
- Offline: no network and no external scripts, styles, fonts or images; use inline SVG or data:
  URIs. Scripts run. A block over 256 KB is shown as source.
- The first 4 previews of a message are drawn at once; later ones start as source.
- A preview grows with its content up to 1600 px, then scrolls.
- The reader can annotate elements or text of the page; the notes come back in [user_annotations].
- Chat channels get the HTML as a code block."#;

const ZH: &str = r#"HTML 预览

消息里可以用三种方式显示 HTML，画法各不相同。
- ```html preview：立即内联绘制，画在消息自己的底上。它跟随应用的深浅色主题，所以要按主题来写（见「主题」）。
- 不带 preview 的 ```html：显示为代码，读者可以点一下把它当网页预览。
- 用 `-f` 附上的 .html 文件（MCP 里是 `files`）：整页按原样绘制，像浏览器标签页：浏览器默认样式，用你自己的配色。独立设计的整页用它。

主题（内联预览）
- 不要写死浅色或深色配色（白色面板、米白页面、黑色文字）。页面铺了浅色底却没写文字色，在深色窗口里文字会是近白色，看不清。
- 颜色从 CSS 变量取：--foreground、--background、--card、--card-foreground、--muted、--muted-foreground、--border、--primary、--primary-foreground、--accent、--destructive、--viz-series-1 到 --viz-series-6（图表系列）、--font-size-base、--radius。
- 不要设页面背景。自己铺了面板，就在同一个元素上写文字色。
- 不要用 @media (prefers-color-scheme) 选颜色：它跟随系统，可能和应用自己的主题设置不一致。

限制
- 离线：没有网络，不能引用外部脚本、样式、字体和图片，用内联 SVG 或 data: URI。脚本可以运行。超过 256 KB 的块显示为源码。
- 一条消息里前 4 个预览立即绘制，之后的先显示源码。
- 预览随内容增高，最高 1600 px，再高就在块内滚动。
- 读者可以标注页面上的元素或文字，批注在 [user_annotations] 里返回。
- IM 渠道收到的是 HTML 代码块。"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_languages_carry_the_same_facts() {
        for guide in [EN, ZH] {
            for fact in [
                "```html preview",
                ".html",
                "--foreground",
                "--viz-series-1",
                "256 KB",
                "1600 px",
                crate::cli::output::MARKER_USER_ANNOTATIONS,
                "prefers-color-scheme",
            ] {
                assert!(guide.contains(fact), "{fact} is missing from\n{guide}");
            }
            // The first four previews are drawn at once.
            assert!(
                guide.contains(" 4 "),
                "the count of eager previews is missing"
            );
        }
    }

    #[test]
    fn each_language_reads_its_own_text() {
        assert_eq!(text(Lang::En), EN);
        assert_eq!(text(Lang::Zh), ZH);
        assert!(!EN.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)));
    }
}
