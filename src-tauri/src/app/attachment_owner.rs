//! Who may preview which attachments.
//!
//! The preview commands never take a file path from the frontend. They take an *owner id* and an
//! attachment index, and the path comes from here:
//!
//! - the Popup window owns the attachments of its active request (owner id = request id);
//! - the History window owns the attachments of one recorded entry (owner id = `history:<entry id>`).
//!
//! The window label and the owner kind must agree: a Popup cannot name a history entry, and the
//! History window cannot name a request. Any other window owns nothing.
//!
//! The one exception is a file the owner's text links to: when the user clicks the link, the
//! frontend names its path to `popup_preview_link`, which registers it behind the owner's real
//! attachments (see `linked_files`). From then on it is addressed by index like any attachment.
use super::linked_files::LinkedFiles;
use crate::attachment_preview::{
    NativeGeneration, NativePermits, ReadGeneration, HISTORY_OWNER_PREFIX,
};
use crate::models::FileAttachment;
use tauri::{AppHandle, Manager, Window};

pub fn allow_local_files(app: &AppHandle, label: &str, owner: Option<&str>) -> Result<(), String> {
    if label == POPUP {
        if let Some(inbox) = app.try_state::<super::popup_inbox::Inbox>() {
            return inbox.allow_local_files(owner);
        }
    }
    Ok(())
}

pub const POPUP: &str = "popup";
pub const HISTORY: &str = "history";
pub const POPUP_HISTORY_PREFIX: &str = "popup-history:";
pub const POPUP_REMOTE_HISTORY_PREFIX: &str = "popup-remote-history:";
const HISTORY_REPLY_PREFIX: &str = "reply:";

/// Target inside a recorded history entry: either its main/note attachments or a specific
/// question's submitted/draft reply images or files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryTarget<'a> {
    Attachments(&'a str),
    Reply {
        entry_id: &'a str,
        scope: crate::history::ReplyAttachmentScope,
        kind: crate::history::ReplyAttachmentKind,
        question_index: usize,
    },
}

impl<'a> HistoryTarget<'a> {
    fn entry_id(self) -> &'a str {
        match self {
            Self::Attachments(entry_id) | Self::Reply { entry_id, .. } => entry_id,
        }
    }
}

/// Parse the entry portion of a `history:` or `popup-history:` owner id.
pub fn parse_history_target(raw: &str) -> Result<HistoryTarget<'_>, String> {
    if raw.is_empty() {
        return Err("attachment owner does not belong to this window".to_string());
    }
    if let Some(rest) = raw.strip_prefix(HISTORY_REPLY_PREFIX) {
        let Some((coords, entry_id)) = rest.split_once("::") else {
            return Err("invalid history reply attachment owner".to_string());
        };
        if entry_id.is_empty() {
            return Err("invalid history reply attachment owner".to_string());
        }
        let mut parts = coords.split(':');
        let (Some(scope_str), Some(kind_str), Some(q_str), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err("invalid history reply attachment owner".to_string());
        };
        let scope = match scope_str {
            "answer" => crate::history::ReplyAttachmentScope::Answer,
            "draft" => crate::history::ReplyAttachmentScope::Draft,
            _ => return Err("invalid history reply attachment owner".to_string()),
        };
        let kind = match kind_str {
            "image" => crate::history::ReplyAttachmentKind::Image,
            "file" => crate::history::ReplyAttachmentKind::File,
            _ => return Err("invalid history reply attachment owner".to_string()),
        };
        let question_index = q_str
            .parse::<usize>()
            .map_err(|_| "invalid history reply attachment owner".to_string())?;
        return Ok(HistoryTarget::Reply {
            entry_id,
            scope,
            kind,
            question_index,
        });
    }
    Ok(HistoryTarget::Attachments(raw))
}

fn validate_popup_history_target(target: HistoryTarget<'_>) -> Result<(), String> {
    if matches!(
        target,
        HistoryTarget::Reply {
            scope: crate::history::ReplyAttachmentScope::Draft,
            ..
        }
    ) {
        return Err("popup session history does not expose cancelled drafts".to_string());
    }
    Ok(())
}

fn validate_popup_history_entry(entry: &crate::history::HistoryEntry) -> Result<(), String> {
    if !crate::history::is_own(entry) || entry.action != crate::models::ChannelAction::Send {
        return Err("history entry is not part of popup session history".to_string());
    }
    Ok(())
}

fn resolve_history_target(target: HistoryTarget<'_>) -> Result<Vec<FileAttachment>, String> {
    match target {
        HistoryTarget::Attachments(entry_id) => crate::history::attachment_files(entry_id),
        HistoryTarget::Reply {
            entry_id,
            scope,
            kind,
            question_index,
        } => crate::history::reply_attachment_files(entry_id, scope, kind, question_index),
    }
    .ok_or_else(|| "history entry no longer exists".to_string())
}

/// Parse a Popup-owned local historical attachment owner (`popup-history:<request_id>::<entry_id>`).
pub fn parse_popup_history_owner(owner_id: &str) -> Option<(&str, &str)> {
    let rest = owner_id.strip_prefix(POPUP_HISTORY_PREFIX)?;
    let (request_id, entry_id) = rest.split_once("::")?;
    (!request_id.is_empty() && !entry_id.is_empty()).then_some((request_id, entry_id))
}

/// Parse a Popup-owned remote historical attachment owner (`popup-remote-history:<request_id>::<asset_id>`).
pub fn parse_popup_remote_history_owner(owner_id: &str) -> Option<(&str, &str)> {
    let rest = owner_id.strip_prefix(POPUP_REMOTE_HISTORY_PREFIX)?;
    let (request_id, asset_id) = rest.split_once("::")?;
    (!request_id.is_empty() && !asset_id.is_empty()).then_some((request_id, asset_id))
}

/// Underlying popup request id for a popup owner (active request, local history turn, or remote history asset).
pub fn underlying_request_id(owner_id: &str) -> &str {
    if let Some((request_id, _)) = parse_popup_history_owner(owner_id) {
        request_id
    } else if let Some((request_id, _)) = parse_popup_remote_history_owner(owner_id) {
        request_id
    } else {
        owner_id
    }
}

pub fn is_remote(window: &Window, owner_id: &str) -> bool {
    if window.label() != POPUP {
        return false;
    }
    if let Some((request_id, _)) = parse_popup_remote_history_owner(owner_id) {
        return window
            .app_handle()
            .try_state::<super::popup_inbox::Inbox>()
            .and_then(|inbox| inbox.request(request_id).ok())
            .is_some_and(|show| show.remote_ref().is_some());
    }
    window
        .app_handle()
        .try_state::<super::popup_inbox::Inbox>()
        .and_then(|inbox| inbox.request(owner_id).ok())
        .is_some_and(|show| show.remote_ref().is_some())
}

/// One attachment for read-only preview (text/image/Quick Look). Remote popup owners resolve to
/// their cached private temporary file rather than ever probing a receiver-local path.
pub fn preview_file(
    window: &Window,
    owner_id: &str,
    index: usize,
    require_presented: bool,
) -> Result<FileAttachment, String> {
    if let Some((request_id, asset_id)) = parse_popup_remote_history_owner(owner_id) {
        if window.label() != POPUP {
            return Err(unavailable());
        }
        if index != 0 {
            return Err("invalid attachment index".into());
        }
        let inbox = window
            .app_handle()
            .try_state::<super::popup_inbox::Inbox>()
            .ok_or_else(unavailable)?;
        if require_presented && !inbox.active(request_id) {
            return Err("Popup request is not active".into());
        }
        return inbox.cached_remote_history_preview_file(request_id, asset_id);
    }
    if is_remote(window, owner_id) {
        let inbox = window
            .app_handle()
            .try_state::<super::popup_inbox::Inbox>()
            .ok_or_else(unavailable)?;
        if require_presented && !inbox.active(owner_id) {
            return Err("Popup request is not active".into());
        }
        return inbox.cached_remote_preview_file(owner_id, index);
    }
    file(window, owner_id, index, require_presented)
}

/// The window an owner id belongs to.
pub fn window_label(owner_id: &str) -> &'static str {
    if owner_id.starts_with(HISTORY_OWNER_PREFIX) {
        HISTORY
    } else {
        POPUP
    }
}

fn history_entry(owner_id: &str) -> Result<&str, String> {
    owner_id
        .strip_prefix(HISTORY_OWNER_PREFIX)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "attachment owner does not belong to this window".to_string())
}

fn unavailable() -> String {
    "attachment preview is unavailable in this window".to_string()
}

/// The owner's real attachments, without the files its text links to.
fn attachments(
    window: &Window,
    owner_id: &str,
    require_presented: bool,
) -> Result<Vec<FileAttachment>, String> {
    allow_local_files(window.app_handle(), window.label(), Some(owner_id))?;
    match window.label() {
        POPUP => {
            if let Some((request_id, raw_target)) = parse_popup_history_owner(owner_id) {
                let target = parse_history_target(raw_target)?;
                validate_popup_history_target(target)?;
                let session_target = super::popup_preview::assigned_session_target(
                    window,
                    request_id,
                    require_presented,
                )?;
                let entry = crate::history::entry_by_id(target.entry_id())
                    .ok_or_else(|| "history entry no longer exists".to_string())?;
                validate_popup_history_entry(&entry)?;
                if !session_target.matches_history_entry(&entry) {
                    return Err("history entry does not belong to this session".to_string());
                }
                resolve_history_target(target)
            } else {
                super::popup_preview::assigned_request(window, owner_id, require_presented)
                    .map(|request| request.message.files)
            }
        }
        HISTORY => resolve_history_target(parse_history_target(history_entry(owner_id)?)?),
        _ => Err(unavailable()),
    }
}

/// What the owner can preview: its attachments, then the files its text links to (registered by
/// [`link`] when the user clicked them, see `linked_files`). One index space, so every command
/// that takes an index treats both alike. `require_presented` only matters for a Popup, whose
/// request must already be on screen; a history entry has no such phase.
pub fn files(
    window: &Window,
    owner_id: &str,
    require_presented: bool,
) -> Result<Vec<FileAttachment>, String> {
    let mut files = attachments(window, owner_id, require_presented)?;
    if let Some(linked) = window.app_handle().try_state::<LinkedFiles>() {
        files.extend(linked.of(owner_id));
    }
    Ok(files)
}

/// Register a file the owner's text links to and return its index. The one place a preview path
/// comes from the frontend; the caller has already looked at the file.
pub fn link(window: &Window, owner_id: &str, file: FileAttachment) -> Result<usize, String> {
    let attachments = attachments(window, owner_id, true)?;
    let linked = window
        .app_handle()
        .try_state::<LinkedFiles>()
        .ok_or_else(unavailable)?;
    linked
        .add(owner_id, &attachments, file)
        .map_err(str::to_owned)
}

/// One attachment of the owner; the index is checked against the owner's own list.
pub fn file(
    window: &Window,
    owner_id: &str,
    index: usize,
    require_presented: bool,
) -> Result<FileAttachment, String> {
    files(window, owner_id, require_presented)?
        .into_iter()
        .nth(index)
        .ok_or_else(|| "invalid attachment index".to_string())
}

/// Geometry and cancellation only need the owner to belong to the window, never its files.
/// A history entry that was just deleted can therefore still collapse its panel, but cannot
/// read anything: every read goes through [`file`].
pub fn check_window(window: &Window, owner_id: &str) -> Result<(), String> {
    match window.label() {
        POPUP => {
            if let Some((request_id, raw_target)) = parse_popup_history_owner(owner_id) {
                let target = parse_history_target(raw_target)?;
                validate_popup_history_target(target)?;
                return super::popup_preview::assigned_session_target(window, request_id, false)
                    .map(|_| ());
            }
            if let Some((request_id, _)) = parse_popup_remote_history_owner(owner_id) {
                return super::popup_preview::assigned_session_target(window, request_id, false)
                    .map(|_| ());
            }
            super::popup_preview::request(window, owner_id).map(|_| ())
        }
        HISTORY => parse_history_target(history_entry(owner_id)?).map(|_| ()),
        _ => Err(unavailable()),
    }
}

/// Everything the History window leaves behind when it closes: its panel geometry, the read
/// generations, the native-preview permits and the files its entry's text linked to. A window
/// opened later starts from nothing.
pub fn forget_history(app: &AppHandle) {
    super::popup_preview::reset_history(app);
    if let Some(state) = app.try_state::<LinkedFiles>() {
        state.forget_history();
    }
    if let Some(state) = app.try_state::<ReadGeneration>() {
        state.forget_history();
    }
    if let Some(state) = app.try_state::<NativeGeneration>() {
        state.0.forget_history();
    }
    if let Some(state) = app.try_state::<NativePermits>() {
        state.forget_history();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_ids_name_their_window() {
        assert_eq!(window_label("history:1700000000000-ab"), HISTORY);
        assert_eq!(window_label("0f1e2d3c"), POPUP);
        // Only the prefix decides; the Popup has no id that looks like a history entry.
        assert_eq!(window_label("xhistory:1"), POPUP);
    }

    #[test]
    fn history_owner_ids_need_a_prefix_and_an_entry() {
        assert_eq!(history_entry("history:abc"), Ok("abc"));
        assert!(history_entry("history:").is_err());
        assert!(history_entry("abc").is_err());
        // Entry ids are opaque, so a colon inside one is kept.
        assert_eq!(history_entry("history:a:b"), Ok("a:b"));
    }

    #[test]
    fn popup_history_and_remote_history_owners_parse_and_route_to_popup() {
        let local = "popup-history:req-1::entry-99";
        assert_eq!(
            parse_popup_history_owner(local),
            Some(("req-1", "entry-99"))
        );
        assert_eq!(parse_popup_remote_history_owner(local), None);
        assert_eq!(underlying_request_id(local), "req-1");
        assert_eq!(window_label(local), POPUP);

        // Remote request ids contain `/` and `:`, and history picture ids contain `:`.
        let remote = "popup-remote-history:remote/mac-a:r1::hp:e1:m:0";
        assert_eq!(
            parse_popup_remote_history_owner(remote),
            Some(("remote/mac-a:r1", "hp:e1:m:0"))
        );
        assert_eq!(parse_popup_history_owner(remote), None);
        assert_eq!(underlying_request_id(remote), "remote/mac-a:r1");
        assert_eq!(window_label(remote), POPUP);

        // Malformed owners with empty parts are rejected.
        assert_eq!(parse_popup_history_owner("popup-history:req-1::"), None);
        assert_eq!(parse_popup_history_owner("popup-history:::entry-1"), None);
        assert_eq!(
            parse_popup_remote_history_owner("popup-remote-history:only-one"),
            None
        );
    }

    #[test]
    fn history_reply_targets_parse_for_history_and_popup_owners() {
        use crate::history::{ReplyAttachmentKind, ReplyAttachmentScope};

        let hist_img = "history:reply:answer:image:2::1700000000-ab";
        assert_eq!(window_label(hist_img), HISTORY);
        assert_eq!(
            parse_history_target(history_entry(hist_img).unwrap()),
            Ok(HistoryTarget::Reply {
                entry_id: "1700000000-ab",
                scope: ReplyAttachmentScope::Answer,
                kind: ReplyAttachmentKind::Image,
                question_index: 2,
            })
        );

        let popup_file = "popup-history:req-1::reply:draft:file:0::opaque:id:with:colons";
        assert_eq!(window_label(popup_file), POPUP);
        assert_eq!(underlying_request_id(popup_file), "req-1");
        let (req_id, raw_target) = parse_popup_history_owner(popup_file).unwrap();
        assert_eq!(req_id, "req-1");
        assert_eq!(
            parse_history_target(raw_target),
            Ok(HistoryTarget::Reply {
                entry_id: "opaque:id:with:colons",
                scope: ReplyAttachmentScope::Draft,
                kind: ReplyAttachmentKind::File,
                question_index: 0,
            })
        );

        // Malformed reply descriptors fail closed rather than falling back to attachment lookup.
        assert!(parse_history_target("reply:unknown:image:0::entry").is_err());
        assert!(parse_history_target("reply:answer:other:0::entry").is_err());
        assert!(parse_history_target("reply:answer:image:notanumber::entry").is_err());
        assert!(parse_history_target("reply:answer:image:0::").is_err());
        assert!(parse_history_target("reply:answer:image:0").is_err());

        // Popup session history only serves own sent entries, never cancelled drafts.
        assert!(validate_popup_history_target(HistoryTarget::Reply {
            entry_id: "e1",
            scope: ReplyAttachmentScope::Draft,
            kind: ReplyAttachmentKind::File,
            question_index: 0,
        })
        .is_err());
        assert!(validate_popup_history_target(HistoryTarget::Reply {
            entry_id: "e1",
            scope: ReplyAttachmentScope::Answer,
            kind: ReplyAttachmentKind::File,
            question_index: 0,
        })
        .is_ok());

        let mut sent = crate::history::HistoryEntry {
            id: "sent".into(),
            timestamp_ms: 1,
            asked_at_ms: None,
            project: "/work/app".into(),
            source: "Agent".into(),
            agent_kind: None,
            agent_session_id: None,
            session_title: None,
            mcp_instance_id: None,
            channel: "popup".into(),
            action: crate::models::ChannelAction::Send,
            is_markdown: false,
            message: Default::default(),
            questions: vec![],
            answers: vec![],
            annotations: vec![],
            attachment_annotations: vec![],
            draft: None,
            r#async: false,
            note_id: None,
            away_report: false,
            note_reply: None,
            winner_device: None,
            device_name: None,
            platform: None,
            remote: None,
        };
        assert!(validate_popup_history_entry(&sent).is_ok());
        sent.action = crate::models::ChannelAction::Cancel;
        assert!(validate_popup_history_entry(&sent).is_err());
    }
}
