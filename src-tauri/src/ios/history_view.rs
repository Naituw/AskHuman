//! What the phone sees of one recorded exchange (docs/specs/ios-session-history.md §5.3).
//!
//! A pure projection of a [`HistoryEntry`]: it keeps the Agent's message, the questions and what was
//! chosen or written to them, cuts every text to the limits of the wire, and turns everything that
//! lives on disk (attachments, saved images, reply files, notes) into a count. No path ever goes on
//! the wire (the same stance as the todos, docs/specs/ios-todos.md I6).
//!
//! The one exception to "a count" is the images (docs/specs/ios-history-pictures.md): [`with_pictures`]
//! adds a reference to each of them, with a name, a size, a thumbnail and an id that is a hash of where
//! the image sits in the exchange ([`picture_id`]) — never its path. What the Mac finds out about a file
//! goes through [`PictureProbe`], so the projection stays free of disk access.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::crypto;
use super::preview;
use super::views::{clean_session_title, mime_for};
use super::wire::{
    AssetRef, InlineAssetRef, InlineAssetStatus, RefView, SessionAttachmentAnnotation,
    SessionExchange, SessionNoteReply, SessionQuestion, SessionTextAnnotation, SessionTitleChange,
    HISTORY_INPUT_MAX_CHARS, HISTORY_MESSAGE_MAX_CHARS, HISTORY_OPTION_MAX_CHARS,
    HISTORY_PICTURES_MAX, HISTORY_QUESTION_MAX_CHARS, MAX_ASSET_BYTES, MAX_INLINE_ASSETS,
    SESSION_TITLE_HISTORY_MAX,
};
use crate::agents::title_history::{TitlePeriod, TitleSource};
use crate::history::{HistoryAnswer, HistoryEntry};

/// Cuts `text` to at most `max` characters; a cut text ends in `…` (which counts toward `max`).
fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// The titles of a session as the phone gets them (docs/specs/session-title-sync.md §7.5): oldest first, the
/// latest [`SESSION_TITLE_HISTORY_MAX`] of them, each worded like the title of a request ([`clean_session_title`]:
/// one line, cut at `SESSION_TITLE_MAX_CHARS`). A session that has had fewer than two titles has no history to
/// show, so it gets none.
pub fn title_changes(periods: &[TitlePeriod]) -> Vec<SessionTitleChange> {
    if periods.len() < 2 {
        return Vec::new();
    }
    let skipped = periods.len().saturating_sub(SESSION_TITLE_HISTORY_MAX);
    periods
        .iter()
        .skip(skipped)
        .filter_map(|period| {
            Some(SessionTitleChange {
                t: period.from_ms,
                title: clean_session_title(&period.title)?,
                src: match period.src {
                    TitleSource::Agent => "agent",
                    TitleSource::Manual => "manual",
                    TitleSource::Auto => "auto",
                    TitleSource::Backfill => "backfill",
                }
                .to_string(),
            })
        })
        .collect()
}

fn question_of(text: &str, answer: Option<&HistoryAnswer>) -> SessionQuestion {
    let mut question = SessionQuestion {
        text: clip(text, HISTORY_QUESTION_MAX_CHARS),
        selected: Vec::new(),
        input: None,
        images: 0,
        files: 0,
        pictures: Vec::new(),
    };
    if let Some(answer) = answer {
        question.selected = answer
            .selected_options
            .iter()
            .map(|option| clip(option, HISTORY_OPTION_MAX_CHARS))
            .collect();
        question.input = answer
            .user_input
            .as_deref()
            .filter(|input| !input.trim().is_empty())
            .map(|input| {
                let todo_plain = crate::todo_refs::flatten(input);
                let plain = crate::agent_refs::flatten(&todo_plain);
                clip(&plain, HISTORY_INPUT_MAX_CHARS)
            });
        question.images = answer.images.len() as u64;
        question.files = answer.files.len() as u64;
    }
    question
}

/// The exchange a phone shows for one history entry. Question `i` gets `answers[i]`; an automatic reply
/// records a single answer, which therefore lands on the first question.
pub fn exchange_of(entry: &HistoryEntry) -> SessionExchange {
    SessionExchange {
        id: entry.id.clone(),
        at: entry.timestamp_ms,
        asked_at: entry.asked_at_ms,
        channel: entry.channel.clone(),
        markdown: entry.is_markdown,
        // Inline refs are written out as plain words here; `keep_refs_for` restores the ones a peer opens.
        message: clip(
            &crate::agent_refs::flatten(&crate::todo_refs::flatten(&entry.message.text)),
            HISTORY_MESSAGE_MAX_CHARS,
        ),
        attachments: entry.message.files.len() as u64,
        pictures: Vec::new(),
        qs: entry
            .questions
            .iter()
            .enumerate()
            .map(|(index, question)| {
                let todo_plain = crate::todo_refs::flatten(&question.message);
                let plain = crate::agent_refs::flatten(&todo_plain);
                question_of(&plain, entry.answers.get(index))
            })
            .collect(),
        notes: entry.annotations.len() as u64,
        attachment_annotations: project_attachment_annotations(entry),
        r#async: entry.r#async,
        away_report: entry.away_report,
        note_reply: entry.note_reply.as_ref().map(|reply| {
            let todo_plain = crate::todo_refs::flatten(&reply.text);
            let plain = crate::agent_refs::flatten(&todo_plain);
            SessionNoteReply {
                delivery: reply.delivery,
                text: clip(&plain, HISTORY_INPUT_MAX_CHARS),
                attachments: reply.attachments.len() as u64,
                notes: reply.annotations.len() as u64,
            }
        }),
        inline_assets: Vec::new(),
        refs: Vec::new(),
    }
}

/// `text` cut to at most `max` characters like [`clip`], but never inside a `todo-ref` or `agent-ref`.
fn clip_whole(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut cut = super::message_refs::prefix_whole(text, max.saturating_sub(1)).to_string();
    cut.push('…');
    cut
}

fn flatten_plain_reply_fields(
    entry: &HistoryEntry,
    exchange: &mut SessionExchange,
    titles: &std::collections::HashMap<String, String>,
) {
    for (shown, answer) in exchange.qs.iter_mut().zip(&entry.answers) {
        if let Some(input) = answer
            .user_input
            .as_deref()
            .filter(|input| !input.trim().is_empty() && crate::agent_refs::may_contain(input))
        {
            let todo_plain = crate::todo_refs::flatten(input);
            let plain = crate::agent_refs::flatten_with(&todo_plain, |target| {
                titles.get(&target.key()).cloned()
            });
            shown.input = Some(clip(&plain, HISTORY_INPUT_MAX_CHARS));
        }
    }
    if let (Some(shown), Some(reply)) = (exchange.note_reply.as_mut(), entry.note_reply.as_ref()) {
        if crate::agent_refs::may_contain(&reply.text) {
            let todo_plain = crate::todo_refs::flatten(&reply.text);
            let plain = crate::agent_refs::flatten_with(&todo_plain, |target| {
                titles.get(&target.key()).cloned()
            });
            shown.text = clip(&plain, HISTORY_INPUT_MAX_CHARS);
        }
    }
}

fn append_reply_agent_texts<'a>(entry: &'a HistoryEntry, texts: &mut Vec<&'a str>) {
    for answer in &entry.answers {
        if let Some(input) = answer
            .user_input
            .as_deref()
            .filter(|s| crate::agent_refs::may_contain(s))
        {
            texts.push(input);
        }
    }
    if let Some(reply) = entry
        .note_reply
        .as_ref()
        .filter(|r| crate::agent_refs::may_contain(&r.text))
    {
        texts.push(reply.text.as_str());
    }
}

/// For a peer that opens `todo-ref` (`keep_todo`) and/or `agent-ref` (`keep_agent`): restores the
/// links it supports from `entry`, flattens the rest (with live titles for `agent-ref`), clips
/// without splitting any kept link, and populates `exchange.refs` with only the kept kinds.
/// Human replies (`qs[].input` and `note_reply.text`) are shown as plain text on mobile, so they
/// always stay flattened (upgrading `agent-ref`s to live titles when available).
pub fn keep_refs_for(
    entry: &HistoryEntry,
    exchange: &mut SessionExchange,
    keep_todo: bool,
    keep_agent: bool,
    resolve: impl FnOnce(&[&str]) -> Vec<RefView>,
) {
    let has_todo = std::iter::once(entry.message.text.as_str())
        .chain(entry.questions.iter().map(|q| q.message.as_str()))
        .any(crate::todo_refs::may_contain);
    let has_agent = std::iter::once(entry.message.text.as_str())
        .chain(entry.questions.iter().map(|q| q.message.as_str()))
        .any(crate::agent_refs::may_contain);
    let has_reply_agent = entry
        .answers
        .iter()
        .filter_map(|a| a.user_input.as_deref())
        .chain(entry.note_reply.iter().map(|r| r.text.as_str()))
        .any(crate::agent_refs::may_contain);
    let need_todo_restore = entry.is_markdown && keep_todo && has_todo;
    let need_agent_restore = entry.is_markdown && keep_agent && has_agent;
    let need_agent_live_flatten = (has_agent && !need_agent_restore) || has_reply_agent;
    if !need_todo_restore && !need_agent_restore && !need_agent_live_flatten {
        return;
    }

    if !need_agent_restore && (has_agent || has_reply_agent) {
        // Resolve live agent titles before flattening `agent-ref` links.
        let mut raw_texts: Vec<&str> = std::iter::once(entry.message.text.as_str())
            .chain(entry.questions.iter().map(|q| q.message.as_str()))
            .collect();
        if has_reply_agent {
            append_reply_agent_texts(entry, &mut raw_texts);
        }
        let mut resolved = resolve(&raw_texts);
        let titles = super::message_refs::agent_titles_from_refs(&resolved);
        let shape = |raw: &str, max: usize| -> String {
            let step1 = if need_todo_restore {
                std::borrow::Cow::Borrowed(raw)
            } else {
                crate::todo_refs::flatten(raw)
            };
            let step2 = crate::agent_refs::flatten_with(&step1, |target| {
                titles.get(&target.key()).cloned()
            });
            if need_todo_restore {
                clip_whole(&step2, max)
            } else {
                clip(&step2, max)
            }
        };
        exchange.message = shape(&entry.message.text, HISTORY_MESSAGE_MAX_CHARS);
        for (shown, question) in exchange.qs.iter_mut().zip(&entry.questions) {
            shown.text = shape(&question.message, HISTORY_QUESTION_MAX_CHARS);
        }
        if has_reply_agent {
            flatten_plain_reply_fields(entry, exchange, &titles);
        }
        if need_todo_restore {
            resolved.retain(|item| item.kind == "todo");
            exchange.refs = resolved;
            super::message_refs::prune_exchange_refs(exchange);
        }
        return;
    }

    // No agent-ref flattening needed on message/questions: shape & clip first so `resolve` only inspects links that fit.
    let shape = |raw: &str, max: usize| -> String {
        let shaped = if keep_todo {
            std::borrow::Cow::Borrowed(raw)
        } else {
            crate::todo_refs::flatten(raw)
        };
        clip_whole(&shaped, max)
    };
    exchange.message = shape(&entry.message.text, HISTORY_MESSAGE_MAX_CHARS);
    for (shown, question) in exchange.qs.iter_mut().zip(&entry.questions) {
        shown.text = shape(&question.message, HISTORY_QUESTION_MAX_CHARS);
    }
    let mut clipped_texts: Vec<&str> = std::iter::once(exchange.message.as_str())
        .chain(exchange.qs.iter().map(|q| q.text.as_str()))
        .collect();
    if has_reply_agent {
        append_reply_agent_texts(entry, &mut clipped_texts);
    }
    let mut resolved = resolve(&clipped_texts);
    if has_reply_agent {
        let titles = super::message_refs::agent_titles_from_refs(&resolved);
        flatten_plain_reply_fields(entry, exchange, &titles);
    }
    resolved.retain(|item| match item.kind.as_str() {
        "todo" => keep_todo,
        "agent" => keep_agent,
        _ => false,
    });
    exchange.refs = resolved;
    super::message_refs::prune_exchange_refs(exchange);
}

/// For a phone that opens the links to todos (`SessionHistoryGet::refs`): puts the links back into the texts of
/// an exchange that [`exchange_of`] wrote them out of, and says in `exchange.refs` how each linked todo stands
/// (`resolve` looks them up). A text is cut as before, but never inside a link. A plain-text record has no way to
/// show a link, so it stays written out.
#[cfg(test)]
pub fn keep_refs(
    entry: &HistoryEntry,
    exchange: &mut SessionExchange,
    resolve: impl FnOnce(&[&str]) -> Vec<RefView>,
) {
    keep_refs_for(entry, exchange, true, false, resolve);
}

// ---------------------------------------------------------------- pictures

/// Where a picture sits in an exchange. The slot, with the id of the exchange, is all that makes the id
/// of the picture, so it must never change for a recorded entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureSlot {
    /// The `index`-th file of the Agent's message (counting every file, not only the images).
    Message(usize),
    /// The `index`-th image of the answer to question number `question`.
    Reply { question: usize, index: usize },
}

impl PictureSlot {
    fn label(self) -> String {
        match self {
            Self::Message(index) => format!("m{index}"),
            Self::Reply { question, index } => format!("q{question}.{index}"),
        }
    }
}

/// The id a phone asks a picture for with `asset.get` (docs/specs/ios-history-pictures.md HP7): the 26
/// base32 characters every asset id has, here the first 16 bytes of a hash of the exchange and the slot.
/// The same exchange and slot always give the same id, so a thumbnail the phone already shows still
/// opens after the Mac restarted; and nothing about the path is in it.
pub fn picture_id(exchange_id: &str, slot: PictureSlot) -> String {
    let digest = Sha256::digest(
        format!("askhuman.history.picture\0{exchange_id}\0{}", slot.label()).as_bytes(),
    );
    crypto::base32_lower(&digest[..16])
}

/// One picture an entry holds: where it sits, where the file is and what the phone calls it.
struct Held<'a> {
    slot: PictureSlot,
    path: &'a str,
    name: String,
}

/// The name of a file on disk, for a picture that was recorded as a path only.
fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "image".to_string())
}

/// Projects `entry.attachment_annotations` onto path-free wire items for iOS history replay.
fn project_attachment_annotations(entry: &HistoryEntry) -> Vec<SessionAttachmentAnnotation> {
    use crate::annotations::{AttachmentAnnotationGroup, AttachmentAnnotationTarget, DiffSide};

    entry
        .attachment_annotations
        .iter()
        .filter_map(|group| {
            let target = match group {
                AttachmentAnnotationGroup::Text { target, .. }
                | AttachmentAnnotationGroup::Image { target, .. }
                | AttachmentAnnotationGroup::Html { target, .. } => target,
            };
            let (name, pid, block_index) = match target {
                AttachmentAnnotationTarget::Attachment {
                    index, path, name, ..
                } => {
                    let resolved_idx = (*index).or_else(|| {
                        path.as_deref()
                            .and_then(|p| entry.message.files.iter().position(|f| f.path == p))
                    });
                    let base = name
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .map(file_name)
                        .or_else(|| {
                            resolved_idx
                                .and_then(|i| entry.message.files.get(i))
                                .map(|f| file_name(&f.name))
                        })
                        .or_else(|| path.as_deref().map(file_name))
                        .unwrap_or_else(|| "attachment".to_string());
                    let pid = resolved_idx.map(|i| picture_id(&entry.id, PictureSlot::Message(i)));
                    (base, pid, None)
                }
                AttachmentAnnotationTarget::LinkedFile { path, name } => {
                    let base = name
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .map(file_name)
                        .unwrap_or_else(|| file_name(path));
                    (base, None, None)
                }
                AttachmentAnnotationTarget::ReplyImage {
                    question_index,
                    image_index,
                    filename,
                    ..
                } => {
                    let base = filename
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .map(file_name)
                        .unwrap_or_else(|| {
                            format!("reply-{}.png", image_index.map(|i| i + 1).unwrap_or(1))
                        });
                    let pid = image_index.map(|idx| {
                        picture_id(
                            &entry.id,
                            PictureSlot::Reply {
                                question: *question_index,
                                index: idx,
                            },
                        )
                    });
                    (base, pid, None)
                }
                AttachmentAnnotationTarget::InlineHtml { block_index, label } => {
                    let base = label
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| format!("inline-html-preview #{}", block_index + 1));
                    (base, None, Some(*block_index))
                }
            };
            match group {
                AttachmentAnnotationGroup::Text { entries, .. } => {
                    if entries.is_empty() {
                        return None;
                    }
                    let projected = entries
                        .iter()
                        .map(|e| {
                            let line = match (e.line_start, e.line_end) {
                                (Some(s), Some(end)) if end > s => Some(format!("L{s}-L{end}")),
                                (Some(s), _) => Some(format!("L{s}")),
                                _ => None,
                            };
                            let line = match (e.diff_side, line) {
                                (Some(DiffSide::Old), Some(l)) => Some(format!("old {l}")),
                                (Some(DiffSide::New), Some(l)) => Some(format!("new {l}")),
                                (_, l) => l,
                            };
                            let loc = match (e.heading.as_deref(), line) {
                                (Some(h), Some(l)) => Some(format!("{h}, {l}")),
                                (Some(h), None) => Some(h.to_string()),
                                (None, Some(l)) => Some(l),
                                (None, None) => None,
                            };
                            SessionTextAnnotation {
                                quote: clip(&e.quote, HISTORY_OPTION_MAX_CHARS),
                                note: clip(&e.note, HISTORY_INPUT_MAX_CHARS),
                                location: loc.map(|s| clip(&s, HISTORY_OPTION_MAX_CHARS)),
                            }
                        })
                        .collect();
                    Some(SessionAttachmentAnnotation {
                        kind: "text".into(),
                        name: clip(&name, HISTORY_OPTION_MAX_CHARS),
                        picture_id: None,
                        block_index: None,
                        viewport: None,
                        entries: projected,
                        marks: Vec::new(),
                        html_entries: Vec::new(),
                    })
                }
                AttachmentAnnotationGroup::Image { marks, .. } => {
                    if marks.is_empty() {
                        return None;
                    }
                    let clipped_marks = marks
                        .iter()
                        .map(|m| crate::annotations::ImageMark {
                            number: m.number,
                            geometry: m.geometry.clone(),
                            note: m.note.as_deref().map(|n| clip(n, HISTORY_INPUT_MAX_CHARS)),
                        })
                        .collect();
                    Some(SessionAttachmentAnnotation {
                        kind: "image".into(),
                        name: clip(&name, HISTORY_OPTION_MAX_CHARS),
                        picture_id: pid,
                        block_index: None,
                        viewport: None,
                        entries: Vec::new(),
                        marks: clipped_marks,
                        html_entries: Vec::new(),
                    })
                }
                AttachmentAnnotationGroup::Html {
                    viewport, entries, ..
                } => {
                    if entries.is_empty() {
                        return None;
                    }
                    let clipped = entries
                        .iter()
                        .map(|e| {
                            let payload = match &e.payload {
                                crate::annotations::HtmlAnnotationKind::Element {
                                    label,
                                    selector,
                                    html_snippet,
                                    bbox,
                                } => crate::annotations::HtmlAnnotationKind::Element {
                                    label: clip(label, HISTORY_OPTION_MAX_CHARS),
                                    selector: clip(selector, HISTORY_OPTION_MAX_CHARS),
                                    html_snippet: html_snippet
                                        .as_deref()
                                        .map(|s| clip(s, HISTORY_OPTION_MAX_CHARS)),
                                    bbox: *bbox,
                                },
                                crate::annotations::HtmlAnnotationKind::Area {
                                    bbox,
                                    container,
                                    elements,
                                    total_elements,
                                } => crate::annotations::HtmlAnnotationKind::Area {
                                    bbox: *bbox,
                                    container: container
                                        .as_deref()
                                        .map(|s| clip(s, HISTORY_OPTION_MAX_CHARS)),
                                    elements: elements
                                        .iter()
                                        .map(|el| crate::annotations::HtmlAreaElement {
                                            label: clip(&el.label, HISTORY_OPTION_MAX_CHARS),
                                            selector: clip(&el.selector, HISTORY_OPTION_MAX_CHARS),
                                        })
                                        .collect(),
                                    total_elements: *total_elements,
                                },
                                crate::annotations::HtmlAnnotationKind::Text {
                                    quote,
                                    prefix,
                                    suffix,
                                    label,
                                    selector,
                                    bbox,
                                } => crate::annotations::HtmlAnnotationKind::Text {
                                    quote: clip(quote, HISTORY_OPTION_MAX_CHARS),
                                    prefix: prefix.clone(),
                                    suffix: suffix.clone(),
                                    label: clip(label, HISTORY_OPTION_MAX_CHARS),
                                    selector: clip(selector, HISTORY_OPTION_MAX_CHARS),
                                    bbox: *bbox,
                                },
                            };
                            crate::annotations::HtmlAnnotationEntry {
                                number: e.number,
                                payload,
                                note: e.note.as_deref().map(|n| clip(n, HISTORY_INPUT_MAX_CHARS)),
                            }
                        })
                        .collect();
                    Some(SessionAttachmentAnnotation {
                        kind: "html".into(),
                        name: clip(&name, HISTORY_OPTION_MAX_CHARS),
                        picture_id: None,
                        block_index,
                        viewport: *viewport,
                        entries: Vec::new(),
                        marks: Vec::new(),
                        html_entries: clipped,
                    })
                }
            }
        })
        .collect()
}

/// The images among the files of the Agent's message, in the order they were attached, at most
/// `HISTORY_PICTURES_MAX`. This is the only place that decides which files are pictures, for both the
/// projection and the lookup by id.
fn message_pictures(entry: &HistoryEntry) -> Vec<Held<'_>> {
    entry
        .message
        .files
        .iter()
        .enumerate()
        .filter(|(_, file)| file.is_image)
        .take(HISTORY_PICTURES_MAX)
        .map(|(index, file)| Held {
            slot: PictureSlot::Message(index),
            path: &file.path,
            name: file.name.clone(),
        })
        .collect()
}

/// The images the user attached to the answer of question `question`, at most `HISTORY_PICTURES_MAX`.
/// Question `i` has `answers[i]`, as in [`exchange_of`].
fn reply_pictures(entry: &HistoryEntry, question: usize) -> Vec<Held<'_>> {
    let Some(answer) = entry.answers.get(question) else {
        return Vec::new();
    };
    answer
        .images
        .iter()
        .enumerate()
        .take(HISTORY_PICTURES_MAX)
        .map(|(index, path)| Held {
            slot: PictureSlot::Reply { question, index },
            path,
            name: file_name(path),
        })
        .collect()
}

/// What the Mac finds out about a picture file when it describes the picture to a phone.
pub trait PictureProbe {
    /// The size of the file in bytes, or `None` when it is not there any more (or is not a regular file).
    fn size(&self, path: &Path) -> Option<u64>;
    /// A small JPEG of it, or `None` when it cannot be decoded. Only asked for files within the limit of
    /// what a phone may download.
    fn thumbnail(&self, path: &Path) -> Option<Vec<u8>>;
}

/// The reference to one picture, as far as the probe can tell.
fn picture_ref(entry: &HistoryEntry, held: &Held<'_>, probe: &dyn PictureProbe) -> AssetRef {
    let path = Path::new(held.path);
    let mut reference = AssetRef {
        asset_id: picture_id(&entry.id, held.slot),
        name: held.name.clone(),
        size: 0,
        mime: mime_for(&held.name).to_string(),
        is_image: true,
        thumb: None,
        too_large: false,
        gone: false,
        preview: false,
        project_file_links: false,
        // The file of a picture is read as it is when a phone asks for it, so there is no hash to remember
        // (docs/specs/ios-attachment-traffic.md AT13).
        sha256: None,
    };
    match probe.size(path) {
        None => reference.gone = true,
        Some(size) => {
            reference.size = size;
            reference.too_large = size > MAX_ASSET_BYTES;
            if !reference.too_large {
                reference.thumb = probe.thumbnail(path).map(|bytes| crypto::b64u(&bytes));
                reference.preview = preview::eligible(&held.name, size);
            }
        }
    }
    reference
}

/// [`exchange_of`] with the pictures: a reference to each image of the message and of every answer
/// (docs/specs/ios-history-pictures.md §5). The counts stay what they were, so a phone can tell how many
/// files and images there are besides the pictures it shows.
pub fn exchange_with_pictures(entry: &HistoryEntry, probe: &dyn PictureProbe) -> SessionExchange {
    let mut exchange = exchange_of(entry);
    exchange.pictures = message_pictures(entry)
        .iter()
        .map(|held| picture_ref(entry, held, probe))
        .collect();
    for (question, projected) in exchange.qs.iter_mut().enumerate() {
        projected.pictures = reply_pictures(entry, question)
            .iter()
            .map(|held| picture_ref(entry, held, probe))
            .collect();
    }
    exchange
}

/// Where a picture's file is and what it is called: what the Mac needs to serve it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PictureLocation {
    pub path: PathBuf,
    pub name: String,
}

/// Deterministic 26-char base32 asset id for an inline Markdown reference in a recorded exchange.
pub fn inline_asset_id(exchange_id: &str, primary_ref_key: &str) -> String {
    let digest = Sha256::digest(
        format!("askhuman.history.inline\0{exchange_id}\0{primary_ref_key}").as_bytes(),
    );
    crypto::base32_lower(&digest[..16])
}

fn entry_inline_targets(entry: &HistoryEntry) -> Vec<crate::inline_links::ResolvedInlineTarget> {
    if !entry.is_markdown {
        return Vec::new();
    }
    let mut texts: Vec<&str> = Vec::with_capacity(1 + entry.questions.len());
    texts.push(entry.message.text.as_str());
    for q in &entry.questions {
        texts.push(q.message.as_str());
    }
    let base_dir = (!entry.project.trim().is_empty()).then(|| Path::new(entry.project.as_str()));
    crate::inline_links::resolve_inline_targets(
        &texts,
        base_dir,
        MAX_INLINE_ASSETS,
        MAX_ASSET_BYTES,
    )
}

/// Populates `exchange.inline_assets` for a recorded exchange using `probe` for file sizes and thumbnails.
pub fn populate_inline_assets(
    entry: &HistoryEntry,
    exchange: &mut SessionExchange,
    probe: &dyn PictureProbe,
) {
    let targets = entry_inline_targets(entry);
    let mut out = Vec::with_capacity(targets.len());
    for target in targets {
        let Some(primary_key) = target.ref_keys.first() else {
            continue;
        };
        if target.status != InlineAssetStatus::File {
            out.push(InlineAssetRef {
                ref_keys: target.ref_keys,
                status: target.status,
                asset: None,
                name: Some(target.name),
            });
            continue;
        }
        let Some(path) = target.path else {
            continue;
        };
        let asset_id = inline_asset_id(&entry.id, primary_key);
        let mut reference = AssetRef {
            asset_id,
            name: target.name.clone(),
            size: 0,
            mime: mime_for(&target.name).to_string(),
            is_image: target.is_image,
            thumb: None,
            too_large: false,
            gone: false,
            preview: false,
            project_file_links: false,
            sha256: None,
        };
        match probe.size(&path) {
            None => reference.gone = true,
            Some(size) => {
                reference.size = size;
                reference.too_large = size > MAX_ASSET_BYTES;
                if !reference.too_large && target.is_image {
                    reference.thumb = probe.thumbnail(&path).map(|bytes| crypto::b64u(&bytes));
                    reference.preview = preview::eligible(&target.name, size);
                }
            }
        }
        out.push(InlineAssetRef {
            ref_keys: target.ref_keys,
            status: InlineAssetStatus::File,
            asset: Some(reference),
            name: None,
        });
    }
    exchange.inline_assets = out;
}

/// Finds an inline asset previously handed out by [`populate_inline_assets`] for one of `entries`.
pub fn find_inline_asset<'a>(
    entries: impl IntoIterator<Item = &'a HistoryEntry>,
    asset_id: &str,
) -> Option<PictureLocation> {
    for entry in entries {
        for target in entry_inline_targets(entry) {
            if target.status != InlineAssetStatus::File {
                continue;
            }
            let Some(primary_key) = target.ref_keys.first() else {
                continue;
            };
            if inline_asset_id(&entry.id, primary_key) == asset_id {
                if let Some(path) = target.path {
                    return Some(PictureLocation {
                        path,
                        name: target.name,
                    });
                }
            }
        }
    }
    None
}

/// The picture of one of `entries` that [`picture_id`] gave `asset_id`, if there is one. It only finds
/// what [`exchange_with_pictures`] hands out, so an id that was never given out is not found.
pub fn find_picture<'a>(
    entries: impl IntoIterator<Item = &'a HistoryEntry>,
    asset_id: &str,
) -> Option<PictureLocation> {
    for entry in entries {
        let replies =
            (0..entry.questions.len()).flat_map(|question| reply_pictures(entry, question));
        for held in message_pictures(entry).into_iter().chain(replies) {
            if picture_id(&entry.id, held.slot) == asset_id {
                return Some(PictureLocation {
                    path: PathBuf::from(held.path),
                    name: held.name,
                });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotations::UserAnnotation;
    use crate::ios::wire::SESSION_TITLE_MAX_CHARS;
    use crate::models::{ChannelAction, FileAttachment, MessagePrompt, OptionItem, Question};

    fn entry() -> HistoryEntry {
        HistoryEntry {
            winner_device: None,
            device_name: None,
            platform: None,
            id: "req-1".into(),
            timestamp_ms: 1_700_000_000_123,
            asked_at_ms: None,
            project: "/work/app".into(),
            source: "Codex".into(),
            agent_kind: Some("codex".into()),
            agent_session_id: Some("s1".into()),
            session_title: None,
            mcp_instance_id: None,
            channel: "popup".into(),
            action: ChannelAction::Send,
            is_markdown: true,
            message: MessagePrompt::new("Plan ready".into(), Vec::new()),
            questions: vec![
                Question::new(
                    "Which database?".into(),
                    vec![
                        OptionItem::new("Postgres", true),
                        OptionItem::new("SQLite", false),
                    ],
                ),
                Question::new("Anything else?".into(), Vec::new()),
            ],
            answers: vec![
                HistoryAnswer {
                    selected_options: vec!["Postgres".into()],
                    ..Default::default()
                },
                HistoryAnswer {
                    user_input: Some("Keep the migration reversible".into()),
                    ..Default::default()
                },
            ],
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            draft: None,
            r#async: false,
            note_id: None,
            away_report: false,
            note_reply: None,
            remote: None,
        }
    }

    #[test]
    fn an_exchange_keeps_the_questions_and_only_what_was_chosen_or_written() {
        let mut recorded = entry();
        recorded.asked_at_ms = Some(1_700_000_000_000);
        let exchange = exchange_of(&recorded);
        assert_eq!(exchange.id, "req-1");
        assert_eq!(exchange.at, 1_700_000_000_123);
        assert_eq!(exchange.asked_at, Some(1_700_000_000_000));
        assert_eq!(exchange.channel, "popup");
        assert!(exchange.markdown);
        assert_eq!(exchange.message, "Plan ready");
        assert_eq!(exchange.qs.len(), 2);
        assert_eq!(exchange.qs[0].text, "Which database?");
        // The option that was not chosen does not travel.
        assert_eq!(exchange.qs[0].selected, ["Postgres"]);
        assert_eq!(exchange.qs[0].input, None);
        assert_eq!(exchange.qs[1].selected, Vec::<String>::new());
        assert_eq!(
            exchange.qs[1].input.as_deref(),
            Some("Keep the migration reversible")
        );
        assert_eq!((exchange.attachments, exchange.notes), (0, 0));
    }

    #[test]
    fn files_images_and_notes_become_counts_and_no_path_travels() {
        let mut recorded = entry();
        recorded.message.files = vec![FileAttachment {
            path: "/Users/me/secret/plan.pdf".into(),
            name: "plan.pdf".into(),
            size: 10,
            is_image: false,
        }];
        recorded.answers[0].images = vec!["/tmp/a.png".into(), "/tmp/b.png".into()];
        recorded.answers[0].files = vec!["/Users/me/notes.txt".into()];
        recorded.annotations = vec![UserAnnotation {
            quote: "a passage".into(),
            note: "why?".into(),
        }];

        let exchange = exchange_of(&recorded);
        assert_eq!(exchange.attachments, 1);
        assert_eq!((exchange.qs[0].images, exchange.qs[0].files), (2, 1));
        assert_eq!(exchange.notes, 1);

        let json = serde_json::to_string(&exchange).unwrap();
        for leaked in [
            "/Users",
            "/tmp",
            "plan.pdf",
            "notes.txt",
            "a passage",
            "why?",
        ] {
            assert!(!json.contains(leaked), "{leaked} is on the wire");
        }
    }

    #[test]
    fn away_report_exchange_keeps_only_the_mark_of_a_report() {
        let mut note = entry();
        note.r#async = true;
        let ordinary = serde_json::to_value(exchange_of(&note)).unwrap();
        assert_eq!(ordinary["async"], true);
        assert!(ordinary.get("awayReport").is_none());
        let read: SessionExchange = serde_json::from_value(ordinary).unwrap();
        assert!(!read.away_report);

        note.away_report = true;
        let marked = serde_json::to_value(exchange_of(&note)).unwrap();
        assert_eq!(marked["awayReport"], true);
        let read: SessionExchange = serde_json::from_value(marked).unwrap();
        assert!(read.away_report);
    }

    #[test]
    fn a_note_keeps_its_reply_as_words_and_counts() {
        use crate::history::{NoteDelivery, NoteReply};

        let mut note = entry();
        note.r#async = true;
        let received = exchange_of(&note);
        assert!(received.r#async && received.note_reply.is_none());
        assert!(!exchange_of(&entry()).r#async);

        note.note_reply = Some(NoteReply {
            delivery: NoteDelivery::Wake,
            text: "语".repeat(HISTORY_INPUT_MAX_CHARS + 3),
            attachments: vec![
                FileAttachment {
                    path: "/Users/me/secret/log.txt".into(),
                    name: "log.txt".into(),
                    size: 3,
                    is_image: false,
                },
                FileAttachment {
                    path: "/tmp/shot.png".into(),
                    name: "shot.png".into(),
                    size: 4,
                    is_image: true,
                },
            ],
            annotations: vec![UserAnnotation {
                quote: "a passage".into(),
                note: "why?".into(),
            }],
        });
        let exchange = exchange_of(&note);
        let reply = exchange.note_reply.as_ref().unwrap();
        assert_eq!(reply.delivery, NoteDelivery::Wake);
        assert_eq!(reply.text.chars().count(), HISTORY_INPUT_MAX_CHARS);
        assert!(reply.text.ends_with('…'));
        assert_eq!((reply.attachments, reply.notes), (2, 1));

        let json = serde_json::to_string(&exchange).unwrap();
        for leaked in ["/Users", "/tmp", "log.txt", "shot.png", "a passage", "why?"] {
            assert!(!json.contains(leaked), "{leaked} is on the wire");
        }
    }

    #[test]
    fn references_to_todos_are_written_out_for_the_phone() {
        let link = "[Fix login](askhuman://todo/a1b2c3d4-0000-4000-8000-000000000001)";
        let mut recorded = entry();
        recorded.message.text = format!("About {link}");
        recorded.questions[0].message = format!("Start {link}?");
        let exchange = exchange_of(&recorded);
        assert_eq!(exchange.message, "About 📌 Fix login (#a1b2c3d4)");
        assert_eq!(exchange.qs[0].text, "Start 📌 Fix login (#a1b2c3d4)?");
    }

    const LINK_ID: &str = "a1b2c3d4-0000-4000-8000-000000000001";

    fn pending_ref() -> RefView {
        RefView::todo(LINK_ID, "pending", None)
    }

    #[test]
    fn a_phone_that_opens_links_gets_them_back_with_the_state_of_each_todo() {
        let link = crate::todo_refs::link("Fix login", LINK_ID);
        let mut recorded = entry();
        recorded.message.text = format!("About {link}");
        recorded.questions[0].message = format!("Start {link}?");
        let mut exchange = exchange_of(&recorded);
        assert!(exchange.refs.is_empty());
        let asked = std::cell::RefCell::new(Vec::new());
        keep_refs(&recorded, &mut exchange, |texts| {
            asked
                .borrow_mut()
                .extend(texts.iter().map(|text| text.to_string()));
            vec![pending_ref()]
        });
        assert_eq!(exchange.message, format!("About {link}"));
        assert_eq!(exchange.qs[0].text, format!("Start {link}?"));
        assert_eq!(exchange.refs, [pending_ref()]);
        assert_eq!(
            asked.into_inner(),
            [
                format!("About {link}"),
                format!("Start {link}?"),
                "Anything else?".to_string()
            ],
            "the texts as they are sent"
        );
    }

    #[test]
    fn a_record_without_a_link_is_left_as_it_was_and_asks_about_no_todo() {
        let recorded = entry();
        let mut exchange = exchange_of(&recorded);
        let before = exchange.clone();
        keep_refs(&recorded, &mut exchange, |_| {
            panic!("there is no todo to ask about")
        });
        assert_eq!(exchange, before);
    }

    #[test]
    fn a_plain_text_record_stays_written_out_whatever_the_phone_opens() {
        let link = crate::todo_refs::link("Fix login", LINK_ID);
        let mut recorded = entry();
        recorded.is_markdown = false;
        recorded.message.text = format!("About {link}");
        let mut exchange = exchange_of(&recorded);
        keep_refs(&recorded, &mut exchange, |_| {
            panic!("a plain text shows no chip")
        });
        assert_eq!(exchange.message, "About 📌 Fix login (#a1b2c3d4)");
        assert!(exchange.refs.is_empty());
    }

    #[test]
    fn a_long_text_with_links_is_cut_to_the_limit_but_never_inside_a_link() {
        let link = crate::todo_refs::link("Fix login", LINK_ID);
        let mut recorded = entry();
        // The link starts a few characters before the cut, so the cut would land inside it.
        let head = HISTORY_MESSAGE_MAX_CHARS - 1 - 10;
        recorded.message.text = format!("{}{link}{}", "m".repeat(head), "z".repeat(500));
        let mut exchange = exchange_of(&recorded);
        let kept = std::cell::RefCell::new(Vec::new());
        keep_refs(&recorded, &mut exchange, |texts| {
            kept.borrow_mut()
                .extend(texts.iter().map(|t| t.to_string()));
            Vec::new()
        });
        assert_eq!(exchange.message, format!("{}…", "m".repeat(head)));
        assert!(exchange.message.chars().count() <= HISTORY_MESSAGE_MAX_CHARS);
        assert!(
            !kept.into_inner()[0].contains("askhuman://"),
            "the link that did not fit is left out whole"
        );
    }

    #[test]
    fn history_refs_gate_todo_and_agent_refs_independently() {
        let todo_link = crate::todo_refs::link("Fix login", LINK_ID);
        let agent_link = "[Stale](askhuman://agent/codex:0195a1b2-3c4d-7e8f)";
        let agent_ref = RefView {
            kind: "agent".into(),
            id: "codex:0195a1b2-3c4d-7e8f".into(),
            state: "ended".into(),
            project: None,
            resolved_id: Some("codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b".into()),
            agent_kind: Some("codex".into()),
            title: Some("Fix login test".into()),
            ambiguous: false,
        };
        let mut recorded = entry();
        recorded.message.text = format!("Check {todo_link} and {agent_link}");

        // Peer with todo refs only: keeps todo-ref, flattens agent-ref with live title.
        let mut todo_only = exchange_of(&recorded);
        keep_refs_for(&recorded, &mut todo_only, true, false, |_| {
            vec![pending_ref(), agent_ref.clone()]
        });
        assert!(todo_only.message.contains("askhuman://todo/"));
        assert!(!todo_only.message.contains("askhuman://agent/"));
        assert!(todo_only.message.contains("[Codex] Fix login test"));
        assert_eq!(todo_only.refs, [pending_ref()]);

        // Peer with both todo + agent refs: keeps both links and sidecars.
        let mut both = exchange_of(&recorded);
        keep_refs_for(&recorded, &mut both, true, true, |_| {
            vec![pending_ref(), agent_ref.clone()]
        });
        assert!(both.message.contains("askhuman://todo/"));
        assert!(both
            .message
            .contains("askhuman://agent/codex:0195a1b2-3c4d-7e8f"));
        assert_eq!(both.refs, [pending_ref(), agent_ref.clone()]);

        // Peer with neither: flattens both (with live agent title) and keeps refs empty.
        let mut neither = exchange_of(&recorded);
        keep_refs_for(&recorded, &mut neither, false, false, |_| {
            vec![pending_ref(), agent_ref]
        });
        assert_eq!(
            neither.message,
            "Check 📌 Fix login (#a1b2c3d4) and [Codex] Fix login test"
        );
        assert!(neither.refs.is_empty());
    }

    #[test]
    fn history_human_replies_always_flatten_todo_and_agent_refs() {
        let todo_link = crate::todo_refs::link("Fix login", LINK_ID);
        let agent_link = "[Old](askhuman://agent/codex:0195a1b2-3c4d-7e8f)";
        let agent_ref = RefView {
            kind: "agent".into(),
            id: "codex:0195a1b2-3c4d-7e8f".into(),
            state: "working".into(),
            project: None,
            resolved_id: Some("codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b".into()),
            agent_kind: Some("codex".into()),
            title: Some("Fresh Codex Title".into()),
            ambiguous: false,
        };
        let mut recorded = entry();
        recorded.answers[0].user_input = Some(format!("Pick {todo_link} and ask {agent_link}"));
        recorded.note_reply = Some(crate::history::NoteReply {
            delivery: crate::history::NoteDelivery::Interject,
            text: format!("See {agent_link} for {todo_link}"),
            attachments: Vec::new(),
            annotations: Vec::new(),
        });

        // Base `exchange_of` flattens replies without needing live resolution.
        let plain = exchange_of(&recorded);
        let q_input = plain.qs[0].input.as_deref().unwrap();
        let note_text = plain.note_reply.as_ref().unwrap().text.as_str();
        assert!(!q_input.contains("askhuman://"), "{q_input}");
        assert!(!note_text.contains("askhuman://"), "{note_text}");
        assert!(q_input.contains("📌 Fix login (#a1b2c3d4)"), "{q_input}");
        assert!(q_input.contains("[Codex] Old"), "{q_input}");
        assert!(note_text.contains("[Codex] Old"), "{note_text}");

        // Even when the peer supports chips (`keep_todo=true, keep_agent=true`), plain-text replies
        // stay flattened (upgraded with live agent titles) and emit no unused sidecar entries.
        let mut kept = exchange_of(&recorded);
        keep_refs_for(
            &recorded,
            &mut kept,
            true,
            true,
            |_| vec![agent_ref.clone()],
        );
        let q_input_live = kept.qs[0].input.as_deref().unwrap();
        let note_text_live = kept.note_reply.as_ref().unwrap().text.as_str();
        assert!(!q_input_live.contains("askhuman://"), "{q_input_live}");
        assert!(!note_text_live.contains("askhuman://"), "{note_text_live}");
        assert!(
            q_input_live.contains("[Codex] Fresh Codex Title"),
            "{q_input_live}"
        );
        assert!(
            note_text_live.contains("[Codex] Fresh Codex Title"),
            "{note_text_live}"
        );
        assert!(
            kept.refs.is_empty(),
            "reply-only refs must not leak into exchange.refs"
        );
    }

    #[test]
    fn long_texts_are_cut_to_the_limits_and_end_in_an_ellipsis() {
        let mut recorded = entry();
        recorded.message.text = "m".repeat(HISTORY_MESSAGE_MAX_CHARS + 50);
        recorded.questions[0].message = "q".repeat(HISTORY_QUESTION_MAX_CHARS + 1);
        recorded.answers[0].selected_options = vec!["o".repeat(HISTORY_OPTION_MAX_CHARS * 2)];
        recorded.answers[1].user_input = Some("语".repeat(HISTORY_INPUT_MAX_CHARS + 7));

        let exchange = exchange_of(&recorded);
        let count = |text: &str| text.chars().count();
        assert_eq!(count(&exchange.message), HISTORY_MESSAGE_MAX_CHARS);
        assert!(exchange.message.ends_with('…'));
        assert_eq!(count(&exchange.qs[0].text), HISTORY_QUESTION_MAX_CHARS);
        assert!(exchange.qs[0].text.ends_with('…'));
        assert_eq!(count(&exchange.qs[0].selected[0]), HISTORY_OPTION_MAX_CHARS);
        let input = exchange.qs[1].input.as_deref().unwrap();
        assert_eq!(count(input), HISTORY_INPUT_MAX_CHARS);
        assert!(input.ends_with('…'));

        // Texts at the limit are left alone.
        recorded.message.text = "m".repeat(HISTORY_MESSAGE_MAX_CHARS);
        let exact = exchange_of(&recorded);
        assert_eq!(count(&exact.message), HISTORY_MESSAGE_MAX_CHARS);
        assert!(!exact.message.ends_with('…'));
    }

    #[test]
    fn an_automatic_reply_answers_the_first_question_only() {
        let mut recorded = entry();
        recorded.channel = "away".into();
        recorded.answers = vec![HistoryAnswer {
            user_input: Some("Decide for me, I am away.".into()),
            ..Default::default()
        }];
        let exchange = exchange_of(&recorded);
        assert_eq!(exchange.channel, "away");
        assert_eq!(
            exchange.qs[0].input.as_deref(),
            Some("Decide for me, I am away.")
        );
        assert_eq!(exchange.qs[1].input, None);
        assert!(exchange.qs[1].selected.is_empty());
    }

    #[test]
    fn a_blank_answer_and_a_missing_answer_read_as_not_answered() {
        let mut recorded = entry();
        recorded.answers = vec![HistoryAnswer {
            user_input: Some("  \n ".into()),
            ..Default::default()
        }];
        let exchange = exchange_of(&recorded);
        assert_eq!(exchange.qs[0].input, None);
        assert_eq!(exchange.qs[1].input, None);

        // More answers than questions cannot index past the questions.
        let mut extra = entry();
        extra.answers.push(HistoryAnswer {
            user_input: Some("stray".into()),
            ..Default::default()
        });
        assert_eq!(exchange_of(&extra).qs.len(), 2);
    }

    #[test]
    fn a_message_less_ask_has_an_empty_message_and_its_question() {
        let mut recorded = entry();
        recorded.message.text = String::new();
        recorded.questions.truncate(1);
        let exchange = exchange_of(&recorded);
        assert_eq!(exchange.message, "");
        assert_eq!(exchange.qs.len(), 1);
    }

    // ------------------------------------------------------------ pictures

    use std::cell::RefCell;
    use std::collections::HashMap;

    /// A probe that knows a few files by path: their size and, for some, a thumbnail. It records the
    /// files it was asked a thumbnail of.
    #[derive(Default)]
    struct Probe {
        sizes: HashMap<String, u64>,
        thumbs: HashMap<String, Vec<u8>>,
        asked: RefCell<Vec<String>>,
    }

    impl Probe {
        fn with(mut self, path: &str, size: u64, thumb: Option<&[u8]>) -> Self {
            self.sizes.insert(path.into(), size);
            if let Some(bytes) = thumb {
                self.thumbs.insert(path.into(), bytes.to_vec());
            }
            self
        }
    }

    impl PictureProbe for Probe {
        fn size(&self, path: &Path) -> Option<u64> {
            self.sizes.get(path.to_str().unwrap()).copied()
        }
        fn thumbnail(&self, path: &Path) -> Option<Vec<u8>> {
            let key = path.to_str().unwrap().to_string();
            self.asked.borrow_mut().push(key.clone());
            self.thumbs.get(&key).cloned()
        }
    }

    fn attachment(path: &str, name: &str, is_image: bool) -> crate::models::FileAttachment {
        crate::models::FileAttachment {
            path: path.into(),
            name: name.into(),
            size: 1,
            is_image,
        }
    }

    /// An entry with pictures: two images and a PDF on the message (the PDF in the middle), two reply
    /// images on the first question, none on the second.
    fn entry_with_pictures() -> HistoryEntry {
        let mut recorded = entry();
        recorded.message.files = vec![
            attachment("/work/a.png", "a.png", true),
            attachment("/work/plan.pdf", "plan.pdf", false),
            attachment("/work/b.jpg", "b.jpg", true),
        ];
        recorded.answers[0].images =
            vec!["/tmp/askhuman/r/q0/one.png".into(), "/tmp/two.heic".into()];
        recorded
    }

    #[test]
    fn a_picture_id_is_a_stable_asset_id_that_differs_by_exchange_and_slot() {
        // Pinned: the phone keeps showing thumbnails across a restart of the Mac, so the ids may never change.
        assert_eq!(
            picture_id("req-1", PictureSlot::Message(0)),
            "bymlf6obzcgrlotgyepjdpjlxi"
        );
        assert_eq!(
            picture_id("req-1", PictureSlot::Message(3)),
            "hinmutsyspw5lssot23dm3holu"
        );
        assert_eq!(
            picture_id(
                "req-1",
                PictureSlot::Reply {
                    question: 1,
                    index: 2
                }
            ),
            "bldf7zxddersvmitjazfe2rvo4"
        );
        assert_eq!(
            picture_id("other", PictureSlot::Message(0)),
            "qx6rerw4nctgc3tt2u67hsr5au"
        );
        for id in [
            picture_id("req-1", PictureSlot::Message(0)),
            picture_id(
                "x",
                PictureSlot::Reply {
                    question: 0,
                    index: 0,
                },
            ),
        ] {
            assert!(crypto::is_valid_id(&id), "{id}");
        }
        // The slots do not collide: message file 1 and the first reply image are different pictures.
        assert_ne!(
            picture_id("req-1", PictureSlot::Message(1)),
            picture_id(
                "req-1",
                PictureSlot::Reply {
                    question: 0,
                    index: 1
                }
            )
        );
    }

    #[test]
    fn the_images_of_the_message_and_of_the_answers_become_references_in_order() {
        let probe = Probe::default()
            .with("/work/a.png", 344_000, Some(b"thumb-a"))
            .with("/work/b.jpg", 20_000, None)
            .with("/tmp/askhuman/r/q0/one.png", 9_000, Some(b"thumb-one"))
            .with("/tmp/two.heic", 5_000, None);
        let recorded = entry_with_pictures();
        let exchange = exchange_with_pictures(&recorded, &probe);

        // The counts are what exchange_of says: three files, two reply images.
        assert_eq!(exchange.attachments, 3);
        assert_eq!(exchange.qs[0].images, 2);

        let names: Vec<_> = exchange.pictures.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["a.png", "b.jpg"], "the PDF is only counted");
        let first = &exchange.pictures[0];
        assert_eq!(first.asset_id, picture_id("req-1", PictureSlot::Message(0)));
        assert_eq!(
            exchange.pictures[1].asset_id,
            picture_id("req-1", PictureSlot::Message(2)),
            "the slot counts every file, not only the images"
        );
        assert_eq!((first.size, first.mime.as_str()), (344_000, "image/png"));
        assert!(first.is_image && !first.too_large && !first.gone);
        assert_eq!(
            crypto::b64u_decode(first.thumb.as_deref().unwrap()).unwrap(),
            b"thumb-a"
        );
        assert!(
            exchange.pictures[1].thumb.is_none(),
            "an undecodable picture has none"
        );

        // The reply images come with the name of the file, on the question they were attached to.
        let replies: Vec<_> = exchange.qs[0]
            .pictures
            .iter()
            .map(|p| (p.name.as_str(), p.mime.as_str()))
            .collect();
        assert_eq!(
            replies,
            [("one.png", "image/png"), ("two.heic", "image/heic")]
        );
        assert_eq!(
            exchange.qs[0].pictures[1].asset_id,
            picture_id(
                "req-1",
                PictureSlot::Reply {
                    question: 0,
                    index: 1
                }
            )
        );
        assert!(exchange.qs[1].pictures.is_empty());
    }

    #[test]
    fn a_picture_whose_file_is_gone_is_marked_and_a_huge_one_has_no_thumbnail() {
        let mut recorded = entry_with_pictures();
        recorded.message.files = vec![
            attachment("/work/gone.png", "gone.png", true),
            attachment("/work/huge.png", "huge.png", true),
            attachment("/work/ok.png", "ok.png", true),
        ];
        let probe = Probe::default()
            .with("/work/huge.png", MAX_ASSET_BYTES + 1, Some(b"never"))
            .with("/work/ok.png", MAX_ASSET_BYTES, Some(b"ok"));
        let exchange = exchange_with_pictures(&recorded, &probe);

        let gone = &exchange.pictures[0];
        assert!(gone.gone);
        assert_eq!((gone.size, gone.thumb.as_deref()), (0, None));
        assert_eq!(gone.name, "gone.png", "a missing file keeps its name");
        assert_eq!(gone.mime, "image/png");

        let huge = &exchange.pictures[1];
        assert!(huge.too_large && !huge.gone);
        assert_eq!(huge.size, MAX_ASSET_BYTES + 1);
        assert!(huge.thumb.is_none());
        assert!(
            !probe.asked.borrow().contains(&"/work/huge.png".to_string()),
            "a file over the limit is not decoded"
        );

        // Exactly at the limit is still fetchable.
        let ok = &exchange.pictures[2];
        assert!(!ok.too_large && ok.thumb.is_some());
    }

    /// A picture of the history offers a preview by its type and size alone (docs/specs/ios-attachment-traffic.md
    /// AT10, AT17), and never carries a hash (AT13).
    #[test]
    fn a_big_picture_of_a_supported_type_offers_a_preview_and_no_picture_has_a_hash() {
        let min = preview::PREVIEW_MIN_ORIGINAL_BYTES;
        let mut recorded = entry_with_pictures();
        recorded.message.files = [
            "big.png",
            "short.jpg",
            "wide.webp",
            "moving.gif",
            "limit.png",
        ]
        .iter()
        .map(|name| attachment(&format!("/work/{name}"), name, true))
        .chain([
            attachment("/work/huge.png", "huge.png", true),
            attachment("/work/gone.png", "gone.png", true),
        ])
        .collect();
        let probe = Probe::default()
            .with("/work/big.png", min, None)
            .with("/work/short.jpg", min - 1, None)
            .with("/work/wide.webp", 2_000_000, None)
            .with("/work/moving.gif", 2_000_000, None)
            .with("/work/limit.png", MAX_ASSET_BYTES, None)
            .with("/work/huge.png", MAX_ASSET_BYTES + 1, None);
        let exchange = exchange_with_pictures(&recorded, &probe);

        let offered: Vec<(&str, bool)> = exchange
            .pictures
            .iter()
            .map(|picture| (picture.name.as_str(), picture.preview))
            .collect();
        assert_eq!(
            offered,
            [
                ("big.png", true),
                ("short.jpg", false),
                ("wide.webp", true),
                ("moving.gif", false),
                ("limit.png", true),
                ("huge.png", false),
                ("gone.png", false),
            ]
        );
        assert!(exchange
            .pictures
            .iter()
            .all(|picture| picture.sha256.is_none()));
        // And the bit is left out of the JSON of a picture that does not offer one.
        let value = serde_json::to_value(&exchange.pictures[1]).unwrap();
        assert!(
            value.get("preview").is_none() && value.get("sha256").is_none(),
            "{value}"
        );
    }

    #[test]
    fn at_most_twelve_pictures_are_described_for_the_message_and_for_each_answer() {
        let mut recorded = entry();
        recorded.message.files = (0..15)
            .map(|i| attachment(&format!("/w/{i}.png"), &format!("{i}.png"), true))
            .collect();
        recorded.answers[1].images = (0..14).map(|i| format!("/r/{i}.png")).collect();
        let exchange = exchange_with_pictures(&recorded, &Probe::default());
        assert_eq!(exchange.pictures.len(), HISTORY_PICTURES_MAX);
        assert_eq!(exchange.pictures[11].name, "11.png");
        assert_eq!(exchange.attachments, 15, "the count still says all of them");
        assert_eq!(exchange.qs[1].pictures.len(), HISTORY_PICTURES_MAX);
        assert_eq!(exchange.qs[1].images, 14);
        // The ones left out cannot be asked for either.
        assert!(
            find_picture([&recorded], &picture_id("req-1", PictureSlot::Message(12))).is_none()
        );
        assert!(
            find_picture([&recorded], &picture_id("req-1", PictureSlot::Message(11))).is_some()
        );
    }

    #[test]
    fn the_names_travel_but_no_path_does() {
        let probe = Probe::default()
            .with("/Users/me/secret/a.png", 10, Some(b"t"))
            .with("/private/tmp/askhuman/r/q0/pasted.png", 10, None);
        let mut recorded = entry();
        recorded.message.files = vec![attachment("/Users/me/secret/a.png", "a.png", true)];
        recorded.answers[0].images = vec!["/private/tmp/askhuman/r/q0/pasted.png".into()];
        let json = serde_json::to_string(&exchange_with_pictures(&recorded, &probe)).unwrap();
        assert!(json.contains("a.png") && json.contains("pasted.png"));
        for leaked in ["/Users", "secret", "/private", "/tmp", "askhuman"] {
            assert!(!json.contains(leaked), "{leaked} is on the wire");
        }
    }

    #[test]
    fn an_exchange_without_images_gets_no_pictures_and_asks_the_probe_nothing() {
        let probe = Probe::default();
        let mut recorded = entry();
        recorded.message.files = vec![attachment("/w/plan.pdf", "plan.pdf", false)];
        recorded.answers[0].files = vec!["/w/notes.txt".into()];
        let exchange = exchange_with_pictures(&recorded, &probe);
        assert!(exchange.pictures.is_empty());
        assert!(exchange.qs.iter().all(|q| q.pictures.is_empty()));
        assert!(probe.asked.borrow().is_empty());
        assert_eq!(exchange.attachments, 1);
        // Without the probe's help the projection is exactly the plain one.
        assert_eq!(exchange, exchange_of(&recorded));
    }

    #[test]
    fn an_automatic_reply_puts_its_images_on_the_first_question_only() {
        let mut recorded = entry();
        recorded.channel = "away".into();
        recorded.answers = vec![HistoryAnswer {
            images: vec!["/tmp/auto.png".into()],
            ..Default::default()
        }];
        let exchange =
            exchange_with_pictures(&recorded, &Probe::default().with("/tmp/auto.png", 5, None));
        assert_eq!(exchange.qs[0].pictures.len(), 1);
        assert!(exchange.qs[1].pictures.is_empty());
        // And a cancelled entry, without answers, has none.
        recorded.answers.clear();
        assert!(exchange_with_pictures(&recorded, &Probe::default())
            .qs
            .iter()
            .all(|q| q.pictures.is_empty()));
    }

    #[test]
    fn a_picture_is_found_by_the_id_that_was_handed_out_and_by_nothing_else() {
        let first = entry_with_pictures();
        let mut second = entry_with_pictures();
        second.id = "req-2".into();
        second.message.files = vec![attachment("/other/c.png", "c.png", true)];
        second.answers.clear();
        let entries = [&first, &second];

        let found = |id: &str| find_picture(entries, id);
        assert_eq!(
            found(&picture_id("req-1", PictureSlot::Message(2))),
            Some(PictureLocation {
                path: "/work/b.jpg".into(),
                name: "b.jpg".into()
            })
        );
        assert_eq!(
            found(&picture_id(
                "req-1",
                PictureSlot::Reply {
                    question: 0,
                    index: 0
                }
            )),
            Some(PictureLocation {
                path: "/tmp/askhuman/r/q0/one.png".into(),
                name: "one.png".into()
            })
        );
        assert_eq!(
            found(&picture_id("req-2", PictureSlot::Message(0))).map(|p| p.name),
            Some("c.png".into())
        );
        // The PDF is not a picture, so its slot has no id; neither has a slot nobody holds, nor a stranger.
        assert_eq!(found(&picture_id("req-1", PictureSlot::Message(1))), None);
        assert_eq!(found(&picture_id("req-2", PictureSlot::Message(5))), None);
        assert_eq!(found(&picture_id("req-3", PictureSlot::Message(0))), None);
        assert_eq!(found("not-an-id"), None);
        assert_eq!(found(""), None);
        // Every reference the projection hands out is found again.
        let probe = Probe::default();
        let exchange = exchange_with_pictures(&first, &probe);
        for picture in exchange
            .pictures
            .iter()
            .chain(exchange.qs.iter().flat_map(|q| q.pictures.iter()))
        {
            assert!(found(&picture.asset_id).is_some(), "{}", picture.name);
        }
    }

    // ------------------------------------------------------------ title history

    fn period(title: &str, src: TitleSource, from_ms: i64) -> TitlePeriod {
        TitlePeriod {
            title: title.into(),
            src,
            from_ms,
            to_ms: None,
            requests: Some(3),
        }
    }

    #[test]
    fn the_titles_of_a_session_go_to_the_phone_oldest_first_with_who_gave_each() {
        let changes = title_changes(&[
            period("First look", TitleSource::Backfill, 1_000),
            period("Fix the crash", TitleSource::Agent, 2_000),
            period("My own name", TitleSource::Manual, 3_000),
            period("Auto name", TitleSource::Auto, 4_000),
        ]);
        let seen: Vec<_> = changes
            .iter()
            .map(|change| (change.t, change.title.as_str(), change.src.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                (1_000, "First look", "backfill"),
                (2_000, "Fix the crash", "agent"),
                (3_000, "My own name", "manual"),
                (4_000, "Auto name", "auto"),
            ]
        );
    }

    #[test]
    fn a_session_with_fewer_than_two_titles_has_no_history_for_the_phone() {
        assert!(title_changes(&[]).is_empty());
        assert!(title_changes(&[period("Only", TitleSource::Agent, 1)]).is_empty());
    }

    #[test]
    fn the_phone_gets_the_latest_titles_and_each_is_cut_to_the_limit() {
        let periods: Vec<_> = (0..SESSION_TITLE_HISTORY_MAX + 7)
            .map(|index| period(&format!("title {index}"), TitleSource::Agent, index as i64))
            .collect();
        let changes = title_changes(&periods);
        assert_eq!(changes.len(), SESSION_TITLE_HISTORY_MAX);
        assert_eq!(changes[0].title, "title 7", "the oldest seven are dropped");
        assert_eq!(
            changes[SESSION_TITLE_HISTORY_MAX - 1].title,
            format!("title {}", SESSION_TITLE_HISTORY_MAX + 6)
        );

        // A title is worded like the title of a request: one line, cut with an ellipsis after the limit.
        let long = "标".repeat(SESSION_TITLE_MAX_CHARS + 30);
        let cut = title_changes(&[
            period("short\n  title", TitleSource::Agent, 1),
            period(&long, TitleSource::Agent, 2),
        ]);
        assert_eq!(cut[0].title, "short title");
        assert_eq!(cut[1].title.chars().count(), SESSION_TITLE_MAX_CHARS + 1);
        assert!(cut[1].title.ends_with('…'));
    }

    #[test]
    fn a_title_with_nothing_in_it_is_left_out() {
        let changes = title_changes(&[
            period("First", TitleSource::Agent, 1),
            period("  \n ", TitleSource::Auto, 2),
            period("Third", TitleSource::Agent, 3),
        ]);
        let titles: Vec<_> = changes.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["First", "Third"]);
    }
}
