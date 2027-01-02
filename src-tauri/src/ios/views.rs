//! Projections of daemon requests onto the wire views the phone renders (plan §4.4).

use std::path::{Path, PathBuf};

use crate::agents::AgentKind;
use crate::channels::ConversationOrigin;
use crate::confirm::ActionRole;
use crate::image_thumbnail;
use crate::models::{
    AskRequest, ConfirmFieldKind, ConfirmRequest, FileAttachment, DEFAULT_SOURCE_NAME,
};

use super::crypto;
use super::preview;
use super::wire::{
    AgentRef, AskView, AssetRef, ConfirmChoiceView, ConfirmDetailView, ConfirmFieldView,
    ConfirmInputView, ConfirmView, InlineAssetRef, InlineAssetStatus, MessageView, OptionView,
    ProjectRef, QuestionView, RefView, RequestView, HISTORY_THUMB_MAX_BYTES, MAX_ASSET_BYTES,
    MAX_INLINE_ASSETS, MAX_REQUEST_IMAGES, SESSION_TITLE_MAX_CHARS, THUMB_MAX_BYTES,
};

/// A file the phone may fetch with `asset.get` while the request is pending.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetSource {
    pub asset_id: String,
    pub path: PathBuf,
    pub name: String,
    pub mime: String,
    pub size: u64,
    /// SHA-256 (lowercase hex) of the file as it was when the request was built, the same value as
    /// `AssetRef::sha256`. A preview made from other bytes is not served for this asset
    /// (docs/specs/ios-attachment-traffic.md AT19). `None` for a picture of the history, whose file is read as it is,
    /// and for a file that could not be read when the request was built.
    pub sha256: Option<String>,
}

pub struct BuiltView {
    pub view: RequestView,
    pub assets: Vec<AssetSource>,
}

/// A pending Markdown document can name files in its project. Only an original message
/// attachment can use a temporary directory for the document itself.
pub(super) fn project_document(
    project: &Path,
    source: &AssetSource,
    direct: bool,
) -> Result<(PathBuf, PathBuf), &'static str> {
    if !project.is_absolute() || source.mime != "text/markdown" {
        return Err("outsideProject");
    }
    let root = project.canonicalize().map_err(|_| "outsideProject")?;
    if root.parent().is_none() || !root.is_dir() {
        return Err("outsideProject");
    }
    let document = source.path.canonicalize().map_err(|_| "notFound")?;
    if !document.starts_with(&root) {
        let temporary = |dir: &Path| {
            dir.canonicalize()
                .is_ok_and(|base| base.parent().is_some() && document.starts_with(base))
        };
        if !direct
            || !(temporary(&std::env::temp_dir()) || cfg!(unix) && temporary(Path::new("/tmp")))
        {
            return Err("outsideProject");
        }
    }
    Ok((root, document))
}

fn agent_ref(origin: &ConversationOrigin) -> AgentRef {
    AgentRef {
        kind: origin.agent_kind().unwrap_or("other").to_string(),
        label: origin
            .agent_label()
            .unwrap_or_else(|| origin.source())
            .to_string(),
    }
}

fn project_ref(origin: &ConversationOrigin) -> ProjectRef {
    ProjectRef {
        key: origin.project_key().to_string(),
        name: origin.project_name().unwrap_or_default().to_string(),
        repo: None,
    }
}

/// Source label shown next to the agent: only a custom `ASKHUMAN_SOURCE` name, since the Agent
/// itself already has its own badge.
fn source_label(origin: &ConversationOrigin) -> String {
    let source = origin.source();
    if source.eq_ignore_ascii_case(DEFAULT_SOURCE_NAME) || origin.agent_label() == Some(source) {
        String::new()
    } else {
        source.to_string()
    }
}

/// Longest model / reasoning / workspace strings carried in `RequestView::session_info`.
const SESSION_MODEL_MAX_CHARS: usize = 80;
const SESSION_REASONING_MAX_CHARS: usize = 32;
const SESSION_WORKSPACE_MAX_CHARS: usize = 512;

fn clean_single_line(raw: &str, max_chars: usize) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    Some(collapsed.chars().take(max_chars).collect())
}

fn looks_like_workspace_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.starts_with('/')
        || trimmed.starts_with('~')
        || trimmed.starts_with("\\\\")
        || (trimmed.len() >= 3
            && trimmed.as_bytes()[0].is_ascii_alphabetic()
            && trimmed.as_bytes()[1] == b':'
            && matches!(trimmed.as_bytes()[2], b'/' | b'\\'))
}

/// Convert native [`crate::agents::session_info::SessionInfo`] into the additive iOS wire snapshot.
/// Returns `None` when nothing useful is known so empty objects stay off the wire.
pub fn session_info_view(
    info: &crate::agents::session_info::SessionInfo,
    fallback_workspace: Option<&str>,
) -> Option<crate::ios::wire::RequestSessionInfo> {
    let model = info
        .model
        .as_deref()
        .and_then(|s| clean_single_line(s, SESSION_MODEL_MAX_CHARS));
    let reasoning = info
        .reasoning
        .as_deref()
        .and_then(|s| clean_single_line(s, SESSION_REASONING_MAX_CHARS));
    let workspace = info
        .workspace
        .as_deref()
        .or_else(|| fallback_workspace.filter(|s| looks_like_workspace_path(s)))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.chars()
                .take(SESSION_WORKSPACE_MAX_CHARS)
                .collect::<String>()
        });
    let context = info
        .context
        .as_ref()
        .filter(|c| c.window_tokens > 0)
        .map(|c| crate::ios::wire::ContextUsageView {
            used_tokens: c.used_tokens,
            window_tokens: c.window_tokens,
            remaining_percent: c.remaining_percent.clamp(0.0, 100.0).round() as u8,
            estimated: c.estimated,
        });
    let reported_at = info
        .reported_at
        .filter(|&secs| secs > 0)
        .map(|secs| (secs as i64).saturating_mul(1000));
    let view = crate::ios::wire::RequestSessionInfo {
        model,
        reasoning,
        speed: info.speed,
        max_mode: info.max_mode,
        context,
        workspace,
        reported_at,
    };
    if view.model.is_none()
        && view.reasoning.is_none()
        && view.speed.is_none()
        && view.max_mode.is_none()
        && view.context.is_none()
        && view.workspace.is_none()
    {
        None
    } else {
        Some(view)
    }
}

/// Keep one portable path component. Popup previews preserve dotfiles and use the attachment
/// index for unnamed files. Uploads strip leading dots so the delivered file stays visible.
pub(crate) fn safe_asset_filename(raw: &str, preview_index: Option<usize>) -> String {
    const MAX_FILENAME_BYTES: usize = 180;
    const MAX_EXTENSION_BYTES: usize = 32;

    let base: String = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap()
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            _ => c,
        })
        .collect();
    let mut name = base.trim().trim_end_matches(['.', ' ']);
    if preview_index.is_none() {
        name = name.trim_start_matches(['.', ' ']);
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext))
            if !stem.is_empty()
                && ext.len() <= MAX_EXTENSION_BYTES
                && !ext.chars().any(char::is_whitespace) =>
        {
            (stem.trim_end_matches(['.', ' ']), Some(ext))
        }
        _ => (name, None),
    };
    // Windows recognizes device names up to the first dot, even with multiple extensions.
    let device = stem
        .split('.')
        .next()
        .unwrap()
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || device
            .strip_prefix("COM")
            .or_else(|| device.strip_prefix("LPT"))
            .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']) || matches!(n, "¹" | "²" | "³"));
    let mut end = stem
        .len()
        .min(MAX_FILENAME_BYTES - ext.map_or(0, |e| e.len() + 1) - usize::from(reserved));
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    let stem = stem[..end].trim_end_matches(['.', ' ']);
    let mut result = if stem.chars().all(|c| c == '.' || c == '_') {
        preview_index.map_or_else(|| "file".to_string(), |i| format!("attachment-{i}"))
    } else if reserved {
        format!("_{stem}")
    } else {
        stem.to_string()
    };
    if let Some(ext) = ext {
        result.push('.');
        result.push_str(ext);
    }
    result
}

pub fn mime_for(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "heic" | "heif" => "image/heic",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "json" => "application/json",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "zip" => "application/zip",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        _ => "application/octet-stream",
    }
}

/// Small JPEG preview (<= 24 KB) of an image file; `None` when it cannot be decoded.
pub fn thumbnail(path: &Path) -> Option<Vec<u8>> {
    image_thumbnail::render_wire_jpeg_thumbnail(
        path,
        &[(240, 70), (200, 60), (160, 50), (120, 40)],
        THUMB_MAX_BYTES,
    )
}

const HISTORY_LADDER: &[(u32, u8)] = &[(200, 60), (160, 50), (120, 40), (96, 35)];

/// The preview of a picture in the history (docs/specs/ios-history-pictures.md HP6): smaller than a request's
/// (<= 6 KiB), because a page can carry a few dozen of them; `None` when it cannot be decoded.
pub fn history_thumbnail(path: &Path) -> Option<Vec<u8>> {
    image_thumbnail::render_wire_jpeg_thumbnail(path, HISTORY_LADDER, HISTORY_THUMB_MAX_BYTES)
}

/// Keep an already compact, decodable JPEG without another lossy encoding pass.
pub fn history_thumbnail_from_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    image_thumbnail::render_wire_jpeg_thumbnail_from_bytes(
        bytes,
        HISTORY_LADDER,
        HISTORY_THUMB_MAX_BYTES,
    )
}

/// The identifier a phone uses for one Agent session: `{kind}:{sessionId}`. `AgentView::key`,
/// `RequestView::agent_key` and `history.session.get` all carry it, so there is one place that writes it.
pub fn agent_key(kind: AgentKind, session_id: &str) -> String {
    format!("{}:{session_id}", kind.as_str())
}

/// Splits `{kind}:{sessionId}`; the session id may contain colons itself.
pub fn split_agent_key(key: &str) -> Option<(AgentKind, &str)> {
    let (kind, session_id) = key.split_once(':')?;
    let kind = AgentKind::parse(kind)?;
    (!session_id.is_empty()).then_some((kind, session_id))
}

/// A session title as a request carries it: one line (whitespace runs collapse into one space) of
/// at most `SESSION_TITLE_MAX_CHARS` characters, `None` when nothing is left.
pub fn clean_session_title(raw: &str) -> Option<String> {
    let one_line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.is_empty() {
        return None;
    }
    if one_line.chars().count() <= SESSION_TITLE_MAX_CHARS {
        return Some(one_line);
    }
    let cut: String = one_line.chars().take(SESSION_TITLE_MAX_CHARS).collect();
    Some(format!("{}…", cut.trim_end()))
}

/// SHA-256 (lowercase hex) of the file at `path`; `None` when it cannot be read or has grown past what a phone may
/// download. Blocking. The file is read in pieces, so a request with several large pictures does not hold them all.
fn file_sha256(path: &std::path::Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if total > MAX_ASSET_BYTES {
            return None;
        }
        hasher.update(&buffer[..read]);
    }
    Some(crypto::hex_lower(&hasher.finalize()))
}

pub(super) fn asset_for(
    file: &FileAttachment,
    with_thumb: bool,
) -> (AssetRef, Option<AssetSource>) {
    let asset_id = crypto::new_id();
    let mime = mime_for(&file.name).to_string();
    let too_large = file.size > MAX_ASSET_BYTES;
    let thumb = (with_thumb && file.is_image && !too_large)
        .then(|| thumbnail(std::path::Path::new(&file.path)))
        .flatten()
        .map(|bytes| crypto::b64u(&bytes));
    let sha256 = (!too_large)
        .then(|| file_sha256(std::path::Path::new(&file.path)))
        .flatten();
    let reference = AssetRef {
        asset_id: asset_id.clone(),
        name: file.name.clone(),
        size: file.size,
        mime: mime.clone(),
        is_image: file.is_image,
        thumb,
        too_large,
        gone: false,
        preview: file.is_image && !too_large && preview::eligible(&file.name, file.size),
        project_file_links: false,
        sha256: sha256.clone(),
    };
    let source = (!too_large).then(|| AssetSource {
        asset_id,
        path: PathBuf::from(&file.path),
        name: file.name.clone(),
        mime,
        size: file.size,
        sha256,
    });
    (reference, source)
}

fn allows_project_links(source: Option<&AssetSource>, project: &Path, direct: bool) -> bool {
    source.is_some_and(|source| {
        source.sha256.is_some() && project_document(project, source, direct).is_ok()
    })
}

/// Build `inline_assets` sidecar entries and matching `AssetSource`s for Markdown text blocks.
/// An ask can have no explicit files. A confirmation (`None`) cannot resolve document links.
fn build_inline_assets(
    texts: &[&str],
    base_dir: Option<&std::path::Path>,
    ask_files: Option<&[(&FileAttachment, &AssetRef)]>,
    assets: &mut Vec<AssetSource>,
    thumbs_left: &mut usize,
) -> Vec<InlineAssetRef> {
    let resolved = crate::inline_links::resolve_inline_targets(
        texts,
        base_dir,
        MAX_INLINE_ASSETS,
        MAX_ASSET_BYTES,
    );
    let mut out = Vec::with_capacity(resolved.len());
    for target in resolved {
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
        let canon = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        // Reuse an explicit `-f` attachment's AssetRef when pointing at the same file on disk.
        if let Some((_, existing_ref)) = ask_files.unwrap_or_default().iter().find(|(file, _)| {
            std::fs::canonicalize(&file.path)
                .map(|c| c == canon)
                .unwrap_or_else(|_| std::path::Path::new(&file.path) == path.as_path())
        }) {
            out.push(InlineAssetRef {
                ref_keys: target.ref_keys,
                status: InlineAssetStatus::File,
                asset: Some((*existing_ref).clone()),
                name: None,
            });
            continue;
        }
        let file = FileAttachment {
            path: path.to_string_lossy().into_owned(),
            name: target.name,
            size: target.size,
            is_image: target.is_image,
        };
        let (mut reference, source) = asset_for(&file, *thumbs_left > 0);
        if reference.thumb.is_some() {
            *thumbs_left -= 1;
        }
        reference.project_file_links = ask_files.is_some()
            && base_dir.is_some_and(|root| allows_project_links(source.as_ref(), root, false));
        assets.extend(source);
        out.push(InlineAssetRef {
            ref_keys: target.ref_keys,
            status: InlineAssetStatus::File,
            asset: Some(reference),
            name: None,
        });
    }
    out
}

/// The phone view of a question. Blocking (reads and decodes attachments and the todo store): call it from a
/// blocking context.
pub fn ask_view(
    request: &AskRequest,
    origin: &ConversationOrigin,
    created_at_ms: i64,
    sequence: u64,
) -> BuiltView {
    ask_view_with(
        request,
        origin,
        created_at_ms,
        sequence,
        &super::message_refs::resolve,
    )
}

/// [`ask_view`] with the way the todos that a text links to are looked up given by `refs`.
pub fn ask_view_with(
    request: &AskRequest,
    origin: &ConversationOrigin,
    created_at_ms: i64,
    sequence: u64,
    refs: &dyn Fn(&[&str]) -> Vec<RefView>,
) -> BuiltView {
    let mut assets = Vec::new();
    let mut files = Vec::new();
    let mut thumbs_left = MAX_REQUEST_IMAGES;
    for file in &request.message.files {
        let (mut reference, source) = asset_for(file, thumbs_left > 0);
        if reference.thumb.is_some() {
            thumbs_left -= 1;
        }
        reference.project_file_links =
            allows_project_links(source.as_ref(), Path::new(origin.project_key()), true);
        files.push(reference);
        assets.extend(source);
    }
    let mut texts: Vec<&str> = Vec::with_capacity(1 + request.questions.len());
    texts.push(request.message.text.as_str());
    for q in &request.questions {
        texts.push(q.message.as_str());
    }
    let (inline_assets, view_refs, plain_agent_titles) = if request.is_markdown {
        let base_dir = looks_like_workspace_path(origin.project_key())
            .then(|| std::path::Path::new(origin.project_key()));
        let existing: Vec<(&FileAttachment, &AssetRef)> =
            request.message.files.iter().zip(files.iter()).collect();
        (
            build_inline_assets(
                &texts,
                base_dir,
                Some(&existing),
                &mut assets,
                &mut thumbs_left,
            ),
            refs(&texts),
            std::collections::HashMap::new(),
        )
    } else {
        // Plain-text asks cannot show chips, so links are flattened below. Look up live titles
        // only when an `askhuman://agent/` link is actually present.
        let titles = if texts.iter().any(|t| crate::agent_refs::may_contain(t)) {
            super::message_refs::agent_titles_from_refs(&refs(&texts))
        } else {
            std::collections::HashMap::new()
        };
        (Vec::new(), Vec::new(), titles)
    };
    // A Markdown text keeps its inline links (`todo-ref`, `agent-ref`): the peer draws them as chips
    // (`refs` carries their state) or, when it lacks a capability, the gateway flattens them. A plain
    // text has no way to show a link, so both kinds are flattened here.
    let shown = |text: &str| -> String {
        if request.is_markdown {
            text.to_string()
        } else {
            let todo_plain = crate::todo_refs::flatten(text);
            crate::agent_refs::flatten_with(&todo_plain, |target| {
                plain_agent_titles.get(&target.key()).cloned()
            })
            .into_owned()
        }
    };
    let questions = request
        .questions
        .iter()
        .map(|question| QuestionView {
            text: shown(&question.message),
            options: question
                .predefined_options
                .iter()
                .map(|option| OptionView {
                    text: option.text.clone(),
                    recommended: option.recommended,
                    todo: option.todo_id.is_some(),
                })
                .collect(),
        })
        .collect();
    let view = RequestView {
        popup_kind: None,
        note_alert: request.note_alert,
        id: request.id.clone(),
        sequence: Some(sequence),
        kind: "ask".into(),
        created_at: created_at_ms,
        agent: agent_ref(origin),
        project: project_ref(origin),
        session_title: None,
        agent_key: None,
        session_info: None,
        source: source_label(origin),
        content_hash: String::new(),
        truncated: false,
        escalated: request.escalated.is_some(),
        ask: Some(AskView {
            quick_reply: None,
            is_markdown: request.is_markdown,
            message: MessageView {
                text: shown(&request.message.text),
                files,
            },
            questions,
            select_only: request.select_only,
            single: request.single,
            whats_next: request.whats_next,
            todo_queue: request.todo_queue,
            quick_replies: request.quick_replies.clone(),
            annotatable: request.annotatable,
            r#async: request.r#async,
            reply_mode: None,
            away_report: request.away_report,
        }),
        confirm: None,
        inline_assets,
        refs: view_refs,
    };
    BuiltView { view, assets }
}

fn role_name(role: ActionRole) -> &'static str {
    match role {
        ActionRole::Primary => "primary",
        ActionRole::Destructive => "destructive",
        ActionRole::Default => "default",
    }
}

fn field_kind_name(kind: ConfirmFieldKind) -> &'static str {
    match kind {
        ConfirmFieldKind::Text => "text",
        ConfirmFieldKind::Path => "path",
        ConfirmFieldKind::Timestamp => "timestamp",
    }
}

/// Prefix-tier variants have no level selector on the phone: only the recommended variant of a
/// group is offered (wire indices still refer to the full list).
fn variant_visible(choice: &crate::models::ConfirmChoice) -> bool {
    choice
        .variant
        .as_ref()
        .is_none_or(|variant| variant.recommended)
}

/// The view alone, for the tests that do not look at the assets behind it.
#[cfg(test)]
pub fn confirm_view(
    request: &ConfirmRequest,
    origin: &ConversationOrigin,
    sequence: u64,
) -> RequestView {
    confirm_view_with_assets(request, origin, sequence).view
}

pub fn confirm_view_with_assets(
    request: &ConfirmRequest,
    origin: &ConversationOrigin,
    sequence: u64,
) -> BuiltView {
    let form = request.choice_form_view();
    let choices: Vec<ConfirmChoiceView> = request
        .choices
        .iter()
        .enumerate()
        .filter(|(_, choice)| variant_visible(choice))
        .map(|(wire_index, choice)| ConfirmChoiceView {
            wire_index,
            label: choice.label.clone(),
            description: choice.description.clone(),
            role: role_name(choice.role).into(),
            recommended: false,
        })
        .collect();
    let offered = |index: usize| choices.iter().any(|c| c.wire_index == index);
    let default_index = form.default_index.filter(|index| offered(*index));
    let input = form.input.as_ref().map(|input| {
        let (visible_when_index, visible_when_indices) = match &input.visibility {
            crate::models::ChoiceFormInputVisibility::Always => (None, Vec::new()),
            crate::models::ChoiceFormInputVisibility::WhenIndex(index) => {
                (Some(*index), Vec::new())
            }
            crate::models::ChoiceFormInputVisibility::WhenIndices(indices) => {
                (indices.first().copied(), indices.clone())
            }
        };
        ConfirmInputView {
            id: input.id.clone(),
            label: input.label.clone(),
            placeholder: input.placeholder.clone(),
            max_chars: input.max_chars,
            visible_when_index,
            visible_when_indices,
            required: request
                .presentation
                .input()
                .is_some_and(|spec| spec.requires_value()),
        }
    });
    let mut assets = Vec::new();
    let mut thumbs_left = MAX_REQUEST_IMAGES;
    let inline_assets = if !request.detail.body_md.is_empty() {
        let base_dir = looks_like_workspace_path(origin.project_key())
            .then(|| std::path::Path::new(origin.project_key()));
        build_inline_assets(
            &[request.detail.body_md.as_str()],
            base_dir,
            None,
            &mut assets,
            &mut thumbs_left,
        )
    } else {
        Vec::new()
    };
    let view = RequestView {
        popup_kind: None,
        note_alert: false,
        id: request.id.clone(),
        sequence: Some(sequence),
        kind: "confirm".into(),
        created_at: request.created_at_ms as i64,
        agent: agent_ref(origin),
        project: project_ref(origin),
        session_title: None,
        agent_key: None,
        session_info: None,
        source: source_label(origin),
        content_hash: String::new(),
        truncated: false,
        escalated: false,
        ask: None,
        confirm: Some(ConfirmView {
            title: request.title.clone(),
            context: request
                .context
                .iter()
                .map(|field| ConfirmFieldView {
                    id: field.id.clone(),
                    label: field.label.clone(),
                    value: field.value.clone(),
                    kind: field_kind_name(field.kind).into(),
                })
                .collect(),
            detail: ConfirmDetailView {
                summary: request.detail.summary.clone(),
                body_md: request.detail.body_md.clone(),
            },
            choices,
            default_index,
            input,
            dismiss_index: Some(request.dismiss_index()),
            submit_label: form.submit_label,
            expires_at: request.expires_at_ms as i64,
        }),
        inline_assets,
        refs: Vec::new(),
    };
    BuiltView { view, assets }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        ChoiceVariant, ConfirmChoice, ConfirmDetail, ConfirmField, ConfirmInput,
        ConfirmPresentation, MessagePrompt, OptionItem, Question,
    };

    fn origin() -> ConversationOrigin {
        ConversationOrigin::new("Codex", Some("codex"), "/Users/me/work/HumanInLoop")
    }

    #[test]
    fn remote_filenames_are_portable_for_uploads_and_previews() {
        for index in [None, Some(2)] {
            for (raw, expected) in [
                (r"C:\reports\CON.foo.txt.  ", "_CON.foo.txt"),
                ("../aux .pdf", "_aux.pdf"),
                ("lPt2", "_lPt2"),
                ("COM¹.txt", "_COM¹.txt"),
                ("COM10.txt", "COM10.txt"),
            ] {
                assert_eq!(safe_asset_filename(raw, index), expected);
            }
            let name = safe_asset_filename(&format!("NUL.{}.png", "图".repeat(100)), index);
            assert!(name.starts_with("_NUL.图") && name.ends_with(".png"));
            assert!(name.len() <= 180);
            assert_eq!(safe_asset_filename(&name, index), name);
        }
        assert_eq!(safe_asset_filename("...", None), "file");
    }

    #[test]
    fn ask_view_carries_origin_options_and_flags() {
        let mut request = AskRequest::new(
            MessagePrompt {
                development: None,
                text: "Pick one".into(),
                files: Vec::new(),
            },
            vec![Question::new(
                "Which?".into(),
                vec![OptionItem::new("a", false), OptionItem::new("b", true)],
            )],
            true,
        );
        request.single = true;
        let built = ask_view(&request, &origin(), 42, 7);
        let view = built.view;
        assert_eq!(view.kind, "ask");
        assert_eq!(view.created_at, 42);
        assert_eq!(view.sequence, Some(7));
        assert_eq!(view.agent.kind, "codex");
        assert_eq!(view.agent.label, "Codex");
        assert_eq!(view.project.name, "HumanInLoop");
        assert_eq!(view.project.key, "/Users/me/work/HumanInLoop");
        let ask = view.ask.unwrap();
        assert!(ask.is_markdown && ask.single && !ask.select_only);
        assert!(!ask.r#async);
        assert_eq!(ask.reply_mode, None);
        assert_eq!(ask.questions[0].options[1].text, "b");
        assert!(ask.questions[0].options[1].recommended);
        assert!(built.assets.is_empty());
    }

    #[test]
    fn ask_view_keeps_question_text_clean_when_todos_are_omitted_for_im() {
        let mut request = AskRequest::new(
            MessagePrompt::new("Done".into(), Vec::new()),
            vec![Question::new(
                "What should we do next?".into(),
                vec![OptionItem::new("End this turn", false)],
            )
            .with_omitted_todos(6)],
            true,
        );
        request.whats_next = true;
        let ask = ask_view(&request, &origin(), 1, 1).view.ask.unwrap();
        assert_eq!(ask.questions[0].text, "What should we do next?");
    }

    const LINK: &str = "[Fix login](askhuman://todo/a1b2c3d4-0000-4000-8000-000000000001)";

    fn pending_ref() -> RefView {
        RefView::todo(
            "a1b2c3d4-0000-4000-8000-000000000001",
            "pending",
            Some("p1".into()),
        )
    }

    #[test]
    fn a_markdown_text_keeps_its_links_to_todos_and_says_how_each_stands() {
        let request = AskRequest::new(
            MessagePrompt::new(format!("About {LINK}"), Vec::new()),
            vec![Question::new(format!("Start {LINK}?"), vec![])],
            true,
        );
        let asked = std::cell::RefCell::new(Vec::new());
        let built = ask_view_with(&request, &origin(), 1, 1, &|texts| {
            asked.borrow_mut().push(
                texts
                    .iter()
                    .map(|text| text.to_string())
                    .collect::<Vec<_>>(),
            );
            vec![pending_ref()]
        });
        let ask = built.view.ask.unwrap();
        assert_eq!(ask.message.text, format!("About {LINK}"));
        assert_eq!(ask.questions[0].text, format!("Start {LINK}?"));
        assert_eq!(built.view.refs, [pending_ref()]);
        assert_eq!(
            asked.into_inner(),
            [[format!("About {LINK}"), format!("Start {LINK}?")]],
            "the message and every question are looked at, once"
        );
    }

    #[test]
    fn a_plain_text_has_no_way_to_show_a_link_so_it_is_written_out() {
        let request = AskRequest::new(
            MessagePrompt::new(format!("About {LINK}"), Vec::new()),
            vec![Question::new(format!("Start {LINK}?"), vec![])],
            false,
        );
        let built = ask_view_with(&request, &origin(), 1, 1, &|_| {
            panic!("a plain text asks about no todo")
        });
        let ask = built.view.ask.unwrap();
        assert_eq!(ask.message.text, "About 📌 Fix login (#a1b2c3d4)");
        assert_eq!(ask.questions[0].text, "Start 📌 Fix login (#a1b2c3d4)?");
        assert!(built.view.refs.is_empty());
    }

    #[test]
    fn a_plain_text_ask_flattens_agent_refs_with_live_titles_and_drops_sidecars() {
        let agent_link = "[Old](askhuman://agent/codex:0195a1b2-3c4d-7e8f)";
        let request = AskRequest::new(
            MessagePrompt::new(format!("See {agent_link} and {LINK}"), Vec::new()),
            vec![Question::new(format!("Check {agent_link}?"), vec![])],
            false,
        );
        let built = ask_view_with(&request, &origin(), 1, 1, &|_| {
            vec![RefView {
                kind: "agent".into(),
                id: "codex:0195a1b2-3c4d-7e8f".into(),
                state: "working".into(),
                project: None,
                resolved_id: Some("codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b".into()),
                agent_kind: Some("codex".into()),
                title: Some("Fix login test".into()),
                ambiguous: false,
            }]
        });
        let ask = built.view.ask.unwrap();
        assert_eq!(
            ask.message.text,
            "See [Codex] Fix login test and 📌 Fix login (#a1b2c3d4)"
        );
        assert_eq!(ask.questions[0].text, "Check [Codex] Fix login test?");
        assert!(built.view.refs.is_empty());
    }

    /// The phone offers notes on the message only for a question the Mac marked as annotatable;
    /// a view of a request that is not stays as old phones know it (the flag is not even sent).
    #[test]
    fn ask_view_says_whether_notes_may_be_written() {
        let mut request = AskRequest::new(MessagePrompt::default(), vec![], false);
        let view = ask_view(&request, &origin(), 0, 0).view;
        assert!(!view.ask.as_ref().unwrap().annotatable);
        assert!(serde_json::to_value(view.ask.unwrap())
            .unwrap()
            .get("annotatable")
            .is_none());

        request.annotatable = true;
        let ask = ask_view(&request, &origin(), 0, 0).view.ask.unwrap();
        assert!(ask.annotatable);
        assert_eq!(serde_json::to_value(ask).unwrap()["annotatable"], true);
    }

    #[test]
    fn note_views_leave_live_reply_mode_for_the_gateway() {
        let mut request = AskRequest::new(MessagePrompt::default(), vec![], false);
        request.r#async = true;
        // The daemon never marks a note annotatable; a phone that knows notes decides from `async`.
        request.annotatable = false;
        request.reply_mode = Some(crate::models::ReplyMode::Wake);
        let ask = ask_view(&request, &origin(), 0, 0).view.ask.unwrap();
        assert!(ask.r#async && !ask.annotatable);
        assert_eq!(ask.reply_mode, None);
    }

    #[test]
    fn an_away_report_view_carries_its_mark_and_other_views_omit_it() {
        let mut request = AskRequest::new(MessagePrompt::default(), vec![], false);
        request.r#async = true;
        let note = ask_view(&request, &origin(), 0, 0).view.ask.unwrap();
        assert!(!note.away_report);
        assert!(serde_json::to_value(&note)
            .unwrap()
            .get("awayReport")
            .is_none());

        request.away_report = true;
        let report = ask_view(&request, &origin(), 0, 0).view.ask.unwrap();
        assert!(report.away_report);
        assert_eq!(serde_json::to_value(&report).unwrap()["awayReport"], true);
    }

    #[test]
    fn default_source_without_an_agent_is_labelled_by_the_source_name() {
        let origin = ConversationOrigin::new(DEFAULT_SOURCE_NAME, None, "");
        let request = AskRequest::new(MessagePrompt::default(), vec![], false);
        let view = ask_view(&request, &origin, 0, 0).view;
        assert_eq!(view.agent.kind, "other");
        assert_eq!(view.agent.label, DEFAULT_SOURCE_NAME);
        assert_eq!(view.source, "");
    }

    #[test]
    fn a_session_title_is_one_short_line_or_nothing() {
        assert_eq!(clean_session_title(""), None);
        assert_eq!(clean_session_title(" \n\t "), None);
        assert_eq!(
            clean_session_title("  Fix the\n flaky   test\t"),
            Some("Fix the flaky test".into()),
            "whitespace runs collapse into one space"
        );
        let exact = "字".repeat(SESSION_TITLE_MAX_CHARS);
        assert_eq!(clean_session_title(&exact), Some(exact.clone()));
        let long = format!("{exact}尾巴");
        let cut = clean_session_title(&long).unwrap();
        assert_eq!(cut.chars().count(), SESSION_TITLE_MAX_CHARS + 1);
        assert!(cut.ends_with('…'));
        // A cut never leaves a space in front of the ellipsis.
        let spaced = format!(
            "{} {}",
            "a".repeat(SESSION_TITLE_MAX_CHARS - 1),
            "b".repeat(30)
        );
        assert!(!clean_session_title(&spaced).unwrap().ends_with(" …"));
    }

    #[test]
    fn views_start_without_a_session_title() {
        let request = AskRequest::new(MessagePrompt::default(), vec![], false);
        assert_eq!(ask_view(&request, &origin(), 0, 0).view.session_title, None);
    }

    #[test]
    fn only_rendered_thumbnails_use_the_request_and_inline_quota() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("icon.png");
        image::RgbImage::new(16, 16).save(&png).unwrap();
        let mut files = Vec::new();
        let mut markdown = String::new();
        for i in 0..MAX_REQUEST_IMAGES {
            let name = format!("{i}.svg");
            let path = dir.path().join(&name);
            std::fs::write(&path, "<svg/>").unwrap();
            markdown.push_str(&format!("![]({name})\n"));
            files.push(FileAttachment {
                path: path.display().to_string(),
                name,
                size: path.metadata().unwrap().len(),
                is_image: true,
            });
        }
        files.push(FileAttachment {
            path: png.display().to_string(),
            name: "icon.png".into(),
            size: png.metadata().unwrap().len(),
            is_image: true,
        });
        let request = AskRequest::new(MessagePrompt::new(String::new(), files), vec![], false);
        let files = ask_view(&request, &origin(), 0, 0)
            .view
            .ask
            .unwrap()
            .message
            .files;
        assert!(files[..MAX_REQUEST_IMAGES]
            .iter()
            .all(|file| file.thumb.is_none()));
        assert!(files[MAX_REQUEST_IMAGES].thumb.is_some());

        markdown.push_str("![](icon.png)");
        let mut left = MAX_REQUEST_IMAGES;
        let inline =
            build_inline_assets(&[&markdown], Some(dir.path()), None, &mut vec![], &mut left);
        assert!(inline[MAX_REQUEST_IMAGES]
            .asset
            .as_ref()
            .unwrap()
            .thumb
            .is_some());
        assert_eq!(left, MAX_REQUEST_IMAGES - 1);
    }

    #[test]
    fn attachments_become_assets_with_thumbnails_for_images() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("shot.png");
        image::RgbImage::from_pixel(640, 480, image::Rgb([200, 30, 30]))
            .save(&png)
            .unwrap();
        let txt = dir.path().join("notes.txt");
        std::fs::write(&txt, "hello").unwrap();
        let request = AskRequest::new(
            MessagePrompt {
                development: None,
                text: String::new(),
                files: vec![
                    FileAttachment {
                        path: png.display().to_string(),
                        name: "shot.png".into(),
                        size: std::fs::metadata(&png).unwrap().len(),
                        is_image: true,
                    },
                    FileAttachment {
                        path: txt.display().to_string(),
                        name: "notes.txt".into(),
                        size: 5,
                        is_image: false,
                    },
                    FileAttachment {
                        path: "/nonexistent/huge.bin".into(),
                        name: "huge.bin".into(),
                        size: MAX_ASSET_BYTES + 1,
                        is_image: false,
                    },
                ],
            },
            vec![Question::new("q".into(), vec![])],
            false,
        );
        let built = ask_view(&request, &origin(), 0, 0);
        let files = built.view.ask.unwrap().message.files;
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].mime, "image/png");
        let thumb = crypto::b64u_decode(files[0].thumb.as_deref().unwrap()).unwrap();
        assert!(thumb.len() <= THUMB_MAX_BYTES);
        assert_eq!(&thumb[..2], &[0xff, 0xd8], "JPEG");
        assert!(files[1].thumb.is_none());
        assert_eq!(files[1].mime, "text/plain");
        assert!(files[2].too_large);
        // Oversized files are listed but cannot be fetched.
        assert_eq!(built.assets.len(), 2);
        assert_eq!(built.assets[0].asset_id, files[0].asset_id);
    }

    /// The files of a request carry the SHA-256 of what is on the disk, and the pictures that qualify offer a
    /// preview (docs/specs/ios-attachment-traffic.md AT10, AT13); the source the gateway keeps carries the same hash.
    #[test]
    fn attachments_carry_the_hash_of_their_file_and_big_pictures_offer_a_preview() {
        let dir = tempfile::tempdir().unwrap();
        let min = preview::PREVIEW_MIN_ORIGINAL_BYTES as usize;
        // More than one read buffer, so the hash really runs over pieces.
        let big: Vec<u8> = (0..min + 3_000).map(|i| (i % 253) as u8).collect();
        let small = vec![5u8; 2_000];
        let file = |name: &str, data: &[u8], is_image: bool| {
            let path = dir.path().join(name);
            std::fs::write(&path, data).unwrap();
            FileAttachment {
                path: path.display().to_string(),
                name: name.into(),
                size: data.len() as u64,
                is_image,
            }
        };
        let mut files = vec![
            file("big.png", &big, true),
            file("small.png", &small, true),
            file("big.gif", &big, true),
            file("big.txt", &big, false),
        ];
        files.push(FileAttachment {
            path: dir.path().join("gone.png").display().to_string(),
            name: "gone.png".into(),
            size: big.len() as u64,
            is_image: true,
        });
        files.push(FileAttachment {
            path: dir.path().join("huge.png").display().to_string(),
            name: "huge.png".into(),
            size: MAX_ASSET_BYTES + 1,
            is_image: true,
        });
        let request = AskRequest::new(
            MessagePrompt {
                development: None,
                text: String::new(),
                files,
            },
            vec![],
            false,
        );

        let built = ask_view(&request, &origin(), 0, 0);
        let shown = built.view.ask.unwrap().message.files;
        let summary: Vec<(&str, bool, bool)> = shown
            .iter()
            .map(|f| (f.name.as_str(), f.preview, f.sha256.is_some()))
            .collect();
        assert_eq!(
            summary,
            [
                ("big.png", true, true),
                ("small.png", false, true),
                ("big.gif", false, true),
                ("big.txt", false, true),
                // The file is gone: nothing to hash, and the phone finds that out when it asks.
                ("gone.png", true, false),
                // Over the limit: not fetchable, so neither previewed nor hashed.
                ("huge.png", false, false),
            ]
        );
        assert_eq!(
            shown[0].sha256.as_deref(),
            Some(crypto::sha256_hex(&big).as_str())
        );
        assert_eq!(
            shown[1].sha256.as_deref(),
            Some(crypto::sha256_hex(&small).as_str())
        );

        // The gateway's own record of each fetchable file has the same hash.
        for source in &built.assets {
            let reference = shown
                .iter()
                .find(|f| f.asset_id == source.asset_id)
                .unwrap();
            assert_eq!(source.sha256, reference.sha256, "{}", source.name);
        }
        assert_eq!(
            built.assets.len(),
            5,
            "everything but the huge file can be fetched"
        );
    }

    /// A screenshot-like picture: flat areas with a few edges, which is what the history mostly holds.
    fn screenshot_like(path: &std::path::Path, width: u32, height: u32) {
        image::RgbImage::from_fn(width, height, |x, y| {
            if (x / 40 + y / 40) % 7 == 0 {
                image::Rgb([30, 60, 200])
            } else if y % 97 < 3 {
                image::Rgb([20, 20, 20])
            } else {
                image::Rgb([240, 240, 245])
            }
        })
        .save(path)
        .unwrap();
    }

    #[test]
    fn a_history_thumbnail_is_a_small_jpeg_within_its_own_byte_limit() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("shot.png");
        screenshot_like(&png, 1170, 2532);
        let thumb = history_thumbnail(&png).expect("a thumbnail");
        assert!(
            thumb.len() <= HISTORY_THUMB_MAX_BYTES,
            "{} bytes",
            thumb.len()
        );
        assert_eq!(&thumb[..2], &[0xff, 0xd8], "JPEG");
        let decoded = image::load_from_memory(&thumb).unwrap();
        assert!(decoded.width().max(decoded.height()) <= 200);
        // The aspect ratio survives: a tall phone screenshot stays tall.
        assert!(decoded.height() > decoded.width());
        // It is smaller than the preview of a request.
        assert!(thumb.len() < thumbnail(&png).unwrap().len());
    }

    #[test]
    fn wire_jpegs_show_black_icons_against_white_without_upscaling() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("icon.png");
        image::RgbaImage::from_fn(32, 16, |x, _| {
            image::Rgba([0, 0, 0, if x < 16 { 0 } else { 255 }])
        })
        .save(&path)
        .unwrap();
        for bytes in [
            thumbnail(&path).unwrap(),
            history_thumbnail(&path).unwrap(),
            history_thumbnail_from_bytes(&std::fs::read(&path).unwrap()).unwrap(),
        ] {
            let rgb = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
                .unwrap()
                .into_rgb8();
            assert_eq!(rgb.dimensions(), (32, 16));
            assert!(rgb.get_pixel(4, 8).0.iter().all(|&c| c >= 240));
            assert!(rgb.get_pixel(24, 8).0.iter().all(|&c| c <= 20));
        }
    }

    #[test]
    fn wire_thumbnails_apply_exif_even_to_compact_jpegs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rotated.jpg");
        let jpeg = image_thumbnail::rotated_test_jpeg(80, 40);
        assert!(jpeg.len() <= HISTORY_THUMB_MAX_BYTES);
        std::fs::write(&path, &jpeg).unwrap();
        for bytes in [
            thumbnail(&path).unwrap(),
            history_thumbnail_from_bytes(&jpeg).unwrap(),
        ] {
            let rgb = image::load_from_memory(&bytes).unwrap().into_rgb8();
            assert_eq!(rgb.dimensions(), (40, 80));
            assert!(rgb.get_pixel(20, 10)[0] > 240);
            assert!(rgb.get_pixel(20, 70)[2] > 240);
        }
    }

    #[test]
    fn wire_thumbnails_detect_jpeg_content_in_a_png_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.png");
        image::RgbImage::new(24, 16)
            .save_with_format(&path, image::ImageFormat::Jpeg)
            .unwrap();
        let bytes = thumbnail(&path).unwrap();
        let rgb = image::load_from_memory(&bytes).unwrap().into_rgb8();
        assert_eq!(rgb.dimensions(), (24, 16));
    }

    #[test]
    fn compact_wire_jpegs_are_preserved_only_if_decodable() {
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 80)
            .encode_image(&image::RgbImage::new(32, 32))
            .unwrap();
        let decoded = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (32, 32));
        assert_eq!(history_thumbnail_from_bytes(&jpeg).unwrap(), jpeg);
        assert!(history_thumbnail_from_bytes(&[0xff, 0xd8]).is_none());
    }

    #[test]
    fn large_wire_images_fit_the_history_budget() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shot.png");
        image::RgbImage::from_fn(240, 240, |x, y| image::Rgb([((x * y) % 256) as u8; 3]))
            .save(&path)
            .unwrap();
        let bytes = thumbnail(&path).unwrap();
        assert!(bytes.len() > HISTORY_THUMB_MAX_BYTES);
        let compact = history_thumbnail_from_bytes(&bytes).unwrap();
        assert!(image::load_from_memory(&compact).unwrap().width() <= 200);
        assert!(compact.len() <= HISTORY_THUMB_MAX_BYTES);
    }

    #[test]
    fn a_picture_that_cannot_be_decoded_or_is_missing_has_no_thumbnail() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("fake.png");
        std::fs::write(&fake, b"this is not a picture").unwrap();
        assert!(history_thumbnail(&fake).is_none());
        assert!(history_thumbnail(&dir.path().join("missing.png")).is_none());

        // Noise does not compress: no step of the ladder fits in 6 KiB, so there is none rather than a
        // thumbnail over the limit.
        let noise = dir.path().join("noise.png");
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        image::RgbImage::from_fn(600, 600, |_, _| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            image::Rgb([state as u8, (state >> 8) as u8, (state >> 16) as u8])
        })
        .save(&noise)
        .unwrap();
        match history_thumbnail(&noise) {
            None => {}
            Some(thumb) => assert!(thumb.len() <= HISTORY_THUMB_MAX_BYTES),
        }
    }

    fn confirm_request() -> ConfirmRequest {
        let choice = |id: &str, role, variant| ConfirmChoice {
            id: id.into(),
            label: id.into(),
            description: String::new(),
            role,
            variant,
        };
        let variant = |group: &str, level, recommended| {
            Some(ChoiceVariant {
                group: group.into(),
                level,
                level_label: String::new(),
                segment_label: String::new(),
                recommended,
            })
        };
        ConfirmRequest {
            id: "c1".into(),
            title: "Permission".into(),
            context: vec![ConfirmField {
                id: "tool".into(),
                label: "Tool".into(),
                value: "shell".into(),
                kind: ConfirmFieldKind::Path,
            }],
            detail: ConfirmDetail {
                summary: "Run it".into(),
                body_md: "```sh\nls\n```".into(),
            },
            choices: vec![
                choice("approve", ActionRole::Primary, None),
                choice("prefix0", ActionRole::Default, variant("p", 0, false)),
                choice("prefix1", ActionRole::Default, variant("p", 1, true)),
                choice("deny", ActionRole::Destructive, None),
            ],
            presentation: ConfirmPresentation::SingleSelectSubmit {
                input: Some(ConfirmInput {
                    id: "note".into(),
                    visible_when_action_id: "deny".into(),
                    visible_when_action_ids: Vec::new(),
                    always_visible: false,
                    required: true,
                    prefix_chars_by_action_id: Default::default(),
                    label: "Why".into(),
                    placeholder: "reason".into(),
                    max_chars: 300,
                }),
                submit_label: "Send".into(),
                default_action_id: Some("approve".into()),
            },
            dismiss_action_id: "deny".into(),
            created_at_ms: 1_000,
            expires_at_ms: 61_000,
        }
    }

    #[test]
    fn confirm_view_offers_only_recommended_variants_and_keeps_wire_indices() {
        let view = confirm_view(&confirm_request(), &origin(), 9);
        assert_eq!(view.sequence, Some(9));
        assert_eq!(view.kind, "confirm");
        assert_eq!(view.created_at, 1_000);
        let confirm = view.confirm.unwrap();
        let wire_indices: Vec<usize> = confirm.choices.iter().map(|c| c.wire_index).collect();
        assert_eq!(
            wire_indices,
            [0, 2, 3],
            "non-recommended variant 1 is hidden"
        );
        assert_eq!(confirm.choices[2].role, "destructive");
        assert_eq!(confirm.default_index, Some(0));
        assert_eq!(confirm.dismiss_index, Some(3));
        assert_eq!(confirm.expires_at, 61_000);
        assert_eq!(confirm.submit_label, "Send");
        assert_eq!(confirm.context[0].kind, "path");
        let input = confirm.input.unwrap();
        assert_eq!(input.visible_when_index, Some(3));
        assert!(input.required);
        assert_eq!(input.max_chars, 300);
    }

    #[test]
    fn a_hidden_default_choice_is_not_offered_as_the_default() {
        let mut request = confirm_request();
        let ConfirmPresentation::SingleSelectSubmit {
            default_action_id, ..
        } = &mut request.presentation;
        *default_action_id = Some("prefix0".into());
        let confirm = confirm_view(&request, &origin(), 0).confirm.unwrap();
        assert_eq!(confirm.default_index, None);
    }

    #[test]
    fn confirm_view_forwards_multiple_visible_input_indices_with_legacy_fallback() {
        let mut request = confirm_request();
        request.choices.push(ConfirmChoice {
            id: "deny_pair".into(),
            label: "Always deny".into(),
            description: String::new(),
            role: ActionRole::Destructive,
            variant: None,
        });
        let ConfirmPresentation::SingleSelectSubmit { input, .. } = &mut request.presentation;
        input.as_mut().unwrap().visible_when_action_ids = vec!["deny_pair".into()];
        let input_view = confirm_view(&request, &origin(), 1)
            .confirm
            .unwrap()
            .input
            .unwrap();
        assert_eq!(input_view.visible_when_index, Some(3));
        assert_eq!(input_view.visible_when_indices, vec![3, 4]);
    }

    #[test]
    fn mime_types_follow_the_extension() {
        assert_eq!(mime_for("a.PNG"), "image/png");
        assert_eq!(mime_for("report.pdf"), "application/pdf");
        assert_eq!(mime_for("noext"), "application/octet-stream");
    }

    #[test]
    fn session_info_view_omits_empty_snapshots_and_maps_all_fields() {
        use crate::agents::model_catalog::TaskSpeed;
        use crate::agents::session_info::{ContextUsage, SessionInfo};

        assert_eq!(
            session_info_view(&SessionInfo::default(), Some("HumanInLoop")),
            None
        );

        let fallback_only =
            session_info_view(&SessionInfo::default(), Some("/Users/a/repo")).unwrap();
        assert_eq!(fallback_only.workspace.as_deref(), Some("/Users/a/repo"));
        assert_eq!(fallback_only.model, None);

        let info = SessionInfo {
            workspace: Some("/Users/a/real".into()),
            model: Some("  GPT-5.4\n  Pro ".into()),
            reasoning: Some("high".into()),
            speed: Some(TaskSpeed::Fast),
            max_mode: Some(true),
            context: Some(ContextUsage {
                used_tokens: 56_000,
                window_tokens: 200_000,
                remaining_percent: 72.4,
                estimated: true,
            }),
            reported_at: Some(1_700_000_000),
        };
        let mapped = session_info_view(&info, Some("/ignored")).unwrap();
        assert_eq!(mapped.model.as_deref(), Some("GPT-5.4 Pro"));
        assert_eq!(mapped.reasoning.as_deref(), Some("high"));
        assert_eq!(mapped.speed, Some(TaskSpeed::Fast));
        assert_eq!(mapped.max_mode, Some(true));
        assert_eq!(mapped.workspace.as_deref(), Some("/Users/a/real"));
        assert_eq!(mapped.reported_at, Some(1_700_000_000_000));
        let ctx = mapped.context.unwrap();
        assert_eq!(ctx.used_tokens, 56_000);
        assert_eq!(ctx.window_tokens, 200_000);
        assert_eq!(ctx.remaining_percent, 72);
        assert!(ctx.estimated);
    }
}
