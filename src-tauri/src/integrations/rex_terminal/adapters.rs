//! What each Agent's terminal UI looks like when it waits for a message.
//!
//! An adapter reads a [`Screen`] and either returns the input box it shows or says why the screen
//! has none. The reading is positive: the layout has to be matched row by row, and anything the
//! adapter does not recognise (a dialog, a menu, a survey, a layout of another version) is "not an
//! input box". Nothing is ever typed on a guess.
//!
//! Each layout below was captured from the real program (see `fixtures/`), and a new version of an
//! Agent is only trusted after its screens have been captured the same way.

use super::block::ProcessInfo;
use super::engine::DeliveryMode;
use super::screen::{Cell, Color, Row, Screen, Style};
use crate::agents::detect::is_unified_grok_file;
use crate::agents::AgentKind;
use std::path::Path;

/// The most rows an input box is allowed to have before it stops looking like one.
const MAX_INPUT_ROWS: usize = 24;

/// Why a screen has no input box. For the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NotReady(pub &'static str);

/// The input box of an Agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Prompt {
    /// The screen rows of the input area, between its edges.
    pub input: std::ops::Range<usize>,
    /// What the box holds, row by row, without its markers and without placeholder hints.
    pub text: String,
    /// Whether the box shows all of its text. A box that scrolls shows the end of it only.
    pub complete: bool,
    /// The Agent says a draft is parked in its stash.
    pub stashed: bool,
}

impl Prompt {
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Busy {
    Working(&'static str),
    Modal(&'static str),
}

const WORKING: Busy = Busy::Working("the footer says the Agent is busy");
const MODAL: Busy = Busy::Modal("the footer says the Agent is in a confirmation or menu");

fn merge_busy(a: Option<Busy>, b: Option<Busy>) -> Option<Busy> {
    match b {
        Some(Busy::Modal(_)) => b,
        _ => a.or(b),
    }
}

/// What the screen shows of an Agent: its input box, and whether it is busy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reading {
    pub prompt: Prompt,
    /// What on the screen says the Agent is not waiting for a message.
    pub busy: Option<Busy>,
}

/// What may be done about a draft that is already in the box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Drafts {
    /// Nothing: a message is never typed next to somebody's draft.
    Refuse,
    /// The Agent has a stash of its own. The key parks the draft out of the box while the stash
    /// is free, and brings it back when the box is empty. `restores` is whether the Agent also
    /// brings it back by itself when the next message is sent.
    Stash { key: &'static str, restores: bool },
}

pub(crate) trait Adapter: Sync {
    /// Whether the foreground program of the terminal is this Agent.
    fn owns(&self, process: &ProcessInfo) -> bool;
    fn read(&self, screen: &Screen) -> Result<Reading, NotReady>;
    fn drafts(&self) -> Drafts;
    fn submit_key(&self, mode: DeliveryMode, busy: Option<Busy>) -> &'static str {
        let _ = (mode, busy);
        "enter"
    }
    /// Whether a message that starts with `first` is more than a message to this Agent when it is
    /// pasted into an empty box: a command, a shell line, a mention that opens a menu.
    fn risky_start(&self, first: char) -> bool;
}

pub(crate) fn adapter_for(kind: AgentKind) -> Option<&'static dyn Adapter> {
    match kind {
        AgentKind::Antigravity => Some(&AGY),
        AgentKind::Claude => Some(&CLAUDE),
        AgentKind::Grok => Some(&GROK),
        AgentKind::Codex => Some(&CODEX),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TrustDialogMatch {
    /// Stable identifier for diagnostics and structured receipts.
    pub reason: &'static str,
}

pub(crate) fn detect_trust_dialog(kind: AgentKind, screen: &Screen) -> Option<TrustDialogMatch> {
    if adapter_for(kind).is_some_and(|adapter| adapter.read(screen).is_ok()) {
        return None;
    }

    let (headings, choices, reason): (&[&str], &[&str], _) = match kind {
        AgentKind::Claude => (
            &["accessing workspace", "quick safety check"],
            &["yes, i trust this folder", "no, exit"],
            "claude_trust_dialog",
        ),
        AgentKind::Grok => (
            &["do you trust the contents of this directory?"],
            &["yes, proceed", "no, quit"],
            "grok_trust_dialog",
        ),
        AgentKind::Antigravity => (
            &[
                "do you trust the contents of this project?",
                "trust this folder?",
            ],
            &[
                "yes, i trust this folder",
                "trust this workspace",
                "no, exit",
                "don't trust",
            ],
            "agy_trust_dialog",
        ),
        AgentKind::Codex => (
            &[
                "trust this folder?",
                "do you trust the contents of this directory?",
            ],
            &[
                "trust and continue",
                "open restricted",
                "continue without trusting",
                "yes, continue",
                "trust all and continue",
            ],
            "codex_trust_dialog",
        ),
        AgentKind::Pi => (
            &["trust project folder?"],
            &[
                "do not trust",
                "trust (this session only)",
                "trust parent folder (",
            ],
            "pi_trust_dialog",
        ),
        AgentKind::Dsh | AgentKind::Cursor => return None,
    };

    let lines: Vec<_> = screen
        .rows
        .iter()
        .filter(|row| !row.is_blank())
        .map(|row| row.text().trim().to_ascii_lowercase())
        .collect();
    let heading = |line: &str| headings.iter().any(|&text| line.contains(text));
    let has_heading = lines.iter().any(|line| heading(line));
    let has_choice = lines
        .iter()
        .any(|line| !heading(line) && choices.iter().any(|&text| line.contains(text)));
    (has_heading && has_choice).then_some(TrustDialogMatch { reason })
}

/// Whether `shown` is what an Agent shows for a long paste it folded: one bracketed token. The
/// text itself is held by the Agent and sent with the message.
pub(crate) fn is_folded_paste(shown: &str) -> bool {
    let shown = shown.trim();
    shown.starts_with("[Pasted")
        && shown.ends_with(']')
        && !shown.contains('\n')
        && shown.matches('[').count() == 1
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The footer rows say the Agent is doing something other than waiting for a message.
fn busy_footer(rows: &[String]) -> Option<Busy> {
    let mut busy = None;
    for row in rows {
        let row = row.to_ascii_lowercase();
        if ["again to exit", "again to quit", "to confirm"]
            .iter()
            .any(|marker| row.contains(marker))
        {
            return Some(MODAL);
        }
        if [
            "esc to cancel",
            "esc to interrupt",
            "esc to stop",
            "ctrl+c to interrupt",
            "ctrl+c:cancel",
        ]
        .iter()
        .any(|marker| row.contains(marker))
        {
            busy = Some(WORKING);
        }
    }
    busy
}

fn above_box(screen: &Screen, prompt: &Prompt) -> Vec<String> {
    let top = prompt.input.start - 1;
    footer_rows(&screen.rows[top.saturating_sub(3)..top])
}

/// The text of the cells after the first `skip`, without what the Agent draws as hints (dim
/// cells). A placeholder is drawn dim, and its first letter sits under the cursor, in reverse.
fn typed(cells: &[Cell], skip: usize) -> String {
    let cells = cells.get(skip..).unwrap_or_default();
    let mut kept: Vec<&Cell> = Vec::new();
    for (i, cell) in cells.iter().enumerate() {
        if cell.style.dim {
            continue;
        }
        let first_letter_of_a_hint = cell.style.reverse
            && i == kept.len()
            && cells.get(i + 1).is_some_and(|next| next.style.dim);
        if first_letter_of_a_hint {
            continue;
        }
        kept.push(cell);
    }
    kept.iter()
        .map(|cell| cell.ch)
        .collect::<String>()
        .trim_end()
        .to_string()
}

fn footer_rows(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .filter(|row| !row.is_blank())
        .map(Row::trimmed)
        .collect()
}

fn cursor_in(screen: &Screen, input: &std::ops::Range<usize>) -> Result<(), NotReady> {
    match screen.cursor {
        Some(cursor) if input.contains(&cursor.row) => Ok(()),
        Some(_) => Err(NotReady("the cursor is not in the input box")),
        None => Err(NotReady("the screen has no cursor position")),
    }
}

/// A box drawn between two horizontal rules, at the bottom of the screen with at most
/// `footer_max` rows of footer under it. The first input row starts with `marker`, the text of
/// every row after the first `prefix` cells, and every row after the first is indented by two
/// blank cells.
fn ruled_box(
    screen: &Screen,
    marker: &[char],
    prefix: usize,
    footer_max: usize,
) -> Result<(Prompt, Vec<String>), NotReady> {
    let rows = &screen.rows;
    let bottom = rows
        .iter()
        .rposition(Row::is_rule)
        .ok_or(NotReady("no input box"))?;
    let footer = footer_rows(&rows[bottom + 1..]);
    if footer.len() > footer_max {
        return Err(NotReady("more rows under the input box than a footer"));
    }
    Ok((ruled_prompt(screen, bottom, marker, prefix)?, footer))
}

fn prompt_lines(
    screen: &Screen,
    input: std::ops::Range<usize>,
    marker: &[char],
    prefix: usize,
) -> Result<Prompt, NotReady> {
    let rows = &screen.rows;
    if input.is_empty() || input.len() > MAX_INPUT_ROWS {
        return Err(NotReady("the input box has an odd height"));
    }
    let first = &rows[input.start].cells;
    let marked = first.len() >= marker.len()
        && first
            .iter()
            .zip(marker)
            .all(|(cell, expected)| cell.ch == *expected);
    if !marked {
        return Err(NotReady("the input row has no prompt marker"));
    }
    let mut lines = Vec::new();
    for (n, i) in input.clone().enumerate() {
        let cells = &rows[i].cells;
        let indented = cells.len() >= 2 && cells[0].ch == ' ' && cells[1].ch == ' ';
        if n > 0 && !rows[i].is_blank() && !indented {
            return Err(NotReady("an input row is not indented like a continuation"));
        }
        lines.push(typed(cells, prefix));
    }
    cursor_in(screen, &input)?;
    Ok(Prompt {
        input,
        text: lines.join("\n"),
        complete: true,
        stashed: false,
    })
}

fn ruled_prompt(
    screen: &Screen,
    bottom: usize,
    marker: &[char],
    prefix: usize,
) -> Result<Prompt, NotReady> {
    let rows = &screen.rows;
    let top = (0..bottom)
        .rev()
        .find(|&i| rows[i].is_rule())
        .ok_or(NotReady("the input box has no top edge"))?;
    prompt_lines(screen, top + 1..bottom, marker, prefix)
}

/// Antigravity CLI (`agy`). Its UI is drawn inline on the primary screen:
///
/// ```text
/// ────────────────────────────────────────
/// > message
///   second row
/// ────────────────────────────────────────
/// ? for shortcuts                 model · effort
/// ```
struct Agy;
static AGY: Agy = Agy;

/// Agy 1.6.7 draws the mode hint in indexed grey with the cursor at the start of the box.
fn is_agy_empty_hint(screen: &Screen, prompt: &Prompt) -> bool {
    if prompt.input.len() != 1 || screen.cursor.is_none_or(|c| c.col != 2) {
        return false;
    }
    let hint_style = Style {
        fg: Color::Indexed(8),
        ..Style::default()
    };
    screen.rows[prompt.input.start]
        .cells
        .iter()
        .skip(2)
        .all(|cell| cell.ch.is_whitespace() || cell.style.dim || cell.style == hint_style)
}

/// A running task adds one status row and another rule below the normal box.
fn agy_task_box(screen: &Screen) -> Result<(Prompt, Vec<String>), NotReady> {
    let rows = &screen.rows;
    let missing = NotReady("no running task drawer");
    let Some(end) = rows.iter().rposition(Row::is_rule) else {
        return Err(missing);
    };
    let footer = footer_rows(&rows[end + 1..]);
    let [.., bottom, task] = &rows[..end] else {
        return Err(missing);
    };
    let task = task.trimmed();
    if footer.len() != 1
        || !(footer[0].contains("task(s)") || footer[0].contains("/tasks"))
        || !bottom.is_rule()
        || !task.trim_start().starts_with("● [")
        || !task.ends_with(" running")
    {
        return Err(missing);
    }
    Ok((ruled_prompt(screen, end - 2, &['>'], 2)?, footer))
}

pub(super) fn agy_submit_key_from_settings(path: &Path) -> &'static str {
    let immediate = std::fs::read(path)
        .ok()
        .and_then(|data| serde_json::from_slice::<serde_json::Value>(&data).ok())
        .is_some_and(|settings| settings["queuedMessages"] == "send-immediately");
    if immediate {
        "enter"
    } else {
        "alt+m"
    }
}

impl Adapter for Agy {
    fn owns(&self, process: &ProcessInfo) -> bool {
        [
            &process.name,
            &process.path,
            &process.invoked_path,
            &process.argv0,
        ]
        .iter()
        .any(|name| basename(name) == "agy")
    }

    fn read(&self, screen: &Screen) -> Result<Reading, NotReady> {
        let (mut prompt, footer) =
            ruled_box(screen, &['>'], 2, 1).or_else(|_| agy_task_box(screen))?;
        if !prompt.is_empty() && is_agy_empty_hint(screen, &prompt) {
            prompt.text.clear();
        }
        if footer.len() != 1 {
            return Err(NotReady("no footer under the input box"));
        }
        let preview = above_box(screen, &prompt)
            .iter()
            .any(|row| row.contains("(alt+m to send immediately)"))
            || footer[0]
                .to_ascii_lowercase()
                .contains("press up to edit queued messages");
        Ok(Reading {
            busy: merge_busy(busy_footer(&footer), preview.then_some(WORKING)),
            prompt,
        })
    }

    fn submit_key(&self, mode: DeliveryMode, busy: Option<Busy>) -> &'static str {
        if mode.steering() && matches!(busy, Some(Busy::Working(_))) {
            agy_submit_key_from_settings(
                &crate::paths::home().join(".gemini/antigravity-cli/settings.json"),
            )
        } else {
            "enter"
        }
    }

    fn drafts(&self) -> Drafts {
        // `agy` has no way to put a draft aside: its only way to empty the box is a keystroke
        // that has to be timed against its own double-Escape detection.
        Drafts::Refuse
    }

    fn risky_start(&self, first: char) -> bool {
        // A pasted `/` runs a command even after blanks; `@` opens the file menu.
        matches!(first, '/' | '@')
    }
}

/// Claude Code. A full-screen UI; the input row is `❯` and a no-break space:
///
/// ```text
///                                       draft stashed
/// ────────────────────────────────────────
/// ❯ message
/// ────────────────────────────────────────
///   ⏸ manual mode on · ? for shortcuts
/// ```
struct Claude;
static CLAUDE: Claude = Claude;

impl Adapter for Claude {
    fn owns(&self, process: &ProcessInfo) -> bool {
        [&process.name, &process.invoked_path, &process.argv0]
            .iter()
            .any(|name| basename(name) == "claude")
            || process.path.contains("/claude/versions/")
    }

    fn read(&self, screen: &Screen) -> Result<Reading, NotReady> {
        // The no-break space is what tells the input row from a menu entry, which is `❯` and a
        // plain space.
        let (mut prompt, footer) = ruled_box(screen, &['❯', '\u{a0}'], 2, 2)?;
        let above = above_box(screen, &prompt);
        prompt.stashed = above.iter().any(|row| row.contains("draft stashed"));
        let busy = merge_busy(busy_footer(&footer), busy_footer(&above));
        Ok(Reading { prompt, busy })
    }

    fn drafts(&self) -> Drafts {
        // Ctrl+S parks the draft and Ctrl+S on an empty box brings it back; the next message
        // sent brings it back as well. A `draft stashed` note shows while the stash is taken.
        Drafts::Stash {
            key: "ctrl+s",
            restores: true,
        }
    }

    fn risky_start(&self, first: char) -> bool {
        // `/` commands, `!` a shell line, `#` a memory note, `@` a mention menu, `&` a
        // background task.
        matches!(first, '/' | '!' | '#' | '@' | '&')
    }
}

/// Grok Build. A full-screen UI with a rounded box:
///
/// ```text
///   ╭────────────────────────────── Stashed ─╮
///   │ ❯ message                            │
///   │   second row                         │
///   ╰───────────────── model · mode ──────╯
///   Enter:send  │  Shift+Enter/Opt+Enter:newline
/// ```
struct Grok;
static GROK: Grok = Grok;

impl Grok {
    fn edge(row: &Row, left: char, right: char) -> bool {
        let text = row.trimmed();
        let text = text.trim_start();
        text.starts_with(left) && text.ends_with(right)
    }
}

/// The two cells before the right side of a Grok box are where its scrollbar is drawn.
fn is_scrollbar(cell: &Cell) -> bool {
    ('\u{2580}'..='\u{259f}').contains(&cell.ch)
}

impl Adapter for Grok {
    fn owns(&self, process: &ProcessInfo) -> bool {
        [&process.invoked_path, &process.argv0]
            .iter()
            .any(|name| basename(name) == "grok")
            || basename(&process.name).starts_with("grok")
            // The unified build, started as `cursor-agent`, `agent` or by its own file name.
            || [&process.name, &process.path]
                .iter()
                .any(|file| is_unified_grok_file(file))
    }

    fn read(&self, screen: &Screen) -> Result<Reading, NotReady> {
        let rows = &screen.rows;
        let bottom = rows
            .iter()
            .rposition(|row| Self::edge(row, '╰', '╯'))
            .ok_or(NotReady("no input box"))?;
        let footer = footer_rows(&rows[bottom + 1..]);
        if footer.len() > 3 {
            return Err(NotReady("more rows under the input box than a footer"));
        }
        let top = (0..bottom)
            .rev()
            .find(|&i| Self::edge(&rows[i], '╭', '╮'))
            .ok_or(NotReady("the input box has no top edge"))?;
        let input = top + 1..bottom;
        if input.is_empty() || input.len() > MAX_INPUT_ROWS {
            return Err(NotReady("the input box has an odd height"));
        }
        let mut lines = Vec::new();
        let mut scrolls = false;
        for (n, i) in input.clone().enumerate() {
            let cells = &rows[i].cells;
            let (Some(left), Some(right)) = (
                cells.iter().position(|cell| cell.ch == '│'),
                cells.iter().rposition(|cell| cell.ch == '│'),
            ) else {
                return Err(NotReady("an input row has no side"));
            };
            if left >= right {
                return Err(NotReady("an input row has one side only"));
            }
            let mut inner = &cells[left + 1..right];
            // The scrollbar is a block glyph in the last two cells; anything else there is text.
            if inner.len() >= 2 {
                let gutter = &inner[inner.len() - 2..];
                if gutter
                    .iter()
                    .all(|cell| cell.ch == ' ' || is_scrollbar(cell))
                {
                    scrolls |= gutter.iter().any(is_scrollbar);
                    inner = &inner[..inner.len() - 2];
                }
            }
            // ` ❯ ` on the first row, three blanks on the others.
            let marker_ok = if n == 0 {
                inner.len() >= 2 && inner[0].ch == ' ' && inner[1].ch == '❯'
            } else {
                inner.iter().take(3).all(|cell| cell.ch == ' ')
            };
            if !marker_ok {
                return Err(NotReady("an input row has no prompt marker"));
            }
            lines.push(typed(inner, 3));
        }
        cursor_in(screen, &input)?;
        Ok(Reading {
            prompt: Prompt {
                input,
                text: lines.join("\n"),
                complete: !scrolls,
                stashed: rows[top].text().contains("Stashed"),
            },
            // Grok replaces Ctrl+C:cancel with Enter:queue while text is present.
            busy: busy_footer(&footer).or_else(|| {
                footer
                    .iter()
                    .any(|row| row.contains("Enter:queue"))
                    .then_some(WORKING)
            }),
        })
    }

    fn drafts(&self) -> Drafts {
        // Ctrl+S parks the draft while the stash is free and brings it back from an empty box.
        // Unified Grok restores it on submit. Older builds can leave it safely stashed.
        Drafts::Stash {
            key: "ctrl+s",
            restores: true,
        }
    }

    fn risky_start(&self, first: char) -> bool {
        // A pasted `/` opens the command menu, and Enter would pick from it.
        first == '/'
    }
}

/// Codex CLI shows its interrupt hint above the box and its queue shortcut below.
struct Codex;
static CODEX: Codex = Codex;

impl Codex {
    fn full_width_edges(screen: &Screen, top: &Row, bottom: &Row) -> bool {
        top.cells.len() == bottom.cells.len()
            && !screen
                .rows
                .iter()
                .any(|row| row.cells.len() > top.cells.len())
    }

    fn prompt_for_range(
        screen: &Screen,
        input: std::ops::Range<usize>,
    ) -> Result<Prompt, NotReady> {
        match prompt_lines(screen, input.clone(), &['›', ' '], 2) {
            Ok(prompt) => Ok(prompt),
            Err(NotReady("the input row has no prompt marker")) => {
                prompt_lines(screen, input, &['»', ' '], 2)
            }
            Err(err) => Err(err),
        }
    }

    fn ruled(screen: &Screen) -> Result<(Prompt, Vec<String>), NotReady> {
        let (prompt, footer) = match ruled_box(screen, &['›', ' '], 2, 4) {
            Ok(found) => found,
            Err(NotReady("the input row has no prompt marker")) => {
                ruled_box(screen, &['»', ' '], 2, 4)?
            }
            Err(err) => return Err(err),
        };
        if footer.is_empty() {
            return Err(NotReady("no footer under the input box"));
        }
        let top = &screen.rows[prompt.input.start - 1];
        let bottom = &screen.rows[prompt.input.end];
        if !Self::full_width_edges(screen, top, bottom)
            || [top, bottom]
                .iter()
                .any(|row| row.cells.iter().any(|cell| cell.ch != '─'))
        {
            return Err(NotReady("the input box rules do not span the screen"));
        }
        Ok((prompt, footer))
    }

    /// Codex renders its composer as a contiguous full-width shaded block (blank top/bottom
    /// padding rows and shaded input rows sharing one non-default background colour) when the
    /// terminal reports theme background colours, with no `─` rule characters.
    fn shaded(screen: &Screen) -> Result<(Prompt, Vec<String>), NotReady> {
        let rows = &screen.rows;
        let (bottom, bg) = rows
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, row)| row.shaded_blank_bg().map(|bg| (i, bg)))
            .ok_or(NotReady("no input box"))?;
        if rows[bottom + 1..]
            .iter()
            .any(|row| row.cells.iter().any(|cell| cell.style.bg == bg))
        {
            return Err(NotReady("the input box has no bottom edge"));
        }
        let footer = footer_rows(&rows[bottom + 1..]);
        if footer.is_empty() {
            return Err(NotReady("no footer under the input box"));
        }
        if footer.len() > 4 {
            return Err(NotReady("more rows under the input box than a footer"));
        }
        let mut top = bottom;
        while top > 0 && rows[top - 1].has_uniform_bg(bg) {
            top -= 1;
        }
        if top == bottom || rows[top].shaded_blank_bg() != Some(bg) {
            return Err(NotReady("the input box has no top edge"));
        }
        if !Self::full_width_edges(screen, &rows[top], &rows[bottom]) {
            return Err(NotReady("the input box does not span the screen"));
        }
        let width = rows[top].cells.len();
        let input = top + 1..bottom;
        if input.clone().any(|i| {
            let cells = &rows[i].cells;
            let min_cols = cells.len();
            let max_cols: usize = cells
                .iter()
                .enumerate()
                .map(|(idx, c)| if idx == 0 || c.ch.is_ascii() { 1 } else { 2 })
                .sum();
            min_cols > width || max_cols < width
        }) {
            return Err(NotReady("an input row does not span the screen"));
        }
        let prompt = Self::prompt_for_range(screen, input)?;
        Ok((prompt, footer))
    }
}

impl Adapter for Codex {
    fn owns(&self, process: &ProcessInfo) -> bool {
        [
            &process.name,
            &process.path,
            &process.invoked_path,
            &process.argv0,
        ]
        .iter()
        .any(|name| basename(name) == "codex")
    }

    fn read(&self, screen: &Screen) -> Result<Reading, NotReady> {
        let (prompt, footer) = match Self::ruled(screen) {
            Ok(found) => found,
            Err(ruled_err) => match Self::shaded(screen) {
                Ok(found) => found,
                Err(shaded_err) => {
                    return Err(if ruled_err.0 == "no input box" {
                        shaded_err
                    } else {
                        ruled_err
                    });
                }
            },
        };
        let above = above_box(screen, &prompt);
        let busy = merge_busy(busy_footer(&footer), busy_footer(&above));
        let queue = footer
            .iter()
            .any(|row| row.to_ascii_lowercase().contains("tab to queue message"));
        Ok(Reading {
            prompt,
            busy: merge_busy(busy, queue.then_some(WORKING)),
        })
    }

    fn drafts(&self) -> Drafts {
        Drafts::Refuse
    }

    fn risky_start(&self, first: char) -> bool {
        matches!(first, '/' | '@' | '!' | '$')
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    //! 24-row screens with cursor positions. Agy and Codex trust dialogs are synthetic.
    use super::super::screen::Screen;

    pub const ROWS: usize = 24;

    macro_rules! fixture {
        ($dir:literal, $name:literal) => {
            include_str!(concat!("fixtures/", $dir, "/", $name, ".vt"))
        };
    }

    pub const AGY_IDLE_EMPTY: &str = fixture!("agy-1.5.28", "idle-empty");
    pub const AGY_DRAFT_SINGLE: &str = fixture!("agy-1.5.28", "draft-single");
    pub const AGY_DRAFT_MULTILINE: &str = fixture!("agy-1.5.28", "draft-multiline");
    pub const AGY_DRAFT_FOLDED: &str = fixture!("agy-1.5.28", "draft-pasted-placeholder");
    pub const AGY_DRAFT_WRAPPED: &str = fixture!("agy-1.5.28", "draft-wrapped");
    pub const AGY_POPUP_SLASH: &str = fixture!("agy-1.5.28", "popup-slash");
    pub const AGY_POPUP_AT: &str = fixture!("agy-1.5.28", "popup-at");
    pub const AGY_WORKING: &str = fixture!("agy-1.5.28", "just-after-submit");
    pub const AGY_AFTER_ERROR: &str = fixture!("agy-1.5.28", "after-error-turn");
    pub const AGY_SURVEY: &str = fixture!("agy-1.5.28", "survey-feedback");
    pub const CLAUDE_TRUST: &str = fixture!("claude-2.1.341", "trust-dialog");
    pub const CLAUDE_IDLE_EMPTY: &str = fixture!("claude-2.1.341", "idle-empty");
    pub const CLAUDE_DRAFT_SINGLE: &str = fixture!("claude-2.1.341", "draft-single");
    pub const CLAUDE_STASHED_EMPTY: &str = fixture!("claude-2.1.341", "stashed-empty");
    pub const CLAUDE_POPUP_SLASH: &str = fixture!("claude-2.1.341", "popup-slash");
    pub const GROK_TRUST: &str = fixture!("grok-1.0.106", "trust-dialog");
    pub const GROK_IDLE_EMPTY: &str = fixture!("grok-1.0.106", "idle-empty");
    pub const GROK_DRAFT_SINGLE: &str = fixture!("grok-1.0.106", "draft-single");
    pub const GROK_DRAFT_MULTILINE: &str = fixture!("grok-1.0.106", "draft-multiline");
    pub const GROK_STASHED_EMPTY: &str = fixture!("grok-1.0.106", "stashed-empty");
    pub const GROK_DRAFT_LONG: &str = fixture!("grok-1.0.106", "draft-long");
    pub const GROK_UNIFIED_TRUST: &str = fixture!("grok-2.0.15", "trust-dialog");
    pub const GROK_UNIFIED_IDLE_EMPTY: &str = fixture!("grok-2.0.15", "idle-empty");
    pub const GROK_UNIFIED_IDLE_IN_SESSION: &str = fixture!("grok-2.0.15", "idle-empty-session");
    pub const GROK_UNIFIED_DRAFT_SINGLE: &str = fixture!("grok-2.0.15", "draft-single");
    pub const GROK_UNIFIED_DRAFT_MULTILINE: &str = fixture!("grok-2.0.15", "draft-multiline");
    pub const GROK_UNIFIED_STASHED_EMPTY: &str = fixture!("grok-2.0.15", "stashed-empty");
    pub const GROK_UNIFIED_DRAFT_LONG: &str = fixture!("grok-2.0.15", "draft-long");
    pub const GROK_UNIFIED_POPUP_SLASH: &str = fixture!("grok-2.0.15", "popup-slash");
    pub const GROK_UNIFIED_QUIT_CONFIRM: &str = fixture!("grok-2.0.15", "quit-confirm");

    pub const AGY_TRUST: &str = fixture!("agy-1.6.1", "trust-dialog");
    pub const AGY_16_IDLE_EMPTY: &str = fixture!("agy-1.6.1", "idle-empty");
    pub const AGY_16_WORKING_EMPTY: &str = fixture!("agy-1.6.1", "working-empty");
    pub const AGY_16_WORKING_DRAFT: &str = fixture!("agy-1.6.1", "working-draft");
    pub const AGY_16_PARKED_EMPTY: &str = fixture!("agy-1.6.1", "parked-empty");
    pub const AGY_16_KEYBOARD_PREVIEW: &str = fixture!("agy-1.6.1", "keyboard-preview");
    pub const AGY_167_IDLE_EMPTY: &str = fixture!("agy-1.6.7", "idle-empty");
    pub const AGY_167_IDLE_EMPTY_POST_TURN: &str = fixture!("agy-1.6.7", "idle-empty-post-turn");
    pub const AGY_167_IDLE_EMPTY_PLAN: &str = fixture!("agy-1.6.7", "idle-empty-plan");
    pub const AGY_167_IDLE_EMPTY_NARROW: &str = fixture!("agy-1.6.7", "idle-empty-narrow");
    pub const AGY_167_WORKING_EMPTY: &str = fixture!("agy-1.6.7", "working-empty");
    pub const AGY_167_WORKING_DRAFT: &str = fixture!("agy-1.6.7", "working-draft");
    pub const AGY_167_DRAFT_SINGLE: &str = fixture!("agy-1.6.7", "draft-single");
    pub const AGY_167_DRAFT_FOLDED: &str = fixture!("agy-1.6.7", "draft-pasted-placeholder");
    pub const AGY_167_IDLE_CAPTURES: [&str; 4] = [
        AGY_167_IDLE_EMPTY,
        AGY_167_IDLE_EMPTY_POST_TURN,
        AGY_167_IDLE_EMPTY_PLAN,
        AGY_167_IDLE_EMPTY_NARROW,
    ];
    pub const CLAUDE_WORKING_EMPTY: &str = fixture!("claude-2.1.341", "working-empty");
    pub const CLAUDE_WORKING_DRAFT: &str = fixture!("claude-2.1.341", "working-draft");
    pub const CLAUDE_WORKING_STASHED: &str = fixture!("claude-2.1.341", "working-stashed");
    pub const CLAUDE_WORKING_QUEUED: &str = fixture!("claude-2.1.341", "working-queued");
    pub const GROK_WORKING_EMPTY: &str = fixture!("grok-2.0.25", "working-empty");
    pub const GROK_WORKING_DRAFT: &str = fixture!("grok-2.0.25", "working-draft");
    pub const GROK_WORKING_STASHED: &str = fixture!("grok-2.0.25", "working-stashed");
    pub const GROK_WORKING_QUEUED: &str = fixture!("grok-2.0.25", "working-queued");
    pub const CODEX_TRUST: &str = fixture!("codex-0.177.3", "trust-dialog");
    pub const CODEX_IDLE_EMPTY: &str = fixture!("codex-0.177.3", "idle-empty");
    pub const CODEX_DRAFT_SINGLE: &str = fixture!("codex-0.177.3", "draft-single");
    pub const CODEX_WORKING_EMPTY: &str = fixture!("codex-0.177.3", "working-empty");
    pub const CODEX_WORKING_DRAFT: &str = fixture!("codex-0.177.3", "working-draft");
    pub const CODEX_SHADED_IDLE_EMPTY: &str = fixture!("codex-0.177.3", "shaded-idle-empty");
    pub const CODEX_SHADED_DRAFT_SINGLE: &str = fixture!("codex-0.177.3", "shaded-draft-single");
    pub const CODEX_SHADED_WORKING_EMPTY: &str = fixture!("codex-0.177.3", "shaded-working-empty");
    pub const CODEX_SHADED_WORKING_DRAFT: &str = fixture!("codex-0.177.3", "shaded-working-draft");

    pub fn screen(vt: &str) -> Screen {
        Screen::parse(vt, ROWS).expect("fixture parses")
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;

    const TRUST_KINDS: [AgentKind; 7] = [
        AgentKind::Claude,
        AgentKind::Grok,
        AgentKind::Antigravity,
        AgentKind::Codex,
        AgentKind::Pi,
        AgentKind::Dsh,
        AgentKind::Cursor,
    ];

    #[test]
    fn trust_dialogs_have_no_readable_prompt_and_match_only_their_agent() {
        assert!(AGY.read(&screen(AGY_TRUST)).is_err());
        assert!(CODEX.read(&screen(CODEX_TRUST)).is_err());
        for (owner, vt, reason) in [
            (AgentKind::Claude, CLAUDE_TRUST, "claude_trust_dialog"),
            (AgentKind::Grok, GROK_TRUST, "grok_trust_dialog"),
            (AgentKind::Grok, GROK_UNIFIED_TRUST, "grok_trust_dialog"),
            (AgentKind::Antigravity, AGY_TRUST, "agy_trust_dialog"),
            (AgentKind::Codex, CODEX_TRUST, "codex_trust_dialog"),
        ] {
            let visible = screen(vt);
            for kind in TRUST_KINDS {
                assert_eq!(
                    detect_trust_dialog(kind, &visible),
                    (kind == owner).then_some(TrustDialogMatch { reason }),
                    "{owner:?} screen for {kind:?}"
                );
            }
        }
    }

    #[test]
    fn pi_trust_conversation_is_not_a_dialog() {
        let conversation = Screen::parse("We should trust this project\nYes, trust it", 2).unwrap();
        assert_eq!(detect_trust_dialog(AgentKind::Pi, &conversation), None);
    }

    #[test]
    fn trust_requires_a_choice_and_no_readable_prompt() {
        let pi = Screen::parse("Trust project folder?", 1).unwrap();
        assert_eq!(detect_trust_dialog(AgentKind::Pi, &pi), None);
        let pi = Screen::parse("Trust project folder?\n❯ Do not trust", 2).unwrap();
        assert_eq!(
            detect_trust_dialog(AgentKind::Pi, &pi),
            Some(TrustDialogMatch {
                reason: "pi_trust_dialog"
            })
        );

        let mut idle = screen(CODEX_IDLE_EMPTY);
        idle.rows[..13].clone_from_slice(&screen(CODEX_TRUST).rows[..13]);
        assert!(CODEX.read(&idle).is_ok());
        assert_eq!(detect_trust_dialog(AgentKind::Codex, &idle), None);
    }

    #[test]
    fn other_captures_never_match_a_trust_dialog() {
        for vt in [
            AGY_IDLE_EMPTY,
            AGY_DRAFT_SINGLE,
            AGY_DRAFT_MULTILINE,
            AGY_DRAFT_FOLDED,
            AGY_DRAFT_WRAPPED,
            AGY_POPUP_SLASH,
            AGY_POPUP_AT,
            AGY_WORKING,
            AGY_AFTER_ERROR,
            AGY_SURVEY,
            CLAUDE_IDLE_EMPTY,
            CLAUDE_DRAFT_SINGLE,
            CLAUDE_STASHED_EMPTY,
            CLAUDE_POPUP_SLASH,
            GROK_IDLE_EMPTY,
            GROK_DRAFT_SINGLE,
            GROK_DRAFT_MULTILINE,
            GROK_STASHED_EMPTY,
            GROK_DRAFT_LONG,
            GROK_UNIFIED_IDLE_EMPTY,
            GROK_UNIFIED_IDLE_IN_SESSION,
            GROK_UNIFIED_DRAFT_SINGLE,
            GROK_UNIFIED_DRAFT_MULTILINE,
            GROK_UNIFIED_STASHED_EMPTY,
            GROK_UNIFIED_DRAFT_LONG,
            GROK_UNIFIED_POPUP_SLASH,
            GROK_UNIFIED_QUIT_CONFIRM,
            AGY_16_IDLE_EMPTY,
            AGY_16_WORKING_EMPTY,
            AGY_16_WORKING_DRAFT,
            AGY_16_PARKED_EMPTY,
            AGY_16_KEYBOARD_PREVIEW,
            AGY_167_IDLE_EMPTY,
            AGY_167_IDLE_EMPTY_POST_TURN,
            AGY_167_IDLE_EMPTY_PLAN,
            AGY_167_IDLE_EMPTY_NARROW,
            AGY_167_WORKING_EMPTY,
            AGY_167_WORKING_DRAFT,
            AGY_167_DRAFT_SINGLE,
            AGY_167_DRAFT_FOLDED,
            CLAUDE_WORKING_EMPTY,
            CLAUDE_WORKING_DRAFT,
            CLAUDE_WORKING_STASHED,
            CLAUDE_WORKING_QUEUED,
            GROK_WORKING_EMPTY,
            GROK_WORKING_DRAFT,
            GROK_WORKING_STASHED,
            GROK_WORKING_QUEUED,
            CODEX_IDLE_EMPTY,
            CODEX_DRAFT_SINGLE,
            CODEX_WORKING_EMPTY,
            CODEX_WORKING_DRAFT,
            CODEX_SHADED_IDLE_EMPTY,
            CODEX_SHADED_DRAFT_SINGLE,
            CODEX_SHADED_WORKING_EMPTY,
            CODEX_SHADED_WORKING_DRAFT,
        ] {
            let visible = screen(vt);
            for kind in TRUST_KINDS {
                assert_eq!(
                    detect_trust_dialog(kind, &visible),
                    None,
                    "{kind:?}: {vt:?}"
                );
            }
        }
    }

    /// The input box, when the Agent is waiting for a message.
    fn prompt(adapter: &dyn Adapter, vt: &str) -> Result<Prompt, NotReady> {
        let reading = adapter.read(&screen(vt))?;
        match reading.busy {
            Some(Busy::Working(why) | Busy::Modal(why)) => Err(NotReady(why)),
            None => Ok(reading.prompt),
        }
    }

    fn reading(adapter: &dyn Adapter, vt: &str) -> Reading {
        adapter.read(&screen(vt)).expect("a layout")
    }

    #[test]
    fn agy_reads_its_idle_prompt_and_its_drafts() {
        let empty = prompt(&AGY, AGY_IDLE_EMPTY).unwrap();
        assert!(empty.is_empty());
        assert_eq!(empty.input, 8..9);
        assert!(prompt(&AGY, AGY_AFTER_ERROR).unwrap().is_empty());

        assert_eq!(prompt(&AGY, AGY_DRAFT_SINGLE).unwrap().text, "hello");
        assert_eq!(
            prompt(&AGY, AGY_DRAFT_MULTILINE).unwrap().text,
            "line one\nline two\nline three"
        );
        let folded = prompt(&AGY, AGY_DRAFT_FOLDED).unwrap();
        assert!(is_folded_paste(&folded.text), "{:?}", folded.text);
        let wrapped = prompt(&AGY, AGY_DRAFT_WRAPPED).unwrap();
        assert_eq!(wrapped.input.len(), 3);
        assert!(wrapped.text.starts_with("word word"), "{:?}", wrapped.text);
    }

    #[test]
    fn agy_167_mode_hints_leave_idle_and_working_boxes_empty() {
        for vt in AGY_167_IDLE_CAPTURES {
            let idle = reading(&AGY, vt);
            assert!(idle.prompt.is_empty(), "{idle:?}");
            assert!(idle.busy.is_none());
        }
        let working = reading(&AGY, AGY_167_WORKING_EMPTY);
        assert!(working.prompt.is_empty());
        assert_eq!(working.busy, Some(WORKING));
        let draft = reading(&AGY, AGY_167_WORKING_DRAFT);
        assert_eq!(draft.prompt.text, "draft test");
        assert_eq!(draft.busy, Some(WORKING));

        let mut parked = screen(AGY_16_PARKED_EMPTY);
        let hint = screen(AGY_167_IDLE_EMPTY);
        parked.rows[parked.cursor.unwrap().row] = hint.rows[hint.cursor.unwrap().row].clone();
        let drawer = AGY.read(&parked).unwrap();
        assert!(drawer.prompt.is_empty() && drawer.busy.is_none());
    }

    #[test]
    fn agy_167_preserves_drafts_even_at_the_start_of_the_box() {
        let mut draft = screen(AGY_167_DRAFT_SINGLE);
        assert_eq!(AGY.read(&draft).unwrap().prompt.text, "hello world");
        draft.cursor.as_mut().unwrap().col = 2;
        assert_eq!(AGY.read(&draft).unwrap().prompt.text, "hello world");

        let folded = prompt(&AGY, AGY_167_DRAFT_FOLDED).unwrap();
        assert!(!folded.is_empty() && is_folded_paste(&folded.text));

        let mut literal = screen(AGY_167_IDLE_EMPTY);
        let cells = &mut literal.rows[literal.cursor.unwrap().row].cells[2..];
        let wording: String = cells.iter().map(|cell| cell.ch).collect();
        for cell in cells {
            cell.style = Style::default();
        }
        assert_eq!(AGY.read(&literal).unwrap().prompt.text, wording);
    }

    #[test]
    fn agy_167_requires_a_single_uniform_hint_with_the_cursor_at_home() {
        let hint = screen(AGY_167_IDLE_EMPTY);
        let row = hint.cursor.unwrap().row;
        let cells = &hint.rows[row].cells[2..];
        let wording: String = cells.iter().map(|cell| cell.ch).collect();
        let grey = cells[0].style;
        for style in [
            Style::default(),
            Style { bold: true, ..grey },
            Style {
                reverse: true,
                ..grey
            },
            Style {
                bg: Color::Indexed(1),
                ..grey
            },
        ] {
            let mut mixed = hint.clone();
            mixed.rows[row].cells[2].style = style;
            assert_eq!(AGY.read(&mixed).unwrap().prompt.text, wording, "{style:?}");
        }

        let mut moved = hint.clone();
        moved.cursor.as_mut().unwrap().col += 1;
        assert_eq!(AGY.read(&moved).unwrap().prompt.text, wording);

        let mut multiline = hint;
        let mut continuation = multiline.rows[row].clone();
        continuation.cells[0].ch = ' ';
        multiline.rows.insert(row + 1, continuation);
        assert_eq!(
            AGY.read(&multiline).unwrap().prompt.text,
            format!("{wording}\n{wording}")
        );
    }

    #[test]
    fn agy_is_not_a_prompt_while_a_menu_a_survey_or_a_turn_is_on_screen() {
        for (name, vt) in [
            ("slash menu", AGY_POPUP_SLASH),
            ("file menu", AGY_POPUP_AT),
            ("working", AGY_WORKING),
            ("survey", AGY_SURVEY),
        ] {
            assert!(prompt(&AGY, vt).is_err(), "{name} read as a prompt");
        }
        // The working screen still has a box, so a draft in it can be seen.
        let working = reading(&AGY, AGY_WORKING);
        assert!(working.busy.is_some());
        assert!(working.prompt.is_empty());
    }

    #[test]
    fn claude_reads_its_idle_prompt_and_its_drafts() {
        let empty = prompt(&CLAUDE, CLAUDE_IDLE_EMPTY).unwrap();
        assert!(empty.is_empty(), "{:?}", empty.text);
        assert!(!empty.stashed);
        assert_eq!(prompt(&CLAUDE, CLAUDE_DRAFT_SINGLE).unwrap().text, "hello");
        // A command being typed is a draft like any other.
        assert_eq!(prompt(&CLAUDE, CLAUDE_POPUP_SLASH).unwrap().text, "/he");
    }

    #[test]
    fn claude_shows_when_its_stash_is_taken_and_its_hint_is_not_a_draft() {
        // The stash is taken, the box is empty, and its hint (dim, with its first letter under
        // the cursor) is not text.
        let stashed = prompt(&CLAUDE, CLAUDE_STASHED_EMPTY).unwrap();
        assert!(stashed.stashed);
        assert!(stashed.is_empty(), "{:?}", stashed.text);
    }

    #[test]
    fn claude_is_not_a_prompt_in_a_dialog() {
        assert!(prompt(&CLAUDE, CLAUDE_TRUST).is_err());
    }

    #[test]
    fn grok_reads_its_idle_prompt_its_drafts_and_its_stash_label() {
        let empty = prompt(&GROK, GROK_IDLE_EMPTY).unwrap();
        assert!(empty.is_empty() && !empty.stashed && empty.complete);
        let single = prompt(&GROK, GROK_DRAFT_SINGLE).unwrap();
        assert_eq!(single.text, "hello");
        assert!(!single.stashed);
        let multi = prompt(&GROK, GROK_DRAFT_MULTILINE).unwrap();
        assert_eq!(multi.text, "alpha\nbeta\ngamma");
        let stashed = prompt(&GROK, GROK_STASHED_EMPTY).unwrap();
        assert!(stashed.stashed && stashed.is_empty());
        assert!(prompt(&GROK, GROK_TRUST).is_err());
    }

    #[test]
    fn grok_does_not_take_its_scrollbar_for_text() {
        let long = prompt(&GROK, GROK_DRAFT_LONG).unwrap();
        assert!(!long.complete);
        assert!(
            !long.text.contains('█') && !long.text.contains('▂'),
            "{:?}",
            long.text
        );
        assert!(long.text.starts_with("abcdefghi abcdefghi"));
    }

    #[test]
    fn the_unified_grok_build_reads_like_the_stable_one() {
        for vt in [GROK_UNIFIED_IDLE_EMPTY, GROK_UNIFIED_IDLE_IN_SESSION] {
            let empty = prompt(&GROK, vt).unwrap();
            assert!(empty.is_empty() && !empty.stashed && empty.complete);
        }
        let single = prompt(&GROK, GROK_UNIFIED_DRAFT_SINGLE).unwrap();
        assert_eq!(single.text, "hello");
        assert!(!single.stashed);
        let multi = prompt(&GROK, GROK_UNIFIED_DRAFT_MULTILINE).unwrap();
        assert_eq!(multi.text, "alpha\nbeta\ngamma");
        let stashed = prompt(&GROK, GROK_UNIFIED_STASHED_EMPTY).unwrap();
        assert!(stashed.stashed && stashed.is_empty());
        assert!(prompt(&GROK, GROK_UNIFIED_TRUST).is_err());
    }

    #[test]
    fn the_unified_grok_build_does_not_take_its_scrollbar_for_text() {
        let long = prompt(&GROK, GROK_UNIFIED_DRAFT_LONG).unwrap();
        assert!(!long.complete);
        assert!(
            !long.text.contains('█') && !long.text.contains('▁'),
            "{:?}",
            long.text
        );
        assert!(long.text.starts_with("abcdefghi abcdefghi"));
    }

    #[test]
    fn the_unified_grok_build_is_not_waiting_while_it_asks_to_press_again_to_quit() {
        let quitting = reading(&GROK, GROK_UNIFIED_QUIT_CONFIRM);
        assert_eq!(quitting.busy, Some(MODAL));
    }

    #[test]
    fn a_slash_in_the_unified_grok_box_is_a_draft_and_not_an_empty_box() {
        // The command menu is drawn above the box. What is typed is what the box holds.
        let popup = prompt(&GROK, GROK_UNIFIED_POPUP_SLASH).unwrap();
        assert_eq!(popup.text, "/");
        assert!(!popup.is_empty());
    }

    #[test]
    fn modal_markers_win_over_working_hints_in_either_order() {
        for marker in ["again to exit", "again to quit", "to confirm"] {
            let rows = ["Esc to interrupt".into(), marker.into()];
            assert_eq!(busy_footer(&rows), Some(MODAL));
        }
        assert_eq!(merge_busy(Some(WORKING), Some(MODAL)), Some(MODAL));
        assert_eq!(merge_busy(Some(MODAL), Some(WORKING)), Some(MODAL));
    }

    #[test]
    fn claude_and_grok_show_the_working_draft_stash_and_automatic_restore() {
        for vt in [GROK_WORKING_DRAFT, GROK_WORKING_QUEUED] {
            assert_eq!(reading(&GROK, vt).busy, Some(WORKING));
        }
        for (adapter, draft, stashed, queued, text) in [
            (
                &CLAUDE as &dyn Adapter,
                CLAUDE_WORKING_DRAFT,
                CLAUDE_WORKING_STASHED,
                CLAUDE_WORKING_QUEUED,
                "my working draft",
            ),
            (
                &GROK,
                GROK_WORKING_DRAFT,
                GROK_WORKING_STASHED,
                GROK_WORKING_QUEUED,
                "draft hello",
            ),
        ] {
            assert_eq!(reading(adapter, draft).prompt.text, text);
            let parked = reading(adapter, stashed);
            assert!(parked.prompt.is_empty() && parked.prompt.stashed);
            assert_eq!(parked.busy, Some(WORKING));
            let restored = reading(adapter, queued).prompt;
            assert_eq!(restored.text, text);
            assert!(!restored.stashed);
            assert_eq!(
                adapter.drafts(),
                Drafts::Stash {
                    key: "ctrl+s",
                    restores: true
                }
            );
        }
    }

    #[test]
    fn agy_only_accepts_the_running_task_drawer_with_the_cursor_in_the_box() {
        assert!(prompt(&AGY, AGY_16_IDLE_EMPTY).unwrap().is_empty());
        let parked = prompt(&AGY, AGY_16_PARKED_EMPTY).unwrap();
        assert!(parked.is_empty());
        assert_eq!(parked.input, 19..20);
        let mut frame = screen(AGY_16_PARKED_EMPTY);
        frame.cursor.as_mut().unwrap().row = 21;
        assert!(AGY.read(&frame).is_err());
        for row in [20, 21, 23] {
            let mut frame = screen(AGY_16_PARKED_EMPTY);
            frame.rows[row] = frame.rows[13].clone();
            assert!(AGY.read(&frame).is_err(), "row {row}");
        }
        for vt in [AGY_POPUP_SLASH, AGY_POPUP_AT, AGY_SURVEY] {
            assert!(AGY.read(&screen(vt)).is_err());
        }
    }

    #[test]
    fn agy_recognises_a_working_draft_and_either_queue_preview_hint() {
        let draft = reading(&AGY, AGY_16_WORKING_DRAFT);
        assert_eq!(draft.prompt.text, "draft test");
        assert_eq!(draft.busy, Some(WORKING));
        for row in [19, 23] {
            let mut frame = screen(AGY_16_KEYBOARD_PREVIEW);
            frame.rows[row] = frame.rows[16].clone();
            assert_eq!(AGY.read(&frame).unwrap().busy, Some(WORKING));
        }
    }

    #[test]
    fn agy_immediate_submission_follows_the_queue_setting_only_while_working() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        assert_eq!(agy_submit_key_from_settings(&file), "alt+m");
        for (data, key) in [
            ("invalid", "alt+m"),
            ("{}", "alt+m"),
            (r#"{"queuedMessages":"queue"}"#, "alt+m"),
            (r#"{"queuedMessages":"send-immediately"}"#, "enter"),
        ] {
            std::fs::write(&file, data).unwrap();
            assert_eq!(agy_submit_key_from_settings(&file), key);
        }
        for mode in [DeliveryMode::Idle, DeliveryMode::Parked] {
            assert_eq!(AGY.submit_key(mode, Some(WORKING)), "enter");
        }
        assert_eq!(AGY.submit_key(DeliveryMode::WorkingSteer, None), "enter");
    }

    #[test]
    fn codex_requires_a_full_box_and_reads_both_working_hints() {
        assert!(prompt(&CODEX, CODEX_IDLE_EMPTY).unwrap().is_empty());
        assert_eq!(prompt(&CODEX, CODEX_DRAFT_SINGLE).unwrap().text, "hello");
        assert_eq!(CODEX.drafts(), Drafts::Refuse);
        let mut frame = screen(CODEX_WORKING_DRAFT);
        frame.rows[15] = Row::default();
        frame.rows[18].cells[0].ch = '»';
        let queued = CODEX.read(&frame).unwrap();
        assert_eq!(queued.busy, Some(WORKING));
        assert_eq!(queued.prompt.text, "hello");
        frame.rows.push(frame.rows[23].clone());
        assert!(CODEX.read(&frame).is_err());
        frame.rows.truncate(20);
        assert!(CODEX.read(&frame).is_err());
        let mut frame = screen(CODEX_IDLE_EMPTY);
        frame.rows[18].cells.pop();
        assert!(CODEX.read(&frame).is_err());
        let mut frame = screen(CODEX_IDLE_EMPTY);
        frame.rows.insert(20, frame.rows[21].clone());
        assert!(CODEX.read(&frame).is_ok());
        frame.rows[20].cells[0].ch = 'x';
        assert!(CODEX.read(&frame).is_err());
        let mut frame = screen(CODEX_IDLE_EMPTY);
        frame.cursor.as_mut().unwrap().row = 21;
        assert!(CODEX.read(&frame).is_err());
    }

    #[test]
    fn codex_reads_shaded_composer_and_rejects_malformed_or_non_composer_blocks() {
        use super::super::screen::{Color, Style};

        let empty = prompt(&CODEX, CODEX_SHADED_IDLE_EMPTY).unwrap();
        assert!(empty.is_empty());
        assert_eq!(empty.input, 19..20);
        assert_eq!(
            prompt(&CODEX, CODEX_SHADED_DRAFT_SINGLE).unwrap().text,
            "hello"
        );

        let working_empty = reading(&CODEX, CODEX_SHADED_WORKING_EMPTY);
        assert_eq!(working_empty.busy, Some(WORKING));
        assert!(working_empty.prompt.is_empty());

        let working_draft = reading(&CODEX, CODEX_SHADED_WORKING_DRAFT);
        assert_eq!(working_draft.busy, Some(WORKING));
        assert_eq!(working_draft.prompt.text, "hello");

        // Queue marker `»` with `tab to queue message` below (no above-box interrupt line).
        let mut queue_only = screen(CODEX_SHADED_WORKING_DRAFT);
        queue_only.rows[15] = Row::default();
        queue_only.rows[18].cells[0].ch = '»';
        let queued = CODEX.read(&queue_only).unwrap();
        assert_eq!(queued.busy, Some(WORKING));
        assert_eq!(queued.prompt.text, "hello");

        // A Markdown horizontal rule printed in model output above a shaded composer must not
        // prevent Codex from reading the shaded composer below it.
        let mut with_markdown_rule = screen(CODEX_SHADED_IDLE_EMPTY);
        with_markdown_rule.rows[14] = Screen::parse(&"─".repeat(80), 1).unwrap().rows.remove(0);
        assert!(prompt(&CODEX, CODEX_SHADED_IDLE_EMPTY).is_ok());
        assert!(CODEX.read(&with_markdown_rule).unwrap().prompt.is_empty());

        let shaded_row = |text: &str, bg: Color, width: usize| {
            let style = Style {
                bg,
                ..Style::default()
            };
            let mut cells: Vec<Cell> = text.chars().map(|ch| Cell { ch, style }).collect();
            while cells.len() < width {
                cells.push(Cell { ch: ' ', style });
            }
            Row { cells }
        };

        // Multiline draft with an internal blank line, plus a trailing blank line with cursor on
        // the trailing blank line.
        let bg = Color::Rgb(42, 45, 50);
        let mut multiline = screen(CODEX_SHADED_IDLE_EMPTY);
        multiline.rows[15] = shaded_row("", bg, 80);
        multiline.rows[16] = shaded_row("› first line", bg, 80);
        multiline.rows[17] = shaded_row("", bg, 80);
        multiline.rows[18] = shaded_row("  third line", bg, 80);
        multiline.rows[19] = shaded_row("", bg, 80);
        multiline.rows[20] = shaded_row("", bg, 80);
        multiline.cursor.as_mut().unwrap().row = 19;
        let parsed = CODEX.read(&multiline).unwrap();
        assert_eq!(parsed.prompt.input, 16..20);
        assert_eq!(parsed.prompt.text, "first line\n\nthird line\n");
        assert!(!parsed.prompt.is_empty());

        // Wide characters (CJK) have fewer cells than columns; still recognised as a draft.
        let mut cjk = screen(CODEX_SHADED_IDLE_EMPTY);
        cjk.rows[19] = shaded_row("› 你好", bg, 78);
        assert_eq!(CODEX.read(&cjk).unwrap().prompt.text, "你好");

        // Alternate non-default backgrounds (256-color indexed or light theme RGB) also match.
        for alt_bg in [Color::Indexed(236), Color::Rgb(235, 237, 240)] {
            let mut themed = screen(CODEX_SHADED_IDLE_EMPTY);
            for row in &mut themed.rows[18..=20] {
                for cell in &mut row.cells {
                    cell.style.bg = alt_bg;
                }
            }
            assert!(CODEX.read(&themed).unwrap().prompt.is_empty());
        }

        // Scrolled draft (top visible line lost its `›` marker) fails closed.
        let mut scrolled = screen(CODEX_SHADED_DRAFT_SINGLE);
        scrolled.rows[19] = shaded_row("  continued line", bg, 80);
        assert!(CODEX.read(&scrolled).is_err());

        // Truncated box (missing top or bottom padding row) fails closed.
        let mut no_top = screen(CODEX_SHADED_IDLE_EMPTY);
        no_top.rows[18] = Row::default();
        assert!(CODEX.read(&no_top).is_err());
        let mut no_bottom = screen(CODEX_SHADED_IDLE_EMPTY);
        no_bottom.rows[20] = Row::default();
        assert!(CODEX.read(&no_bottom).is_err());

        // Missing bottom padding after an internal blank line followed by draft text must NOT
        // mistake the internal blank line for the bottom edge and read an empty prompt.
        let mut missing_bottom_with_draft = screen(CODEX_SHADED_IDLE_EMPTY);
        missing_bottom_with_draft.rows[17] = shaded_row("", bg, 80);
        missing_bottom_with_draft.rows[18] = shaded_row("› ", bg, 80);
        missing_bottom_with_draft.rows[19] = shaded_row("", bg, 80);
        missing_bottom_with_draft.rows[20] = shaded_row("  hidden draft below", bg, 80);
        missing_bottom_with_draft.cursor.as_mut().unwrap().row = 18;
        assert!(CODEX.read(&missing_bottom_with_draft).is_err());

        // Truncated input row inside full-width shaded padding fails closed (ASCII and Unicode).
        let mut truncated_input = screen(CODEX_SHADED_IDLE_EMPTY);
        truncated_input.rows[19] = shaded_row("›  ", bg, 3);
        assert!(CODEX.read(&truncated_input).is_err());
        let mut truncated_unicode = screen(CODEX_SHADED_IDLE_EMPTY);
        truncated_unicode.rows[19] = shaded_row("› é", bg, 40);
        assert!(CODEX.read(&truncated_unicode).is_err());

        // Narrow/non-full-width shaded block fails closed.
        let mut narrow = screen(CODEX_SHADED_IDLE_EMPTY);
        narrow.rows[18].cells.pop();
        narrow.rows[20].cells.pop();
        assert!(CODEX.read(&narrow).is_err());

        // Unindented continuation row inside shaded box fails closed.
        let mut bad_indent = screen(CODEX_SHADED_IDLE_EMPTY);
        bad_indent.rows[17] = shaded_row("", bg, 80);
        bad_indent.rows[18] = shaded_row("› first", bg, 80);
        bad_indent.rows[19] = shaded_row("x unindented", bg, 80);
        assert!(CODEX.read(&bad_indent).is_err());

        // Cursor on top padding, bottom padding, or footer fails closed.
        for bad_row in [18, 20, 21] {
            let mut moved = screen(CODEX_SHADED_IDLE_EMPTY);
            moved.cursor.as_mut().unwrap().row = bad_row;
            assert!(CODEX.read(&moved).is_err(), "row {bad_row}");
        }

        // Missing footer or too many footer rows (>4) fail closed.
        let mut no_footer = screen(CODEX_SHADED_IDLE_EMPTY);
        no_footer.rows.truncate(21);
        assert!(CODEX.read(&no_footer).is_err());
        let mut too_many = screen(CODEX_SHADED_IDLE_EMPTY);
        too_many.rows.push(too_many.rows[23].clone());
        too_many.rows.push(too_many.rows[23].clone());
        assert!(CODEX.read(&too_many).is_err());

        // Non-composer shaded blocks (code block, banner, empty rectangle, or history user bubble
        // without the cursor inside) must never read as a ready prompt.
        let mut code_block = screen(CODEX_SHADED_IDLE_EMPTY);
        code_block.rows[19] = shaded_row("  fn main() {}", bg, 80);
        assert!(CODEX.read(&code_block).is_err());

        let mut empty_rect = screen(CODEX_SHADED_IDLE_EMPTY);
        empty_rect.rows[19] = shaded_row("", bg, 80);
        assert!(CODEX.read(&empty_rect).is_err());

        let mut history_only = screen(CODEX_SHADED_WORKING_EMPTY);
        for row in &mut history_only.rows[9..21] {
            *row = Row::default();
        }
        history_only.cursor.as_mut().unwrap().row = 21;
        assert!(CODEX.read(&history_only).is_err());
    }

    #[test]
    fn codex_requires_the_exact_program_basename() {
        let mut process = super::super::testkit::process(1, "codex-helper", "/bin/node");
        assert!(!CODEX.owns(&process));
        for field in 0..4 {
            let mut candidate = process.clone();
            match field {
                0 => candidate.name = "codex".into(),
                1 => candidate.path = "/bin/codex".into(),
                2 => candidate.invoked_path = "/bin/codex".into(),
                _ => candidate.argv0 = "codex".into(),
            }
            assert!(CODEX.owns(&candidate));
        }
        process.argv0 = "codex-cli".into();
        assert!(!CODEX.owns(&process));
    }

    #[test]
    fn each_adapter_rejects_the_screens_of_the_others() {
        let adapters: [(&str, &dyn Adapter); 4] = [
            ("agy", &AGY),
            ("claude", &CLAUDE),
            ("grok", &GROK),
            ("codex", &CODEX),
        ];
        let screens = [
            ("agy", AGY_IDLE_EMPTY),
            ("claude", CLAUDE_IDLE_EMPTY),
            ("grok", GROK_IDLE_EMPTY),
            ("grok", GROK_UNIFIED_IDLE_EMPTY),
            ("codex", CODEX_IDLE_EMPTY),
            ("codex", CODEX_SHADED_IDLE_EMPTY),
            ("agy", AGY_16_WORKING_EMPTY),
            ("agy", AGY_16_PARKED_EMPTY),
            ("agy", AGY_167_IDLE_EMPTY),
            ("agy", AGY_167_IDLE_EMPTY_POST_TURN),
            ("agy", AGY_167_IDLE_EMPTY_PLAN),
            ("agy", AGY_167_IDLE_EMPTY_NARROW),
            ("agy", AGY_167_WORKING_EMPTY),
            ("agy", AGY_167_WORKING_DRAFT),
            ("agy", AGY_167_DRAFT_SINGLE),
            ("agy", AGY_167_DRAFT_FOLDED),
            ("claude", CLAUDE_WORKING_EMPTY),
            ("grok", GROK_WORKING_EMPTY),
            ("codex", CODEX_WORKING_EMPTY),
            ("codex", CODEX_SHADED_WORKING_EMPTY),
        ];
        for (screen_of, vt) in screens {
            for (adapter_name, adapter) in adapters {
                if screen_of != adapter_name {
                    assert!(
                        adapter.read(&screen(vt)).is_err(),
                        "{adapter_name} read the {screen_of} screen"
                    );
                }
            }
        }
    }

    #[test]
    fn programs_are_told_apart_by_their_names() {
        let process = |name: &str, path: &str, invoked: &str| ProcessInfo {
            pid: 1,
            name: name.into(),
            path: path.into(),
            invoked_path: invoked.into(),
            argv0: invoked.into(),
        };
        assert!(AGY.owns(&process(
            "agy",
            "/Users/me/.local/bin/agy",
            "/Users/me/.local/bin/agy"
        )));
        assert!(!AGY.owns(&process("zsh", "/bin/zsh", "/bin/zsh")));
        assert!(CLAUDE.owns(&process(
            "2.1.341",
            "/Users/me/.local/share/claude/versions/2.1.341",
            "/Users/me/.local/bin/claude"
        )));
        assert!(!CLAUDE.owns(&process("node", "/usr/bin/node", "/usr/bin/node")));
        assert!(GROK.owns(&process(
            "grok-macos-aarch64",
            "/Users/me/.grok/downloads/grok-macos-aarch64",
            "/Users/me/.grok/bin/grok"
        )));
        assert!(!GROK.owns(&process("agy", "/x/agy", "/x/agy")));
    }

    #[test]
    fn the_unified_grok_build_is_owned_under_every_name_it_is_linked_as() {
        let file = "/Users/me/.grok/downloads/agent-host-2.0.15-macos-aarch64";
        let started_as = |invoked: &str, argv0: &str| ProcessInfo {
            pid: 1,
            name: "agent-host-2.0.15-macos-aarch64".into(),
            path: file.into(),
            invoked_path: invoked.into(),
            argv0: argv0.into(),
        };
        for (invoked, argv0) in [
            ("/Users/me/.local/bin/cursor-agent", "cursor-agent"),
            ("/Users/me/.local/bin/agent", "agent"),
            ("/Users/me/.grok/bin/grok", "grok"),
            // `AskHuman cursor` runs the file itself and names it `cursor-agent`.
            (file, "cursor-agent"),
        ] {
            assert!(GROK.owns(&started_as(invoked, argv0)), "{invoked} {argv0}");
        }

        // The Node-based Cursor CLI goes by the same names and has another layout.
        let node_cli = ProcessInfo {
            pid: 1,
            name: "node".into(),
            path: "/Users/me/.local/share/cursor-agent/versions/2026.01.01/node".into(),
            invoked_path: "/Users/me/.local/bin/cursor-agent".into(),
            argv0: "cursor-agent".into(),
        };
        assert!(!GROK.owns(&node_cli));
    }

    #[test]
    fn folded_pastes_are_one_bracketed_token() {
        assert!(is_folded_paste("[Pasted text #1 +30 lines]"));
        assert!(is_folded_paste("[Pasted text #1 3000 chars]"));
        assert!(is_folded_paste("[Pasted text #5]"));
        assert!(!is_folded_paste("[Pasted text #1 +3 lines] and more [x]"));
        assert!(!is_folded_paste("hello"));
        assert!(!is_folded_paste("[Pasted text #1 +3 lines]\nsecond"));
    }

    #[test]
    fn only_the_starts_that_do_something_are_risky() {
        assert!(AGY.risky_start('/') && AGY.risky_start('@') && !AGY.risky_start('!'));
        assert!(CLAUDE.risky_start('!') && CLAUDE.risky_start('#') && !CLAUDE.risky_start('a'));
        assert!(GROK.risky_start('/') && !GROK.risky_start('!') && !GROK.risky_start('#'));
    }
}
