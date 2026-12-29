//! What this Mac keeps of a request that another Mac asked, once the request has ended (Mac Multiplex).
//!
//! The History window lists these beside the replies to this Mac's own requests, the way the iOS app's history
//! lists the requests of every Mac it is paired with: the receiving side records what it showed and how the
//! request ended. Nothing is fetched from the origin, so the record holds only what reached this Mac. An answer
//! that another device sent never did.
use super::remote_entry::RemoteEntry;
use crate::{
    history::{HistoryAnswer, HistoryEntry, RemoteOutcome, RemoteRecord},
    ios::{crypto, views, wire},
    ipc::{PopupOrigin, PopupRequestKind, ShowPayload},
    models::*,
};

/// The `cancel_reason` of an outcome that says nothing about the request itself: the pairing was removed.
const UNPAIRED: &str = "unpaired";
/// The `cancel_reason` of an outcome this Mac made up because the origin no longer knew the request.
const ORIGIN_UNRESOLVED: &str = "origin_unresolved";

fn compact_thumb(thumb: &str) -> Option<String> {
    let bytes = crypto::b64u_decode(thumb)?;
    views::history_thumbnail_from_bytes(&bytes).map(|jpeg| crypto::b64u(&jpeg))
}

/// The history entry of a remote request that ended as `outcome` says, or `None` when it is not kept: only asks are
/// (a Stop card is one, kept as it is on the Mac that asks it; a permission card is no reply there either), a note
/// that ended without being handled is no exchange, and a request that ended only because its pairing was removed
/// has nothing recorded about it.
///
/// `sent` is the answer this Mac submitted for it. It is known only when this Mac won the request.
pub(crate) fn entry(
    remote: &RemoteEntry,
    outcome: &wire::ResolvedOutcome,
    sent: Option<&wire::AnswerSubmit>,
    now_ms: i64,
) -> Option<HistoryEntry> {
    if outcome.cancel_reason.as_deref() == Some(UNPAIRED) {
        return None;
    }
    let ShowPayload {
        origin,
        kind,
        interaction,
        source,
        project,
        agent_kind,
        agent_session_id,
        agent_session_title,
        created_at_ms,
        ..
    } = remote.show();
    let Some(PopupOrigin::Remote(origin)) = origin else {
        return None;
    };
    let InteractionRequest::Ask(mut ask) = interaction else {
        return None;
    };
    // A permission card has no ask to begin with; this keeps one that came with an ask view out all the same.
    if kind == PopupRequestKind::Permission {
        return None;
    }
    let (how, by) = ended_as(outcome);
    let (action, answers, annotations) = match (how, sent) {
        (RemoteOutcome::Answered, Some(sent)) if sent.action == "cancel" => {
            (ChannelAction::Cancel, Vec::new(), Vec::new())
        }
        (RemoteOutcome::Answered, Some(sent)) => (
            ChannelAction::Send,
            answers_of(sent, &ask.questions),
            // The notes as the origin keeps them: only where the request offered notes, and cleaned.
            crate::annotations::sanitize(sent.annotations.clone(), ask.annotatable),
        ),
        // This Mac won, yet the answer it sent is gone (the daemon was restarted in between).
        (RemoteOutcome::Answered, None) => (ChannelAction::Send, Vec::new(), Vec::new()),
        _ => (ChannelAction::Cancel, Vec::new(), Vec::new()),
    };
    if ask.r#async && how != RemoteOutcome::AnsweredElsewhere && action == ChannelAction::Cancel {
        return None;
    }
    // A todo option names an entry of the origin's queue; there is nothing here for it to point at.
    for question in &mut ask.questions {
        for option in &mut question.predefined_options {
            option.todo_id = None;
        }
    }
    let timestamp_ms = match outcome.resolved_at_ms {
        // The origin's clock may run ahead of this one; an entry is never from the future.
        at if at > 0 => at.min(now_ms),
        _ => now_ms,
    };
    let asked_at_ms = (created_at_ms > 0).then(|| (created_at_ms as i64).min(timestamp_ms));
    // show() already cloned the view, so compact that copy in place.
    let view = origin.view;
    let attachment_thumbs = view
        .as_ref()
        .and_then(|v| v.ask.as_ref())
        .into_iter()
        .flat_map(|ask| &ask.message.files)
        .filter(|file| file.is_image)
        .filter_map(|file| {
            let thumb = compact_thumb(file.thumb.as_deref()?)?;
            Some((file.asset_id.clone(), thumb))
        })
        .collect();
    let mut inline_assets = view.map(|v| v.inline_assets).unwrap_or_default();
    for asset in inline_assets
        .iter_mut()
        .filter_map(|item| item.asset.as_mut())
    {
        asset.thumb = asset.thumb.as_deref().and_then(compact_thumb);
        asset.sha256 = None;
        asset.preview = false;
        asset.project_file_links = false;
    }
    Some(HistoryEntry {
        winner_device: None,
        device_name: None,
        platform: None,
        id: format!("mac:{}:{}", origin.host_id, origin.origin_request_id),
        timestamp_ms,
        asked_at_ms,
        project,
        source,
        agent_kind,
        agent_session_id,
        session_title: agent_session_title,
        mcp_instance_id: None,
        channel: if how == RemoteOutcome::Answered {
            "popup"
        } else {
            "remote"
        }
        .to_string(),
        action,
        is_markdown: ask.is_markdown,
        message: ask.message,
        questions: ask.questions,
        answers,
        annotations,
        attachment_annotations: Vec::new(),
        draft: None,
        r#async: ask.r#async,
        note_id: ask.note_id,
        away_report: ask.away_report,
        note_reply: None,
        remote: Some(RemoteRecord {
            host_id: origin.host_id,
            host_name: origin.host_name,
            host_icon: origin.host_icon,
            outcome: how,
            by,
            inline_assets,
            attachment_thumbs,
        }),
    })
}

/// How the origin says the request ended, and who answered instead of this Mac when it names one.
fn ended_as(outcome: &wire::ResolvedOutcome) -> (RemoteOutcome, Option<String>) {
    let by = outcome.by.clone().filter(|name| !name.trim().is_empty());
    match outcome.how.as_str() {
        "answered" if outcome.this_desktop_won == Some(true) => (RemoteOutcome::Answered, None),
        // A request this Mac did not win and that the origin calls answered went to the origin's own popup or an
        // IM channel, which have no name to give.
        "answered" | "answeredElsewhere" => (RemoteOutcome::AnsweredElsewhere, by),
        "cancelled" => (RemoteOutcome::Cancelled, by),
        "expired" if outcome.cancel_reason.as_deref() == Some(ORIGIN_UNRESOLVED) => {
            (RemoteOutcome::Ended, None)
        }
        "expired" => (RemoteOutcome::Expired, None),
        _ => (RemoteOutcome::Ended, None),
    }
}

/// What this Mac sent, question by question: the chosen options by their text and what was typed. Pictures and
/// files went to the origin as uploads and have no copy here, so none is recorded.
fn answers_of(sent: &wire::AnswerSubmit, questions: &[Question]) -> Vec<HistoryAnswer> {
    let mut answers = vec![HistoryAnswer::default(); questions.len()];
    for item in &sent.answers {
        let Some(slot) = answers.get_mut(item.q) else {
            continue;
        };
        let options = &questions[item.q].predefined_options;
        slot.selected_options = item
            .sel
            .iter()
            .filter_map(|index| options.get(*index))
            .map(|option| option.text.clone())
            .collect();
        slot.user_input = item.text.clone().filter(|text| !text.is_empty());
    }
    answers
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::remote_entry::Mirror;
    use crate::ipc::PopupRef;
    use serde_json::json;

    const NOW: i64 = 1_700_000_100_000;

    /// A mirror of a request of the given `popupKind` (`ask`, `stop`, `note`, or `permission`, which is a
    /// confirmation on the wire).
    fn mirror_entry(kind: &str, project_key: &str, with_view: bool) -> RemoteEntry {
        let project = json!({ "key": project_key, "name": "app" });
        let wire_kind = if kind == "permission" {
            "confirm"
        } else {
            "ask"
        };
        let summary: wire::RequestSummary = serde_json::from_value(json!({
            "id": "r1", "kind": wire_kind, "popupKind": kind, "project": project,
            "agent": { "kind": "claude", "label": "Claude Code" }, "source": "Claude Code",
            "sessionTitle": "Fix the build", "createdAt": 1_700_000_000_000i64,
            "contentHash": "abc", "preview": "Pick the next step", "size": 10
        }))
        .unwrap();
        let mut view = json!({
            "id": "r1", "kind": wire_kind, "popupKind": kind, "sequence": 0,
            "agentKey": "claude:ns:sess:42", "project": project,
            "agent": { "kind": "claude", "label": "Claude Code" }, "source": "Claude Code",
            "createdAt": 1_700_000_000_000i64, "contentHash": "abc"
        });
        if kind == "permission" {
            view["confirm"] = json!({
                "title": "Run a command?", "context": [],
                "detail": { "summary": "ls", "bodyMd": "" },
                "choices": [{
                    "wireIndex": 0, "label": "Allow", "description": "",
                    "role": "primary", "recommended": true
                }],
                "submitLabel": "Send", "expiresAt": 1_700_000_900_000i64
            });
        } else {
            view["ask"] = json!({
                "message": { "text": "Pick the next step", "files": [{
                    "assetId": "a1", "name": "spec.pdf", "size": 2048,
                    "mime": "application/pdf", "isImage": false
                }] },
                "questions": [
                    { "text": "Which?", "options": [
                        { "text": "alpha", "recommended": false, "todo": false },
                        { "text": "beta", "recommended": true, "todo": false },
                        { "text": "from the queue", "recommended": false, "todo": true }
                    ] },
                    { "text": "Anything else?", "options": [] }
                ],
                "isMarkdown": true, "selectOnly": false, "single": false, "annotatable": true,
                "async": kind == "note"
            });
        }
        let view: wire::RequestView = serde_json::from_value(view).unwrap();
        RemoteEntry::new(Mirror {
            request: PopupRef {
                ui_key: "remote/u1".into(),
                target_host: "mac-a".into(),
                origin_request_id: "r1".into(),
            },
            sequence: 3,
            host_name: "Studio Mac".into(),
            host_icon: None,
            summary,
            view: with_view.then_some(view),
            from_snapshot: false,
            draft_binding: None,
        })
    }

    fn ask_entry() -> RemoteEntry {
        mirror_entry("ask", "/Users/me/app", true)
    }

    fn resolved(how: &str, won: Option<bool>, by: Option<&str>) -> wire::ResolvedOutcome {
        wire::ResolvedOutcome {
            this_desktop_won: won,
            id: "r1".into(),
            how: how.into(),
            by: by.map(str::to_owned),
            cancel_reason: None,
            resolved_at_ms: NOW - 1_000,
        }
    }

    fn submission(value: serde_json::Value) -> wire::AnswerSubmit {
        let mut base = json!({ "clientMsgId": "op", "requestId": "r1", "action": "send" });
        base.as_object_mut()
            .unwrap()
            .extend(value.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    #[test]
    fn an_answer_this_mac_sent_is_kept_as_the_text_of_its_choices() {
        let sent = submission(json!({
            "answers": [{ "q": 0, "sel": [1, 7], "text": "go ahead" }, { "q": 1, "sel": [], "text": "" }],
            "annotations": [{ "quote": "Pick", "note": "which one?" }]
        }));
        let kept = entry(
            &ask_entry(),
            &resolved("answered", Some(true), None),
            Some(&sent),
            NOW,
        )
        .expect("an ask this Mac answered is kept");

        assert_eq!(kept.id, "mac:mac-a:r1");
        assert!(!crate::history::is_own(&kept));
        assert_eq!(kept.project, "mac:mac-a:/Users/me/app");
        assert_eq!(kept.agent_kind.as_deref(), Some("claude"));
        assert_eq!(kept.agent_session_id.as_deref(), Some("ns:sess:42"));
        assert_eq!(kept.session_title.as_deref(), Some("Fix the build"));
        assert_eq!(kept.source, "Claude Code");
        assert_eq!(kept.channel, "popup");
        assert_eq!(kept.action, ChannelAction::Send);
        assert_eq!(kept.timestamp_ms, NOW - 1_000);
        assert_eq!(kept.message.text, "Pick the next step");
        assert_eq!(kept.message.files[0].name, "spec.pdf");
        assert_eq!(kept.questions.len(), 2);
        // An option that does not exist is no choice; the one that does is kept by its text.
        assert_eq!(kept.answers[0].selected_options, ["beta"]);
        assert_eq!(kept.answers[0].user_input.as_deref(), Some("go ahead"));
        assert!(kept.answers[1].selected_options.is_empty());
        assert_eq!(kept.answers[1].user_input, None);
        assert_eq!(kept.annotations.len(), 1);
        let remote = kept.remote.expect("it is a remote entry");
        assert_eq!(
            (remote.host_id.as_str(), remote.host_name.as_str()),
            ("mac-a", "Studio Mac")
        );
        assert_eq!(remote.outcome, RemoteOutcome::Answered);
        assert_eq!(remote.by, None);
    }

    #[test]
    fn a_todo_option_does_not_keep_the_id_of_the_origins_queue() {
        let kept = entry(
            &ask_entry(),
            &resolved("answered", Some(false), None),
            None,
            NOW,
        )
        .unwrap();
        let options = &kept.questions[0].predefined_options;
        assert_eq!(options[2].text, "from the queue");
        assert!(options.iter().all(|option| option.todo_id.is_none()));
    }

    #[test]
    fn a_cancel_this_mac_sent_is_a_cancel_without_answers() {
        let sent = submission(json!({ "action": "cancel" }));
        let kept = entry(
            &ask_entry(),
            &resolved("answered", Some(true), None),
            Some(&sent),
            NOW,
        )
        .unwrap();
        assert_eq!(kept.action, ChannelAction::Cancel);
        assert!(kept.answers.is_empty());
        assert_eq!(kept.channel, "popup");
        assert_eq!(kept.remote.unwrap().outcome, RemoteOutcome::Answered);
    }

    #[test]
    fn a_win_whose_answer_was_lost_is_still_a_win() {
        let kept = entry(
            &ask_entry(),
            &resolved("answered", Some(true), None),
            None,
            NOW,
        )
        .unwrap();
        assert_eq!(kept.action, ChannelAction::Send);
        assert!(kept.answers.is_empty());
        assert_eq!(kept.remote.unwrap().outcome, RemoteOutcome::Answered);
    }

    #[test]
    fn a_request_another_device_answered_keeps_the_request_and_who_won() {
        for (how, by, expected_by) in [
            ("answeredElsewhere", Some("iPhone 15"), Some("iPhone 15")),
            ("answeredElsewhere", Some("  "), None),
            // The origin's own popup or an IM channel: no name to give.
            ("answered", None, None),
        ] {
            let kept = entry(&ask_entry(), &resolved(how, Some(false), by), None, NOW).unwrap();
            assert!(!crate::history::is_own(&kept));
            assert_eq!(kept.device_name, None);
            assert_eq!(kept.platform, None);
            let remote = kept.remote.as_ref().unwrap();
            assert_eq!(remote.outcome, RemoteOutcome::AnsweredElsewhere, "{how}");
            assert_eq!(remote.by.as_deref(), expected_by, "{how}");
            assert_eq!(kept.channel, "remote");
            assert_eq!(kept.action, ChannelAction::Cancel);
            assert!(kept.answers.is_empty());
            assert_eq!(kept.message.text, "Pick the next step");
            assert_eq!(kept.questions.len(), 2);
        }
    }

    #[test]
    fn the_other_endings_are_told_apart() {
        let mut origin_gone = resolved("expired", Some(false), None);
        origin_gone.cancel_reason = Some(ORIGIN_UNRESOLVED.into());
        let mut caller_left = resolved("cancelled", Some(false), None);
        caller_left.cancel_reason = Some("caller_disconnected".into());
        for (outcome, expected) in [
            (
                resolved("expired", Some(false), None),
                RemoteOutcome::Expired,
            ),
            (caller_left, RemoteOutcome::Cancelled),
            (origin_gone, RemoteOutcome::Ended),
            (resolved("something-new", None, None), RemoteOutcome::Ended),
        ] {
            let kept = entry(&ask_entry(), &outcome, None, NOW).unwrap();
            assert_eq!(kept.remote.unwrap().outcome, expected, "{}", outcome.how);
        }
    }

    #[test]
    fn what_is_not_an_ask_or_never_happened_to_the_request_is_not_kept() {
        let unpaired = wire::ResolvedOutcome {
            cancel_reason: Some(UNPAIRED.into()),
            ..resolved("cancelled", Some(false), None)
        };
        assert!(entry(&ask_entry(), &unpaired, None, NOW).is_none());
        // A permission card is a decision on a tool call and no reply, whoever decided it.
        let card = mirror_entry("permission", "/Users/me/app", true);
        for outcome in [
            resolved("answered", Some(true), None),
            resolved("answeredElsewhere", Some(false), Some("iPhone 15")),
            resolved("cancelled", Some(false), None),
        ] {
            assert!(
                entry(&card, &outcome, None, NOW).is_none(),
                "{}",
                outcome.how
            );
        }
    }

    #[test]
    fn a_stop_card_is_kept_like_the_one_this_mac_asks_itself() {
        let sent = submission(json!({ "answers": [{ "q": 0, "sel": [0], "text": "" }] }));
        let card = mirror_entry("stop", "/Users/me/app", true);
        let kept = entry(
            &card,
            &resolved("answered", Some(true), None),
            Some(&sent),
            NOW,
        )
        .expect("a Stop card is an ask whose reply is recorded where it is asked");
        assert_eq!(kept.answers[0].selected_options, ["alpha"]);
        assert_eq!(kept.remote.unwrap().outcome, RemoteOutcome::Answered);
    }

    #[test]
    fn a_note_is_kept_when_handled_here_or_on_another_device() {
        let note = mirror_entry("note", "/Users/me/app", true);
        let handled = entry(&note, &resolved("answered", Some(true), None), None, NOW).unwrap();
        assert!(handled.r#async);
        assert_eq!(handled.channel, "popup");
        assert_eq!(handled.action, ChannelAction::Send);
        assert_eq!(handled.asked_at_ms, Some(1_700_000_000_000));
        assert_eq!(handled.timestamp_ms, NOW - 1_000);
        assert_eq!(handled.remote.unwrap().outcome, RemoteOutcome::Answered);

        for (how, by, expected_by) in [
            ("answeredElsewhere", Some("iPhone 15"), Some("iPhone 15")),
            ("answeredElsewhere", Some("  "), None),
            // Handled on the origin's own popup or an IM channel.
            ("answered", None, None),
        ] {
            let kept = entry(&note, &resolved(how, Some(false), by), None, NOW)
                .unwrap_or_else(|| panic!("note settled via {how} should be kept"));
            assert!(!crate::history::is_own(&kept));
            assert!(kept.r#async);
            assert!(!kept.away_report);
            assert_eq!(kept.note_id, None);
            assert_eq!(kept.winner_device, None);
            assert_eq!(kept.device_name, None);
            assert_eq!(kept.platform, None);
            assert_eq!(kept.channel, "remote");
            assert_eq!(kept.action, ChannelAction::Cancel);
            assert!(kept.answers.is_empty());
            assert_eq!(kept.asked_at_ms, Some(1_700_000_000_000));
            assert_eq!(kept.timestamp_ms, NOW - 1_000);
            assert_eq!(kept.message.text, "Pick the next step");
            let remote = kept.remote.as_ref().unwrap();
            assert_eq!(remote.outcome, RemoteOutcome::AnsweredElsewhere, "{how}");
            assert_eq!(remote.by.as_deref(), expected_by, "{how}");
        }

        // A note whose body had not arrived yet still records its preview when settled elsewhere.
        let summary_only = mirror_entry("note", "/Users/me/app", false);
        let kept_preview = entry(
            &summary_only,
            &resolved("answeredElsewhere", Some(false), Some("iPhone 15")),
            None,
            NOW,
        )
        .expect("summary-only remote note settled elsewhere should be kept");
        assert!(kept_preview.r#async);
        assert_eq!(kept_preview.message.text, "Pick the next step");
        assert_eq!(
            kept_preview.remote.unwrap().outcome,
            RemoteOutcome::AnsweredElsewhere
        );

        // An away report note settled elsewhere keeps its away_report mark.
        let away = mirror_entry("note", "/Users/me/app", true);
        away.mirror
            .lock()
            .unwrap()
            .view
            .as_mut()
            .unwrap()
            .ask
            .as_mut()
            .unwrap()
            .away_report = true;
        let kept_away = entry(
            &away,
            &resolved("answeredElsewhere", Some(false), Some("iPhone 15")),
            None,
            NOW,
        )
        .expect("away report settled elsewhere should be kept");
        assert!(kept_away.r#async);
        assert!(kept_away.away_report);
        assert_eq!(
            kept_away.remote.unwrap().outcome,
            RemoteOutcome::AnsweredElsewhere
        );
    }

    #[test]
    fn a_note_that_was_not_handled_anywhere_is_not_kept() {
        let note = mirror_entry("note", "/Users/me/app", true);
        let mut origin_gone = resolved("expired", Some(false), None);
        origin_gone.cancel_reason = Some(ORIGIN_UNRESOLVED.into());
        let mut caller_left = resolved("cancelled", Some(false), None);
        caller_left.cancel_reason = Some("caller_disconnected".into());
        let mut unpaired = resolved("cancelled", Some(false), None);
        unpaired.cancel_reason = Some(UNPAIRED.into());
        for outcome in [
            resolved("expired", Some(false), None),
            resolved("cancelled", Some(false), None),
            caller_left,
            origin_gone,
            resolved("something-new", None, None),
            unpaired,
        ] {
            assert!(
                entry(&note, &outcome, None, NOW).is_none(),
                "unhandled note outcome {} should not be kept",
                outcome.how
            );
        }
        let local_cancel = submission(json!({ "action": "cancel" }));
        assert!(entry(
            &note,
            &resolved("answered", Some(true), None),
            Some(&local_cancel),
            NOW
        )
        .is_none());
    }

    #[test]
    fn a_request_whose_body_never_arrived_is_kept_with_its_preview() {
        let kept = entry(
            &mirror_entry("ask", "/Users/me/app", false),
            &resolved("answeredElsewhere", Some(false), Some("Mini")),
            None,
            NOW,
        )
        .unwrap();
        assert_eq!(kept.message.text, "Pick the next step");
        assert!(kept.questions.is_empty());
    }

    #[test]
    fn the_time_is_the_origins_but_never_later_than_now() {
        let at = |resolved_at_ms: i64| wire::ResolvedOutcome {
            resolved_at_ms,
            ..resolved("answered", Some(false), None)
        };
        let stamp = |outcome: &wire::ResolvedOutcome| {
            entry(&ask_entry(), outcome, None, NOW)
                .unwrap()
                .timestamp_ms
        };
        assert_eq!(stamp(&at(NOW - 60_000)), NOW - 60_000);
        assert_eq!(stamp(&at(NOW + 60_000)), NOW);
        assert_eq!(stamp(&at(0)), NOW);
    }

    #[test]
    fn remote_history_compacts_pictures_and_omits_transfer_fields() {
        let picture =
            image::RgbImage::from_fn(240, 240, |x, y| image::Rgb([((x * y) % 256) as u8; 3]));
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 55)
            .encode_image(&picture)
            .unwrap();
        assert!(jpeg.len() > wire::HISTORY_THUMB_MAX_BYTES);
        let remote = ask_entry();
        {
            let mut mirror = remote.mirror.lock().unwrap();
            let view = mirror.view.as_mut().unwrap();
            let asset = json!({
                "assetId": "photo", "name": "photo.jpg", "mime": "image/jpeg",
                "size": jpeg.len(), "isImage": true, "thumb": crypto::b64u(&jpeg),
                "sha256": "abc", "preview": true, "projectFileLinks": true
            });
            let files = &mut view.ask.as_mut().unwrap().message.files;
            files[0].thumb = Some(crypto::b64u(&jpeg));
            files.push(serde_json::from_value(asset.clone()).unwrap());
            view.inline_assets = serde_json::from_value(json!([
                {"refKeys": ["photo.jpg"], "status": "file", "asset": asset},
                {"refKeys": ["missing.jpg"], "status": "missing"}
            ]))
            .unwrap();
        }
        let kept = entry(&remote, &resolved("answered", Some(false), None), None, NOW).unwrap();
        let line = serde_json::to_value(&kept).unwrap();
        let back: HistoryEntry = serde_json::from_value(line.clone()).unwrap();
        assert_eq!(back.remote, kept.remote);
        let stored = &line["remote"];
        let inline = &stored["inlineAssets"];
        assert_eq!(inline[1]["status"], "missing");
        let asset = &inline[0]["asset"];
        for key in ["sha256", "preview", "projectFileLinks"] {
            assert!(asset.get(key).is_none());
        }
        let thumbs = &stored["attachmentThumbs"];
        assert_eq!(thumbs.as_object().unwrap().len(), 1);
        assert_eq!(asset["thumb"], thumbs["photo"]);
        let bytes = crypto::b64u_decode(thumbs["photo"].as_str().unwrap()).unwrap();
        assert!(bytes.len() <= wire::HISTORY_THUMB_MAX_BYTES);
        assert!(image::load_from_memory(&bytes).is_ok());
        assert!(compact_thumb("!").is_none());
        assert!(compact_thumb("dGh1bWI").is_none());
    }

    #[test]
    fn a_remote_entry_survives_the_store_and_leaves_local_ones_alone() {
        let kept = entry(
            &ask_entry(),
            &resolved("answeredElsewhere", Some(false), Some("iPhone 15")),
            None,
            NOW,
        )
        .unwrap();
        let line = serde_json::to_value(&kept).unwrap();
        assert_eq!(line["remote"]["outcome"], "answeredElsewhere");
        assert_eq!(line["remote"]["by"], "iPhone 15");
        assert_eq!(line["remote"]["hostId"], "mac-a");
        assert!(line["remote"].get("inlineAssets").is_none());
        assert!(line["remote"].get("attachmentThumbs").is_none());
        let back: HistoryEntry = serde_json::from_value(line).unwrap();
        assert_eq!(back.remote, kept.remote);

        // Entries written before the field existed read back as local ones, and local ones do not write it.
        let local: HistoryEntry =
            serde_json::from_value(json!({ "id": "old", "timestampMs": 1, "action": "send" }))
                .unwrap();
        assert_eq!(local.remote, None);
        assert!(serde_json::to_value(&local)
            .unwrap()
            .get("remote")
            .is_none());
    }
}
