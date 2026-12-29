//! The visible screen of a Rex terminal block, read from its `vt` dump.
//!
//! Rex answers `format` with the scrollback followed by the screen, as the escape sequences that
//! redraw them: one `\r\n`-terminated line per screen row (a row the terminal wrapped is a line of
//! its own), SGR sequences for colours and styles, `CSI n C` for runs of blank cells, a few mode
//! sequences in front, and, when asked for, the cursor as a final `CSI row ; col H`. This module
//! reads exactly that. Every other sequence is skipped, so a dump from a newer Rex cannot make it
//! misread a row; at worst a row shows less than it should, and the adapters refuse what they do
//! not recognise.

/// The most blank cells one `CSI n C` is allowed to add, against a corrupt count.
const MAX_SKIP: usize = 4096;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Color {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Style {
    pub bold: bool,
    pub dim: bool,
    pub reverse: bool,
    pub underline: bool,
    pub fg: Color,
    pub bg: Color,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cell {
    pub ch: char,
    pub style: Style,
}

impl Cell {
    fn blank() -> Self {
        Cell {
            ch: ' ',
            style: Style::default(),
        }
    }
}

/// One screen row. A cell is one character: a wide character is one cell here, because the dump
/// does not repeat it for its second column.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Row {
    pub cells: Vec<Cell>,
}

impl Row {
    pub fn text(&self) -> String {
        self.cells.iter().map(|cell| cell.ch).collect()
    }

    /// The row without the blank cells at its end.
    pub fn trimmed(&self) -> String {
        self.text().trim_end().to_string()
    }

    pub fn is_blank(&self) -> bool {
        self.cells.iter().all(|cell| cell.ch.is_whitespace())
    }

    /// Whether the row is a horizontal rule: nothing but `─` (and the blanks around it).
    pub fn is_rule(&self) -> bool {
        let text = self.text();
        let text = text.trim();
        text.chars().count() >= 8 && text.chars().all(|c| c == '─')
    }

    /// If the row is a full run of spaces (at least 8 cells) painted with one uniform non-default
    /// background colour, returns that background colour.
    pub fn shaded_blank_bg(&self) -> Option<Color> {
        let first = self.cells.first()?;
        if self.cells.len() < 8 || first.style.bg == Color::Default {
            return None;
        }
        let bg = first.style.bg;
        self.cells
            .iter()
            .all(|cell| cell.ch == ' ' && cell.style.bg == bg)
            .then_some(bg)
    }

    /// Whether the row is non-empty and every cell shares background colour `bg`.
    pub fn has_uniform_bg(&self, bg: Color) -> bool {
        !self.cells.is_empty() && self.cells.iter().all(|cell| cell.style.bg == bg)
    }
}

/// The cursor, 0-based, in rows and columns of the visible screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cursor {
    pub row: usize,
    pub col: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Screen {
    pub rows: Vec<Row>,
    /// Where the terminal's cursor is. A program that hides its cursor still has one, and that is
    /// where its next character goes, which is what matters here.
    pub cursor: Option<Cursor>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ScreenError {
    /// The dump holds fewer lines than the terminal has rows.
    Short { lines: usize, rows: usize },
}

impl std::fmt::Display for ScreenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScreenError::Short { lines, rows } => {
                write!(f, "the dump has {lines} lines for a screen of {rows} rows")
            }
        }
    }
}

impl Screen {
    /// The last `rows` lines of `vt`, which are the screen: whatever comes before them is the
    /// scrollback.
    pub fn parse(vt: &str, rows: usize) -> Result<Screen, ScreenError> {
        let mut lines: Vec<Row> = Vec::new();
        let mut row = Row::default();
        let mut style = Style::default();
        let mut cursor: Option<(usize, usize)> = None;
        let mut at_line_start = true;
        let mut chars = vt.chars();
        while let Some(c) = chars.next() {
            at_line_start = false;
            match c {
                '\u{1b}' => match chars.next() {
                    Some('[') => {
                        let mut params = String::new();
                        let mut last = None;
                        for next in chars.by_ref() {
                            if ('\u{40}'..='\u{7e}').contains(&next) {
                                last = Some(next);
                                break;
                            }
                            // Parameter and intermediate bytes only; a corrupt sequence must not
                            // swallow the rest of the dump.
                            if params.len() >= 64 || !('\u{20}'..='\u{3f}').contains(&next) {
                                break;
                            }
                            params.push(next);
                        }
                        if let Some(last) = last {
                            apply_csi(&params, last, &mut style, &mut row, &mut cursor);
                        }
                    }
                    Some(']') => skip_string(&mut chars),
                    // Character set designation: one more byte.
                    Some('(' | ')' | '*' | '+') => {
                        chars.next();
                    }
                    _ => {}
                },
                '\n' => {
                    lines.push(std::mem::take(&mut row));
                    at_line_start = true;
                }
                // A row's own terminator, or noise.
                c if c.is_control() => {}
                c => row.cells.push(Cell { ch: c, style }),
            }
        }
        // The last line has no terminator, unless the dump ends with one.
        if !at_line_start {
            lines.push(row);
        }
        if lines.len() < rows {
            return Err(ScreenError::Short {
                lines: lines.len(),
                rows,
            });
        }
        let rows_vec = lines.split_off(lines.len() - rows);
        let cursor = cursor
            .filter(|(row, _)| *row < rows)
            .map(|(row, col)| Cursor { row, col });
        Ok(Screen {
            rows: rows_vec,
            cursor,
        })
    }
}

fn apply_csi(
    params: &str,
    last: char,
    style: &mut Style,
    row: &mut Row,
    cursor: &mut Option<(usize, usize)>,
) {
    // `CSI > 4 ; 2 m`, `CSI = 5 ; 1 u`, `CSI ? 2004 h`: private sequences, never a style or a move.
    if params.starts_with(['>', '<', '=', '?', '!']) {
        return;
    }
    match last {
        'm' => apply_sgr(style, params),
        'C' => {
            let n = params.parse::<usize>().unwrap_or(1).clamp(1, MAX_SKIP);
            row.cells.extend(std::iter::repeat_n(Cell::blank(), n));
        }
        'H' | 'f' => {
            let mut parts = params.split(';');
            let number = |part: Option<&str>| {
                part.and_then(|p| p.parse::<usize>().ok())
                    .filter(|n| *n > 0)
                    .unwrap_or(1)
            };
            let r = number(parts.next());
            let c = number(parts.next());
            *cursor = Some((r - 1, c - 1));
        }
        _ => {}
    }
}

fn apply_sgr(style: &mut Style, params: &str) {
    if params.is_empty() {
        *style = Style::default();
        return;
    }
    let numbers: Vec<u32> = params
        .split([';', ':'])
        .map(|part| part.parse().unwrap_or(0))
        .collect();
    let mut i = 0;
    while i < numbers.len() {
        match numbers[i] {
            0 => *style = Style::default(),
            1 => style.bold = true,
            2 => style.dim = true,
            22 => {
                style.bold = false;
                style.dim = false;
            }
            4 => style.underline = true,
            24 => style.underline = false,
            7 => style.reverse = true,
            27 => style.reverse = false,
            n @ 30..=37 => style.fg = Color::Indexed((n - 30) as u8),
            n @ 90..=97 => style.fg = Color::Indexed((n - 90 + 8) as u8),
            39 => style.fg = Color::Default,
            n @ 40..=47 => style.bg = Color::Indexed((n - 40) as u8),
            n @ 100..=107 => style.bg = Color::Indexed((n - 100 + 8) as u8),
            49 => style.bg = Color::Default,
            n @ (38 | 48 | 58) => {
                let (color, used) = match numbers.get(i + 1) {
                    Some(5) => (numbers.get(i + 2).map(|n| Color::Indexed(*n as u8)), 2usize),
                    Some(2) => (
                        match (numbers.get(i + 2), numbers.get(i + 3), numbers.get(i + 4)) {
                            (Some(r), Some(g), Some(b)) => {
                                Some(Color::Rgb(*r as u8, *g as u8, *b as u8))
                            }
                            _ => None,
                        },
                        4,
                    ),
                    _ => (None, 0),
                };
                if let Some(color) = color {
                    match n {
                        38 => style.fg = color,
                        48 => style.bg = color,
                        _ => {}
                    }
                }
                i += used;
            }
            _ => {}
        }
        i += 1;
    }
}

/// Skips an OSC string, which ends with BEL or `ESC \`.
fn skip_string(chars: &mut std::str::Chars<'_>) {
    while let Some(c) = chars.next() {
        match c {
            '\u{7}' => return,
            '\u{1b}' => {
                chars.next();
                return;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(vt: &str, rows: usize) -> Screen {
        Screen::parse(vt, rows).unwrap()
    }

    #[test]
    fn rows_are_the_last_lines_and_the_rest_is_scrollback() {
        let screen = parse("old 1\r\nold 2\r\nrow a\r\nrow b", 2);
        assert_eq!(screen.rows.len(), 2);
        assert_eq!(screen.rows[0].text(), "row a");
        assert_eq!(screen.rows[1].text(), "row b");
    }

    #[test]
    fn a_dump_shorter_than_the_screen_is_an_error() {
        assert_eq!(
            Screen::parse("only\r\none", 5),
            Err(ScreenError::Short { lines: 2, rows: 5 })
        );
    }

    #[test]
    fn a_trailing_line_terminator_does_not_add_a_row() {
        let screen = parse("a\r\nb\r\n", 2);
        assert_eq!(
            screen.rows.iter().map(Row::text).collect::<Vec<_>>(),
            ["a", "b"]
        );
    }

    #[test]
    fn styles_blank_runs_and_the_cursor_are_read() {
        let vt = "\x1b[?2004h\x1b[0m\x1b[7mO\x1b[0m\x1b[2mnce\x1b[0m\x1b[3C\x1b[38;2;1;2;3mX\x1b[0m\r\nb\x1b[>4;2m\x1b[2;4H\x1b[=5;1u";
        let screen = parse(vt, 2);
        let row = &screen.rows[0];
        assert_eq!(row.text(), "Once   X");
        assert!(row.cells[0].style.reverse && !row.cells[0].style.dim);
        assert!(row.cells[1].style.dim && !row.cells[1].style.reverse);
        assert_eq!(row.cells[7].style.fg, Color::Rgb(1, 2, 3));
        assert_eq!(screen.rows[1].text(), "b");
        assert_eq!(screen.cursor, Some(Cursor { row: 1, col: 3 }));
    }

    #[test]
    fn private_sequences_are_never_taken_for_styles_or_moves() {
        // `CSI > 4 ; 2 m` must not turn on underline, `CSI ? 25 h` must not move anything.
        let screen = parse("\x1b[>4;2mx\x1b[?25h\x1b[=5;1uy", 1);
        assert_eq!(screen.rows[0].text(), "xy");
        assert!(!screen.rows[0].cells[0].style.underline);
        assert_eq!(screen.cursor, None);
    }

    #[test]
    fn a_cursor_outside_the_screen_is_dropped() {
        assert_eq!(parse("a\r\nb\x1b[9;1H", 2).cursor, None);
    }

    #[test]
    fn strings_and_character_sets_are_skipped() {
        let vt = "\x1b]8;;https://example.com\x07link\x1b]8;;\x1b\\\x1b(B!";
        assert_eq!(parse(vt, 1).rows[0].text(), "link!");
    }

    #[test]
    fn a_corrupt_sequence_does_not_swallow_the_dump() {
        let long = "1".repeat(200);
        let screen = parse(&format!("\x1b[{long}\r\nnext"), 2);
        assert_eq!(screen.rows[1].text(), "next");
    }

    #[test]
    fn rules_are_rows_of_nothing_but_dashes() {
        let rule = parse(&"─".repeat(40), 1).rows.remove(0);
        assert!(rule.is_rule());
        assert!(!parse("──── title ────", 1).rows[0].is_rule());
        assert!(!parse("───", 1).rows[0].is_rule());
    }

    #[test]
    fn shaded_rows_require_uniform_non_default_background() {
        let bg = Color::Rgb(42, 45, 50);
        let pad = parse(&format!("\x1b[48;2;42;45;50m{}\x1b[0m", " ".repeat(20)), 1)
            .rows
            .remove(0);
        assert_eq!(pad.shaded_blank_bg(), Some(bg));
        assert!(pad.has_uniform_bg(bg));

        let prompt_row = parse(
            &format!("\x1b[1m\x1b[48;2;42;45;50m› hi{}\x1b[0m", " ".repeat(16)),
            1,
        )
        .rows
        .remove(0);
        assert_eq!(prompt_row.shaded_blank_bg(), None);
        assert!(prompt_row.has_uniform_bg(bg));

        let plain = parse(&" ".repeat(20), 1).rows.remove(0);
        assert_eq!(plain.shaded_blank_bg(), None);

        let mixed = parse(
            &format!("\x1b[48;2;42;45;50m{}\x1b[0m  ", " ".repeat(18)),
            1,
        )
        .rows
        .remove(0);
        assert_eq!(mixed.shaded_blank_bg(), None);
        assert!(!mixed.has_uniform_bg(bg));
    }
}
