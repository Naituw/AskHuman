//! A pretend terminal block for the tests of the delivery protocol.
//!
//! [`Sim`] keeps what a person could see of an Agent's input box (a draft, a stash, what was
//! sent) and draws it the way the real Agents do, so the adapters read it like a real screen.
//! The few ways the real thing misbehaves that matter to the protocol are switches on it.

use super::block::{Block, InputMode, IoError, Modes, ProcessInfo, Status};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    Agy,
    Claude,
    Codex,
    Grok,
}

pub(crate) const ROWS: usize = 24;
const COLS: usize = 80;

pub(crate) struct Sim {
    pub look: Look,
    pub foreground: ProcessInfo,
    pub bracketed: bool,
    pub canonical: bool,
    pub statuses: Vec<Status>,
    /// What the box holds. A folded paste is kept whole and shown as a placeholder.
    pub draft: String,
    folded: bool,
    pub stash: Option<String>,
    pub submitted: Vec<String>,
    /// Everything done to the terminal, in order: `paste`, `enter`, `ctrl+s`, `bs:3`.
    pub log: Vec<String>,
    /// The footer says the Agent is working.
    pub busy: bool,
    /// A turn ends or starts between observing the paste and the final read.
    pub busy_before_submit: Option<bool>,
    pub quit_confirm: bool,
    pub auto_restore: bool,
    /// Render the Codex composer with shaded RGB background rows instead of horizontal rules.
    pub codex_shaded: bool,
    /// Replay a captured screen instead of rendering the simulated box.
    pub capture: Option<&'static str>,
    /// The screen shows a dialog instead of the box.
    pub dialog: bool,
    /// Text of this many characters or more is folded into a placeholder.
    pub fold_at: usize,
    /// The paste loses the character at this index.
    pub drop_char: Option<usize>,
    /// The paste never arrives.
    pub ignore_paste: bool,
    /// The stash key does nothing.
    pub stash_key_dead: bool,
    /// The cursor moves on every look.
    pub restless: bool,
    /// After this many looks that follow a paste, a person types this.
    pub person_types: Option<(usize, String)>,
    /// One method fails with an error: `submit`, `dump`, `process`, ...
    pub fail: Option<&'static str>,
    looks_since_paste: usize,
    pasted: bool,
    tick: usize,
}

impl Sim {
    pub fn new(look: Look, pid: u32) -> Sim {
        let foreground = match look {
            Look::Codex => process(pid, "codex", "/usr/local/bin/codex"),
            Look::Agy => process(pid, "agy", "/Users/me/.local/bin/agy"),
            Look::Claude => ProcessInfo {
                pid,
                name: "2.1.341".into(),
                path: "/Users/me/.local/share/claude/versions/2.1.341".into(),
                invoked_path: "/Users/me/.local/bin/claude".into(),
                argv0: "claude".into(),
            },
            Look::Grok => ProcessInfo {
                pid,
                name: "grok-macos-aarch64".into(),
                path: "/Users/me/.grok/downloads/grok-macos-aarch64".into(),
                invoked_path: "/Users/me/.grok/bin/grok".into(),
                argv0: "/Users/me/.grok/bin/grok".into(),
            },
        };
        Sim {
            look,
            foreground,
            bracketed: true,
            canonical: false,
            statuses: vec![Status {
                state: "idle".into(),
                owner_pid: Some(pid),
            }],
            draft: String::new(),
            folded: false,
            stash: None,
            submitted: Vec::new(),
            log: Vec::new(),
            busy: false,
            busy_before_submit: None,
            quit_confirm: false,
            auto_restore: matches!(look, Look::Claude | Look::Grok),
            codex_shaded: false,
            capture: None,
            dialog: false,
            fold_at: 1000,
            drop_char: None,
            ignore_paste: false,
            stash_key_dead: false,
            restless: false,
            person_types: None,
            fail: None,
            looks_since_paste: 0,
            pasted: false,
            tick: 0,
        }
    }

    pub fn with_draft(mut self, draft: &str) -> Sim {
        self.draft = draft.to_string();
        self
    }

    pub fn with_stash(mut self, stash: &str) -> Sim {
        self.stash = Some(stash.to_string());
        self
    }

    fn shown_draft(&self) -> String {
        if self.folded {
            let lines = self.draft.lines().count();
            if lines > 3 {
                format!("[Pasted text #1 +{lines} lines]")
            } else {
                format!("[Pasted text #1 {} chars]", self.draft.chars().count())
            }
        } else {
            self.draft.clone()
        }
    }

    fn rule() -> String {
        "─".repeat(COLS)
    }

    /// The rows of `text` as the box wraps them.
    fn wrapped(text: &str, width: usize) -> Vec<String> {
        let mut rows = Vec::new();
        for line in text.split('\n') {
            let chars: Vec<char> = line.chars().collect();
            if chars.is_empty() {
                rows.push(String::new());
            }
            for chunk in chars.chunks(width) {
                rows.push(chunk.iter().collect());
            }
        }
        rows
    }

    /// The screen, bottom up, as `(lines, cursor row, cursor column)`.
    fn draw(&self) -> (Vec<String>, usize, usize) {
        let mut lines: Vec<String> = vec!["earlier output of the Agent".into(); 6];
        if self.dialog {
            lines.extend([
                "Do you trust the files in this folder?".to_string(),
                "❯ 1. Yes".to_string(),
                "  2. No, exit".to_string(),
            ]);
            return (lines, 1, 1);
        }
        let shown = self.shown_draft();
        let (cursor_row, cursor_col);
        match self.look {
            Look::Agy | Look::Codex => {
                let codex = self.look == Look::Codex;
                let marker = if codex { '›' } else { '>' };
                if codex && self.busy {
                    lines.push("• Working (5s • esc to interrupt)".into());
                    lines.push(String::new());
                }
                let rows = Self::wrapped(&shown, COLS - 4);
                if codex && self.codex_shaded {
                    const BG: &str = "\u{1b}[48;2;42;45;50m";
                    const RESET: &str = "\u{1b}[0m";
                    let blank = format!("{RESET}{BG}{}{RESET}", " ".repeat(COLS));
                    lines.push(blank.clone());
                    for (n, row) in rows.iter().enumerate() {
                        if n == 0 && shown.is_empty() {
                            let hint = "Ask Codex to do anything";
                            let pad = COLS.saturating_sub(2 + hint.chars().count());
                            lines.push(format!(
                                "{RESET}\u{1b}[1m{BG}{marker}{RESET}{BG} {RESET}\u{1b}[2m{BG}{hint}{RESET}{BG}{}{RESET}",
                                " ".repeat(pad)
                            ));
                        } else if n == 0 {
                            let pad = COLS.saturating_sub(2 + row.chars().count());
                            lines.push(format!(
                                "{RESET}\u{1b}[1m{BG}{marker}{RESET}{BG} {row}{}{RESET}",
                                " ".repeat(pad)
                            ));
                        } else {
                            let pad = COLS.saturating_sub(2 + row.chars().count());
                            lines.push(format!("{RESET}{BG}  {row}{}{RESET}", " ".repeat(pad)));
                        }
                    }
                    cursor_row = lines.len() - 1;
                    cursor_col = 2 + rows.last().map_or(0, |r| r.chars().count());
                    lines.push(blank);
                } else {
                    lines.push(Self::rule());
                    for (n, row) in rows.iter().enumerate() {
                        lines.push(if !codex && n == 0 && shown.is_empty() {
                            "\x1b[0m\x1b[38;5;12m>\x1b[1C\x1b[0m\x1b[38;5;8mAuto mode: edits & safe commands auto-approved (shift+tab to cycle)\x1b[0m"
                                .into()
                        } else if n == 0 {
                            format!("{marker} {row}")
                        } else {
                            format!("  {row}")
                        });
                    }
                    cursor_row = lines.len() - 1;
                    cursor_col = 2 + rows.last().map_or(0, |r| r.chars().count());
                    lines.push(Self::rule());
                }
                lines.push(if codex {
                    "  model · /tmp/project".into()
                } else if self.busy {
                    "esc to cancel                                  Gemini 3.1 Pro · low".into()
                } else if shown.is_empty() {
                    "? for shortcuts                                Gemini 3.1 Pro · low".into()
                } else {
                    "                                               Gemini 3.1 Pro · low".into()
                });
            }
            Look::Claude => {
                lines.push(if self.stash.is_some() {
                    format!("{:>79}", "draft stashed")
                } else {
                    String::new()
                });
                lines.push(Self::rule());
                let rows = Self::wrapped(&shown, COLS - 4);
                for (n, row) in rows.iter().enumerate() {
                    if n == 0 && row.is_empty() {
                        // The hint, dim, with its first letter under the cursor.
                        lines.push(
                            "❯\u{a0}\u{1b}[0m\u{1b}[7mO\u{1b}[0m\u{1b}[2mnce fixed, resend your message\u{1b}[0m"
                                .into(),
                        );
                    } else if n == 0 {
                        lines.push(format!("❯\u{a0}{row}\u{1b}[7m \u{1b}[0m"));
                    } else {
                        lines.push(format!("  {row}"));
                    }
                }
                cursor_row = lines.len() - 1;
                cursor_col = 2 + rows.last().map_or(0, |r| r.chars().count());
                lines.push(Self::rule());
                lines.push(if self.busy {
                    "  esc to interrupt".into()
                } else if shown.is_empty() {
                    "  ⏸ manual mode on · ? for shortcuts".into()
                } else {
                    "  ⏸ manual mode on".into()
                });
            }
            Look::Grok => {
                let all = Self::wrapped(&shown, 60);
                let scrolls = all.len() > 8;
                let rows: Vec<String> = if scrolls {
                    all[all.len() - 8..].to_vec()
                } else {
                    all
                };
                let label = if self.stash.is_some() {
                    " Stashed ─"
                } else {
                    "─"
                };
                lines.push(format!(
                    "  ╭{}{label}╮",
                    "─".repeat(COLS - 6 - label.chars().count())
                ));
                for (n, row) in rows.iter().enumerate() {
                    let marker = if n == 0 { "❯" } else { " " };
                    let bar = if scrolls && n >= rows.len() - 2 {
                        '█'
                    } else {
                        ' '
                    };
                    lines.push(format!("  │ {marker} {row:<60}  {bar} │"));
                }
                cursor_row = lines.len() - 1;
                cursor_col = 5 + rows.last().map_or(0, |r| r.chars().count());
                lines.push(format!(
                    "  ╰{} Grok 4.7 (high) · auto-review ─╯",
                    "─".repeat(COLS - 6 - 31)
                ));
                lines.push(String::new());
                lines.push(if self.busy {
                    "  Shift+Tab:mode  │  Ctrl+c:cancel  │  Ctrl+.:shortcuts".into()
                } else if shown.is_empty() {
                    "  Shift+Tab:mode  │  Ctrl+.:shortcuts".into()
                } else {
                    "  Enter:send  │  Shift+Enter/Opt+Enter:newline  │  Shift+Tab:mode".into()
                });
            }
        }
        if self.quit_confirm {
            lines.last_mut().unwrap().push_str("  Press again to quit");
        }
        (lines, cursor_row, cursor_col)
    }

    fn render(&mut self) -> String {
        if let Some(vt) = self.capture {
            return vt.into();
        }
        self.tick += 1;
        if self.pasted {
            self.looks_since_paste += 1;
            if self.looks_since_paste == 3 {
                if let Some(busy) = self.busy_before_submit {
                    self.busy = busy;
                }
            }
            if let Some((after, text)) = self.person_types.clone() {
                if self.looks_since_paste == after {
                    self.draft.push_str(&text);
                }
            }
        }
        let (mut lines, mut cursor_row, cursor_col) = self.draw();
        // The screen is the last rows; whatever is above is scrollback.
        if lines.len() < ROWS {
            let pad = ROWS - lines.len();
            lines.splice(0..0, vec![String::new(); pad]);
            cursor_row += pad;
        }
        let top = lines.len() - ROWS;
        // Rows are separated by `\r\n`, and the last one is followed by the cursor directly.
        let mut vt = String::from("\u{1b}[?1049h\u{1b}[?2004h");
        vt.push_str(&lines.join("\r\n"));
        let screen_row = cursor_row.saturating_sub(top) + 1;
        let col = if self.restless {
            cursor_col + self.tick % 5 + 1
        } else {
            cursor_col + 1
        };
        vt.push_str(&format!("\u{1b}[{screen_row};{col}H"));
        vt
    }

    fn apply_paste(&mut self, text: &str) {
        self.log.push("paste".into());
        self.pasted = true;
        self.looks_since_paste = 0;
        if self.ignore_paste {
            return;
        }
        let mut text: String = text.to_string();
        if let Some(index) = self.drop_char {
            text = text
                .chars()
                .enumerate()
                .filter(|(i, _)| *i != index)
                .map(|(_, c)| c)
                .collect();
        }
        if text.chars().count() >= self.fold_at && self.draft.is_empty() {
            self.folded = true;
        }
        self.draft.push_str(&text);
    }

    fn apply_key(&mut self, key: &str) {
        match key {
            "enter" | "alt+m" if key == "enter" || (self.look == Look::Agy && self.busy) => {
                if self.draft.trim().is_empty() {
                    return;
                }
                self.submitted.push(std::mem::take(&mut self.draft));
                self.folded = false;
                if self.auto_restore {
                    self.draft = self.stash.take().unwrap_or_default();
                }
            }
            "ctrl+s" if matches!(self.look, Look::Claude | Look::Grok) && !self.stash_key_dead => {
                if self.draft.is_empty() {
                    self.draft = self.stash.take().unwrap_or_default();
                } else if self.stash.is_none() {
                    self.stash = Some(std::mem::take(&mut self.draft));
                    self.folded = false;
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn process(pid: u32, name: &str, path: &str) -> ProcessInfo {
    ProcessInfo {
        pid,
        name: name.into(),
        path: path.into(),
        invoked_path: path.into(),
        argv0: path.into(),
    }
}

pub(crate) struct FakeBlock(pub Mutex<Sim>);

impl FakeBlock {
    pub fn new(sim: Sim) -> FakeBlock {
        FakeBlock(Mutex::new(sim))
    }

    pub fn sim<T>(&self, read: impl FnOnce(&mut Sim) -> T) -> T {
        read(&mut self.0.lock().unwrap())
    }

    fn check(&self, method: &'static str) -> Result<(), IoError> {
        if self.sim(|sim| sim.fail) == Some(method) {
            return Err(IoError::new(format!("{method} failed")));
        }
        Ok(())
    }
}

impl Block for FakeBlock {
    async fn process(&self) -> Result<ProcessInfo, IoError> {
        self.check("process")?;
        Ok(self.sim(|sim| sim.foreground.clone()))
    }

    async fn modes(&self) -> Result<Modes, IoError> {
        self.check("modes")?;
        Ok(Modes {
            bracketed_paste: self.sim(|sim| sim.bracketed),
        })
    }

    async fn input_mode(&self) -> Result<InputMode, IoError> {
        self.check("input_mode")?;
        Ok(InputMode {
            echo: false,
            canonical: self.sim(|sim| sim.canonical),
        })
    }

    async fn statuses(&self) -> Result<Vec<Status>, IoError> {
        self.check("statuses")?;
        Ok(self.sim(|sim| sim.statuses.clone()))
    }

    async fn rows(&self) -> Result<usize, IoError> {
        Ok(ROWS)
    }

    async fn dump(&self) -> Result<String, IoError> {
        self.check("dump")?;
        Ok(self.sim(|sim| sim.render()))
    }

    async fn paste(&self, text: &str) -> Result<(), IoError> {
        self.check("paste")?;
        self.sim(|sim| sim.apply_paste(text));
        Ok(())
    }

    async fn type_raw(&self, data: &str) -> Result<(), IoError> {
        self.check("type_raw")?;
        self.sim(|sim| {
            let presses = data.chars().filter(|c| *c == '\u{7f}').count();
            sim.log.push(format!("bs:{presses}"));
            if sim.folded {
                // One press removes a whole placeholder.
                sim.draft.clear();
                sim.folded = false;
                return;
            }
            for _ in 0..presses {
                sim.draft.pop();
            }
        });
        Ok(())
    }

    async fn key(&self, key: &str) -> Result<(), IoError> {
        self.sim(|sim| sim.log.push(key.into()));
        self.check(if matches!(key, "enter" | "alt+m") {
            "submit"
        } else {
            "key"
        })?;
        self.sim(|sim| sim.apply_key(key));
        Ok(())
    }
}
