//! Notes a person wrote on passages of an Agent's message (spec `message-annotations`).
//!
//! The popup and the phone let the user select text in the message, write a note, and send the
//! notes together with the answer. Everything funnels through one choke point,
//! `Coordinator::try_submit`, which calls [`sanitize`] once; rendering (text block, JSON,
//! What's next), the reply history and `--show-last` all read the cleaned list.
//!
//! The daemon passes the notes through without interpreting them: like `[user_input]` they are
//! untrusted human input to the Agent.

use crate::cli::output::MARKER_USER_ANNOTATIONS;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Notes per request on the message body itself.
pub const MAX_ANNOTATIONS: usize = 20;
/// Notes or image marks per single attachment or reply image (spec A15).
pub const MAX_ATTACHMENT_ANNOTATIONS_PER_TARGET: usize = 50;
/// Total notes and image marks across message body, attachments, and reply images (spec A15).
pub const MAX_TOTAL_ANNOTATIONS: usize = 300;
/// Characters in one note.
pub const MAX_NOTE_CHARS: usize = 2000;
/// Characters kept of a quoted passage (the selection is cut in the middle beyond this).
pub const MAX_QUOTE_CHARS: usize = 2000;
/// Characters of a quote shown in the text block and in `--show-last`; JSON and history keep the
/// whole stored quote.
pub const TEXT_QUOTE_CHARS: usize = 300;
/// Maximum length of a sanitized inline label (path, file name, heading).
const MAX_INLINE_LABEL_CHARS: usize = 512;
/// Maximum length of an HTML element human-readable label (spec `html-annotations` §4.1).
const MAX_HTML_LABEL_CHARS: usize = 80;
/// Maximum length of a semantic CSS selector path (spec `html-annotations` §4.1).
const MAX_HTML_SELECTOR_CHARS: usize = 256;
/// Maximum length of a React Grab-style single-line HTML snippet (spec `html-annotations` §4.2).
const MAX_HTML_SNIPPET_CHARS: usize = 200;
/// Maximum length of an area container selector label.
const MAX_HTML_CONTAINER_CHARS: usize = 128;
/// Maximum length of W3C TextQuote prefix/suffix context strings (spec `html-annotations` §4.3).
const MAX_HTML_CONTEXT_CHARS: usize = 32;
/// Maximum number of pruned semantic leaf elements retained per HTML area annotation.
const MAX_HTML_AREA_ELEMENTS: usize = 5;
/// Maximum absolute document CSS coordinate accepted for HTML annotations.
const MAX_HTML_COORD: i32 = 100_000;
/// Maximum viewport dimension accepted for HTML annotations.
const MAX_HTML_VIEWPORT: u32 = 16_384;

/// One note: the passage it is about and what the user wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserAnnotation {
    /// The selected text as seen (rendered, not Markdown source), whitespace folded to one line.
    pub quote: String,
    pub note: String,
}

/// Cleans the notes of a submission; the single place every source goes through.
///
/// - `allowed` is false for a cancellation and for a request that never offered notes: all notes
///   are dropped.
/// - Notes with an empty quote or an empty note (after trimming) are dropped.
/// - At most [`MAX_ANNOTATIONS`] are kept, in the order given (the sender sorts by position).
/// - A note is cut to [`MAX_NOTE_CHARS`] characters; a quote has its whitespace folded to single
///   spaces and is cut in the middle to [`MAX_QUOTE_CHARS`].
///
/// Idempotent: cleaning a cleaned list changes nothing.
pub fn sanitize(annotations: Vec<UserAnnotation>, allowed: bool) -> Vec<UserAnnotation> {
    if !allowed {
        return Vec::new();
    }
    annotations
        .into_iter()
        .filter_map(|annotation| {
            let quote = fold_whitespace(&annotation.quote);
            let note = annotation.note.trim();
            if quote.is_empty() || note.is_empty() {
                return None;
            }
            Some(UserAnnotation {
                quote: middle_truncate(&quote, MAX_QUOTE_CHARS),
                note: note.chars().take(MAX_NOTE_CHARS).collect(),
            })
        })
        .take(MAX_ANNOTATIONS)
        .collect()
}

/// Folds every run of whitespace (newlines included) to one space and trims both ends.
pub fn fold_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Keeps at most `max` characters by cutting the middle out and putting `…` in its place; the
/// result is exactly `max` characters long when something was cut, so cutting again is a no-op.
pub fn middle_truncate(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max || max == 0 {
        return text.to_string();
    }
    let head = (max - 1) / 2;
    let tail = max - 1 - head;
    let mut out: String = text.chars().take(head).collect();
    out.push('…');
    out.extend(text.chars().skip(count - tail));
    out
}

/// The quote as the text block and `--show-last` show it: at most [`TEXT_QUOTE_CHARS`].
pub fn quote_for_text(quote: &str) -> String {
    middle_truncate(quote, TEXT_QUOTE_CHARS)
}

/// The `[user_annotations]` block of the text output: per note a `> quote` line followed by the
/// note, a blank line between notes. Empty when there are no notes.
pub fn render_block(annotations: &[UserAnnotation]) -> String {
    if annotations.is_empty() {
        return String::new();
    }
    format!("{MARKER_USER_ANNOTATIONS}\n{}", render_entries(annotations))
}

pub(crate) fn render_entries(annotations: &[UserAnnotation]) -> String {
    annotations
        .iter()
        .map(|a| format!("> {}\n{}", quote_for_text(&a.quote), a.note))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The same notes the way `--show-last` writes them: a `user_annotations:` section, every line
/// indented, a blank line between notes. Empty when there are no notes.
#[cfg(test)]
pub fn render_show_last(annotations: &[UserAnnotation]) -> String {
    render_show_last_combined(annotations, &[])
}

/// Target surface of an attachment or reply-image annotation (spec `attachment-annotations` §4.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AttachmentAnnotationTarget {
    /// Explicit `-f` attachment on the request (`index` on Desktop, `assetId` on iOS/remote).
    Attachment {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none", rename = "assetId")]
        asset_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// Local file link or inline local image opened from message Markdown (Desktop).
    LinkedFile {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// User reply image attached to `question_index` (0-based).
    ReplyImage {
        #[serde(rename = "questionIndex")]
        question_index: usize,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "imageIndex"
        )]
        image_index: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none", rename = "imageId")]
        image_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none", rename = "uploadId")]
        upload_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filename: Option<String>,
    },
    /// Inline ```html preview``` (or manually expanded ```html```) block in the request message
    /// (spec `html-annotations` §5.1).
    InlineHtml {
        /// 0-based index among HTML fenced blocks in `request.message.text`.
        #[serde(rename = "blockIndex")]
        block_index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
}

/// Which view mode a document attachment annotation was created in (spec A14).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TextAnnotationViewMode {
    Rendered,
    Raw,
}

/// Side of a diff line annotation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffSide {
    Old,
    New,
}

/// One text selection note on a document attachment (Markdown, plain text, code, or diff).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextAttachmentEntry {
    pub quote: String,
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_mode: Option<TextAnnotationViewMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_start: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_end: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heading: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_side: Option<DiffSide>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<usize>,
}

/// Vector geometry for one image mark in EXIF-upright normalized coordinates (`0.0..=1.0`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ImageMarkGeometry {
    Box { x: f64, y: f64, w: f64, h: f64 },
    Arrow { x1: f64, y1: f64, x2: f64, y2: f64 },
    Pin { x: f64, y: f64 },
}

/// One numbered mark placed on an image attachment or reply image (spec A2, A3, A13).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageMark {
    pub number: u32,
    pub geometry: ImageMarkGeometry,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Document-space CSS pixel bounding box for a rendered HTML annotation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HtmlRect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// Rendered HTML viewport dimensions in CSS pixels when the annotations were created.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HtmlViewport {
    pub width: u32,
    pub height: u32,
}

/// One pruned semantic leaf element covered by an HTML area selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HtmlAreaElement {
    pub label: String,
    pub selector: String,
}

/// Discriminated payload for a rendered HTML annotation entry (spec `html-annotations` §5.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HtmlAnnotationKind {
    /// Single DOM element picked via hover/click or tap.
    Element {
        label: String,
        selector: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "htmlSnippet"
        )]
        html_snippet: Option<String>,
        bbox: HtmlRect,
    },
    /// Rectangular region dragged over spacing, multi-element groups, SVG, or Canvas.
    Area {
        bbox: HtmlRect,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        container: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        elements: Vec<HtmlAreaElement>,
        #[serde(default, rename = "totalElements")]
        total_elements: u32,
    },
    /// Rendered text selection using W3C TextQuoteSelector (`quote`, `prefix`, `suffix`).
    Text {
        quote: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prefix: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        suffix: Option<String>,
        label: String,
        selector: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bbox: Option<HtmlRect>,
    },
}

/// One numbered annotation on rendered HTML (spec `html-annotations` §5.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HtmlAnnotationEntry {
    pub number: u32,
    #[serde(flatten)]
    pub payload: HtmlAnnotationKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Grouped annotations for one attachment or reply image.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AttachmentAnnotationGroup {
    Text {
        target: AttachmentAnnotationTarget,
        entries: Vec<TextAttachmentEntry>,
    },
    Image {
        target: AttachmentAnnotationTarget,
        marks: Vec<ImageMark>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "annotatedPath"
        )]
        annotated_path: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "originalPath"
        )]
        original_path: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "bakedWidth"
        )]
        baked_width: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "bakedHeight"
        )]
        baked_height: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "naturalWidth"
        )]
        natural_width: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "naturalHeight"
        )]
        natural_height: Option<u32>,
    },
    /// Rendered HTML annotations on a `.html`/`.htm` attachment, linked HTML file, or inline HTML preview.
    Html {
        target: AttachmentAnnotationTarget,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        viewport: Option<HtmlViewport>,
        entries: Vec<HtmlAnnotationEntry>,
    },
}

/// Strips C0/C1 control characters and line separators so file paths or headings cannot inject
/// synthetic section headers or `[files]` markers (spec §5.4).
pub fn sanitize_inline_label(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\u{007F}'..='\u{009F}' | '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let folded = fold_whitespace(&cleaned);
    folded.chars().take(MAX_INLINE_LABEL_CHARS).collect()
}

fn sanitize_optional_label(raw: Option<String>) -> Option<String> {
    raw.map(|s| sanitize_inline_label(&s))
        .filter(|s| !s.is_empty())
}

fn sanitize_bounded_label(raw: &str, max_chars: usize) -> String {
    sanitize_inline_label(raw).chars().take(max_chars).collect()
}

fn sanitize_optional_bounded_label(raw: Option<String>, max_chars: usize) -> Option<String> {
    raw.map(|s| sanitize_bounded_label(&s, max_chars))
        .filter(|s| !s.is_empty())
}

fn sanitize_html_rect(rect: HtmlRect) -> Option<HtmlRect> {
    if rect.w == 0
        || rect.h == 0
        || rect.w > MAX_HTML_COORD as u32
        || rect.h > MAX_HTML_COORD as u32
    {
        return None;
    }
    Some(HtmlRect {
        x: rect.x.clamp(-MAX_HTML_COORD, MAX_HTML_COORD),
        y: rect.y.clamp(-MAX_HTML_COORD, MAX_HTML_COORD),
        w: rect.w,
        h: rect.h,
    })
}

fn sanitize_html_viewport(viewport: Option<HtmlViewport>) -> Option<HtmlViewport> {
    viewport.and_then(|vp| {
        if vp.width == 0 || vp.height == 0 {
            return None;
        }
        Some(HtmlViewport {
            width: vp.width.min(MAX_HTML_VIEWPORT),
            height: vp.height.min(MAX_HTML_VIEWPORT),
        })
    })
}

fn sanitize_optional_note(raw: Option<String>) -> Option<String> {
    raw.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.chars().take(MAX_NOTE_CHARS).collect())
        }
    })
}

fn sanitize_target(target: AttachmentAnnotationTarget) -> Option<AttachmentAnnotationTarget> {
    match target {
        AttachmentAnnotationTarget::Attachment {
            index,
            path,
            asset_id,
            name,
        } => {
            let path = sanitize_optional_label(path);
            let asset_id = sanitize_optional_label(asset_id);
            let name = sanitize_optional_label(name);
            if index.is_none() && path.is_none() && asset_id.is_none() {
                return None;
            }
            Some(AttachmentAnnotationTarget::Attachment {
                index,
                path,
                asset_id,
                name,
            })
        }
        AttachmentAnnotationTarget::LinkedFile { path, name } => {
            let path = sanitize_inline_label(&path);
            if path.is_empty() {
                return None;
            }
            Some(AttachmentAnnotationTarget::LinkedFile {
                path,
                name: sanitize_optional_label(name),
            })
        }
        AttachmentAnnotationTarget::ReplyImage {
            question_index,
            image_index,
            image_id,
            upload_id,
            filename,
        } => {
            let image_id = sanitize_optional_label(image_id);
            let upload_id = sanitize_optional_label(upload_id);
            let filename = sanitize_optional_label(filename);
            if image_index.is_none() && image_id.is_none() && upload_id.is_none() {
                return None;
            }
            Some(AttachmentAnnotationTarget::ReplyImage {
                question_index,
                image_index,
                image_id,
                upload_id,
                filename,
            })
        }
        AttachmentAnnotationTarget::InlineHtml { block_index, label } => {
            Some(AttachmentAnnotationTarget::InlineHtml {
                block_index,
                label: sanitize_optional_bounded_label(label, MAX_HTML_LABEL_CHARS),
            })
        }
    }
}

fn valid_unit(v: f64) -> Option<f64> {
    if !v.is_finite() || v < -0.001 || v > 1.001 {
        return None;
    }
    Some(v.clamp(0.0, 1.0))
}

fn sanitize_geometry(geom: ImageMarkGeometry) -> Option<ImageMarkGeometry> {
    match geom {
        ImageMarkGeometry::Box { x, y, w, h } => {
            let x = valid_unit(x)?;
            let y = valid_unit(y)?;
            if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
                return None;
            }
            let x2 = valid_unit(x + w)?;
            let y2 = valid_unit(y + h)?;
            let cw = x2 - x;
            let ch = y2 - y;
            if cw <= 1e-4 || ch <= 1e-4 {
                return None;
            }
            Some(ImageMarkGeometry::Box { x, y, w: cw, h: ch })
        }
        ImageMarkGeometry::Arrow { x1, y1, x2, y2 } => {
            let x1 = valid_unit(x1)?;
            let y1 = valid_unit(y1)?;
            let x2 = valid_unit(x2)?;
            let y2 = valid_unit(y2)?;
            if (x2 - x1).hypot(y2 - y1) <= 1e-4 {
                return None;
            }
            Some(ImageMarkGeometry::Arrow { x1, y1, x2, y2 })
        }
        ImageMarkGeometry::Pin { x, y } => Some(ImageMarkGeometry::Pin {
            x: valid_unit(x)?,
            y: valid_unit(y)?,
        }),
    }
}

/// Cleans attachment and image annotations at the single `Coordinator::try_submit` choke point.
///
/// - Enforces per-target limit ([`MAX_ATTACHMENT_ANNOTATIONS_PER_TARGET`] = 50) and total request
///   limit ([`MAX_TOTAL_ANNOTATIONS`] = 300, counting `message_count` first).
/// - Fails closed on invalid or out-of-bounds image coordinates.
/// - Renumbers image marks continuously `1..=N` per image (spec A13).
/// - Strips control characters from paths/headings (spec §5.4).
pub fn sanitize_attachments(
    groups: Vec<AttachmentAnnotationGroup>,
    allowed: bool,
    message_count: usize,
) -> Vec<AttachmentAnnotationGroup> {
    if !allowed {
        return Vec::new();
    }
    let mut remaining_total = MAX_TOTAL_ANNOTATIONS.saturating_sub(message_count);
    let mut out = Vec::new();
    for group in groups {
        if remaining_total == 0 {
            break;
        }
        let target_budget = remaining_total.min(MAX_ATTACHMENT_ANNOTATIONS_PER_TARGET);
        match group {
            AttachmentAnnotationGroup::Text { target, entries } => {
                let Some(target) = sanitize_target(target) else {
                    continue;
                };
                let cleaned: Vec<TextAttachmentEntry> = entries
                    .into_iter()
                    .filter_map(|e| {
                        let quote = fold_whitespace(&e.quote);
                        let note = e.note.trim();
                        if quote.is_empty() || note.is_empty() {
                            return None;
                        }
                        let (line_start, line_end) = match (e.line_start, e.line_end) {
                            (Some(s), Some(end)) if s > 0 && end >= s => (Some(s), Some(end)),
                            (Some(s), _) if s > 0 => (Some(s), Some(s)),
                            _ => (None, None),
                        };
                        Some(TextAttachmentEntry {
                            quote: middle_truncate(&quote, MAX_QUOTE_CHARS),
                            note: note.chars().take(MAX_NOTE_CHARS).collect(),
                            view_mode: e.view_mode,
                            line_start,
                            line_end,
                            heading: sanitize_optional_label(e.heading),
                            diff_side: e.diff_side,
                            start: e.start,
                            end: e.end,
                        })
                    })
                    .take(target_budget)
                    .collect();
                if cleaned.is_empty() {
                    continue;
                }
                remaining_total = remaining_total.saturating_sub(cleaned.len());
                out.push(AttachmentAnnotationGroup::Text {
                    target,
                    entries: cleaned,
                });
            }
            AttachmentAnnotationGroup::Image {
                target,
                marks,
                annotated_path,
                original_path,
                baked_width,
                baked_height,
                natural_width,
                natural_height,
            } => {
                let Some(target) = sanitize_target(target) else {
                    continue;
                };
                let mut cleaned = Vec::new();
                for mark in marks {
                    if cleaned.len() >= target_budget {
                        break;
                    }
                    let Some(geometry) = sanitize_geometry(mark.geometry) else {
                        continue;
                    };
                    let note = mark.note.and_then(|raw| {
                        let trimmed = raw.trim();
                        if trimmed.is_empty() {
                            None
                        } else {
                            Some(trimmed.chars().take(MAX_NOTE_CHARS).collect())
                        }
                    });
                    let number = (cleaned.len() + 1) as u32;
                    cleaned.push(ImageMark {
                        number,
                        geometry,
                        note,
                    });
                }
                if cleaned.is_empty() {
                    continue;
                }
                remaining_total = remaining_total.saturating_sub(cleaned.len());
                out.push(AttachmentAnnotationGroup::Image {
                    target,
                    marks: cleaned,
                    annotated_path: sanitize_optional_label(annotated_path),
                    original_path: sanitize_optional_label(original_path),
                    baked_width,
                    baked_height,
                    natural_width,
                    natural_height,
                });
            }
            AttachmentAnnotationGroup::Html {
                target,
                viewport,
                entries,
            } => {
                let Some(target) = sanitize_target(target) else {
                    continue;
                };
                if matches!(target, AttachmentAnnotationTarget::ReplyImage { .. }) {
                    continue;
                }
                let mut cleaned = Vec::new();
                for entry in entries {
                    if cleaned.len() >= target_budget {
                        break;
                    }
                    let number = (cleaned.len() + 1) as u32;
                    let note = sanitize_optional_note(entry.note);
                    let payload = match entry.payload {
                        HtmlAnnotationKind::Element {
                            label,
                            selector,
                            html_snippet,
                            bbox,
                        } => {
                            let label = sanitize_bounded_label(&label, MAX_HTML_LABEL_CHARS);
                            let selector =
                                sanitize_bounded_label(&selector, MAX_HTML_SELECTOR_CHARS);
                            let Some(bbox) = sanitize_html_rect(bbox) else {
                                continue;
                            };
                            if label.is_empty() || selector.is_empty() {
                                continue;
                            }
                            HtmlAnnotationKind::Element {
                                label,
                                selector,
                                html_snippet: sanitize_optional_bounded_label(
                                    html_snippet,
                                    MAX_HTML_SNIPPET_CHARS,
                                ),
                                bbox,
                            }
                        }
                        HtmlAnnotationKind::Area {
                            bbox,
                            container,
                            elements,
                            total_elements,
                        } => {
                            let Some(bbox) = sanitize_html_rect(bbox) else {
                                continue;
                            };
                            let cleaned_elements: Vec<HtmlAreaElement> = elements
                                .into_iter()
                                .filter_map(|el| {
                                    let label =
                                        sanitize_bounded_label(&el.label, MAX_HTML_LABEL_CHARS);
                                    let selector = sanitize_bounded_label(
                                        &el.selector,
                                        MAX_HTML_SELECTOR_CHARS,
                                    );
                                    if label.is_empty() || selector.is_empty() {
                                        return None;
                                    }
                                    Some(HtmlAreaElement { label, selector })
                                })
                                .take(MAX_HTML_AREA_ELEMENTS)
                                .collect();
                            let total_elements = total_elements
                                .max(cleaned_elements.len() as u32)
                                .min(10_000);
                            HtmlAnnotationKind::Area {
                                bbox,
                                container: sanitize_optional_bounded_label(
                                    container,
                                    MAX_HTML_CONTAINER_CHARS,
                                ),
                                elements: cleaned_elements,
                                total_elements,
                            }
                        }
                        HtmlAnnotationKind::Text {
                            quote,
                            prefix,
                            suffix,
                            label,
                            selector,
                            bbox,
                        } => {
                            let quote = fold_whitespace(&quote);
                            if quote.is_empty() || note.is_none() {
                                continue;
                            }
                            let label = {
                                let cleaned_label =
                                    sanitize_bounded_label(&label, MAX_HTML_LABEL_CHARS);
                                if cleaned_label.is_empty() {
                                    "text".to_string()
                                } else {
                                    cleaned_label
                                }
                            };
                            let selector = {
                                let cleaned_sel =
                                    sanitize_bounded_label(&selector, MAX_HTML_SELECTOR_CHARS);
                                if cleaned_sel.is_empty() {
                                    "document".to_string()
                                } else {
                                    cleaned_sel
                                }
                            };
                            HtmlAnnotationKind::Text {
                                quote: middle_truncate(&quote, MAX_QUOTE_CHARS),
                                prefix: sanitize_optional_bounded_label(
                                    prefix,
                                    MAX_HTML_CONTEXT_CHARS,
                                ),
                                suffix: sanitize_optional_bounded_label(
                                    suffix,
                                    MAX_HTML_CONTEXT_CHARS,
                                ),
                                label,
                                selector,
                                bbox: bbox.and_then(sanitize_html_rect),
                            }
                        }
                    };
                    cleaned.push(HtmlAnnotationEntry {
                        number,
                        payload,
                        note,
                    });
                }
                if cleaned.is_empty() {
                    continue;
                }
                remaining_total = remaining_total.saturating_sub(cleaned.len());
                out.push(AttachmentAnnotationGroup::Html {
                    target,
                    viewport: sanitize_html_viewport(viewport),
                    entries: cleaned,
                });
            }
        }
    }
    out
}

/// Counts fenced ```html / ```htm blocks in Markdown using the same language-token rule as
/// `src/lib/markdown.ts` and `ios/AskHuman/Resources/WebMarkdown/render.js`.
pub fn count_inline_html_blocks(markdown: &str) -> usize {
    use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag};

    if markdown.is_empty() {
        return 0;
    }
    let mut count = 0usize;
    for event in Parser::new_ext(markdown, Options::all()) {
        if let Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) = event {
            let first = info
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if first == "html" || first == "htm" {
                count += 1;
            }
        }
    }
    count
}

/// Extracts canonical local file paths referenced as links or images in the request's Markdown.
fn authorized_linked_files(
    request: &crate::models::AskRequest,
    base_dir: Option<&Path>,
) -> HashSet<PathBuf> {
    use pulldown_cmark::{Event, Options, Parser, Tag};

    let base_dir = base_dir
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf);

    let mut allowed = HashSet::new();
    let mut scan = |markdown: &str| {
        if markdown.is_empty() {
            return;
        }
        let parser = Parser::new_ext(markdown, Options::all());
        for event in parser {
            let dest = match event {
                Event::Start(Tag::Link { dest_url, .. })
                | Event::Start(Tag::Image { dest_url, .. }) => dest_url,
                _ => continue,
            };
            if let Some(norm) = crate::inline_links::normalize_inline_href(&dest) {
                if let Some(resolved) =
                    crate::inline_links::resolve_local_path(&norm.canonical, base_dir.as_deref())
                {
                    if let Ok(canon) = std::fs::canonicalize(&resolved) {
                        allowed.insert(canon);
                    }
                }
            }
            if !crate::attachment_markdown::local_file_destination(&dest) {
                continue;
            }
            let raw = dest.split(['?', '#']).next().unwrap_or(&dest);
            let stripped = raw.strip_prefix("file://").unwrap_or(raw);
            let decoded = percent_decode_path(stripped);
            let candidate = PathBuf::from(&decoded);
            let resolved = if candidate.is_absolute() {
                candidate
            } else if let Some(base) = &base_dir {
                base.join(candidate)
            } else {
                continue;
            };
            if let Ok(canon) = std::fs::canonicalize(&resolved) {
                allowed.insert(canon);
            }
        }
    };

    scan(&request.message.text);
    for q in &request.questions {
        scan(&q.message);
    }
    allowed
}

fn percent_decode_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

/// Authorizes every image target against the request's attachments, linked local files, or saved
/// reply images, bakes numbered markers into PNG copies under `temp/askhuman/<request_id>/annotated/`,
/// and returns:
/// 1. The materialized `AttachmentAnnotationGroup` list (with `annotated_path`, `original_path`,
///    and baked/natural pixel sizes populated).
/// 2. A map of `(question_index, image_index) -> annotated_path` so `[files]` replaces annotated
///    reply images with their baked copy (spec A6).
pub fn materialize_attachment_annotations(
    request: &crate::models::AskRequest,
    groups: &[AttachmentAnnotationGroup],
    image_paths_per_q: &[Vec<String>],
    base_dir: Option<&Path>,
) -> (
    Vec<AttachmentAnnotationGroup>,
    HashMap<(usize, usize), String>,
) {
    if groups.is_empty() {
        return (Vec::new(), HashMap::new());
    }
    let linked_allow = authorized_linked_files(request, base_dir);
    let mut materialized = Vec::with_capacity(groups.len());
    let mut reply_replacements: HashMap<(usize, usize), String> = HashMap::new();
    let mut bake_slot = 0usize;

    for group in groups {
        match group {
            AttachmentAnnotationGroup::Text { target, entries } => {
                // Resolve canonical path for Attachment index targets when absent.
                let resolved_target = match target {
                    AttachmentAnnotationTarget::Attachment {
                        index,
                        path,
                        asset_id,
                        name,
                    } => {
                        let resolved_file = index
                            .and_then(|i| request.message.files.get(i))
                            .or_else(|| {
                                path.as_deref().and_then(|p| {
                                    request.message.files.iter().find(|f| f.path == p)
                                })
                            });
                        AttachmentAnnotationTarget::Attachment {
                            index: *index,
                            path: resolved_file
                                .map(|f| sanitize_inline_label(&f.path))
                                .or_else(|| path.clone()),
                            asset_id: asset_id.clone(),
                            name: resolved_file
                                .map(|f| sanitize_inline_label(&f.name))
                                .or_else(|| name.clone()),
                        }
                    }
                    other => other.clone(),
                };
                materialized.push(AttachmentAnnotationGroup::Text {
                    target: resolved_target,
                    entries: entries.clone(),
                });
            }
            AttachmentAnnotationGroup::Image {
                target,
                marks,
                annotated_path: existing_annotated,
                original_path: existing_original,
                baked_width,
                baked_height,
                natural_width,
                natural_height,
            } => {
                // If already baked (e.g. crash recovery restore) and file exists, reuse it.
                if let Some(ann_path) = existing_annotated.as_deref() {
                    if Path::new(ann_path).exists() {
                        if let AttachmentAnnotationTarget::ReplyImage {
                            question_index,
                            image_index: Some(img_idx),
                            ..
                        } = target
                        {
                            reply_replacements
                                .insert((*question_index, *img_idx), ann_path.to_string());
                        }
                        materialized.push(group.clone());
                        continue;
                    }
                }

                // Resolve and authorize source image on disk.
                struct ResolvedSource {
                    path: PathBuf,
                    stem: String,
                    reply_key: Option<(usize, usize)>,
                }
                let resolved: Option<ResolvedSource> =
                    match target {
                        AttachmentAnnotationTarget::Attachment { index, path, .. } => {
                            let matched =
                                index
                                    .and_then(|i| request.message.files.get(i))
                                    .or_else(|| {
                                        path.as_deref().and_then(|p| {
                                            request.message.files.iter().find(|f| f.path == p)
                                        })
                                    });
                            matched.map(|f| ResolvedSource {
                                path: PathBuf::from(&f.path),
                                stem: f.name.clone(),
                                reply_key: None,
                            })
                        }
                        AttachmentAnnotationTarget::LinkedFile { path, name } => {
                            std::fs::canonicalize(path)
                                .ok()
                                .filter(|canon| {
                                    linked_allow.contains(canon)
                                        || request.message.files.iter().any(|f| {
                                            std::fs::canonicalize(&f.path)
                                                .map(|c| c == *canon)
                                                .unwrap_or(false)
                                        })
                                })
                                .map(|canon| {
                                    let stem = name.clone().unwrap_or_else(|| {
                                        canon
                                            .file_name()
                                            .and_then(|s| s.to_str())
                                            .unwrap_or("image")
                                            .to_string()
                                    });
                                    ResolvedSource {
                                        path: canon,
                                        stem,
                                        reply_key: None,
                                    }
                                })
                        }
                        AttachmentAnnotationTarget::ReplyImage {
                            question_index,
                            image_index,
                            filename,
                            ..
                        } => image_index
                            .and_then(|idx| {
                                image_paths_per_q
                                    .get(*question_index)
                                    .and_then(|imgs| imgs.get(idx))
                                    .map(|p| (idx, p))
                            })
                            .map(|(idx, p)| {
                                let stem =
                                    filename.clone().filter(|s| !s.is_empty()).unwrap_or_else(
                                        || format!("q{}-reply-{}", question_index + 1, idx + 1),
                                    );
                                ResolvedSource {
                                    path: PathBuf::from(p),
                                    stem,
                                    reply_key: Some((*question_index, idx)),
                                }
                            }),
                        AttachmentAnnotationTarget::InlineHtml { .. } => None,
                    };

                if let Some(ResolvedSource {
                    path: source_path,
                    stem,
                    reply_key,
                }) = resolved
                {
                    bake_slot += 1;
                    match crate::image_bake::bake_to_request_dir(
                        &request.id,
                        &source_path,
                        &stem,
                        bake_slot,
                        marks,
                    ) {
                        Ok(baked) => {
                            if let Some(key) = reply_key {
                                reply_replacements.insert(key, baked.annotated_path.clone());
                            }
                            materialized.push(AttachmentAnnotationGroup::Image {
                                target: target.clone(),
                                marks: marks.clone(),
                                annotated_path: Some(baked.annotated_path),
                                original_path: Some(baked.original_path),
                                baked_width: Some(baked.baked_width),
                                baked_height: Some(baked.baked_height),
                                natural_width: Some(baked.natural_width),
                                natural_height: Some(baked.natural_height),
                            });
                        }
                        Err(err) => {
                            eprintln!(
                                "askhuman: image annotation baking failed for {}: {err}",
                                source_path.display()
                            );
                            materialized.push(AttachmentAnnotationGroup::Image {
                                target: target.clone(),
                                marks: marks.clone(),
                                annotated_path: None,
                                original_path: Some(source_path.to_string_lossy().into_owned()),
                                baked_width: *baked_width,
                                baked_height: *baked_height,
                                natural_width: *natural_width,
                                natural_height: *natural_height,
                            });
                        }
                    }
                } else {
                    // Unauthorized or missing source image: keep text notes if any, do not bake.
                    materialized.push(AttachmentAnnotationGroup::Image {
                        target: target.clone(),
                        marks: marks.clone(),
                        annotated_path: None,
                        original_path: existing_original.clone(),
                        baked_width: *baked_width,
                        baked_height: *baked_height,
                        natural_width: *natural_width,
                        natural_height: *natural_height,
                    });
                }
            }
            AttachmentAnnotationGroup::Html {
                target,
                viewport,
                entries,
            } => {
                let inline_html_count = count_inline_html_blocks(&request.message.text);
                let resolved_target = match target {
                    AttachmentAnnotationTarget::Attachment {
                        index,
                        path,
                        asset_id,
                        name,
                    } => {
                        let resolved_file = index
                            .and_then(|i| request.message.files.get(i))
                            .or_else(|| {
                                path.as_deref().and_then(|p| {
                                    request.message.files.iter().find(|f| f.path == p)
                                })
                            });
                        Some(AttachmentAnnotationTarget::Attachment {
                            index: *index,
                            path: resolved_file
                                .map(|f| sanitize_inline_label(&f.path))
                                .or_else(|| path.clone()),
                            asset_id: asset_id.clone(),
                            name: resolved_file
                                .map(|f| sanitize_inline_label(&f.name))
                                .or_else(|| name.clone()),
                        })
                    }
                    AttachmentAnnotationTarget::LinkedFile { path, name } => {
                        let authorized = std::fs::canonicalize(path).ok().is_some_and(|canon| {
                            linked_allow.contains(&canon)
                                || request.message.files.iter().any(|f| {
                                    std::fs::canonicalize(&f.path)
                                        .map(|c| c == canon)
                                        .unwrap_or(false)
                                })
                        });
                        if authorized {
                            Some(AttachmentAnnotationTarget::LinkedFile {
                                path: path.clone(),
                                name: name.clone(),
                            })
                        } else {
                            None
                        }
                    }
                    AttachmentAnnotationTarget::InlineHtml { block_index, label } => {
                        if *block_index < inline_html_count {
                            Some(AttachmentAnnotationTarget::InlineHtml {
                                block_index: *block_index,
                                label: label.clone(),
                            })
                        } else {
                            None
                        }
                    }
                    AttachmentAnnotationTarget::ReplyImage { .. } => None,
                };
                if let Some(resolved_target) = resolved_target {
                    materialized.push(AttachmentAnnotationGroup::Html {
                        target: resolved_target,
                        viewport: *viewport,
                        entries: entries.clone(),
                    });
                }
            }
        }
    }

    (materialized, reply_replacements)
}

fn target_display_path(target: &AttachmentAnnotationTarget) -> String {
    match target {
        AttachmentAnnotationTarget::Attachment { path, name, .. } => path
            .as_deref()
            .or(name.as_deref())
            .unwrap_or("attachment")
            .to_string(),
        AttachmentAnnotationTarget::LinkedFile { path, .. } => path.clone(),
        AttachmentAnnotationTarget::ReplyImage {
            question_index,
            image_index,
            filename,
            ..
        } => filename.clone().unwrap_or_else(|| {
            format!(
                "q{}-reply-{}.png",
                question_index + 1,
                image_index.map(|i| i + 1).unwrap_or(1)
            )
        }),
        AttachmentAnnotationTarget::InlineHtml { block_index, .. } => {
            format!("inline-html-preview #{}", block_index + 1)
        }
    }
}

fn format_text_location(entry: &TextAttachmentEntry) -> Option<String> {
    let line_part = match (entry.line_start, entry.line_end) {
        (Some(s), Some(e)) if e > s => Some(format!("L{s}-L{e}")),
        (Some(s), _) => Some(format!("L{s}")),
        _ => None,
    };
    let line_with_side = match (entry.diff_side, line_part) {
        (Some(DiffSide::Old), Some(l)) => Some(format!("old {l}")),
        (Some(DiffSide::New), Some(l)) => Some(format!("new {l}")),
        (_, l) => l,
    };
    match (entry.heading.as_deref(), line_with_side) {
        (Some(h), Some(l)) => Some(format!("{h}, {l}")),
        (Some(h), None) => Some(h.to_string()),
        (None, Some(l)) => Some(l),
        (None, None) => None,
    }
}

fn format_mark_geometry(
    geom: &ImageMarkGeometry,
    width: Option<u32>,
    height: Option<u32>,
) -> String {
    match (width, height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => {
            let wf = w as f64;
            let hf = h as f64;
            match *geom {
                ImageMarkGeometry::Box { x, y, w: bw, h: bh } => {
                    let px = (x * wf).round() as u32;
                    let py = (y * hf).round() as u32;
                    let pw = (bw * wf).round().max(1.0) as u32;
                    let ph = (bh * hf).round().max(1.0) as u32;
                    format!("box (x={px}, y={py}, w={pw}, h={ph})")
                }
                ImageMarkGeometry::Arrow { x1, y1, x2, y2 } => {
                    let px1 = (x1 * wf).round() as u32;
                    let py1 = (y1 * hf).round() as u32;
                    let px2 = (x2 * wf).round() as u32;
                    let py2 = (y2 * hf).round() as u32;
                    format!("arrow (from {px1},{py1} to {px2},{py2})")
                }
                ImageMarkGeometry::Pin { x, y } => {
                    let px = (x * wf).round() as u32;
                    let py = (y * hf).round() as u32;
                    format!("pin (x={px}, y={py})")
                }
            }
        }
        _ => match *geom {
            ImageMarkGeometry::Box { x, y, w: bw, h: bh } => format!(
                "box (x={:.0}%, y={:.0}%, w={:.0}%, h={:.0}%)",
                x * 100.0,
                y * 100.0,
                bw * 100.0,
                bh * 100.0
            ),
            ImageMarkGeometry::Arrow { x1, y1, x2, y2 } => format!(
                "arrow (from {:.0}%,{:.0}% to {:.0}%,{:.0}%)",
                x1 * 100.0,
                y1 * 100.0,
                x2 * 100.0,
                y2 * 100.0
            ),
            ImageMarkGeometry::Pin { x, y } => {
                format!("pin (x={:.0}%, y={:.0}%)", x * 100.0, y * 100.0)
            }
        },
    }
}

/// Renders one `AttachmentAnnotationGroup` as text lines inside `[user_annotations]`.
pub fn render_attachment_group(group: &AttachmentAnnotationGroup) -> String {
    match group {
        AttachmentAnnotationGroup::Text { target, entries } => {
            if entries.is_empty() {
                return String::new();
            }
            let path = sanitize_inline_label(&target_display_path(target));
            if entries.len() == 1 {
                let entry = &entries[0];
                let head = match format_text_location(entry) {
                    Some(loc) => format!("# {path} ({loc})"),
                    None => format!("# {path}"),
                };
                return format!("{head}\n> {}\n{}", quote_for_text(&entry.quote), entry.note);
            }
            let mut blocks = Vec::with_capacity(entries.len());
            for entry in entries {
                let quote_line = format!("> {}\n{}", quote_for_text(&entry.quote), entry.note);
                match format_text_location(entry) {
                    Some(loc) => blocks.push(format!("({loc})\n{quote_line}")),
                    None => blocks.push(quote_line),
                }
            }
            format!("# {path}\n{}", blocks.join("\n\n"))
        }
        AttachmentAnnotationGroup::Image {
            target,
            marks,
            annotated_path,
            original_path,
            baked_width,
            baked_height,
            ..
        } => {
            if marks.is_empty() {
                return String::new();
            }
            let is_reply = matches!(target, AttachmentAnnotationTarget::ReplyImage { .. });
            let fallback_orig = original_path
                .clone()
                .unwrap_or_else(|| target_display_path(target));
            let header = match annotated_path.as_deref() {
                Some(ann) => {
                    let ann = sanitize_inline_label(ann);
                    let orig = sanitize_inline_label(&fallback_orig);
                    let dims = match (baked_width, baked_height) {
                        (Some(w), Some(h)) => format!("{w}×{h}; "),
                        _ => String::new(),
                    };
                    if is_reply {
                        format!("# {ann} ({dims}unmarked original: {orig})")
                    } else {
                        format!("# {ann} ({dims}annotated copy of {orig})")
                    }
                }
                None => {
                    let orig = sanitize_inline_label(&fallback_orig);
                    format!("# {orig} (image annotations; baking unavailable)")
                }
            };
            let mut items = Vec::with_capacity(marks.len());
            for mark in marks {
                let geom = format_mark_geometry(&mark.geometry, *baked_width, *baked_height);
                let line = match mark.note.as_deref() {
                    Some(note) if !note.is_empty() => format!("[{}] {geom}\n{note}", mark.number),
                    _ => format!("[{}] {geom}", mark.number),
                };
                items.push(line);
            }
            format!("{header}\n{}", items.join("\n\n"))
        }
        AttachmentAnnotationGroup::Html {
            target,
            viewport,
            entries,
        } => {
            if entries.is_empty() {
                return String::new();
            }
            let vp_suffix = viewport.map(|vp| format!("viewport {}×{}", vp.width, vp.height));
            let header = match target {
                AttachmentAnnotationTarget::InlineHtml { block_index, label } => {
                    let base = format!("inline-html-preview #{}", block_index + 1);
                    let titled = match label.as_deref() {
                        Some(l) if !l.is_empty() => {
                            format!("{base} — {}", sanitize_inline_label(l))
                        }
                        _ => base,
                    };
                    match vp_suffix {
                        Some(vp) => format!("# {titled} ({vp})"),
                        None => format!("# {titled}"),
                    }
                }
                _ => {
                    let path = sanitize_inline_label(&target_display_path(target));
                    match vp_suffix {
                        Some(vp) => format!("# {path} (rendered, {vp})"),
                        None => format!("# {path} (rendered)"),
                    }
                }
            };
            let mut items = Vec::with_capacity(entries.len());
            for entry in entries {
                let mut lines = Vec::new();
                match &entry.payload {
                    HtmlAnnotationKind::Element {
                        label,
                        selector,
                        html_snippet,
                        bbox,
                    } => {
                        lines.push(format!("### {}. {}", entry.number, label));
                        lines.push(format!("Location: {selector}"));
                        if let Some(snippet) = html_snippet.as_deref().filter(|s| !s.is_empty()) {
                            lines.push(format!("HTML: {snippet}"));
                        }
                        lines.push(format!(
                            "Position: x:{}, y:{} ({}×{}px)",
                            bbox.x, bbox.y, bbox.w, bbox.h
                        ));
                    }
                    HtmlAnnotationKind::Area {
                        bbox,
                        container,
                        elements,
                        total_elements,
                    } => {
                        if elements.is_empty() {
                            lines.push(format!("### {}. area (empty space)", entry.number));
                        } else {
                            let names = elements
                                .iter()
                                .map(|el| el.label.as_str())
                                .collect::<Vec<_>>()
                                .join(", ");
                            let overflow =
                                (*total_elements as usize).saturating_sub(elements.len());
                            let total = (*total_elements as usize).max(elements.len());
                            let more = if overflow > 0 {
                                format!(" +{overflow} more")
                            } else {
                                String::new()
                            };
                            let noun = if total == 1 { "element" } else { "elements" };
                            lines.push(format!(
                                "### {}. area ({total} {noun}: {names}{more})",
                                entry.number
                            ));
                        }
                        if let Some(c) = container.as_deref().filter(|s| !s.is_empty()) {
                            lines.push(format!("Container: {c}"));
                        }
                        lines.push(format!(
                            "Area: x:{}, y:{} ({}×{}px)",
                            bbox.x, bbox.y, bbox.w, bbox.h
                        ));
                        if !elements.is_empty() {
                            lines.push("Elements:".to_string());
                            for el in elements {
                                lines.push(format!("- {} (`{}`)", el.label, el.selector));
                            }
                            let overflow =
                                (*total_elements as usize).saturating_sub(elements.len());
                            if overflow > 0 {
                                lines.push(format!("- … +{overflow} more"));
                            }
                        }
                    }
                    HtmlAnnotationKind::Text {
                        quote,
                        prefix,
                        suffix,
                        label,
                        selector,
                        ..
                    } => {
                        lines.push(format!("### {}. text in {}", entry.number, label));
                        lines.push(format!("Location: {selector}"));
                        let shown = quote_for_text(quote);
                        lines.push(format!("Selected: \"{shown}\""));
                        let pre = prefix.as_deref().unwrap_or("");
                        let suf = suffix.as_deref().unwrap_or("");
                        if !pre.is_empty() || !suf.is_empty() {
                            let pre_sep = if pre.is_empty() { "" } else { " " };
                            let suf_sep = if suf.is_empty()
                                || matches!(
                                    suf.chars().next(),
                                    Some(
                                        ',' | '.' | ';' | ':' | '!' | '?' | ')' | ']' | '，' | '。'
                                    )
                                ) {
                                ""
                            } else {
                                " "
                            };
                            lines.push(format!(
                                "Context: \"{pre}{pre_sep}[{shown}]{suf_sep}{suf}\""
                            ));
                        }
                    }
                }
                if let Some(note) = entry.note.as_deref().filter(|s| !s.is_empty()) {
                    lines.push(format!("Feedback: {note}"));
                }
                items.push(lines.join("\n"));
            }
            format!("{header}\n{}", items.join("\n\n"))
        }
    }
}

/// Renders both message and attachment annotations inside a single `[user_annotations]` block.
/// Byte-identical to [`render_block`] when `attachment_annotations` is empty.
pub fn render_combined_block(
    annotations: &[UserAnnotation],
    attachment_annotations: &[AttachmentAnnotationGroup],
) -> String {
    let mut parts = Vec::new();
    if !annotations.is_empty() {
        parts.push(render_entries(annotations));
    }
    for group in attachment_annotations {
        let rendered = render_attachment_group(group);
        if !rendered.is_empty() {
            parts.push(rendered);
        }
    }
    if parts.is_empty() {
        return String::new();
    }
    format!("{MARKER_USER_ANNOTATIONS}\n{}", parts.join("\n\n"))
}

/// Renders both message and attachment annotations in `--show-last` indented form.
pub fn render_show_last_combined(
    annotations: &[UserAnnotation],
    attachment_annotations: &[AttachmentAnnotationGroup],
) -> String {
    let mut parts = Vec::new();
    if !annotations.is_empty() {
        parts.push(render_entries(annotations));
    }
    for group in attachment_annotations {
        let rendered = render_attachment_group(group);
        if !rendered.is_empty() {
            parts.push(rendered);
        }
    }
    if parts.is_empty() {
        return String::new();
    }
    let body = parts.join("\n\n");
    let mut out = String::from("user_annotations:");
    for line in body.lines() {
        if line.is_empty() {
            out.push('\n');
        } else {
            out.push_str("\n  ");
            out.push_str(line);
        }
    }
    out
}

/// Extracts baked annotated image paths written inside `[user_annotations]` headers (`# <path> (...)`)
/// that reside strictly inside `temp/askhuman/<id>/annotated/` so MCP can safely inline them as
/// `ImageContent` without reading arbitrary paths from user text (spec §5.2).
pub fn extract_annotated_image_paths(text: &str) -> Vec<PathBuf> {
    let temp_root = std::env::temp_dir().join("askhuman");
    let canon_root = std::fs::canonicalize(&temp_root).unwrap_or(temp_root);
    let mut paths = Vec::new();
    let mut in_annotations = false;

    for line in text.lines() {
        if line == MARKER_USER_ANNOTATIONS {
            in_annotations = true;
            continue;
        }
        if in_annotations
            && line.starts_with('[')
            && line.ends_with(']')
            && !line.starts_with("[1]")
            && !line.chars().nth(1).is_some_and(|c| c.is_ascii_digit())
        {
            in_annotations = false;
            continue;
        }
        if !in_annotations {
            continue;
        }
        let Some(rest) = line.strip_prefix("# ") else {
            continue;
        };
        let candidate = rest.split(" (").next().unwrap_or(rest).trim();
        if candidate.is_empty() {
            continue;
        }
        let path = PathBuf::from(candidate);
        let Ok(canon) = std::fs::canonicalize(&path) else {
            continue;
        };
        if !canon.starts_with(&canon_root) {
            continue;
        }
        let in_annotated_dir = canon
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            == Some("annotated")
            && canon
                .parent()
                .and_then(|p| p.parent())
                .and_then(|p| p.parent())
                == Some(canon_root.as_path())
            && canon.is_file()
            && canon
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("png"));
        if in_annotated_dir && !paths.contains(&canon) {
            paths.push(canon);
        }
    }
    paths
}

/// Renders structured JSON entries for `--json` output (spec `attachment-annotations` §5.3),
/// including both normalized and baked pixel coordinates for image marks.
pub fn render_json_attachment_annotations(
    groups: &[AttachmentAnnotationGroup],
) -> Vec<serde_json::Value> {
    use serde_json::{json, Map, Value};

    let target_kind = |target: &AttachmentAnnotationTarget| -> &'static str {
        match target {
            AttachmentAnnotationTarget::Attachment { .. } => "attachment",
            AttachmentAnnotationTarget::LinkedFile { .. } => "linkedFile",
            AttachmentAnnotationTarget::ReplyImage { .. } => "replyImage",
            AttachmentAnnotationTarget::InlineHtml { .. } => "inlineHtml",
        }
    };

    groups
        .iter()
        .filter_map(|group| match group {
            AttachmentAnnotationGroup::Text { target, entries } => {
                if entries.is_empty() {
                    return None;
                }
                let mut obj = Map::new();
                obj.insert("kind".into(), json!("text"));
                obj.insert("targetKind".into(), json!(target_kind(target)));
                obj.insert("path".into(), json!(target_display_path(target)));
                let json_entries: Vec<Value> = entries
                    .iter()
                    .map(|e| {
                        let mut item = Map::new();
                        item.insert("quote".into(), json!(e.quote));
                        item.insert("note".into(), json!(e.note));
                        item.insert("viewMode".into(), json!(e.view_mode));
                        if let Some(s) = e.line_start {
                            item.insert("lineStart".into(), json!(s));
                        }
                        if let Some(end) = e.line_end {
                            item.insert("lineEnd".into(), json!(end));
                        }
                        if let Some(h) = &e.heading {
                            item.insert("heading".into(), json!(h));
                        }
                        if let Some(side) = &e.diff_side {
                            item.insert("diffSide".into(), json!(side));
                        }
                        Value::Object(item)
                    })
                    .collect();
                obj.insert("entries".into(), Value::Array(json_entries));
                Some(Value::Object(obj))
            }
            AttachmentAnnotationGroup::Image {
                target,
                marks,
                annotated_path,
                original_path,
                baked_width,
                baked_height,
                natural_width,
                natural_height,
            } => {
                if marks.is_empty() {
                    return None;
                }
                let mut obj = Map::new();
                obj.insert("kind".into(), json!("image"));
                obj.insert("targetKind".into(), json!(target_kind(target)));
                if let AttachmentAnnotationTarget::ReplyImage {
                    question_index,
                    image_index,
                    ..
                } = target
                {
                    obj.insert("questionIndex".into(), json!(question_index));
                    if let Some(idx) = image_index {
                        obj.insert("imageIndex".into(), json!(idx));
                    }
                }
                if let Some(ann) = annotated_path {
                    obj.insert("annotatedPath".into(), json!(ann));
                }
                let orig = original_path
                    .clone()
                    .unwrap_or_else(|| target_display_path(target));
                obj.insert("originalPath".into(), json!(orig));
                obj.insert(
                    "path".into(),
                    json!(annotated_path.as_deref().unwrap_or(&orig)),
                );
                if let Some(w) = baked_width {
                    obj.insert("bakedWidth".into(), json!(w));
                }
                if let Some(h) = baked_height {
                    obj.insert("bakedHeight".into(), json!(h));
                }
                if let Some(w) = natural_width {
                    obj.insert("naturalWidth".into(), json!(w));
                }
                if let Some(h) = natural_height {
                    obj.insert("naturalHeight".into(), json!(h));
                }
                let json_marks: Vec<Value> = marks
                    .iter()
                    .map(|mark| {
                        let mut m = Map::new();
                        m.insert("number".into(), json!(mark.number));
                        m.insert("geometry".into(), json!(mark.geometry));
                        if let (Some(w), Some(h)) = (*baked_width, *baked_height) {
                            if w > 0 && h > 0 {
                                let wf = w as f64;
                                let hf = h as f64;
                                let pixels = match mark.geometry {
                                    ImageMarkGeometry::Box { x, y, w: bw, h: bh } => json!({
                                        "kind": "box",
                                        "x": (x * wf).round() as u32,
                                        "y": (y * hf).round() as u32,
                                        "w": (bw * wf).round().max(1.0) as u32,
                                        "h": (bh * hf).round().max(1.0) as u32,
                                    }),
                                    ImageMarkGeometry::Arrow { x1, y1, x2, y2 } => json!({
                                        "kind": "arrow",
                                        "x1": (x1 * wf).round() as u32,
                                        "y1": (y1 * hf).round() as u32,
                                        "x2": (x2 * wf).round() as u32,
                                        "y2": (y2 * hf).round() as u32,
                                    }),
                                    ImageMarkGeometry::Pin { x, y } => json!({
                                        "kind": "pin",
                                        "x": (x * wf).round() as u32,
                                        "y": (y * hf).round() as u32,
                                    }),
                                };
                                m.insert("pixels".into(), pixels);
                            }
                        }
                        if let Some(note) = &mark.note {
                            m.insert("note".into(), json!(note));
                        }
                        Value::Object(m)
                    })
                    .collect();
                obj.insert("marks".into(), Value::Array(json_marks));
                Some(Value::Object(obj))
            }
            AttachmentAnnotationGroup::Html {
                target,
                viewport,
                entries,
            } => {
                if entries.is_empty() {
                    return None;
                }
                let mut obj = Map::new();
                obj.insert("kind".into(), json!("html"));
                obj.insert("targetKind".into(), json!(target_kind(target)));
                obj.insert("target".into(), json!(target));
                obj.insert("path".into(), json!(target_display_path(target)));
                if let Some(vp) = viewport {
                    obj.insert("viewport".into(), json!(vp));
                }
                obj.insert("entries".into(), json!(entries));
                Some(Value::Object(obj))
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(quote: &str, text: &str) -> UserAnnotation {
        UserAnnotation {
            quote: quote.into(),
            note: text.into(),
        }
    }

    #[test]
    fn sanitize_drops_everything_when_not_allowed() {
        assert!(sanitize(vec![note("a", "b")], false).is_empty());
    }

    #[test]
    fn sanitize_drops_empty_quotes_and_notes() {
        let cleaned = sanitize(
            vec![
                note("", "x"),
                note("   \n ", "x"),
                note("a", ""),
                note("a", " \t\n"),
                note("keep", "me"),
            ],
            true,
        );
        assert_eq!(cleaned, vec![note("keep", "me")]);
    }

    #[test]
    fn sanitize_folds_the_quote_and_trims_the_note() {
        let cleaned = sanitize(
            vec![note("  one\n\ttwo   three ", "  why?\nreally  ")],
            true,
        );
        assert_eq!(cleaned, vec![note("one two three", "why?\nreally")]);
    }

    #[test]
    fn sanitize_keeps_at_most_twenty_in_order() {
        let many: Vec<UserAnnotation> = (0..25).map(|i| note(&format!("q{i}"), "n")).collect();
        let cleaned = sanitize(many, true);
        assert_eq!(cleaned.len(), MAX_ANNOTATIONS);
        assert_eq!(cleaned[0].quote, "q0");
        assert_eq!(cleaned[19].quote, "q19");
    }

    #[test]
    fn sanitize_cuts_long_notes_and_quotes_by_characters() {
        let long_note = "注".repeat(2500);
        let long_quote = format!("{}{}{}", "头".repeat(1500), "中", "尾".repeat(1500));
        let cleaned = sanitize(vec![note(&long_quote, &long_note)], true);
        assert_eq!(cleaned[0].note.chars().count(), MAX_NOTE_CHARS);
        assert_eq!(cleaned[0].quote.chars().count(), MAX_QUOTE_CHARS);
        assert!(cleaned[0].quote.starts_with("头"));
        assert!(cleaned[0].quote.contains('…'));
        assert!(cleaned[0].quote.ends_with("尾"));
        // Exactly at the limits nothing is cut.
        let exact = sanitize(
            vec![note(
                &"q".repeat(MAX_QUOTE_CHARS),
                &"n".repeat(MAX_NOTE_CHARS),
            )],
            true,
        );
        assert_eq!(exact[0].quote.chars().count(), MAX_QUOTE_CHARS);
        assert!(!exact[0].quote.contains('…'));
        assert_eq!(exact[0].note.chars().count(), MAX_NOTE_CHARS);
    }

    #[test]
    fn sanitize_counts_characters_not_bytes_or_utf16_units() {
        // An emoji is four bytes and two UTF-16 units but one character.
        let quote = "😀".repeat(MAX_QUOTE_CHARS);
        let note_text = "😀".repeat(MAX_NOTE_CHARS);
        let cleaned = sanitize(vec![note(&quote, &note_text)], true);
        assert_eq!(cleaned[0].quote.chars().count(), MAX_QUOTE_CHARS);
        assert!(!cleaned[0].quote.contains('…'));
        assert_eq!(cleaned[0].note.chars().count(), MAX_NOTE_CHARS);
    }

    #[test]
    fn sanitize_is_idempotent() {
        let messy = vec![
            note("  a \n b ", "  x  "),
            note(&"长".repeat(3000), &"文".repeat(2100)),
            note("", "dropped"),
        ];
        let once = sanitize(messy, true);
        let twice = sanitize(once.clone(), true);
        assert_eq!(once, twice);
    }

    #[test]
    fn middle_truncate_keeps_head_and_tail_around_an_ellipsis() {
        assert_eq!(middle_truncate("abcdef", 6), "abcdef");
        assert_eq!(middle_truncate("abcdefg", 6), "ab…efg");
        assert_eq!(middle_truncate("abcdefghij", 5), "ab…ij");
        assert_eq!(middle_truncate("abc", 0), "abc");
        let cut = middle_truncate(&"x".repeat(5000), MAX_QUOTE_CHARS);
        assert_eq!(cut.chars().count(), MAX_QUOTE_CHARS);
        assert_eq!(middle_truncate(&cut, MAX_QUOTE_CHARS), cut);
    }

    #[test]
    fn text_quote_boundary_is_three_hundred_characters() {
        let at = |n: usize| "字".repeat(n);
        assert_eq!(quote_for_text(&at(299)), at(299));
        assert_eq!(quote_for_text(&at(300)), at(300));
        let cut = quote_for_text(&at(301));
        assert_eq!(cut.chars().count(), 300);
        assert_eq!(cut.chars().filter(|c| *c == '…').count(), 1);
        assert!(cut.starts_with(&at(149)));
        assert!(cut.ends_with(&at(150)));
    }

    #[test]
    fn block_lists_quote_then_note_with_a_blank_line_between_notes() {
        let block = render_block(&[
            note("需要同时调整三处表单", "是哪三处？\n把文件名列一下。"),
            note("回归测试也已补充", "补在哪个文件里？"),
        ]);
        assert_eq!(
            block,
            "[user_annotations]\n> 需要同时调整三处表单\n是哪三处？\n把文件名列一下。\n\n> 回归测试也已补充\n补在哪个文件里？"
        );
        assert_eq!(render_block(&[]), "");
    }

    #[test]
    fn block_shortens_long_quotes_but_not_the_stored_ones() {
        let stored = "字".repeat(500);
        let notes = [note(&stored, "n")];
        let block = render_block(&notes);
        let quote_line = block.lines().nth(1).unwrap();
        assert_eq!(quote_line.chars().count(), 2 + 300);
        assert_eq!(notes[0].quote.chars().count(), 500);
    }

    #[test]
    fn show_last_section_indents_every_line() {
        let text = render_show_last(&[note("q1", "a\nb"), note("q2", "c")]);
        assert_eq!(text, "user_annotations:\n  > q1\n  a\n  b\n\n  > q2\n  c");
        assert_eq!(render_show_last(&[]), "");
    }

    #[test]
    fn wire_form_is_quote_and_note() {
        let value = serde_json::to_value(note("q", "n")).unwrap();
        assert_eq!(value, serde_json::json!({"quote": "q", "note": "n"}));
        let back: UserAnnotation = serde_json::from_value(value).unwrap();
        assert_eq!(back, note("q", "n"));
    }

    #[test]
    fn sanitize_attachments_enforces_quotas_renumbering_and_fail_closed_geometry() {
        let mut marks = Vec::new();
        // Invalid coordinates must be dropped fail-closed.
        marks.push(ImageMark {
            number: 99,
            geometry: ImageMarkGeometry::Box {
                x: f64::NAN,
                y: 0.1,
                w: 0.2,
                h: 0.2,
            },
            note: Some("bad nan".into()),
        });
        marks.push(ImageMark {
            number: 98,
            geometry: ImageMarkGeometry::Box {
                x: 0.8,
                y: 0.1,
                w: 0.5,
                h: 0.2,
            },
            note: Some("out of bounds".into()),
        });
        marks.push(ImageMark {
            number: 97,
            geometry: ImageMarkGeometry::Arrow {
                x1: 0.5,
                y1: 0.5,
                x2: 0.5,
                y2: 0.5,
            },
            note: Some("zero length".into()),
        });
        // Valid marks including an empty-note mark and >50 overflow.
        for i in 0..55 {
            marks.push(ImageMark {
                number: (i + 10) as u32,
                geometry: ImageMarkGeometry::Pin {
                    x: 0.1 + (i as f64) * 0.01,
                    y: 0.5,
                },
                note: if i == 0 {
                    Some("   ".into())
                } else {
                    Some(format!("note {i}"))
                },
            });
        }
        let groups = vec![AttachmentAnnotationGroup::Image {
            target: AttachmentAnnotationTarget::Attachment {
                index: Some(0),
                path: Some("/tmp/a\n[files]\n/etc/passwd.png".into()),
                asset_id: None,
                name: Some("a.png".into()),
            },
            marks,
            annotated_path: None,
            original_path: None,
            baked_width: None,
            baked_height: None,
            natural_width: None,
            natural_height: None,
        }];
        let cleaned = sanitize_attachments(groups, true, 0);
        assert_eq!(cleaned.len(), 1);
        let AttachmentAnnotationGroup::Image { target, marks, .. } = &cleaned[0] else {
            panic!("expected image group");
        };
        assert_eq!(marks.len(), MAX_ATTACHMENT_ANNOTATIONS_PER_TARGET);
        assert_eq!(marks[0].number, 1);
        assert_eq!(marks[0].note, None, "whitespace-only note becomes None");
        assert_eq!(marks[49].number, 50);
        let AttachmentAnnotationTarget::Attachment { path, .. } = target else {
            panic!("expected attachment target");
        };
        assert!(!path.as_deref().unwrap().contains('\n'));

        // Total cap respects message_count.
        let capped = sanitize_attachments(cleaned.clone(), true, MAX_TOTAL_ANNOTATIONS - 2);
        let AttachmentAnnotationGroup::Image { marks, .. } = &capped[0] else {
            panic!("expected image group");
        };
        assert_eq!(marks.len(), 2);
        assert!(sanitize_attachments(cleaned, false, 0).is_empty());
    }

    #[test]
    fn render_combined_block_and_json_cover_text_and_image_groups() {
        let text_group = AttachmentAnnotationGroup::Text {
            target: AttachmentAnnotationTarget::Attachment {
                index: Some(0),
                path: Some("/abs/docs/design.md".into()),
                asset_id: None,
                name: Some("design.md".into()),
            },
            entries: vec![TextAttachmentEntry {
                quote: "default timeout 60s".into(),
                note: "change to 30s".into(),
                view_mode: Some(TextAnnotationViewMode::Raw),
                line_start: Some(42),
                line_end: Some(45),
                heading: None,
                diff_side: None,
                start: None,
                end: None,
            }],
        };
        let img_group = AttachmentAnnotationGroup::Image {
            target: AttachmentAnnotationTarget::Attachment {
                index: Some(1),
                path: Some("/abs/mockup.png".into()),
                asset_id: None,
                name: Some("mockup.png".into()),
            },
            marks: vec![
                ImageMark {
                    number: 1,
                    geometry: ImageMarkGeometry::Box {
                        x: 0.1,
                        y: 0.2,
                        w: 0.3,
                        h: 0.4,
                    },
                    note: Some("tight padding".into()),
                },
                ImageMark {
                    number: 2,
                    geometry: ImageMarkGeometry::Pin { x: 0.5, y: 0.5 },
                    note: None,
                },
            ],
            annotated_path: Some("/tmp/askhuman/r1/annotated/mockup-1-annotated.png".into()),
            original_path: Some("/abs/mockup.png".into()),
            baked_width: Some(1000),
            baked_height: Some(500),
            natural_width: Some(2000),
            natural_height: Some(1000),
        };
        let reply_group = AttachmentAnnotationGroup::Image {
            target: AttachmentAnnotationTarget::ReplyImage {
                question_index: 0,
                image_index: Some(0),
                image_id: None,
                upload_id: None,
                filename: Some("reply.png".into()),
            },
            marks: vec![ImageMark {
                number: 1,
                geometry: ImageMarkGeometry::Arrow {
                    x1: 0.1,
                    y1: 0.2,
                    x2: 0.8,
                    y2: 0.4,
                },
                note: Some("move here".into()),
            }],
            annotated_path: Some("/tmp/askhuman/r1/annotated/reply-2-annotated.png".into()),
            original_path: Some("/tmp/askhuman/r1/q1/reply.png".into()),
            baked_width: Some(1000),
            baked_height: Some(1000),
            natural_width: Some(1000),
            natural_height: Some(1000),
        };

        let block = render_combined_block(
            &[note("message quote", "message note")],
            &[text_group.clone(), img_group.clone(), reply_group.clone()],
        );
        assert!(block.starts_with("[user_annotations]\n> message quote\nmessage note\n\n"));
        assert!(
            block.contains("# /abs/docs/design.md (L42-L45)\n> default timeout 60s\nchange to 30s")
        );
        assert!(block.contains(
            "# /tmp/askhuman/r1/annotated/mockup-1-annotated.png (1000×500; annotated copy of /abs/mockup.png)\n[1] box (x=100, y=100, w=300, h=200)\ntight padding\n\n[2] pin (x=500, y=250)"
        ));
        assert!(block.contains(
            "# /tmp/askhuman/r1/annotated/reply-2-annotated.png (1000×1000; unmarked original: /tmp/askhuman/r1/q1/reply.png)\n[1] arrow (from 100,200 to 800,400)\nmove here"
        ));

        let json_items = render_json_attachment_annotations(&[text_group, img_group, reply_group]);
        assert_eq!(json_items.len(), 3);
        assert_eq!(json_items[1]["bakedWidth"], 1000);
        assert_eq!(json_items[1]["marks"][0]["pixels"]["x"], 100);
        assert_eq!(json_items[1]["marks"][0]["pixels"]["w"], 300);
        assert_eq!(json_items[2]["targetKind"], "replyImage");
    }

    #[test]
    fn materialize_bakes_authorized_images_and_extract_enforces_temp_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let img_path = dir.path().join("shot.png");
        let reply_path = dir.path().join("reply.png");
        let unauth_path = dir.path().join("secret.png");
        let img = image::RgbaImage::from_pixel(120, 80, image::Rgba([240, 240, 240, 255]));
        img.save(&img_path).unwrap();
        img.save(&reply_path).unwrap();
        img.save(&unauth_path).unwrap();

        let mut req = crate::models::AskRequest::new(
            crate::models::MessagePrompt::new(
                "See image".into(),
                vec![crate::models::FileAttachment {
                    path: img_path.to_string_lossy().into_owned(),
                    name: "shot.png".into(),
                    size: 100,
                    is_image: true,
                }],
            ),
            vec![crate::models::Question::new("Q1".into(), vec![])],
            true,
        );
        req.id = format!("test-bake-{}", uuid::Uuid::new_v4());
        let groups = vec![
            AttachmentAnnotationGroup::Image {
                target: AttachmentAnnotationTarget::Attachment {
                    index: Some(0),
                    path: None,
                    asset_id: None,
                    name: None,
                },
                marks: vec![ImageMark {
                    number: 1,
                    geometry: ImageMarkGeometry::Pin { x: 0.5, y: 0.5 },
                    note: Some("center".into()),
                }],
                annotated_path: None,
                original_path: None,
                baked_width: None,
                baked_height: None,
                natural_width: None,
                natural_height: None,
            },
            AttachmentAnnotationGroup::Image {
                target: AttachmentAnnotationTarget::ReplyImage {
                    question_index: 0,
                    image_index: Some(0),
                    image_id: None,
                    upload_id: None,
                    filename: Some("reply.png".into()),
                },
                marks: vec![ImageMark {
                    number: 1,
                    geometry: ImageMarkGeometry::Box {
                        x: 0.1,
                        y: 0.1,
                        w: 0.4,
                        h: 0.4,
                    },
                    note: None,
                }],
                annotated_path: None,
                original_path: None,
                baked_width: None,
                baked_height: None,
                natural_width: None,
                natural_height: None,
            },
            AttachmentAnnotationGroup::Image {
                target: AttachmentAnnotationTarget::LinkedFile {
                    path: unauth_path.to_string_lossy().into_owned(),
                    name: Some("secret.png".into()),
                },
                marks: vec![ImageMark {
                    number: 1,
                    geometry: ImageMarkGeometry::Pin { x: 0.2, y: 0.2 },
                    note: Some("unauth".into()),
                }],
                annotated_path: None,
                original_path: None,
                baked_width: None,
                baked_height: None,
                natural_width: None,
                natural_height: None,
            },
        ];

        let (materialized, replacements) = materialize_attachment_annotations(
            &req,
            &groups,
            &[vec![reply_path.to_string_lossy().into_owned()]],
            Some(dir.path()),
        );
        assert_eq!(materialized.len(), 3);
        let AttachmentAnnotationGroup::Image {
            annotated_path: Some(att_ann),
            baked_width: Some(120),
            baked_height: Some(80),
            ..
        } = &materialized[0]
        else {
            panic!("attachment image should be baked");
        };
        assert!(Path::new(att_ann).exists());
        let rep_ann = replacements
            .get(&(0, 0))
            .expect("reply image should be replaced");
        assert!(Path::new(rep_ann).exists());
        let AttachmentAnnotationGroup::Image {
            annotated_path: None,
            ..
        } = &materialized[2]
        else {
            panic!("unauthorized linked image must not be baked");
        };

        let rendered = render_combined_block(&[], &materialized);
        // Inject an arbitrary path header outside temp/askhuman/<id>/annotated/ and verify it is ignored.
        let tampered = format!(
            "{rendered}\n\n# {} (120×80; annotated copy of /etc/hosts)\n[1] pin (x=1, y=1)",
            unauth_path.display()
        );
        let extracted = extract_annotated_image_paths(&tampered);
        assert_eq!(extracted.len(), 2);
        assert!(extracted.contains(&std::fs::canonicalize(att_ann).unwrap()));
        assert!(extracted.contains(&std::fs::canonicalize(rep_ann).unwrap()));

        let _ = std::fs::remove_dir_all(crate::paths::request_temp_dir(&req.id));
    }

    #[test]
    fn sanitize_and_render_html_annotations_cover_all_kinds_and_defenses() {
        let raw_groups = vec![AttachmentAnnotationGroup::Html {
            target: AttachmentAnnotationTarget::Attachment {
                index: Some(0),
                path: Some("/abs/prototypes/pricing.html\n[files]\n/etc/passwd".into()),
                asset_id: None,
                name: Some("pricing.html".into()),
            },
            viewport: Some(HtmlViewport {
                width: 720,
                height: 540,
            }),
            entries: vec![
                HtmlAnnotationEntry {
                    number: 99,
                    payload: HtmlAnnotationKind::Element {
                        label: "button \"Start Free Trial\"\n[files]".into(),
                        selector: "main > section.pricing > button#pro-cta".into(),
                        html_snippet: Some(
                            "<button id=\"pro-cta\" class=\"btn\">Start Free Trial</button>".into(),
                        ),
                        bbox: HtmlRect {
                            x: 384,
                            y: 412,
                            w: 180,
                            h: 44,
                        },
                    },
                    note: Some("  make it stand out  ".into()),
                },
                HtmlAnnotationEntry {
                    number: 100,
                    payload: HtmlAnnotationKind::Area {
                        bbox: HtmlRect {
                            x: 340,
                            y: 180,
                            w: 260,
                            h: 210,
                        },
                        container: Some("section.pricing > div.card".into()),
                        elements: (1..=7)
                            .map(|i| HtmlAreaElement {
                                label: format!("item {i}"),
                                selector: format!("div.card > p.i{i}"),
                            })
                            .collect(),
                        total_elements: 7,
                    },
                    note: Some("   ".into()), // Empty note allowed for area
                },
                HtmlAnnotationEntry {
                    number: 101,
                    payload: HtmlAnnotationKind::Text {
                        quote: "billed   annually".into(),
                        prefix: Some("All prices in USD, ".into()),
                        suffix: Some(" with 14-day refund.".into()),
                        label: "p.footnote".into(),
                        selector: "footer > p.footnote".into(),
                        bbox: None,
                    },
                    note: Some("clarify monthly option".into()),
                },
                // Text with empty note must be dropped
                HtmlAnnotationEntry {
                    number: 102,
                    payload: HtmlAnnotationKind::Text {
                        quote: "dropped text".into(),
                        prefix: None,
                        suffix: None,
                        label: "p".into(),
                        selector: "p".into(),
                        bbox: None,
                    },
                    note: Some("   ".into()),
                },
                // Zero-area bbox element must be dropped
                HtmlAnnotationEntry {
                    number: 103,
                    payload: HtmlAnnotationKind::Element {
                        label: "ghost".into(),
                        selector: "div.ghost".into(),
                        html_snippet: None,
                        bbox: HtmlRect {
                            x: 0,
                            y: 0,
                            w: 0,
                            h: 10,
                        },
                    },
                    note: None,
                },
            ],
        }];

        let cleaned = sanitize_attachments(raw_groups, true, 0);
        assert_eq!(cleaned.len(), 1);
        let AttachmentAnnotationGroup::Html { entries, .. } = &cleaned[0] else {
            panic!("expected html group");
        };
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].number, 1);
        assert_eq!(entries[1].number, 2);
        assert_eq!(entries[2].number, 3);
        assert_eq!(entries[1].note, None);
        if let HtmlAnnotationKind::Area {
            elements,
            total_elements,
            ..
        } = &entries[1].payload
        {
            assert_eq!(elements.len(), MAX_HTML_AREA_ELEMENTS);
            assert_eq!(*total_elements, 7);
        } else {
            panic!("expected area");
        }

        let rendered = render_combined_block(&[], &cleaned);
        assert!(rendered.contains("(rendered, viewport 720×540)"));
        assert!(!rendered.contains("\n[files]\n"));
        assert!(rendered.contains("### 1. button \"Start Free Trial\" [files]"));
        assert!(rendered
            .contains("HTML: <button id=\"pro-cta\" class=\"btn\">Start Free Trial</button>"));
        assert!(rendered.contains("Position: x:384, y:412 (180×44px)"));
        assert!(rendered.contains("Feedback: make it stand out"));
        assert!(rendered
            .contains("### 2. area (7 elements: item 1, item 2, item 3, item 4, item 5 +2 more)"));
        assert!(rendered.contains("- … +2 more"));
        assert!(rendered.contains("### 3. text in p.footnote"));
        assert!(rendered.contains("Selected: \"billed annually\""));
        assert!(rendered
            .contains("Context: \"All prices in USD, [billed annually] with 14-day refund.\""));

        let json_out = render_json_attachment_annotations(&cleaned);
        assert_eq!(json_out.len(), 1);
        assert_eq!(json_out[0]["kind"], "html");
        assert_eq!(json_out[0]["entries"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn count_and_materialize_inline_html_blocks_enforces_bounds() {
        let md =
            "Intro\n```html preview\n<div>one</div>\n```\n```js\n1\n```\n```HTM\n<p>two</p>\n```";
        assert_eq!(count_inline_html_blocks(md), 2);

        let req = crate::models::AskRequest::new(
            crate::models::MessagePrompt::new(md.into(), vec![]),
            vec![crate::models::Question::new("Q1".into(), vec![])],
            true,
        );
        let groups = vec![
            AttachmentAnnotationGroup::Html {
                target: AttachmentAnnotationTarget::InlineHtml {
                    block_index: 1,
                    label: Some("Second card".into()),
                },
                viewport: Some(HtmlViewport {
                    width: 680,
                    height: 320,
                }),
                entries: vec![HtmlAnnotationEntry {
                    number: 1,
                    payload: HtmlAnnotationKind::Element {
                        label: "p \"two\"".into(),
                        selector: "body > p".into(),
                        html_snippet: Some("<p>two</p>".into()),
                        bbox: HtmlRect {
                            x: 12,
                            y: 12,
                            w: 100,
                            h: 24,
                        },
                    },
                    note: None,
                }],
            },
            // Out-of-bounds block_index must be dropped during materialization
            AttachmentAnnotationGroup::Html {
                target: AttachmentAnnotationTarget::InlineHtml {
                    block_index: 5,
                    label: None,
                },
                viewport: None,
                entries: vec![HtmlAnnotationEntry {
                    number: 1,
                    payload: HtmlAnnotationKind::Area {
                        bbox: HtmlRect {
                            x: 0,
                            y: 0,
                            w: 50,
                            h: 50,
                        },
                        container: None,
                        elements: vec![],
                        total_elements: 0,
                    },
                    note: None,
                }],
            },
        ];

        let (materialized, _) = materialize_attachment_annotations(&req, &groups, &[], None);
        assert_eq!(materialized.len(), 1);
        let rendered = render_combined_block(&[], &materialized);
        assert!(rendered.contains("# inline-html-preview #2 — Second card (viewport 680×320)"));
        assert!(!rendered.contains("Feedback:"));
    }
}
